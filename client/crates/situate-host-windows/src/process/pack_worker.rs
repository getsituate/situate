use std::{io, os::windows::fs::OpenOptionsExt, thread, time::Instant};

use situate_host_api::pack_worker::PackWorkerHost;
use windows_sys::Win32::{
    Security::{
        FreeSid, GetTokenInformation,
        Isolation::{CreateAppContainerProfile, DeleteAppContainerProfile},
        PSID, SECURITY_CAPABILITIES, TOKEN_QUERY, TokenIsAppContainer,
    },
    Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ},
    System::{
        JobObjects::{
            JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
            JOB_OBJECT_LIMIT_PROCESS_TIME,
        },
        Threading::{
            GetCurrentProcess, OpenProcessToken, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
        },
    },
};

use super::*;

pub struct Host;

impl PackWorkerHost for Host {
    const MODE: &'static str = "situate_pack_worker_v1";

    fn is_isolated() -> bool {
        let mut token = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return false;
        }
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut isolated = 0u32;
        let mut len = 0;
        let result = unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenIsAppContainer,
                (&raw mut isolated).cast(),
                size_of_val(&isolated) as u32,
                &mut len,
            )
        };
        result != 0 && isolated == 1
    }

    fn run<T>(
        deadline: Instant,
        send: impl FnOnce(File) -> io::Result<()> + Send,
        receive: impl FnOnce(File) -> io::Result<T>,
    ) -> io::Result<T> {
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let job = limited_job()?;
        let (process, input, output, _profile) = spawn(&job)?;
        thread::scope(|scope| {
            // Neither half of a full-duplex pipe exchange may block the deadline.
            let watchdog =
                thread::Builder::new().spawn_scoped(scope, || wait(&process, &job, deadline))?;
            let writer = thread::Builder::new().spawn_scoped(scope, move || send(input))?;
            let result = receive(output);
            if result.is_err() {
                unsafe { TerminateJobObject(job.as_raw_handle(), TERMINATED_EXIT_CODE) };
            }
            let status = watchdog.join().map_err(|_| io::ErrorKind::Other)??;
            let written = writer.join().map_err(|_| io::ErrorKind::Other)?;
            let value = result?;
            written?;
            if status != 0 {
                return Err(io::Error::other("Pack worker failed"));
            }
            Ok(value)
        })
    }
}

fn wait(process: &OwnedHandle, job: &OwnedHandle, deadline: Instant) -> io::Result<u32> {
    let ms = deadline
        .saturating_duration_since(Instant::now())
        .as_millis()
        .min(15_000);
    let handle = process.as_raw_handle();
    match unsafe { WaitForSingleObject(handle, ms as u32) } {
        WAIT_OBJECT_0 => {
            let mut status = 0;
            if unsafe { GetExitCodeProcess(handle, &mut status) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(status)
        }
        result => {
            unsafe {
                TerminateJobObject(job.as_raw_handle(), TERMINATED_EXIT_CODE);
                WaitForSingleObject(handle, CLEANUP_TIMEOUT.as_millis() as u32);
            }
            Err(if result == WAIT_TIMEOUT {
                io::ErrorKind::TimedOut
            } else {
                io::ErrorKind::Other
            }
            .into())
        }
    }
}

fn failed(_: ShellError) -> io::Error {
    io::Error::other("Cannot prepare an isolated pack worker")
}

fn limited_job() -> io::Result<OwnedHandle> {
    let job = owned_job().map_err(failed)?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    let basic = &mut limits.BasicLimitInformation;
    basic.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_PROCESS_TIME;
    basic.ActiveProcessLimit = 1;
    basic.PerProcessUserTimeLimit = 15 * 10_000_000;
    limits.ProcessMemoryLimit = 128 * 1024 * 1024;
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

#[cfg(test)]
mod tests;

struct Container {
    name: Vec<u16>,
    sid: PSID,
}

impl Drop for Container {
    fn drop(&mut self) {
        unsafe {
            FreeSid(self.sid);
            DeleteAppContainerProfile(self.name.as_ptr());
        }
    }
}

fn spawn(job: &OwnedHandle) -> io::Result<(OwnedHandle, File, File, Container)> {
    // Hold the installed image against replacement until CreateProcessW returns.
    let image = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(std::env::current_exe()?)?;
    crate::fs::check_single_link_record(&image)?;
    let path = crate::fs::handle_path(&image)?;
    crate::fs::check_cap_std_mutation_path(&path)?;
    let executable = wide(dunce::simplified(&path).as_os_str()).map_err(failed)?;
    let mut command = wide(format!("situate.exe {}", Host::MODE).as_ref()).map_err(failed)?;
    let cwd = wide(
        system_path(GetSystemDirectoryW)
            .ok_or(io::ErrorKind::NotFound)?
            .as_os_str(),
    )
    .map_err(failed)?;
    let env = environment().map_err(failed)?;

    // A fresh profile cannot inherit grants or loopback exemptions from an earlier run.
    let name = wide(format!("Situate.Pack.{}", uuid::Uuid::new_v4()).as_ref()).map_err(failed)?;
    let mut sid = null_mut();
    let hr = unsafe {
        CreateAppContainerProfile(
            name.as_ptr(),
            name.as_ptr(),
            name.as_ptr(),
            null(),
            0,
            &mut sid,
        )
    };
    if hr < 0 {
        return Err(io::Error::from_raw_os_error(hr));
    }
    let container = Container { name, sid };
    let capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: container.sid,
        ..Default::default()
    };
    let (reader, input) = pipe(true).map_err(failed)?;
    let (writer, output) = pipe(false).map_err(failed)?;
    let handles = [reader.as_raw_handle(), writer.as_raw_handle()];
    let jobs = [job.as_raw_handle()];
    let mut attributes = Attributes::new(3).map_err(failed)?;
    unsafe {
        attributes
            .set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)
            .map_err(failed)?;
        attributes
            .set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)
            .map_err(failed)?;
        attributes
            .set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &capabilities)
            .map_err(failed)?;
    }
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of_val(&startup) as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    // Keep stdout (including test harness output) out of the binary response.
    startup.StartupInfo.hStdError = handles[1];
    startup.lpAttributeList = attributes.as_ptr();
    let mut info = PROCESS_INFORMATION::default();
    if unsafe {
        CreateProcessW(
            executable.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
            env.as_ptr().cast(),
            cwd.as_ptr(),
            (&raw const startup).cast(),
            &mut info,
        )
    } == 0
    {
        return Err(io::Error::other(format!(
            "Cannot start pack worker: {}",
            io::Error::last_os_error()
        )));
    }
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    drop(unsafe { OwnedHandle::from_raw_handle(info.hThread) });
    Ok((process, input.into(), output.into(), container))
}
