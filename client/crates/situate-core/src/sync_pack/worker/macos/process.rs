use std::{
    ffi::{CString, c_char, c_int},
    io,
    os::unix::{ffi::OsStrExt, io::AsRawFd, net::UnixStream},
    path::Path,
    ptr,
};

use super::{MODE, WALL_SECONDS};

#[cfg(test)]
mod tests;

unsafe extern "C" {
    fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
    fn sandbox_free_error(error: *mut c_char);
    fn posix_spawn_file_actions_addchdir_np(
        actions: *mut libc::posix_spawn_file_actions_t,
        path: *const c_char,
    ) -> c_int;
}

pub(super) fn restrict() -> io::Result<()> {
    unsafe { libc::alarm(WALL_SECONDS) };
    for (resource, maximum) in [
        (libc::RLIMIT_CPU, 8),
        (libc::RLIMIT_FSIZE, 0),
        (libc::RLIMIT_CORE, 0),
    ] {
        let mut current = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        syscall(unsafe { libc::getrlimit(resource, &mut current) })?;
        let limit = libc::rlimit {
            rlim_cur: current.rlim_cur.min(maximum),
            rlim_max: current.rlim_max.min(maximum),
        };
        syscall(unsafe { libc::setrlimit(resource, &limit) })?;
    }
    // The scan needs only its connected socket. No filesystem, network or fork
    // permission is needed; failure to apply the policy prevents parsing.
    let mut error = ptr::null_mut();
    let result = unsafe { sandbox_init(c"(version 1) (deny default)".as_ptr(), 0, &mut error) };
    if !error.is_null() {
        unsafe { sandbox_free_error(error) };
    }
    if result != 0 {
        return Err(io::Error::other("Pack worker sandbox unavailable"));
    }
    Ok(())
}

pub(super) fn suppress_sigpipe(channel: &UnixStream) -> io::Result<()> {
    syscall(unsafe {
        libc::setsockopt(
            channel.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_NOSIGPIPE,
            (&1 as *const c_int).cast(),
            size_of::<c_int>() as libc::socklen_t,
        )
    })
}

pub(super) struct Child(Option<libc::pid_t>);

impl Child {
    pub(super) fn spawn(path: &Path, channel: &UnixStream) -> io::Result<Self> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        let mode = CString::new(MODE)?;
        let argv = [path.as_ptr(), mode.as_ptr(), ptr::null()];
        let envp = [ptr::null_mut::<c_char>()];
        let fd = channel.as_raw_fd();
        if fd <= libc::STDERR_FILENO {
            return Err(io::Error::other(
                "Pack worker requires standard descriptors",
            ));
        }
        let mut settings = SpawnSettings::new()?;
        let mut pid = 0;
        // Unlike relying on every app dependency to set FD_CLOEXEC, the kernel
        // closes all descriptors not explicitly moved into the child here.
        unsafe {
            spawn_result(libc::posix_spawnattr_setflags(
                &mut settings.attributes,
                (libc::POSIX_SPAWN_CLOEXEC_DEFAULT
                    | libc::POSIX_SPAWN_SETSIGMASK
                    | libc::POSIX_SPAWN_SETSIGDEF) as i16,
            ))?;
            let mut mask = std::mem::zeroed();
            syscall(libc::sigemptyset(&mut mask))?;
            spawn_result(libc::posix_spawnattr_setsigmask(
                &mut settings.attributes,
                &mask,
            ))?;
            syscall(libc::sigaddset(&mut mask, libc::SIGALRM))?;
            spawn_result(libc::posix_spawnattr_setsigdefault(
                &mut settings.attributes,
                &mask,
            ))?;
            for standard in [libc::STDIN_FILENO, libc::STDOUT_FILENO] {
                spawn_result(libc::posix_spawn_file_actions_adddup2(
                    &mut settings.actions,
                    fd,
                    standard,
                ))?;
            }
            spawn_result(libc::posix_spawn_file_actions_addopen(
                &mut settings.actions,
                libc::STDERR_FILENO,
                c"/dev/null".as_ptr(),
                libc::O_WRONLY,
                0,
            ))?;
            spawn_result(posix_spawn_file_actions_addchdir_np(
                &mut settings.actions,
                c"/".as_ptr(),
            ))?;
            spawn_result(libc::posix_spawn(
                &mut pid,
                path.as_ptr(),
                &settings.actions,
                &settings.attributes,
                argv.as_ptr().cast(),
                envp.as_ptr(),
            ))?;
        }
        Ok(Self(Some(pid)))
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<c_int>> {
        let pid = self.0.expect("worker still running");
        let mut status = 0;
        match unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) } {
            0 => Ok(None),
            -1 => {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    return Ok(None);
                }
                if error.raw_os_error() == Some(libc::ECHILD) {
                    self.0 = None;
                }
                Err(error)
            }
            _ => {
                self.0 = None;
                Ok(Some(status))
            }
        }
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            // A child we have not reaped still owns its PID.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            while unsafe { libc::waitpid(pid, ptr::null_mut(), 0) } == -1
                && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
            {}
        }
    }
}

struct SpawnSettings {
    attributes: libc::posix_spawnattr_t,
    actions: libc::posix_spawn_file_actions_t,
}

impl SpawnSettings {
    fn new() -> io::Result<Self> {
        let mut attributes = ptr::null_mut();
        let mut actions = ptr::null_mut();
        unsafe {
            spawn_result(libc::posix_spawnattr_init(&mut attributes))?;
            if let Err(error) = spawn_result(libc::posix_spawn_file_actions_init(&mut actions)) {
                libc::posix_spawnattr_destroy(&mut attributes);
                return Err(error);
            }
        }
        Ok(Self {
            attributes,
            actions,
        })
    }
}

impl Drop for SpawnSettings {
    fn drop(&mut self) {
        unsafe {
            libc::posix_spawn_file_actions_destroy(&mut self.actions);
            libc::posix_spawnattr_destroy(&mut self.attributes);
        }
    }
}

fn syscall(result: c_int) -> io::Result<()> {
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn spawn_result(result: c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result))
    }
}
