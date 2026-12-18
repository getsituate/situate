use super::*;
use situate_core::{content::ContentStore, workspace_history::WorkspaceSnapshot};
use std::time::Duration;

#[derive(PartialEq, Eq)]
struct Stamp {
    capture: SyncCaptureStamp,
    #[cfg(target_os = "macos")]
    notifications: u64,
}

#[derive(Default)]
struct Checkpoints {
    pending: Option<Stamp>,
    completed: Option<Stamp>,
}

impl Checkpoints {
    // Sample only generation counters while an editor is active. A second equal
    // sample admits one capture, regardless of the number of intervening edits.
    fn ready(&mut self, current: Stamp) -> bool {
        if self.completed.as_ref() == Some(&current) {
            self.pending = None;
            return false;
        }
        if self.pending.as_ref() == Some(&current) {
            return true;
        }
        self.pending = Some(current);
        false
    }

    fn poll(
        &mut self,
        state: &Workspaces,
        session: &AuthorizationSession,
        data: &Path,
        blocked: impl Fn() -> bool,
    ) -> Result<(), PrepareError> {
        let window = &session.0.window;
        let stamp = Stamp {
            capture: state.sync_capture_stamp(window, session, &blocked)?,
            #[cfg(target_os = "macos")]
            notifications: session.0.local_changes.load(Ordering::Acquire),
        };
        if !self.ready(stamp) {
            return Ok(());
        }
        let root = session.sync_capture_root()?;
        let snapshot = capture(session, &root, data)?;
        let operations = state.try_sync_admission(window, session, blocked)?;
        let expected = self.pending.as_ref().ok_or(PrepareError::SourceChanged)?;
        if expected.capture.operations != *operations
            || session.sync_capture_root()? != root
            || expected.capture.files != crate::files::sync_capture_stamp(&session.0.files)?
        {
            return Err(PrepareError::SourceChanged);
        }
        #[cfg(target_os = "macos")]
        if expected.notifications != session.0.local_changes.load(Ordering::Acquire) {
            return Err(PrepareError::SourceChanged);
        }
        crate::files::with_capture_store(&session.0.files, &root, |store| {
            store.record_workspace(&snapshot)
        })?
        .map_err(PrepareError::Content)?;
        self.completed = self.pending.take();
        Ok(())
    }
}

pub(super) fn start(app: &tauri::AppHandle, session: &Session) {
    if session.location.kind != "path" || session.preparation.is_none() {
        return;
    }
    let generation = Arc::downgrade(&session.operations);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut checkpoints = Checkpoints::default();
        let mut delay = Duration::ZERO;
        loop {
            tokio::time::sleep(delay).await;
            let app = app.clone();
            let generation = generation.clone();
            let task = tauri::async_runtime::spawn_blocking(move || {
                let state = app.try_state::<Workspaces>()?;
                if state.quitting.load(Ordering::Acquire) {
                    return None;
                }
                let operations = generation.upgrade()?;
                let session = state
                    .inner
                    .lock()
                    .ok()?
                    .sessions
                    .iter()
                    .find(|s| Arc::ptr_eq(&s.operations, &operations))
                    .cloned()?;
                let data = app.path().app_local_data_dir().ok()?;
                let result =
                    checkpoints.poll(&state, &AuthorizationSession(session), &data, || {
                        crate::lifecycle::quit_pending(&app)
                    });
                let delay = match result {
                    Ok(()) | Err(PrepareError::SourceChanged | PrepareError::SourceBusy) => 1,
                    Err(_) => 30,
                };
                Some((checkpoints, Duration::from_secs(delay)))
            });
            let Ok(Some(next)) = task.await else { return };
            (checkpoints, delay) = next;
        }
    });
}

fn capture(
    session: &AuthorizationSession,
    root: &Path,
    data: &Path,
) -> Result<WorkspaceSnapshot, PrepareError> {
    #[cfg(target_os = "macos")]
    let snapshot = WorkspaceSnapshot::capture_with_chats(
        root,
        session.workspace_id(),
        data,
        session.chat_trees(),
    );
    #[cfg(not(target_os = "macos"))]
    let snapshot = WorkspaceSnapshot::capture(root, session.workspace_id(), data);
    snapshot.map_err(PrepareError::Content)
}

pub(super) fn closing(session: &AuthorizationSession, data: &Path) -> Result<(), PrepareError> {
    session.capture_at_close(|root, _, store| {
        let snapshot = capture(session, root, data)?;
        store
            .record_workspace(&snapshot)
            .map_err(PrepareError::Content)?;
        Ok(())
    })
}

// The editor has released its store, but the prepared workspace still owns the
// installation. A failed checkpoint leaves the owner records for the next open.
pub(super) fn detached(app: &tauri::AppHandle, session: &Session) -> Result<(), PrepareError> {
    if !session.files.detached.load(Ordering::Acquire) || session.location.kind != "path" {
        return Ok(());
    }
    let data = app
        .path()
        .app_local_data_dir()
        .map_err(|_| PrepareError::SourceBusy)?;
    finish(&AuthorizationSession(session.clone()), &data)
}

fn finish(session: &AuthorizationSession, data: &Path) -> Result<(), PrepareError> {
    let root = session.sync_capture_root()?;
    let marker = root.join(".situate");
    let store = match marker.join("history.git").symlink_metadata() {
        Ok(_) => ContentStore::open_existing_history(&root, &marker),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ContentStore::open(&root),
        Err(error) => return Err(error.into()),
    }
    .map_err(PrepareError::Content)?;
    let snapshot = capture(session, &root, data)?;
    if session.sync_capture_root()? != root {
        return Err(PrepareError::SourceChanged);
    }
    store
        .record_workspace(&snapshot)
        .map_err(PrepareError::Content)?;
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::workspaces::sync_capture_tests::{Source, WINDOW};

    #[test]
    fn close_records_the_last_checkpoint_before_detaching_and_never_reacquires_the_store() {
        let source = Source::new();
        let session = &source.authorization;
        session.0.files.close_ready.store(true, Ordering::Release);
        closing(session, source.data.path()).unwrap();
        let tip = source
            .root
            .path()
            .join(".situate/history.git/refs/heads/main");
        let checkpoint = std::fs::read(&tip).unwrap();
        crate::files::complete_close(&session.0.files);
        let reopened = ContentStore::open(source.root.path()).unwrap();
        assert!(closing(session, source.data.path()).is_err());
        assert_eq!(std::fs::read(tip).unwrap(), checkpoint);
        drop(reopened);
    }

    #[test]
    fn close_before_the_first_poll_records_the_pending_owner_state() {
        let source = Source::new();
        let history = source.root.path().join(".situate/history.git");
        let head = std::fs::read(history.join("refs/heads/main")).unwrap();
        crate::files::complete_close(&source.authorization.0.files);
        finish(&source.authorization, source.data.path()).unwrap();
        assert_ne!(
            std::fs::read(history.join("refs/heads/main")).unwrap(),
            head
        );
        assert_eq!(
            std::fs::read(history.join("refs/situate/files")).unwrap(),
            head
        );
    }

    #[test]
    fn checkpoints_coalesce_edits_and_reject_a_reopened_session() {
        let source = Source::new();
        let mut checkpoints = Checkpoints::default();
        let poll = |queue: &mut Checkpoints| {
            queue.poll(
                &source.state,
                &source.authorization,
                source.data.path(),
                || false,
            )
        };
        let tip = source
            .root
            .path()
            .join(".situate/history.git/refs/heads/main");
        let initial = std::fs::read(&tip).unwrap();
        poll(&mut checkpoints).unwrap();
        assert_eq!(std::fs::read(&tip).unwrap(), initial);
        poll(&mut checkpoints).unwrap();
        let first = std::fs::read(&tip).unwrap();
        assert_ne!(first, initial);
        for n in 0..5 {
            source
                .state
                .with_authorization_session(
                    WINDOW,
                    &source.authorization,
                    || false,
                    |location| {
                        let storage = situate_core::ai_storage::Storage::open(
                            Path::new(&location.handle),
                            &location.id,
                        )?;
                        storage.create_conversation(&format!("garden-{n}"), "Notes")?;
                        Ok(())
                    },
                )
                .unwrap();
            poll(&mut checkpoints).unwrap();
            assert_eq!(std::fs::read(&tip).unwrap(), first);
        }
        poll(&mut checkpoints).unwrap();
        let last = std::fs::read(&tip).unwrap();
        assert_ne!(last, first);
        let _reopened = source.reopen_session();
        assert!(poll(&mut checkpoints).is_err());
        assert_eq!(std::fs::read(&tip).unwrap(), last);
    }
}
