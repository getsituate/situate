use crate::{
    actions::{CommandSpec, browser_target},
    owned::{OwnedProcesses, kill_child_group},
    sync_service, text,
};
use nix::{
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use std::{io, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    sync::{mpsc, watch},
    task::JoinHandle,
};

struct Foreground {
    previous: i32,
    handler: nix::libc::sighandler_t,
}
impl Foreground {
    fn give_to(pid: u32) -> io::Result<Self> {
        // Ignore job-control suspension only while transferring the terminal.
        unsafe {
            let previous = nix::libc::tcgetpgrp(0);
            let handler = nix::libc::signal(nix::libc::SIGTTOU, nix::libc::SIG_IGN);
            if nix::libc::tcsetpgrp(0, pid as i32) == -1 {
                nix::libc::signal(nix::libc::SIGTTOU, handler);
                return Err(io::Error::last_os_error());
            }
            nix::libc::kill(-(pid as i32), nix::libc::SIGCONT);
            Ok(Self { previous, handler })
        }
    }
}
impl Drop for Foreground {
    fn drop(&mut self) {
        unsafe {
            nix::libc::tcsetpgrp(0, self.previous);
            nix::libc::signal(nix::libc::SIGTTOU, self.handler);
        }
    }
}

pub const REPORT_LIMIT: usize = 8 * 1024 * 1024;
const LINE_LIMIT: usize = 4096;
const STOP_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum Event {
    SyncReady(usize, sync_service::Endpoints),
    SyncEnding(usize),
    Followup(usize),
    Output(usize, String),
    Finished(usize, Outcome),
}
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub code: Option<i32>,
    pub cancelled: bool,
    pub report: Vec<u8>,
    pub error: Option<String>,
    // None leaves the project's last known cleanup state unchanged.
    pub sync_shutdown_confirmed: Option<bool>,
}
impl Outcome {
    pub fn success(&self) -> bool {
        self.code == Some(0) && !self.cancelled && self.error.is_none()
    }
}

pub fn clean(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&strip_ansi_escapes::strip(bytes))
        .chars()
        .filter(|c| !c.is_control() || *c == '\t')
        .collect()
}

struct Capture {
    bytes: Vec<u8>,
    overflow: bool,
}
async fn read_output(
    mut pipe: impl AsyncRead + Unpin,
    id: usize,
    tx: mpsc::Sender<Event>,
    report: bool,
    events: bool,
) -> io::Result<Capture> {
    let mut buffer = [0; 4096];
    let mut capture = Capture {
        bytes: Vec::new(),
        overflow: false,
    };
    let mut line = Vec::new();
    loop {
        let n = pipe.read(&mut buffer).await?;
        if n == 0 {
            break;
        }
        if report {
            let available = REPORT_LIMIT.saturating_sub(capture.bytes.len());
            capture.bytes.extend_from_slice(&buffer[..n.min(available)]);
            capture.overflow |= n > available;
        }
        if !report || events {
            for byte in &buffer[..n] {
                if *byte == b'\n' || *byte == b'\r' || line.len() >= LINE_LIMIT {
                    if !line.is_empty() {
                        if tx.send(Event::Output(id, clean(&line))).await.is_err() {
                            return Ok(capture);
                        }
                        line.clear();
                    }
                    if *byte == b'\n' || *byte == b'\r' {
                        continue;
                    }
                }
                line.push(*byte);
            }
        }
    }
    if !line.is_empty() {
        let _ = tx.send(Event::Output(id, clean(&line))).await;
    }
    Ok(capture)
}

fn force_stop(child: &mut Child, outcome: &mut Outcome) {
    if let Err(error) = kill_child_group(child) {
        let detail = format!("{}: {error}", text::PROCESS_STOP_FAILED);
        if let Some(previous) = &mut outcome.error {
            previous.push_str("; ");
            previous.push_str(&detail);
        } else {
            outcome.error = Some(detail);
        }
    }
}

async fn cancelled(stop: &mut watch::Receiver<bool>) {
    if *stop.borrow() {
        return;
    }
    let _ = stop.changed().await;
}

pub async fn execute(
    spec: CommandSpec,
    id: usize,
    tx: mpsc::Sender<Event>,
    mut stop: watch::Receiver<bool>,
) -> Outcome {
    if *stop.borrow() {
        return Outcome {
            cancelled: true,
            ..Outcome::default()
        };
    }
    let mut command = Command::new(&spec.program);
    if let Some(sync) = &spec.sync_service {
        sync.configure(&mut command);
    }
    command
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(if spec.interactive {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
        .stdout(if spec.interactive {
            Stdio::inherit()
        } else if spec.handoff {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stderr(if spec.interactive {
            Stdio::inherit()
        } else if spec.handoff {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .env("NO_COLOR", "1")
        .env("FORCE_COLOR", "0")
        .kill_on_drop(true)
        .process_group(0);
    if let Some(target) = &spec.backend_target {
        let receipt = match sync_service::open_target(target) {
            Ok(file) => file,
            Err(error) => {
                return Outcome {
                    error: Some(format!("{}: {error}", text::SYNC_READY_FAILED)),
                    ..Outcome::default()
                };
            }
        };
        command.env_clear().stdin(receipt);
        for name in ["PATH", "HOME"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
    }
    command.env_remove(crate::application_logs::MANIFEST_ENV);
    command.env_remove("SITUATE_TEST_WORKSPACES_DIR");
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(|name| {
            name.eq_ignore_ascii_case(sync_service::API_URL_ENV)
                || name.eq_ignore_ascii_case(sync_service::API_CA_ENV)
                || name.eq_ignore_ascii_case(sync_service::SERVICE_NAMESPACE_ENV)
                || name.eq_ignore_ascii_case("SITUATE_DEV_SYNC_PROFILE")
        }) {
            command.env_remove(name);
        }
    }
    if let Some(instance) = &spec.desktop {
        command.args(["--", &format!("--dev-client-profile={}", instance.profile)]);
        if let Some((api, stopped)) = &spec.desktop_sync
            && !*stopped.borrow()
        {
            command.args([
                &format!("--dev-sync-api-url={}", api.url),
                &format!("--dev-sync-api-ca={}", api.ca),
                &format!("--dev-sync-api-namespace={}", api.namespace),
            ]);
        }
    }
    if let Some(path) = &spec.diagnostics_manifest {
        command.env(crate::application_logs::MANIFEST_ENV, path);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            return Outcome {
                error: Some(format!("{} ({}): {e}", text::START_FAILED, spec.program)),
                ..Outcome::default()
            };
        }
    };
    let mut outcome = Outcome::default();
    let _foreground = if spec.interactive {
        match Foreground::give_to(child.id().expect("spawned editor")) {
            Ok(guard) => Some(guard),
            Err(error) => {
                outcome.error = Some(error.to_string());
                force_stop(&mut child, &mut outcome);
                let _ = child.wait().await;
                return outcome;
            }
        }
    } else {
        None
    };
    let sync = spec.sync_service.is_some();
    let mut owned = match OwnedProcesses::new(child.id().expect("spawned child has an id")) {
        Ok(owned) => Some(owned),
        Err(error) => {
            outcome.error = Some(format!("{}: {error}", text::PROCESS_TABLE));
            if !sync {
                force_stop(&mut child, &mut outcome);
                let _ = child.wait().await;
                return outcome;
            }
            None
        }
    };
    let stdout: Box<dyn AsyncRead + Send + Unpin> = child.stdout.take().map_or_else(
        || Box::new(tokio::io::empty()) as _,
        |pipe| Box::new(pipe) as _,
    );
    let stderr: Box<dyn AsyncRead + Send + Unpin> = child.stderr.take().map_or_else(
        || Box::new(tokio::io::empty()) as _,
        |pipe| Box::new(pipe) as _,
    );
    let mut stdout = tokio::spawn(read_output(
        stdout,
        id,
        tx.clone(),
        spec.report,
        spec.events,
    ));
    let mut stderr = tokio::spawn(read_output(stderr, id, tx.clone(), false, false));
    let mut ready = false;
    let mut portal = None;
    let mut refresh = tokio::time::interval(Duration::from_millis(200));
    refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let exited = loop {
        let Some(owned) = &mut owned else { break None };
        tokio::select! {
            status = child.wait() => break Some(status),
            () = cancelled(&mut stop) => {
                outcome.cancelled = true;
                break None;
            }
            _ = refresh.tick() => {
                if let Err(error) = owned.refresh() {
                    outcome.error = Some(format!("{}: {error}", text::PROCESS_TABLE));
                    if sync {
                        break None;
                    }
                    force_stop(&mut child, &mut outcome);
                    break Some(child.wait().await);
                }
                if !ready && let Some(sync) = &spec.sync_service {
                    match sync.endpoints() {
                        Ok(Some(endpoints)) => {
                            ready = true;
                            if sync_service::uses_mailpit() && !*stop.borrow() {
                                portal = Some(start_portal(&spec.cwd, &endpoints, id, tx.clone()));
                            } else if !*stop.borrow() {
                                let _ = tx.send(Event::Output(id, text::ADMIN_RELAY.into())).await;
                            }
                            let _ = tx.send(Event::SyncReady(id, endpoints)).await;
                        }
                        Ok(None) => {}
                        Err(error) => {
                            outcome.error = Some(format!("{}: {error}", text::SYNC_READY_FAILED));
                            break None;
                        }
                    }
                }
                // Slow inspections must yield before the enclosing browser loop polls cancellation.
                refresh.reset();
            }
        }
    };
    let exited = if sync {
        if let Some((cancel, _)) = &portal {
            cancel.send_replace(true);
        }
        let _ = tx.send(Event::SyncEnding(id)).await;
        // A successful exit before SIGTERM does not confirm cleanup.
        exited.or_else(|| child.try_wait().transpose())
    } else {
        exited
    };
    let mut stop_deadline = None;
    let mut shutdown_confirmed = false;
    let status = if let Some(status) = exited {
        status
    } else {
        let deadline = tokio::time::Instant::now() + STOP_GRACE;
        stop_deadline = Some(deadline);
        let signal = if sync {
            // Let the launcher stop its own Compose project without interrupting Docker.
            let pid = child.id().expect("launcher has not been reaped");
            kill(Pid::from_raw(pid as i32), Signal::SIGTERM).map_err(io::Error::from)
        } else {
            owned
                .as_mut()
                .expect("non-sync process owner")
                .signal(Signal::SIGTERM)
        };
        if let Err(error) = signal {
            outcome.error.get_or_insert_with(|| error.to_string());
            force_stop(&mut child, &mut outcome);
            child.wait().await
        } else {
            match tokio::time::timeout_at(deadline, child.wait()).await {
                Ok(status) => {
                    shutdown_confirmed = status.as_ref().is_ok_and(|status| status.success());
                    status
                }
                Err(_) => {
                    force_stop(&mut child, &mut outcome);
                    child.wait().await
                }
            }
        }
    };
    match status {
        Ok(status) => outcome.code = status.code(),
        Err(e) => {
            outcome.error.get_or_insert_with(|| e.to_string());
        }
    }
    if !sync {
        outcome.cancelled |= *stop.borrow();
    }
    if let Some(mut owned) = owned {
        owned.forget_root();
        // Launchers can exit before their applications finish flushing on SIGTERM.
        if let Some(deadline) = stop_deadline {
            while tokio::time::Instant::now() < deadline {
                match owned.has_live_processes() {
                    Ok(false) => break,
                    Err(error) => {
                        outcome.error.get_or_insert_with(|| error.to_string());
                        break;
                    }
                    Ok(true) => tokio::time::sleep(Duration::from_millis(50)).await,
                }
            }
        }
        // Successful browser handoffs outlive the console and do not retain its pipes.
        if !(spec.handoff && outcome.success())
            && let Err(error) = owned.signal(Signal::SIGKILL)
        {
            outcome.error.get_or_insert_with(|| error.to_string());
        }
        owned.disarm();
    }
    let drained = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(&mut stdout, &mut stderr)
    })
    .await;
    match drained {
        Ok((out, err)) => {
            for result in [out, err] {
                match result {
                    Ok(Ok(capture)) if capture.overflow => {
                        outcome
                            .error
                            .get_or_insert_with(|| text::REPORT_TOO_LARGE.into());
                    }
                    Ok(Ok(capture)) if !capture.bytes.is_empty() => outcome.report = capture.bytes,
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => {
                        outcome.error.get_or_insert_with(|| e.to_string());
                    }
                    Err(e) => {
                        outcome.error.get_or_insert_with(|| e.to_string());
                    }
                }
            }
        }
        Err(_) => {
            stdout.abort();
            stderr.abort();
            outcome
                .error
                .get_or_insert_with(|| text::PIPE_TIMEOUT.into());
        }
    }
    if sync {
        if let Some((_, worker)) = portal
            && let Err(error) = worker.await
        {
            outcome.error.get_or_insert_with(|| error.to_string());
        }
        outcome.sync_shutdown_confirmed = Some(shutdown_confirmed);
        if !outcome.cancelled && outcome.error.is_none() {
            outcome.error = Some(
                if ready {
                    text::SYNC_EXITED
                } else {
                    text::SYNC_EXITED_EARLY
                }
                .into(),
            );
        }
    } else {
        outcome.cancelled |= *stop.borrow();
    }
    outcome
}

fn start_portal(
    root: &std::path::Path,
    endpoints: &sync_service::Endpoints,
    id: usize,
    tx: mpsc::Sender<Event>,
) -> (watch::Sender<bool>, JoinHandle<()>) {
    let (cancel, stopped) = watch::channel(false);
    let mut spec = CommandSpec::new("node", &["client/scripts/admin-dev.mjs"], root);
    spec.backend_target = Some(endpoints.target_dir.join("admin"));
    let opener = browser_target(root, "");
    let worker = tokio::spawn(async move {
        let outcome = execute_with_browser(spec, opener, id, tx.clone(), stopped).await;
        if !outcome.cancelled {
            let mut message = text::ADMIN_EXITED.to_owned();
            if let Some(error) = outcome.error {
                message.push_str(&format!(": {error}"));
            } else if let Some(code) = outcome.code {
                message.push_str(&format!(" (exit code {code})"));
            }
            let _ = tx.send(Event::Output(id, message)).await;
        }
    });
    (cancel, worker)
}

fn preview_url(line: &str) -> Option<&str> {
    let url = line
        .strip_prefix(text::WEBSITE_READY)
        .or_else(|| line.strip_prefix(text::DBGATE_READY))
        .or_else(|| line.strip_prefix(text::ADMIN_READY))
        .or_else(|| line.strip_prefix(text::REQUIREMENTS_READY))
        .or_else(|| line.strip_prefix(text::SCREENSHOT_REVIEW_READY))?;
    let port = url.strip_prefix("http://127.0.0.1:")?.strip_suffix('/')?;
    if port.is_empty()
        || !port.bytes().all(|c| c.is_ascii_digit())
        || port.parse::<u16>().ok()? == 0
    {
        return None;
    }
    Some(url)
}

async fn execute_with_browser(
    spec: CommandSpec,
    mut opener: CommandSpec,
    id: usize,
    tx: mpsc::Sender<Event>,
    mut stop: watch::Receiver<bool>,
) -> Outcome {
    let (events, mut received) = mpsc::channel(128);
    let (cancel, stopped) = watch::channel(*stop.borrow());
    let command = execute(spec, id, events, stopped.clone());
    tokio::pin!(command);
    let mut browser: Option<JoinHandle<Outcome>> = None;
    let mut attempted = false;
    let mut failure = None;
    loop {
        tokio::select! {
            mut outcome = &mut command => {
                let _ = cancel.send(true);
                if let Some(worker) = browser {
                    let opened = worker.await.is_ok_and(|result| result.success());
                    if outcome.success() && !opened && !*stop.borrow() {
                        failure = Some(text::WEBSITE_OPEN_FAILED.into());
                    }
                }
                // The command may exit before its final output reaches the forwarding loop.
                while let Ok(event) = received.try_recv() {
                    let _ = tx.send(event).await;
                }
                if let Some(error) = failure {
                    outcome.error = Some(error);
                    outcome.cancelled = *stop.borrow();
                } else if outcome.success() && !attempted {
                    outcome.error = Some(text::WEBSITE_NOT_READY.into());
                }
                outcome.cancelled |= *stop.borrow();
                return outcome;
            }
            Some(event) = received.recv() => {
                if let Event::Output(_, ref line) = event
                    && !attempted && !*stopped.borrow() && !*stop.borrow()
                    && let Some(url) = preview_url(line)
                {
                    attempted = true;
                    opener.args = vec![url.into()];
                    // The opener is a sibling of the server, so server cleanup cannot adopt a successful browser handoff.
                    browser = Some(tokio::spawn(execute(opener.clone(), id, tx.clone(), stopped.clone())));
                }
                if tx.send(event).await.is_err() {
                    let _ = cancel.send(true);
                }
            }
            result = async { browser.as_mut().expect("active browser worker").await }, if browser.is_some() => {
                browser = None;
                match result {
                    Ok(outcome) if outcome.success() => {
                        let _ = tx.send(Event::Output(id, text::WEBSITE_OPENED.into())).await;
                    }
                    Ok(outcome) if outcome.cancelled && *stop.borrow() => {}
                    result => {
                        let detail = match result {
                            Ok(outcome) => outcome.error.unwrap_or_else(|| format!("{}: {:?}", text::EXIT, outcome.code)),
                            Err(error) => error.to_string(),
                        };
                        failure = Some(format!("{} {detail}", text::WEBSITE_OPEN_FAILED));
                        let _ = cancel.send(true);
                    }
                }
            }
            () = cancelled(&mut stop), if !*stopped.borrow() => {
                let _ = cancel.send(true);
            }
        }
    }
}

pub fn start(
    id: usize,
    spec: CommandSpec,
    after_success: Option<CommandSpec>,
    tx: mpsc::Sender<Event>,
    stop: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let execute_command = |spec: CommandSpec, stop| {
            let tx = tx.clone();
            async move {
                if spec.open_browser {
                    let opener = browser_target(&spec.cwd, "");
                    execute_with_browser(spec, opener, id, tx, stop).await
                } else {
                    execute(spec, id, tx, stop).await
                }
            }
        };
        let mut outcome = execute_command(spec, stop.clone()).await;
        if outcome.success()
            && let Some(next) = after_success
        {
            let browser_handoff = next.handoff;
            let _ = tx.send(Event::Followup(id)).await;
            let _ = tx
                .send(Event::Output(id, format!("> {}", next.display())))
                .await;
            outcome = execute_command(next, stop).await;
            if browser_handoff && !outcome.success() && !outcome.cancelled {
                outcome.error = Some(format!(
                    "{} {}",
                    text::OPEN_FAILED,
                    outcome.error.unwrap_or_default()
                ));
            }
        }
        let _ = tx.send(Event::Finished(id, outcome)).await;
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    async fn run(script: &str, report: bool) -> (Outcome, Vec<String>) {
        let (tx, mut rx) = mpsc::channel(128);
        let (_stop, stop) = watch::channel(false);
        let mut spec = CommandSpec::new("sh", &["-c", script], Path::new("/"));
        spec.report = report;
        let reader = tokio::spawn(async move {
            let mut lines = vec![];
            while let Some(Event::Output(_, line)) = rx.recv().await {
                lines.push(line);
            }
            lines
        });
        let outcome = execute(spec, 0, tx, stop).await;
        (outcome, reader.await.unwrap())
    }
    #[tokio::test]
    async fn captures_both_streams_and_nonzero_exit() {
        let (out, lines) = run("printf 'out\\n'; printf 'err\\n' >&2; exit 7", false).await;
        assert_eq!(out.code, Some(7));
        assert!(lines.contains(&"out".into()) && lines.contains(&"err".into()));
    }
    #[tokio::test]
    async fn keeps_json_stdout_separate_from_logs() {
        let (out, lines) = run(
            "printf '{\"status\":\"no-tests\"}'; printf 'progress\\n' >&2",
            true,
        )
        .await;
        assert_eq!(out.report, br#"{"status":"no-tests"}"#);
        assert_eq!(lines, ["progress"]);
    }
    #[tokio::test]
    async fn stops_the_owned_process_group_without_stopping_other_commands() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("child.pid");
        let script = format!("sleep 60 & echo $! > '{}'; wait", pid_file.display());
        let (tx, mut rx) = mpsc::channel(128);
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(execute(
            CommandSpec::new("sh", &["-c", &script], dir.path()),
            0,
            tx,
            stopped,
        ));
        let mut unrelated = Command::new("sleep")
            .arg("60")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while !pid_file.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let pid: i32 = std::fs::read_to_string(pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        stop.send(true).unwrap();
        while rx.recv().await.is_some() {}
        assert!(
            tokio::time::timeout(Duration::from_secs(8), task)
                .await
                .unwrap()
                .unwrap()
                .cancelled
        );
        assert!(unrelated.try_wait().unwrap().is_none());
        unrelated.kill().await.unwrap();
        // A terminated descendant can briefly remain as an init-owned zombie.
        let status = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&status.stdout);
        assert!(
            state.trim().is_empty() || state.trim().starts_with('Z'),
            "{state}"
        );
    }
    #[tokio::test]
    async fn missing_tool_is_a_visible_failure() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("situate-tool");
        let (tx, _rx) = mpsc::channel(1);
        let (_stop, stop) = watch::channel(false);
        let out = execute(
            CommandSpec::new(missing.to_str().unwrap(), &[], dir.path()),
            0,
            tx,
            stop,
        )
        .await;
        assert!(!out.success());
        assert!(!out.cancelled);
        assert!(out.report.is_empty());
        match (&out.error, out.code) {
            (Some(error), None) => assert!(error.contains(text::START_FAILED)),
            // User-mode emulators can report loader failure as a child exit.
            (None, Some(127)) => {}
            _ => panic!("Unexpected missing-tool outcome: {out:?}"),
        }
        let code = out.code;
        let mut run = crate::app::tests::fake_run(crate::actions::Task::Desktop);
        run.finish(out);
        assert_eq!(run.status, crate::app::Status::Failed);
        assert_eq!(run.code, code);
    }
    #[tokio::test]
    async fn rejected_command_is_a_visible_startup_failure() {
        let (tx, _rx) = mpsc::channel(1);
        let (_stop, stop) = watch::channel(false);
        let out = execute(CommandSpec::new("sh", &["\0"], Path::new("/")), 0, tx, stop).await;
        assert!(!out.success());
        assert!(!out.cancelled);
        assert!(out.code.is_none());
        assert!(out.report.is_empty());
        assert!(out.error.as_deref().unwrap().contains(text::START_FAILED));
        let mut run = crate::app::tests::fake_run(crate::actions::Task::Desktop);
        run.finish(out);
        assert_eq!(run.status, crate::app::Status::Failed);
        assert!(
            run.logs
                .iter()
                .any(|line| line.contains(text::START_FAILED))
        );
    }
    #[tokio::test]
    async fn exit_127_remains_a_failed_exit_rather_than_a_startup_rejection() {
        let (out, lines) = run("printf 'executed\\n'; exit 127", false).await;
        assert_eq!(lines, ["executed"]);
        assert_eq!(out.code, Some(127));
        assert!(!out.cancelled);
        assert!(!out.success());
        assert!(out.error.is_none());
        let mut run = crate::app::tests::fake_run(crate::actions::Task::Desktop);
        run.finish(out);
        assert_eq!(run.status, crate::app::Status::Failed);
        assert_eq!(run.code, Some(127));
        assert!(run.logs.is_empty());
    }
    #[tokio::test]
    async fn bounds_reports_and_splits_oversized_log_lines() {
        let (tx, mut rx) = mpsc::channel(16);
        let capture = read_output(
            tokio::io::repeat(b'x').take(REPORT_LIMIT as u64 + 1),
            0,
            tx.clone(),
            true,
            false,
        )
        .await
        .unwrap();
        assert!(capture.overflow);
        assert_eq!(capture.bytes.len(), REPORT_LIMIT);
        let bytes = vec![b'x'; LINE_LIMIT * 3 + 1];
        read_output(bytes.as_slice(), 0, tx, false, false)
            .await
            .unwrap();
        let mut lengths = vec![];
        while let Ok(Event::Output(_, line)) = rx.try_recv() {
            lengths.push(line.len());
        }
        assert_eq!(lengths, [LINE_LIMIT, LINE_LIMIT, LINE_LIMIT, 1]);
    }
    #[tokio::test]
    async fn successful_browser_handoff_preserves_the_opened_process() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, _rx) = mpsc::channel(16);
        let (_stop, stop) = watch::channel(false);
        let mut spec = CommandSpec::new(
            "sh",
            &["-c", "sleep 60 & echo $! > browser.pid"],
            dir.path(),
        );
        spec.handoff = true;
        let outcome = execute(spec, 0, tx, stop).await;
        let pid: i32 = std::fs::read_to_string(dir.path().join("browser.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let pid = nix::unistd::Pid::from_raw(pid);
        let alive = nix::sys::signal::kill(pid, None).is_ok();
        let _ = nix::sys::signal::kill(pid, Signal::SIGKILL);
        assert!(outcome.success(), "{outcome:?}");
        assert!(alive);
    }
    #[test]
    #[ignore]
    fn detached_fixture() {
        use std::os::unix::process::CommandExt;
        if !Path::new("fixture.enabled").exists() {
            return;
        }
        let mut command = if Path::new("fixture.cleanup").exists() {
            let mut command = std::process::Command::new("sh");
            // A foreground sleep can defer TERM after an earlier child was signalled.
            // The shell's builtin wait is interruptible, even for a replacement child.
            // Its isolated group lets the trap reap sleepers without a PID-assignment race.
            command.args([
                "-c",
                r#"trap 'trap "" TERM; kill -TERM 0; wait; sleep 0.15; echo cleaned > cleanup.done; exit 0' TERM
while :; do
    sleep 60 &
    echo ready > trap.ready
    wait
done"#,
            ]);
            command
        } else {
            let mut command = std::process::Command::new("sleep");
            command.arg("60");
            command
        };
        let mut child = command.process_group(0).spawn().unwrap();
        std::fs::write("detached.pid", child.id().to_string()).unwrap();
        child.wait().unwrap();
    }
    #[tokio::test]
    async fn cancellation_stops_detached_descendants() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("fixture.enabled"), "").unwrap();
        let executable = std::env::current_exe().unwrap();
        let (tx, mut rx) = mpsc::channel(128);
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(execute(
            CommandSpec::new(
                executable.to_str().unwrap(),
                &["--ignored", "--exact", "process::tests::detached_fixture"],
                dir.path(),
            ),
            0,
            tx,
            stopped,
        ));
        tokio::time::timeout(Duration::from_secs(5), async {
            while !dir.path().join("detached.pid").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let pid = std::fs::read_to_string(dir.path().join("detached.pid")).unwrap();
        stop.send(true).unwrap();
        while rx.recv().await.is_some() {}
        assert!(
            tokio::time::timeout(Duration::from_secs(8), task)
                .await
                .unwrap()
                .unwrap()
                .cancelled
        );
        let status = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", pid.trim()])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&status.stdout);
        let stopped = state.trim().is_empty() || state.trim().starts_with('Z');
        if !stopped {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(pid.trim().parse().unwrap()),
                Signal::SIGKILL,
            );
        }
        assert!(stopped, "{state}");
    }
    #[tokio::test]
    async fn stop_allows_descendant_cleanup_after_launcher_exits() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["fixture.enabled", "fixture.cleanup"] {
            std::fs::write(dir.path().join(file), "").unwrap();
        }
        let executable = std::env::current_exe().unwrap();
        let (tx, mut rx) = mpsc::channel(128);
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(execute(
            CommandSpec::new(
                executable.to_str().unwrap(),
                &["--ignored", "--exact", "process::tests::detached_fixture"],
                dir.path(),
            ),
            0,
            tx,
            stopped,
        ));
        tokio::time::timeout(Duration::from_secs(5), async {
            while !dir.path().join("trap.ready").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        stop.send(true).unwrap();
        while rx.recv().await.is_some() {}
        assert!(
            tokio::time::timeout(Duration::from_secs(8), task)
                .await
                .unwrap()
                .unwrap()
                .cancelled
        );
        assert!(dir.path().join("cleanup.done").exists());
    }
    #[test]
    fn preview_readiness_accepts_only_a_loopback_origin_with_a_valid_port() {
        assert_eq!(
            preview_url("Website preview: http://127.0.0.1:43127/"),
            Some("http://127.0.0.1:43127/")
        );
        assert_eq!(
            preview_url("Screenshot review: http://127.0.0.1:43127/"),
            Some("http://127.0.0.1:43127/")
        );
        for line in [
            "DbGate: https://example.com/",
            "Website preview: https://example.com/",
            "Website preview: http://127.0.0.1:0/",
            "Website preview: http://127.0.0.1:65536/",
            "Website preview: http://127.0.0.1:43127/private",
            "Website preview: http://127.0.0.1:43127/?token=private",
            "Website preview: http://127.0.0.1:43127/@example.com",
            "Website preview: http://127.0.0.1:43127/\n",
            "Website preview: http://127.0.0.1:+43127/",
            "Website preview: http://127.0.0.1:43127@evil/",
        ] {
            assert_eq!(preview_url(line), None, "{line}");
        }
    }
    #[test]
    fn strips_terminal_controls() {
        assert_eq!(clean(b"\x1b[31mred\x1b[0m\x07\x1b]52;c;secret\x07"), "red");
    }
}
