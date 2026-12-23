use super::*;
#[cfg(desktop)]
use situate_core::content::ContentStore;
use situate_core::workspace_history::WorkspaceSnapshot;
use std::time::Duration;

#[derive(PartialEq, Eq)]
struct Stamp {
    capture: SyncCaptureStamp,
    #[cfg(any(target_vendor = "apple", windows))]
    notifications: u64,
}

#[derive(Default)]
struct Checkpoints {
    requested: bool,
    pending: Option<Stamp>,
    completed: Option<Stamp>,
    #[cfg(target_vendor = "apple")]
    next_pack: Option<std::time::Instant>,
    #[cfg(target_vendor = "apple")]
    packing: Option<situate_core::content::HistoryPacking>,
}

impl Checkpoints {
    // Sample only generation counters while an editor is active. A second equal
    // sample admits one capture, regardless of the number of intervening edits.
    fn ready(&mut self, current: Stamp) -> bool {
        if self.requested {
            self.pending = Some(current);
            return true;
        }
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
            capture: state.checkpoint_stamp(window, session, &blocked)?,
            #[cfg(any(target_vendor = "apple", windows))]
            notifications: session.0.local_changes.load(Ordering::Acquire),
        };
        if !self.ready(stamp) {
            #[cfg(target_vendor = "apple")]
            if self.pending.is_none()
                && let Some(idle) = &self.completed
                && let Some(packing) = self.packing.as_ref().filter(|p| p.is_open())
                && self
                    .next_pack
                    .is_none_or(|due| std::time::Instant::now() >= due)
            {
                // A failed maintenance pass must not invalidate the checkpoint.
                let delay = match pack_history(state, session, idle, data, packing, blocked) {
                    Ok(true) => Duration::ZERO,
                    Err(PrepareError::SourceChanged | PrepareError::SourceBusy) => {
                        Duration::from_secs(2)
                    }
                    _ => Duration::from_secs(60),
                };
                self.next_pack = Some(std::time::Instant::now() + delay);
            }
            return Ok(());
        }
        let root = session.sync_capture_root()?;
        #[cfg(any(target_vendor = "apple", windows))]
        let snapshot = WorkspaceSnapshot::capture_known(
            &root,
            session.workspace_id(),
            data,
            session.chat_trees(),
        )
        .map_err(PrepareError::Content)?;
        #[cfg(not(any(target_vendor = "apple", windows)))]
        let snapshot = capture(session, &root, data)?;
        let operations = state.try_sync_admission(window, session, blocked)?;
        let expected = self.pending.as_ref().ok_or(PrepareError::SourceChanged)?;
        if expected.capture.operations != *operations
            || session.sync_capture_root()? != root
            || expected.capture.files != crate::files::sync_capture_stamp(&session.0.files)?
        {
            return Err(PrepareError::SourceChanged);
        }
        #[cfg(any(target_vendor = "apple", windows))]
        if expected.notifications != session.0.local_changes.load(Ordering::Acquire) {
            return Err(PrepareError::SourceChanged);
        }
        crate::files::with_capture_store(&session.0.files, &root, |store| {
            #[cfg(target_vendor = "apple")]
            {
                self.packing = Some(store.history_packing());
            }
            store.record_workspace(&snapshot)
        })?
        .map_err(PrepareError::Content)?;
        self.completed = self.pending.take();
        #[cfg(any(target_vendor = "apple", windows))]
        if self.requested {
            session.sync_change().notify_one();
        }
        self.requested = false;
        Ok(())
    }
}

#[cfg(target_vendor = "apple")]
fn pack_history(
    state: &Workspaces,
    session: &AuthorizationSession,
    idle: &Stamp,
    data: &Path,
    packing: &situate_core::content::HistoryPacking,
    blocked: impl Fn() -> bool,
) -> Result<bool, PrepareError> {
    if !idle.capture.files.pending_paths.is_empty() {
        return Err(PrepareError::SourceBusy);
    }
    let root = session.sync_capture_root()?;
    let Some(mut batch) = packing
        .prepare(&root, data)
        .map_err(PrepareError::Content)?
    else {
        return Ok(false);
    };
    // The writer gate also advances both generations, invalidating optimistic
    // captures that might have enumerated a mixture of loose and packed files.
    let window = &session.0.window;
    let mut stamp = &idle.capture;
    let mut next;
    loop {
        if !packing.is_open() {
            return Err(PrepareError::SourceChanged);
        }
        if state.with_sync_writer(window, session, &blocked, stamp, |current, _, store| {
            if current != root
                || session.0.local_changes.load(Ordering::Acquire) != idle.notifications
            {
                return Err(PrepareError::SourceChanged);
            }
            batch
                .install_step(current, store)
                .map_err(PrepareError::Content)
        })?? {
            return Ok(true);
        }
        let expected = stamp.operations.wrapping_add(1);
        std::thread::yield_now();
        next = state.sync_capture_stamp(window, session, &blocked)?;
        if next.operations != expected {
            return Err(PrepareError::SourceChanged);
        }
        stamp = &next;
    }
}

fn active_session(
    state: &Workspaces,
    generation: &std::sync::Weak<Mutex<u64>>,
) -> Option<AuthorizationSession> {
    if state.quitting.load(Ordering::Acquire) {
        return None;
    }
    let operations = generation.upgrade()?;
    state
        .inner
        .lock()
        .ok()?
        .sessions
        .iter()
        .find(|s| Arc::ptr_eq(&s.operations, &operations))
        .cloned()
        .map(AuthorizationSession)
}

impl Workspaces {
    pub(crate) fn observe_external(
        &self,
        session: &AuthorizationSession,
        observer: &mut situate_core::content::ExternalObservation,
        blocked: impl Fn() -> bool,
    ) -> Result<bool, PrepareError> {
        let window = &session.0.window;
        let stamp = self.sync_capture_stamp(window, session, &blocked)?;
        let root = session.sync_capture_root()?;
        // Directory traversal owns neither the editor lock nor the operation lease.
        let candidate = observer.prepare(&root).map_err(PrepareError::Content)?;
        let _lease = self.try_sync_admission(window, session, blocked)?;
        if session.sync_capture_root()? != root {
            return Err(PrepareError::SourceChanged);
        }
        let changed =
            crate::files::record_observation(&session.0.files, &root, &stamp.files, candidate)?;
        if changed {
            session.0.files.checkpoint.notify_one();
        }
        Ok(changed)
    }
}

fn start_observer(
    app: tauri::AppHandle,
    generation: std::sync::Weak<Mutex<u64>>,
    foreground: Arc<tokio::sync::Notify>,
) {
    tauri::async_runtime::spawn(async move {
        let mut observer = Default::default();
        loop {
            let app = app.clone();
            let generation = generation.clone();
            let task = tauri::async_runtime::spawn_blocking(move || {
                let state = app.try_state::<Workspaces>()?;
                let session = active_session(&state, &generation)?;
                let result = state.observe_external(&session, &mut observer, || {
                    crate::lifecycle::quit_pending(&app)
                });
                let delay = match result {
                    Ok(_) => 60,
                    Err(PrepareError::SourceChanged | PrepareError::SourceBusy) => 2,
                    Err(_) => 30,
                };
                Some((observer, Duration::from_secs(delay)))
            });
            let Ok(Some((next, delay))) = task.await else {
                return;
            };
            observer = next;
            // System sleep can pause the monotonic timer. Focus only wakes a
            // scan that is already due, not every switch between windows.
            let started = std::time::SystemTime::now();
            let timer = tokio::time::sleep(delay);
            tokio::pin!(timer);
            loop {
                tokio::select! {
                    _ = &mut timer => break,
                    _ = foreground.notified() => {
                        if started.elapsed().is_ok_and(|elapsed| elapsed >= delay) {
                            break;
                        }
                    }
                }
            }
        }
    });
}

pub(super) fn start(app: &tauri::AppHandle, session: &Session) {
    if !session.location.supports_sync() || session.preparation.is_none() {
        return;
    }
    let generation = Arc::downgrade(&session.operations);
    start_observer(
        app.clone(),
        generation.clone(),
        session.files.foreground.clone(),
    );
    let wake = session.files.checkpoint.clone();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut checkpoints = Checkpoints::default();
        let mut delay = Duration::ZERO;
        loop {
            tokio::select! {
                _ = wake.notified() => {
                    checkpoints.requested = true;
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
                _ = tokio::time::sleep(delay) => {}
            }
            let app = app.clone();
            let generation = generation.clone();
            let task = tauri::async_runtime::spawn_blocking(move || {
                let state = app.try_state::<Workspaces>()?;
                let session = active_session(&state, &generation)?;
                let data = app.path().app_local_data_dir().ok()?;
                let result = checkpoints.poll(&state, &session, &data, || {
                    crate::lifecycle::quit_pending(&app)
                });
                let delay = match result {
                    Ok(()) => Duration::from_secs(1),
                    Err(PrepareError::SourceChanged | PrepareError::SourceBusy) => {
                        Duration::from_millis(250)
                    }
                    Err(_) => Duration::from_secs(30),
                };
                Some((checkpoints, delay))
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
    #[cfg(any(target_vendor = "apple", windows))]
    let snapshot = WorkspaceSnapshot::capture_with_chats(
        root,
        session.workspace_id(),
        data,
        session.chat_trees(),
    );
    #[cfg(not(any(target_vendor = "apple", windows)))]
    let snapshot = WorkspaceSnapshot::capture(root, session.workspace_id(), data);
    snapshot.map_err(PrepareError::Content)
}

pub(super) fn closing(session: &AuthorizationSession, data: &Path) -> Result<(), PrepareError> {
    session.capture_at_close(|root, _, store| {
        store
            .record_external_changes()
            .map_err(PrepareError::Content)?;
        let snapshot = capture(session, root, data)?;
        store
            .record_workspace(&snapshot)
            .map_err(PrepareError::Content)?;
        Ok(())
    })
}

// The editor has released its store, but the prepared workspace still owns the
// installation. A failed checkpoint leaves the owner records for the next open.
#[cfg(desktop)]
pub(super) fn detached(app: &tauri::AppHandle, session: &Session) -> Result<(), PrepareError> {
    if !session.files.detached.load(Ordering::Acquire) || !session.location.supports_sync() {
        return Ok(());
    }
    let data = app
        .path()
        .app_local_data_dir()
        .map_err(|_| PrepareError::SourceBusy)?;
    finish(&AuthorizationSession(session.clone()), &data)
}

#[cfg(desktop)]
fn finish(session: &AuthorizationSession, data: &Path) -> Result<(), PrepareError> {
    let root = session.sync_capture_root()?;
    let marker = root.join(".situate");
    let mut store = match marker.join("history.git").symlink_metadata() {
        Ok(_) => ContentStore::open_existing_history(&root, &marker),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ContentStore::open(&root),
        Err(error) => return Err(error.into()),
    }
    .map_err(PrepareError::Content)?;
    store
        .record_external_changes()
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

    #[tokio::test]
    async fn a_notified_checkpoint_records_offline_before_waking_the_exchange() {
        let mut source = Source::new();
        let ai = crate::ai::Ai::default();
        source.state.turns = ai.turn_activity();
        let session = &source.authorization;
        let root = source.root.path().canonicalize().unwrap();
        let _device =
            situate_core::ai_storage::ConversationDevice::prepare(&root, source.data.path())
                .unwrap();
        let mut checkpoints = Checkpoints::default();
        let tip = root.join(".situate/history.git/refs/heads/main");
        let before = std::fs::read(&tip).unwrap();
        let storage =
            situate_core::ai_storage::Storage::open(&root, session.workspace_id()).unwrap();
        storage
            .create_conversation("offline", "Packing list")
            .unwrap();
        session.note_sync_change();
        tokio::time::timeout(
            Duration::from_secs(1),
            session.0.files.checkpoint.notified(),
        )
        .await
        .unwrap();
        checkpoints.requested = true;
        let poll = |queue: &mut Checkpoints| {
            queue.poll(&source.state, session, source.data.path(), || false)
        };
        crate::files::with_test_editor_lock(&session.0.files, || {
            assert!(matches!(
                poll(&mut checkpoints),
                Err(PrepareError::SourceBusy)
            ));
        });
        let finish = crate::ai::tests::retain_turn(&ai, session.workspace_id(), "offline");
        assert!(matches!(
            poll(&mut checkpoints),
            Err(PrepareError::SourceBusy)
        ));
        assert!(checkpoints.requested);
        assert_eq!(std::fs::read(&tip).unwrap(), before);
        finish();
        poll(&mut checkpoints).unwrap();
        assert_ne!(std::fs::read(&tip).unwrap(), before);
        tokio::time::timeout(Duration::from_secs(1), session.sync_change().notified())
            .await
            .unwrap();
        assert!(!checkpoints.requested);
    }

    #[test]
    fn idle_packing_rejects_intervening_operations_close_and_session_replacement() {
        let source = Source::new();
        let session = &source.authorization;
        for id in 0..150 {
            std::fs::write(source.root.path().join(format!("{id}.txt")), id.to_string()).unwrap();
        }
        source
            .state
            .observe_external(session, &mut Default::default(), || false)
            .unwrap();
        let packs = source.root.path().join(".situate/history.git/objects/pack");
        let idle = |session: &AuthorizationSession| Stamp {
            capture: source
                .state
                .sync_capture_stamp(WINDOW, session, || false)
                .unwrap(),
            notifications: session.0.local_changes.load(Ordering::Acquire),
        };
        let packing =
            crate::files::test_editor_store(&session.0.files, |store| store.history_packing());
        let run = |stamp| {
            pack_history(
                &source.state,
                session,
                stamp,
                source.data.path(),
                &packing,
                || false,
            )
        };
        let first = idle(session);
        source.complete_operation();
        assert!(matches!(run(&first), Err(PrepareError::SourceChanged)));
        let next = idle(session);
        crate::files::with_test_editor_lock(&session.0.files, || {
            assert!(matches!(run(&next), Err(PrepareError::SourceBusy)));
        });
        session.0.files.close_ready.store(true, Ordering::Release);
        assert!(run(&next).is_err());
        session.0.files.close_ready.store(false, Ordering::Release);
        let current = source.reopen_session();
        assert!(run(&next).is_err());
        assert_eq!(std::fs::read_dir(&packs).unwrap().count(), 0);
        let mut checkpoints = Checkpoints::default();
        let poll = |queue: &mut Checkpoints| {
            queue.poll(&source.state, &current, source.data.path(), || false)
        };
        poll(&mut checkpoints).unwrap();
        poll(&mut checkpoints).unwrap();
        let before = idle(&current);
        poll(&mut checkpoints).unwrap();
        assert_eq!(std::fs::read_dir(packs).unwrap().count(), 2);
        assert!(before != idle(&current));
    }

    #[test]
    fn only_a_current_session_can_publish_a_background_observation() {
        let source = Source::new();
        let mut observer = Default::default();
        let mut scan = || {
            source
                .state
                .observe_external(&source.authorization, &mut observer, || false)
        };
        assert!(!scan().unwrap());
        let note = source.root.path().join("Garden.md");
        std::fs::write(&note, "Water the plants").unwrap();
        assert!(scan().unwrap());
        assert!(!scan().unwrap());
        let reference = source
            .root
            .path()
            .join(".situate/history.git/refs/heads/main");
        let observed = std::fs::read(&reference).unwrap();
        let _new = source.reopen_session();
        std::fs::write(&note, "Add fertiliser").unwrap();
        assert!(scan().is_err());
        assert_eq!(std::fs::read(reference).unwrap(), observed);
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
