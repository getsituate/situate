use std::{fs, num::NonZeroU64};

use situate_core::{
    ai_storage::Storage,
    content::{ContentStore, Draft},
};
use situate_sync_protocol::{Scope, UuidV4};

use super::*;
use crate::sync_account::upload::{
    PrepareError, PreparedRevision, SealContext, prepare_open_workspace,
};

pub(crate) const WINDOW: &str = "workspace-1";
pub(crate) const VERSION: &str = "2026.12.73";

pub(crate) struct Source {
    pub(crate) root: tempfile::TempDir,
    pub(crate) data: tempfile::TempDir,
    pub(crate) state: Workspaces,
    pub(crate) authorization: AuthorizationSession,
}

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn seed_chat_archive(storage: &situate_core::ai_storage::Storage) {
    use situate_core::conversation_history::HistoryEntry;
    for index in 0..96 {
        let id = format!("archive-{index}");
        let chat = storage.create_conversation(&id, "Archive").unwrap();
        let entries: Vec<_> = (0..32).map(|i| HistoryEntry::new(
            format!("m{i}"), (i > 0).then(|| format!("m{}", i - 1)), "message",
            serde_json::json!({"message":{"role":"user","timestamp":1_609_459_200_000_i64 + i64::from(index) * 1000 + i64::from(i),
                "content":"abcd".repeat(6144)}}),
        )).collect();
        storage
            .append_conversation_entries(&id, chat.revision, &entries, Some("m31"))
            .unwrap();
    }
}

impl Source {
    pub(crate) fn new() -> Self {
        Self::with_edits(|_| {})
    }

    pub(crate) fn with_edits(edit: impl FnOnce(&mut ContentStore)) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let marker = path.join(".situate");
        fs::create_dir(&marker).unwrap();
        fs::write(
            marker.join("workspace.json"),
            br#"{"version":1,"id":"1d44dd21-3194-42cc-bb00-a2a8e77456ca"}"#,
        )
        .unwrap();
        fs::write(
            marker.join("migrations.json"),
            br#"{"minimumAppVersion":"2026.11.27","lastAppliedMigration":3}"#,
        )
        .unwrap();
        let preparation = crate::workspace_preparation::prepare_capture_fixture(&path);
        let mut store = ContentStore::open(&path).unwrap();
        store.create_text("Garden.md", "Keep this note").unwrap();
        edit(&mut store);
        store
            .stage_draft(&Draft {
                path: "Unsent.md".into(),
                base: None,
                text: "Retain this draft".into(),
            })
            .unwrap();
        let location = situate_core::workspaces::inspect(&path).unwrap();
        Storage::open(&path, &location.id)
            .unwrap()
            .create_conversation("planning", "Garden planning")
            .unwrap();
        Self::admit(root, location, preparation, store)
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn copy_with_edits(&self, edit: impl FnOnce(&mut ContentStore)) -> Self {
        fn copy_tree(from: &Path, to: &Path) {
            for entry in fs::read_dir(from).unwrap() {
                let entry = entry.unwrap();
                let target = to.join(entry.file_name());
                if entry.file_type().unwrap().is_dir() {
                    fs::create_dir(&target).unwrap();
                    copy_tree(&entry.path(), &target);
                } else {
                    assert!(entry.file_type().unwrap().is_file());
                    fs::copy(entry.path(), target).unwrap();
                }
            }
        }
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        copy_tree(self.root.path(), &path);
        let preparation = crate::workspace_preparation::prepare_capture_fixture(&path);
        let mut store = ContentStore::open(&path).unwrap();
        edit(&mut store);
        let location = situate_core::workspaces::inspect(&path).unwrap();
        Self::admit(root, location, preparation, store)
    }

    fn admit(
        root: tempfile::TempDir,
        location: Location,
        preparation: crate::workspace_preparation::PreparedWorkspace,
        store: ContentStore,
    ) -> Self {
        let id = location.id.clone();
        let state = test_workspaces(&[(WINDOW, location)]);
        {
            let mut inner = state.inner.lock().unwrap();
            inner.sessions[0].preparation = Some(Arc::new(preparation));
            inner.sessions[0].files = Arc::new(crate::files::test_content_session(store));
        }
        let authorization = state
            .authorization_session(WINDOW, &id, false, || false)
            .unwrap();
        Self {
            root,
            data: tempfile::tempdir().unwrap(),
            state,
            authorization,
        }
    }

    pub(crate) fn complete_operation(&self) {
        self.state
            .with_operation(
                WINDOW,
                self.authorization.workspace_id(),
                false,
                || false,
                |_| Ok(()),
            )
            .unwrap();
    }

    pub(crate) fn poll_workspace(&self, inspect: impl FnOnce(&Path) -> Result<(), String>) {
        let id = self.authorization.workspace_id();
        self.state
            .with_open_storage_access(WINDOW, id, false, |location, _| {
                let snapshot =
                    situate_core::keyboard_shortcuts::snapshot(Path::new(&location.handle))?;
                assert!(snapshot.revision.is_none());
                Ok(())
            })
            .unwrap();
        let authorization = self
            .state
            .authorization_session(WINDOW, id, false, || false)
            .unwrap();
        self.state
            .with_workspace_inspection(
                WINDOW,
                &authorization,
                || false,
                |location| Ok(std::path::PathBuf::from(&location.handle)),
                |root| inspect(root),
            )
            .unwrap();
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn with_available_lease(&self, action: impl FnOnce()) {
        self.state
            .with_authorization_lease(
                WINDOW,
                &self.authorization,
                || false,
                false,
                |_, _| {
                    action();
                    Ok(())
                },
            )
            .unwrap();
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn reopen_session(&self) -> AuthorizationSession {
        self.with_available_lease(|| {
            let mut inner = self.state.inner.lock().unwrap();
            let mut reopened = inner.sessions.remove(0);
            reopened.operations = Arc::new(Mutex::new(0));
            inner.sessions.push(reopened);
        });
        self.state
            .authorization_session(WINDOW, self.authorization.workspace_id(), false, || false)
            .unwrap()
    }

    fn prepare(
        &self,
        window: &str,
        authorization: &AuthorizationSession,
    ) -> Result<PreparedRevision, PrepareError> {
        self.prepare_with(window, authorization, || false)
    }

    fn prepare_with(
        &self,
        window: &str,
        authorization: &AuthorizationSession,
        quit_pending: impl Fn() -> bool,
    ) -> Result<PreparedRevision, PrepareError> {
        let account = UuidV4::from_bytes(
            *uuid::Uuid::from_u128(0x0123456789ab4def8123456789abcdef).as_bytes(),
        )
        .unwrap();
        let copy = UuidV4::from_bytes(
            *uuid::Uuid::from_u128(0xabcdef012345467889abcdef01234567).as_bytes(),
        )
        .unwrap();
        prepare_open_workspace(
            &self.state,
            window,
            authorization,
            quit_pending,
            SealContext {
                scope: Scope {
                    service: [3; 32],
                    account,
                    copy,
                },
                epoch: NonZeroU64::MIN,
                content_key: &[4; 32],
                revision: [5; 32],
                parent: None,
            },
            self.data.path(),
            1024 * 1024,
        )
    }
}

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn saved_turn(
    device: u8,
    answer: &str,
) -> Vec<situate_core::conversation_history::HistoryEntry> {
    include_str!("../../../../crates/situate-core/src/sync_portable_conversations/fixtures/completed-run.history.jsonl")
        .replace("-1-", &format!("-{device}-"))
        .replace("run-1", &format!("run-{device}"))
        .replace("The note lists two ideas.", answer)
        .lines()
        .map(|line| {
            let mut entry: situate_core::conversation_history::HistoryEntry = serde_json::from_str(line).unwrap();
            for pointer in ["/references", "/input/references"] {
                if let Some(references) = entry.data.pointer_mut(pointer) {
                    *references = serde_json::json!([]);
                }
            }
            entry
        }).collect()
}

#[cfg(any(target_os = "macos", windows))]
#[tokio::test(start_paused = true)]
async fn sync_waits_for_the_last_live_response_in_this_workspace() {
    use tokio::time::{Duration, timeout};

    let ai = crate::ai::Ai::default();
    let mut source = Source::new();
    source.state.turns = ai.turn_activity();
    let session = &source.authorization;
    let scope = session.workspace_id();
    let storage = Storage::open(&source.root.path().canonicalize().unwrap(), scope).unwrap();
    let entries = saved_turn(1, "Herbs");
    let finish_other = crate::ai::tests::retain_turn(&ai, "another-workspace", "planning");
    let finish = crate::ai::tests::retain_turn(&ai, scope, "planning");
    let parallel = crate::ai::tests::retain_turn(&ai, scope, "second");
    let partial = storage
        .append_conversation_entries("planning", 0, &entries[..7], Some(&entries[6].id))
        .unwrap();
    assert!(matches!(
        source.prepare(WINDOW, session),
        Err(PrepareError::SourceBusy)
    ));
    let states = std::cell::RefCell::new(Vec::new());
    let setup = source.state.prepare_after_replies(
        scope,
        || session.check_sync_capture_open(),
        |waiting| states.borrow_mut().push(waiting),
        || async { source.prepare(WINDOW, session) },
    );
    tokio::pin!(setup);
    assert!(timeout(Duration::from_secs(30), &mut setup).await.is_err());
    source.complete_operation();
    storage
        .append_conversation_entries(
            "planning",
            partial.revision,
            &entries[7..],
            Some(&entries.last().unwrap().id),
        )
        .unwrap();
    finish();
    assert!(timeout(Duration::from_secs(2), &mut setup).await.is_err());
    parallel();
    timeout(Duration::from_secs(1), setup)
        .await
        .unwrap()
        .unwrap();
    finish_other();
    assert_eq!(*states.borrow(), [true, false]);
}

#[cfg(any(target_os = "macos", windows))]
#[tokio::test(start_paused = true)]
async fn setup_rechecks_ownership_if_a_reply_starts_during_capture() {
    let ai = crate::ai::Ai::default();
    let mut source = Source::new();
    source.state.turns = ai.turn_activity();
    let session = &source.authorization;
    let scope = session.workspace_id();
    let mut finish = None;
    let result = source
        .state
        .prepare_after_replies(
            scope,
            || {
                source
                    .state
                    .with_authorized_control(WINDOW, session, || false, || Ok(()))
            },
            |waiting| {
                assert!(waiting);
                source.reopen_session();
            },
            || {
                assert!(finish.is_none());
                finish = Some(crate::ai::tests::retain_turn(&ai, scope, "planning"));
                std::future::ready(Err(PrepareError::SourceBusy))
            },
        )
        .await;
    finish.unwrap()();
    assert!(matches!(result, Err(PrepareError::Session(_))));
}

#[test]
fn captures_before_the_first_file_view_opens_without_observing_edits() {
    let mut source = Source::with_edits(|store| {
        #[cfg(target_os = "macos")]
        store
            .create_text("Überblick \"offen\"?.md", "An older note")
            .unwrap();
        #[cfg(not(target_os = "macos"))]
        let _ = store;
    });
    let meta = source
        .root
        .path()
        .join(".situate/history.git/refs/.DS_Store");
    fs::write(&meta, b"Finder metadata").unwrap();
    let location = source.authorization.file_context().0;
    source.state.inner.lock().unwrap().sessions[0].files =
        Arc::new(crate::files::Session::default());
    source.authorization = source
        .state
        .authorization_session(WINDOW, &location.id, false, || false)
        .unwrap();
    drop(source.prepare(WINDOW, &source.authorization).unwrap());
    assert_eq!(fs::read(&meta).unwrap(), b"Finder metadata");

    let tip = source
        .root
        .path()
        .join(".situate/history.git/refs/heads/main");
    let before = fs::read(&tip).unwrap();
    let note = source.root.path().join("Garden.md");
    fs::write(&note, "An edit from another program").unwrap();
    assert!(matches!(
        source.prepare(WINDOW, &source.authorization),
        Err(PrepareError::Content(_))
    ));
    assert_eq!(fs::read(tip).unwrap(), before);
    assert_eq!(
        fs::read_to_string(note).unwrap(),
        "An edit from another program"
    );
}

#[test]
fn reading_a_chat_keeps_the_capture_generation_but_a_write_invalidates_it() {
    let source = Source::new();
    let session = &source.authorization;
    let stamp = || {
        source
            .state
            .sync_capture_stamp(WINDOW, session, || false)
            .unwrap()
    };
    let before = stamp();
    let read = || {
        source
            .state
            .with_retained_storage_read(WINDOW, session, |location| {
                let storage = situate_core::ai_storage::Storage::open(
                    Path::new(&location.handle),
                    &location.id,
                )?;
                storage.read_conversation_metadata("new-chat")
            })
    };
    read().unwrap();
    assert!(stamp() == before);
    source.complete_operation();
    assert!(stamp() != before);
    let _next = source.reopen_session();
    assert!(read().is_err());
}

#[test]
fn prepares_under_the_shared_lease_and_preserves_unobserved_edits() {
    let source = Source::new();
    assert!(matches!(
        situate_migrations::lock_current_exclusively(source.root.path()),
        Err(error) if error.kind() == situate_migrations::MigrationErrorKind::Busy
    ));
    let note = source.root.path().join("Garden.md");
    let tip = source
        .root
        .path()
        .join(".situate/history.git/refs/heads/main");
    let original_tip = fs::read(&tip).unwrap();
    let prepared = source.prepare(WINDOW, &source.authorization).unwrap();
    assert_eq!(prepared.head.git_base(), None);
    assert_eq!(prepared.head.payload().len(), 1);
    assert_eq!(fs::read_to_string(&note).unwrap(), "Keep this note");
    drop(prepared);

    fs::write(&note, "An edit from another program").unwrap();
    assert!(matches!(
        source.prepare(WINDOW, &source.authorization),
        Err(PrepareError::Content(_))
    ));
    assert_eq!(
        fs::read_to_string(&note).unwrap(),
        "An edit from another program"
    );
    assert_eq!(fs::read(tip).unwrap(), original_tip);
    assert_eq!(source.data.path().read_dir().unwrap().count(), 0);
}

#[test]
fn prepares_after_a_real_delete_and_rejects_nonduplicate_retained_state() {
    let source = Source::with_edits(|store| {
        assert!(matches!(
            store.delete_entry("Garden.md").unwrap(),
            situate_core::content::OperationOutcome::Complete { .. }
        ));
        store.create_text("Garden.md", "A replacement").unwrap();
    });
    drop(source.prepare(WINDOW, &source.authorization).unwrap());

    let retained = fs::read_dir(source.root.path().join(".situate"))
        .unwrap()
        .map(|entry| entry.unwrap())
        .find(|entry| entry.file_name().to_str().unwrap().starts_with("deleted-"))
        .unwrap()
        .path();
    assert_eq!(fs::read(&retained).unwrap(), b"Keep this note");
    fs::write(&retained, "Unique retained bytes").unwrap();
    assert!(matches!(
        source.prepare(WINDOW, &source.authorization),
        Err(PrepareError::Content(_))
    ));
    assert_eq!(fs::read(&retained).unwrap(), b"Unique retained bytes");
    assert_eq!(
        fs::read(source.root.path().join("Garden.md")).unwrap(),
        b"A replacement"
    );
    assert_eq!(source.data.path().read_dir().unwrap().count(), 0);
}

#[test]
fn post_seal_check_rejects_close_ready_sessions_without_detaching() {
    let source = Source::new();
    let (_, files) = source.authorization.file_context();
    assert!(matches!(
        source.prepare_with(WINDOW, &source.authorization, || {
            if fs::read_dir(source.data.path()).unwrap().any(|entry| {
                entry.unwrap().file_name().to_str().unwrap().starts_with(".sync-upload-")
            }) {
                files.close_ready.store(true, Ordering::Release);
            }
            false
        }),
        Err(PrepareError::Session(message)) if message == "native.files.workspace.closing"
    ));
    assert_eq!(source.data.path().read_dir().unwrap().count(), 0);
    crate::files::resume_close(&files);
    assert!(source.prepare(WINDOW, &source.authorization).is_ok());
}

#[test]
fn captures_owned_records_despite_unrelated_workspace_and_control_entries() {
    let source = Source::new();
    let marker = source.root.path().join(".situate");
    let unrelated = [
        ".DS_Store",
        ".migrations/notes.txt",
        "plugin-draft-notes.txt",
        "conversation-notes.txt",
    ];
    for name in unrelated {
        fs::write(marker.join(name), b"keep on this device").unwrap();
    }
    fs::write(
        marker.join("appearance.json"),
        br#"{"version":1,"accent":"sky"}"#,
    )
    .unwrap();
    fs::write(
        marker.join("keyboard-shortcuts.json"),
        br#"{"version":1,"bindings":{"macos":{"navigation.files":"Meta+F8"}}}"#,
    )
    .unwrap();
    fs::write(marker.join("appearance.lock"), []).unwrap();
    fs::write(marker.join("keyboard-shortcuts.lock"), []).unwrap();
    let prepared = source.prepare(WINDOW, &source.authorization).unwrap();
    assert!(!prepared.units.is_empty());
    drop(prepared);
    for name in unrelated {
        assert_eq!(fs::read(marker.join(name)).unwrap(), b"keep on this device");
    }

    let pending = marker.join(".migrations/backup.tar.tmp");
    fs::write(&pending, "Interrupted backup").unwrap();
    assert!(matches!(
        source.prepare(WINDOW, &source.authorization),
        Err(PrepareError::Migration(_))
    ));
    assert_eq!(fs::read_to_string(&pending).unwrap(), "Interrupted backup");
    assert_eq!(source.data.path().read_dir().unwrap().count(), 0);
}

#[test]
fn capture_requires_the_selected_window_and_live_session_generation() {
    let source = Source::new();
    assert!(matches!(
        source.prepare("workspace-other", &source.authorization),
        Err(PrepareError::Session(message)) if message == "native.workspace.session.inactive"
    ));
    let workspace = source.authorization.file_context().0.id;
    let mut closed = source
        .state
        .with_close_session(WINDOW, &workspace, false, |session| {
            let mut inner = source.state.inner.lock().unwrap();
            crate::files::complete_close(&session.unwrap().files);
            Ok(inner.sessions.pop().unwrap())
        })
        .unwrap();
    assert!(matches!(
        source.prepare(WINDOW, &source.authorization),
        Err(PrepareError::Session(_))
    ));
    closed.operations = Arc::new(Mutex::new(0));
    let path = Path::new(&closed.location.handle);
    closed.preparation = Some(Arc::new(
        crate::workspace_preparation::prepare_capture_fixture(path),
    ));
    closed.files = Arc::new(crate::files::test_content_session(
        ContentStore::open(path).unwrap(),
    ));
    source.state.inner.lock().unwrap().sessions.push(closed);
    assert!(matches!(
        source.prepare(WINDOW, &source.authorization),
        Err(PrepareError::Session(_))
    ));
    let reopened = source
        .state
        .authorization_session(WINDOW, &workspace, false, || false)
        .unwrap();
    assert!(source.prepare(WINDOW, &reopened).is_ok());
}
