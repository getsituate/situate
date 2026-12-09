use situate_core::platform::process::*;
use std::ffi::{CString, c_char, c_int, c_void};
#[cfg(not(ios_shell_worker))]
use std::io::Write;
use std::io::{PipeReader, Read};
use std::os::fd::{AsRawFd, IntoRawFd};
use std::path::Path;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::unix::AsyncFd;
use tokio::sync::{Mutex, oneshot};
use tokio::time::{Instant, sleep, sleep_until};

static SHELL: Mutex<()> = Mutex::const_new(());

unsafe extern "C" {
    fn situate_ios_shell_available() -> c_int;
    fn situate_ios_shell_create() -> *mut c_void;
    fn situate_ios_shell_destroy(job: *mut c_void);
    fn situate_ios_shell_cancel(job: *mut c_void);
    fn situate_ios_shell_run(
        job: *mut c_void,
        cwd: *const c_char,
        command: *const c_char,
        stdout: c_int,
        stderr: c_int,
    ) -> c_int;
}

pub(crate) struct Job(NonNull<c_void>);

// The bridge synchronizes cancellation with command admission and completion.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    pub(crate) fn new() -> Result<Self, ShellError> {
        unsafe { NonNull::new(situate_ios_shell_create()) }
            .map(Self)
            .ok_or(ShellError::SpawnFailed)
    }

    fn cancel(&self) {
        unsafe { situate_ios_shell_cancel(self.0.as_ptr()) }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe { situate_ios_shell_destroy(self.0.as_ptr()) }
    }
}

pub(super) struct Host;

impl ProcessHost for Host {
    fn capability() -> ShellCapability {
        let available = unsafe { situate_ios_shell_available() } != 0;
        ShellCapability {
            available,
            platform: "ios",
            implementation: if available {
                "embeddedShell"
            } else {
                "unavailable"
            },
            interpreter: available.then(|| "dash".into()),
            interpreter_dialect: available.then_some("posixSh"),
            interpreter_args: if available { vec!["-c"] } else { vec![] },
            unavailable_reason: (!available).then_some("iosEmbeddedHostNotBundled"),
            ownership: match (available, cfg!(ios_shell_worker)) {
                (true, true) => "extensionProcess",
                (true, false) => "embeddedCommandTree",
                (false, _) => "none",
            },
            detached_descendants_contained: false,
            requires_path_backed_workspace: true,
            max_timeout_ms: MAX_TIMEOUT_MS,
            max_output_bytes_per_stream: MAX_OUTPUT_BYTES,
        }
    }

    fn script_args(prefix: &[&str], command: String) -> Vec<String> {
        prefix
            .iter()
            .map(|arg| (*arg).to_owned())
            .chain([command])
            .collect()
    }

    async fn execute(
        request: CommandRequest,
        cancellation: CancellationToken,
    ) -> Result<CommandResult, ShellError> {
        #[cfg(ios_shell_worker)]
        let activity = Arc::new(Job::new()?);
        execute(
            request,
            cancellation,
            #[cfg(ios_shell_worker)]
            activity,
        )
        .await
    }
}

fn capture_pipe() -> Result<(AsyncFd<PipeReader>, std::io::PipeWriter), ShellError> {
    let (read, write) = std::io::pipe().map_err(|_| ShellError::SpawnFailed)?;
    let fd = read.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(ShellError::SpawnFailed);
    }
    Ok((
        AsyncFd::new(read).map_err(|_| ShellError::SpawnFailed)?,
        write,
    ))
}

async fn capture(
    mut read: AsyncFd<PipeReader>,
    limit: usize,
    stop: CancellationToken,
) -> CommandOutput {
    let mut capture = Capture::default();
    let mut buffer = [0; 8192];
    loop {
        let mut ready = match tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            ready = read.readable_mut() => ready,
        } {
            Ok(ready) => ready,
            Err(_) => {
                capture.failed = true;
                break;
            }
        };
        match ready.try_io(|read| read.get_mut().read(&mut buffer)) {
            Ok(Ok(0)) => {
                capture.eof = true;
                break;
            }
            Ok(Ok(count)) => capture.append(&buffer[..count], limit),
            Ok(Err(error)) if error.kind() != std::io::ErrorKind::Interrupted => {
                capture.failed = true;
                break;
            }
            _ => {}
        }
    }
    capture.finish()
}

#[cfg(not(ios_shell_worker))]
fn embedded_command(source: &str) -> Result<(tempfile::NamedTempFile, CString), ShellError> {
    // Pass the script as a file, not through the embedded command dispatcher's quoting rules.
    let mut script = tempfile::NamedTempFile::new().map_err(|_| ShellError::SpawnFailed)?;
    script
        .write_all(source.as_bytes())
        .map_err(|_| ShellError::SpawnFailed)?;
    let path = script
        .path()
        .to_str()
        .filter(|path| !path.contains(['"', '\\']) && !path.chars().any(char::is_control))
        .ok_or(ShellError::SpawnFailed)?;
    let command = CString::new(format!("dash \"{path}\"")).map_err(|_| ShellError::SpawnFailed)?;
    Ok((script, command))
}

pub(super) async fn execute(
    request: CommandRequest,
    cancellation: CancellationToken,
    #[cfg(ios_shell_worker)] job: Arc<Job>,
) -> Result<CommandResult, ShellError> {
    let [flag, source] = request.args.as_slice() else {
        return Err(ShellError::InvalidRequest);
    };
    if request.executable != Path::new("dash")
        || flag != "-c"
        || !request.cwd.is_absolute()
        || source.contains('\0')
        || source.len() > 65_536
        || !(1..=MAX_TIMEOUT_MS).contains(&request.timeout_ms)
        || !(1..=MAX_OUTPUT_BYTES).contains(&request.output_limit_bytes)
    {
        return Err(ShellError::InvalidRequest);
    }
    if !Host::capability().available {
        return Err(ShellError::Unavailable);
    }
    let deadline = Instant::now() + Duration::from_millis(request.timeout_ms);
    let admission = tokio::select! {
        biased;
        _ = cancellation.cancelled() => return Ok(cancelled_before_start()),
        _ = sleep_until(deadline) => return Ok(CommandResult { outcome: CommandOutcome::TimedOut, ..cancelled_before_start() }),
        admission = SHELL.lock() => admission,
    };
    let cwd = CString::new(request.cwd.as_os_str().as_encoded_bytes())
        .map_err(|_| ShellError::InvalidRequest)?;
    #[cfg(not(ios_shell_worker))]
    let (script, command) = embedded_command(source)?;
    #[cfg(ios_shell_worker)]
    let command = CString::new(source.as_bytes()).map_err(|_| ShellError::InvalidRequest)?;
    let (stdout, out_write) = capture_pipe()?;
    let (stderr, err_write) = capture_pipe()?;
    #[cfg(not(ios_shell_worker))]
    let job = Arc::new(Job::new()?);
    let running = job.clone();
    let start_cancel = cancellation.clone();
    let (done, mut completed) = oneshot::channel();
    std::thread::Builder::new()
        .name("situate-ios-shell".into())
        .spawn(move || {
            let status = if start_cancel.is_cancelled() || Instant::now() >= deadline {
                drop((out_write, err_write));
                Err(if start_cancel.is_cancelled() {
                    CommandOutcome::Cancelled
                } else {
                    CommandOutcome::TimedOut
                })
            } else {
                // ios_system retains the first stream binding in thread-local state.
                Ok(unsafe {
                    situate_ios_shell_run(
                        running.0.as_ptr(),
                        cwd.as_ptr(),
                        command.as_ptr(),
                        out_write.into_raw_fd(),
                        err_write.into_raw_fd(),
                    )
                })
            };
            #[cfg(not(ios_shell_worker))]
            drop(script);
            drop(admission);
            let _ = done.send(status);
        })
        .map_err(|_| ShellError::SpawnFailed)?;
    let drain_stop = CancellationToken::new();
    let stdout = tokio::spawn(capture(
        stdout,
        request.output_limit_bytes,
        drain_stop.clone(),
    ));
    let stderr = tokio::spawn(capture(
        stderr,
        request.output_limit_bytes,
        drain_stop.clone(),
    ));
    let (outcome, status) = tokio::select! {
        biased;
        result = &mut completed => (CommandOutcome::Exited, result),
        _ = cancellation.cancelled() => {
            job.cancel();
            (CommandOutcome::Cancelled, completed.await)
        }
        _ = sleep_until(deadline) => {
            job.cancel();
            (CommandOutcome::TimedOut, completed.await)
        }
    };
    let drain = tokio::spawn(async move {
        sleep(Duration::from_millis(500)).await;
        drain_stop.cancel();
    });
    let (stdout, stderr) = tokio::join!(stdout, stderr);
    drain.abort();
    let status = match status.map_err(|_| ShellError::WaitFailed)? {
        Ok(status) => status,
        Err(outcome) => {
            return Ok(CommandResult {
                outcome,
                ..cancelled_before_start()
            });
        }
    };
    let outcome = match status {
        #[cfg(ios_shell_worker)]
        -3 => CommandOutcome::Cancelled,
        -1 => return Err(ShellError::SpawnFailed),
        value if value < 0 => return Err(ShellError::WaitFailed),
        _ => outcome,
    };
    Ok(CommandResult {
        outcome,
        exit_code: (outcome == CommandOutcome::Exited).then_some(status),
        signal: None,
        stdout: stdout.map_err(|_| ShellError::WaitFailed)?,
        stderr: stderr.map_err(|_| ShellError::WaitFailed)?,
    })
}
