use serde_json::{Value, json};
use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::FromRawFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tauri::{Manager, WebviewWindow};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const BUNDLE: &str = "com.getsituate.app.dev.shell-device-smoke";
const NOTE: &str = "ios-shell-note.txt";
const STARTED: &str = "ios-shell-started.txt";
const LATE: &str = "ios-shell-late.txt";

type Session = (
    situate_core::workspaces::Location,
    Arc<crate::files::Session>,
);
type Stage<T> = Result<T, &'static str>;

pub(crate) struct Test {
    run: Uuid,
    reopen: bool,
    documents: PathBuf,
}

impl Test {
    pub(crate) fn claim(app: &tauri::AppHandle) -> Stage<Self> {
        if app.config().identifier != BUNDLE {
            return Err("test-bundle");
        }
        let run = std::env::var("SITUATE_SHELL_DEVICE_RUN").map_err(|_| "test-run")?;
        let run = Uuid::parse_str(&run).map_err(|_| "test-run")?;
        let reopen = match std::env::var("SITUATE_SHELL_DEVICE_PHASE").as_deref() {
            Ok("exercise") => false,
            Ok("reopen") => true,
            _ => return Err("test-phase"),
        };
        let documents = app.path().document_dir().map_err(|_| "test-documents")?;
        Ok(Self {
            run,
            reopen,
            documents,
        })
    }

    fn workspace(&self) -> String {
        format!("Shell device {}", self.run.simple())
    }

    fn report_file(&self, reopen: bool) -> PathBuf {
        let name = if reopen { "reopen" } else { "exercise" };
        self.documents
            .join(format!("shell-device-{}-{name}.json", self.run))
    }

    pub(crate) fn start(self, app: tauri::AppHandle) {
        tauri::async_runtime::spawn(async move {
            let phase = if self.reopen { "reopen" } else { "exercise" };
            let result = self.run(app).await;
            let report = match result {
                Ok(revisions) => {
                    json!({"runId":self.run,"phase":phase,"passed":true,"revisions":revisions})
                }
                Err(stage) => json!({"runId":self.run,"phase":phase,"passed":false,"stage":stage}),
            };
            match OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(self.report_file(self.reopen))
            {
                Ok(mut file) => {
                    if file
                        .write_all(report.to_string().as_bytes())
                        .and_then(|_| file.sync_all())
                        .is_err()
                    {
                        eprintln!("Shell device smoke could not write its report");
                    }
                }
                Err(_) => eprintln!("Shell device smoke could not create its report"),
            }
        });
    }

    async fn run(&self, app: tauri::AppHandle) -> Stage<Value> {
        let window = app.get_webview_window("main").ok_or("test-window")?;
        let state = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let state = snapshot(&app, &window).await?;
                if state["ready"] == true {
                    return Ok::<_, &'static str>(state);
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .map_err(|_| "workspace-ready")??;
        if self.reopen {
            let bytes = std::fs::read(self.report_file(false)).map_err(|_| "exercise-report")?;
            let report: Value = serde_json::from_slice(&bytes).map_err(|_| "exercise-report")?;
            if report["runId"] != self.run.to_string() || report["passed"] != true {
                return Err("exercise-report");
            }
            let session = self.session(&app, &window, &state)?;
            return verify_files(app, session, report["revisions"].clone()).await;
        }
        let known = state["known"].as_array().ok_or("test-workspaces")?;
        let workspace = self.workspace();
        if known.iter().any(|entry| {
            entry["name"].as_str().is_none_or(|name| {
                name == workspace
                    || name
                        .strip_prefix("Shell device ")
                        .is_none_or(|id| Uuid::try_parse(id).is_err())
            })
        }) {
            return Err("test-workspaces");
        }
        let parent = crate::workspaces::workspace_parent(app.clone(), false)
            .await
            .map_err(|_| "workspace-parent")?
            .ok_or("workspace-parent")?;
        if !crate::workspaces::workspace_action(
            app.clone(),
            window.clone(),
            "create".into(),
            Some(parent.id),
            Some(workspace),
            None,
        )
        .await
        .map_err(|_| "workspace-create")?
        {
            return Err("workspace-create");
        }
        let state = snapshot(&app, &window).await?;
        let session = self.session(&app, &window, &state)?;
        let (root, capabilities) = tokio::task::spawn_blocking({
            let app = app.clone();
            let session = session.clone();
            move || {
                let root = crate::files::local_root(&app, &session.0)
                    .map_err(|_| "workspace-path")?
                    .ok_or("workspace-path")?;
                let request = crate::file_tool::parse_native("capabilities", json!({}))
                    .map_err(|_| "capability-request")?;
                let capabilities = crate::files::agent_request(&app, session, request, None)
                    .map_err(|_| "capability-read")?;
                Ok::<_, &'static str>((root, capabilities))
            }
        })
        .await
        .map_err(|_| "capability-task")??;
        let expected = self
            .documents
            .join(self.workspace())
            .canonicalize()
            .map_err(|_| "workspace-location")?;
        if root.canonicalize().map_err(|_| "workspace-location")? != expected
            || capabilities["shell"]["available"] != true
        {
            return Err("shell-capability");
        }
        let reply = shell(app.clone(), session.clone(),
            "{ printf 'keep\\n'; printf 'other\\n'; } > ios-shell-note.txt\ncat ios-shell-note.txt | grep keep".into(),
            CancellationToken::new()).await.map_err(|_| "first-command-task")??;
        let first = revision(&reply, "exited", "keep\n").ok_or("first-command")?;

        let scratch = tempfile::tempdir_in(&self.documents).map_err(|_| "fifo-directory")?;
        let fifo = scratch.path().join("blocked");
        let path = fifo
            .to_str()
            .filter(|path| !path.contains('\'') && !path.chars().any(char::is_control))
            .ok_or("fifo-path")?;
        let native_path = CString::new(path).map_err(|_| "fifo-path")?;
        if unsafe { libc::mkfifo(native_path.as_ptr(), 0o600) } != 0 {
            return Err("fifo-create");
        }
        let token = CancellationToken::new();
        let command = format!(
            "printf 'started\\n' > {STARTED}\ncat '{path}' | grep never\nprintf late > {LATE}"
        );
        let mut running = shell(app.clone(), session.clone(), command, token.clone());
        let writer = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let fd = unsafe {
                    libc::open(
                        native_path.as_ptr(),
                        libc::O_WRONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW,
                    )
                };
                if fd >= 0 {
                    return Ok(unsafe { File::from_raw_fd(fd) });
                }
                if std::io::Error::last_os_error().raw_os_error() != Some(libc::ENXIO) {
                    return Err("fifo-open");
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        token.cancel();
        let writer = match writer {
            Ok(Ok(writer)) => writer,
            _ => return Err("child-not-blocked"),
        };
        // The reader cannot reach EOF until this fixture closes its writer.
        let stopped = tokio::time::timeout(Duration::from_secs(5), &mut running).await;
        drop(writer);
        let reply = match stopped {
            Ok(result) => result.map_err(|_| "cancel-task")??,
            Err(_) => return Err("cancel-did-not-drain"),
        };
        let cancelled = revision(&reply, "cancelled", "").ok_or("cancel-result")?;
        let reply = shell(
            app.clone(),
            session.clone(),
            format!("test ! -e {LATE} && cat {NOTE} {STARTED}"),
            CancellationToken::new(),
        )
        .await
        .map_err(|_| "next-command-task")??;
        if reply["isError"] != false
            || reply["reconciliationError"] != Value::Null
            || reply["commandResult"]["Ok"]["exitCode"] != 0
            || reply["commandResult"]["Ok"]["stdout"]["text"] != "keep\nother\nstarted\n"
            || reply["beforeHistoryRevision"] != reply["afterHistoryRevision"]
        {
            return Err("next-command");
        }
        verify_files(app, session, json!({"first":first,"cancelled":cancelled})).await
    }

    fn session(
        &self,
        app: &tauri::AppHandle,
        window: &WebviewWindow,
        state: &Value,
    ) -> Stage<Session> {
        let current = &state["current"];
        if current["name"] != self.workspace() {
            return Err("workspace-identity");
        }
        let id = current["id"].as_str().ok_or("workspace-identity")?;
        crate::workspaces::file_session(app, window.label(), id).map_err(|_| "workspace-session")
    }
}

async fn snapshot(app: &tauri::AppHandle, window: &WebviewWindow) -> Stage<Value> {
    let state = crate::workspaces::workspace_snapshot(app.clone(), window.clone(), None)
        .await
        .map_err(|_| "workspace-snapshot")?;
    serde_json::to_value(state).map_err(|_| "workspace-snapshot")
}

fn shell(
    app: tauri::AppHandle,
    session: Session,
    command: String,
    token: CancellationToken,
) -> tokio::task::JoinHandle<Stage<Value>> {
    tokio::task::spawn_blocking(move || {
        let request =
            crate::file_tool::parse_native("shell", json!({"command":command,"timeoutMs":15000}))
                .map_err(|_| "shell-request")?;
        crate::files::agent_request(&app, session, request, Some(token))
            .map_err(|_| "shell-request")
    })
}

fn revision(reply: &Value, outcome: &str, output: &str) -> Option<String> {
    let command = &reply["commandResult"]["Ok"];
    let expected_exit = if outcome == "exited" {
        json!(0)
    } else {
        Value::Null
    };
    if reply["reconciliationError"] != Value::Null
        || command["outcome"] != outcome
        || command["exitCode"] != expected_exit
        || command["stdout"]["text"] != output
        || command["stdout"]["incomplete"] != false
        || command["stderr"]["incomplete"] != false
        || reply["beforeHistoryRevision"] == reply["afterHistoryRevision"]
    {
        return None;
    }
    reply["afterHistoryRevision"].as_str().map(str::to_owned)
}

async fn verify_files(app: tauri::AppHandle, session: Session, revisions: Value) -> Stage<Value> {
    tokio::task::spawn_blocking(move || {
        let first = revisions["first"].as_str().ok_or("history-revision")?;
        let cancelled = revisions["cancelled"].as_str().ok_or("history-revision")?;
        let root = crate::files::local_root(&app, &session.0)
            .map_err(|_| "workspace-path")?
            .ok_or("workspace-path")?;
        crate::files::with_content_store(&app, &session, |store| {
            for (file, rev, expected) in [
                (NOTE, first, "keep\nother\n"),
                (STARTED, cancelled, "started\n"),
            ] {
                if store.read_text(file).map_err(|_| "workspace-content")?.text != expected
                    || store
                        .read_revision(file, rev)
                        .map_err(|_| "workspace-history")?
                        != expected.as_bytes()
                {
                    return Err("workspace-history".into());
                }
            }
            if root.join(LATE).try_exists().map_err(|_| "late-write")? {
                return Err("late-write".into());
            }
            Ok(())
        })
        .map_err(|_| "retained-files")?;
        Ok(revisions)
    })
    .await
    .map_err(|_| "verify-task")?
}
