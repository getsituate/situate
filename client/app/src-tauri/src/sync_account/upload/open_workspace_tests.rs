use std::{cell::RefCell, fs};

use super::*;

thread_local! {
    pub(super) static BEFORE_RECORDS: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

pub(super) fn before_records() {
    if let Some(action) = BEFORE_RECORDS.take() {
        action();
    }
}

const IDENTITY: &[u8] = br#"{"version":1,"id":"1d44dd21-3194-42cc-bb00-a2a8e77456ca"}"#;
const COMPATIBILITY: &[u8] = br#"{"minimumAppVersion":"2026.11.27","lastAppliedMigration":3}"#;

pub(super) fn write_workspace_metadata(marker: &Path) {
    fs::write(marker.join("workspace.json"), IDENTITY).unwrap();
    fs::write(marker.join("migrations.json"), COMPATIBILITY).unwrap();
}

#[test]
fn rechecks_working_files_before_packing_only_the_selected_git_objects() {
    let source = tempfile::tempdir().unwrap();
    let source = source.path().canonicalize().unwrap();
    let data = tempfile::tempdir().unwrap();
    fs::create_dir(source.join(".situate")).unwrap();
    write_workspace_metadata(&source.join(".situate"));
    let mut store = ContentStore::open(&source).unwrap();
    store.create_text("Note.md", "Committed").unwrap();
    let note = source.join("Note.md");
    let scope = "test-workspace";
    let capture = OpenWorkspaceCapture::observe(&source, scope, &store, data.path()).unwrap();
    fs::write(&note, "An unobserved edit").unwrap();
    assert!(matches!(
        capture.verify(&source, scope, &store),
        Err(PrepareError::Content(_))
    ));
    fs::write(&note, "Committed").unwrap();
    capture.verify(&source, scope, &store).unwrap();
    drop(store);

    fs::write(&note, "An edit after close").unwrap();
    capture.git.export(1024 * 1024).unwrap();
    assert_eq!(fs::read(note).unwrap(), b"An edit after close");
}

#[test]
fn initial_setup_retries_only_temporary_contention_before_sealing() {
    use crate::workspaces::sync_capture_tests::{Source, WINDOW};

    let source = Source::new();
    let mut reads = 0;
    let result = capture_for_setup(
        || {
            reads += 1;
            if reads == 1 {
                return Err(PrepareError::SourceBusy);
            }
            capture_open_workspace(
                &source.state,
                WINDOW,
                &source.authorization,
                || false,
                source.data.path(),
            )
        },
        |_| {},
    );
    assert!(result.is_ok());
    assert_eq!(reads, 2);

    let mut waits = 0;
    let blocked = capture_for_setup(|| Err(PrepareError::SourceBusy), |_| waits += 1);
    assert!(matches!(blocked, Err(PrepareError::SourceBusy)));
    assert_eq!(waits, 3);
    let changed = capture_for_setup(|| Err(PrepareError::SourceChanged), |_| panic!());
    assert!(matches!(changed, Err(PrepareError::SourceChanged)));
}

#[test]
fn setup_discards_a_capture_that_overlaps_an_operation_even_when_the_bytes_match() {
    use crate::workspaces::sync_capture_tests::{Source, WINDOW};
    let source = std::rc::Rc::new(Source::new());
    let writer = source.clone();
    BEFORE_RECORDS.set(Some(Box::new(move || writer.complete_operation())));
    let mut retries = 0;
    let prepared = capture_for_setup(
        || {
            capture_open_workspace(
                &source.state,
                WINDOW,
                &source.authorization,
                || false,
                source.data.path(),
            )
        },
        |_| retries += 1,
    )
    .unwrap();
    assert_eq!(retries, 1);
    assert!(
        prepared.stamp
            == source
                .state
                .sync_capture_stamp(WINDOW, &source.authorization, || false)
                .unwrap()
    );
}

#[test]
fn reading_and_saving_do_not_wait_for_paused_capture() {
    use crate::workspaces::sync_capture_tests::{Source, WINDOW};
    use std::{sync::mpsc::channel, thread, time::Duration};

    let source = Source::new();
    let (_, files) = source.authorization.file_context();
    let capture = || {
        capture_open_workspace(
            &source.state,
            WINDOW,
            &source.authorization,
            || false,
            source.data.path(),
        )
    };
    thread::scope(|scope| {
        let (entered, paused) = channel();
        let (resume, wait) = channel();
        let running = scope.spawn(|| {
            BEFORE_RECORDS.set(Some(Box::new(move || {
                entered.send(()).unwrap();
                wait.recv().unwrap();
            })));
            capture()
        });
        paused.recv_timeout(Duration::from_secs(5)).unwrap();
        let (saved, finished) = channel();
        let files = files.clone();
        scope.spawn(move || {
            crate::files::test_editor_store(&files, |store| {
                let base = store.read_text("Garden.md").unwrap();
                assert_eq!(base.text, "Keep this note");
                store
                    .save("Garden.md", &base, "Save while syncing")
                    .unwrap();
            });
            saved.send(()).unwrap();
        });
        let result = finished.recv_timeout(Duration::from_secs(2));
        resume.send(()).unwrap();
        assert!(result.is_ok(), "an editor operation waited for capture");
        assert!(matches!(
            running.join().unwrap(),
            Err(PrepareError::SourceChanged)
        ));
    });
    let updated = capture().unwrap();
    assert_eq!(
        fs::read(source.root.path().join("Garden.md")).unwrap(),
        b"Save while syncing"
    );
    #[cfg(any(target_os = "macos", windows))]
    {
        crate::files::test_editor_store(&files, |store| {
            store.create_text("Later.md", "A later local edit").unwrap();
        });
        assert!(matches!(
            source.state.with_sync_writer(
                WINDOW,
                &source.authorization,
                || false,
                &updated.stamp,
                |_, _, _| panic!("stale revision admitted for write"),
            ),
            Err(PrepareError::SourceChanged)
        ));
    }
    assert!(updated.snapshot.git.export(1024 * 1024).is_ok());
}

#[test]
fn periodic_workspace_reads_do_not_invalidate_a_paused_capture() {
    use crate::workspaces::sync_capture_tests::{Source, WINDOW};

    let source = Source::new();
    let state = &source.state;
    let canonical = source.root.path().canonicalize().unwrap();
    let root = canonical.as_path();
    let code = root.join(".situate/plugins/sample/code");
    fs::create_dir_all(&code).unwrap();
    fs::write(code.join("plugin.json"), br#"{"schemaVersion":3,"id":"sample","name":"Sample","description":"Synthetic plugin","serviceEntry":"entry.js","skills":["skill.md"]}"#).unwrap();
    fs::write(code.join("entry.js"), b"throw new Error('never execute');").unwrap();
    fs::write(code.join("skill.md"), b"# Sample skill").unwrap();
    let revision = situate_core::plugins::runtime::list(root).unwrap().revision;
    situate_core::plugins::runtime::set_enabled(root, "sample", true, revision.as_deref()).unwrap();
    let prepared = situate_core::plugins::runtime::prepare(root).unwrap();
    let pinned = prepared.plugins[0].revision.as_deref().unwrap();
    let stamp = || {
        state
            .sync_capture_stamp(WINDOW, &source.authorization, || false)
            .unwrap()
    };
    let before = stamp();
    let reads = || {
        for _ in 0..5 {
            source.poll_workspace(|root| {
                let listing = crate::plugin_runtime::listing_or_prepare(root, || {
                    panic!("an unchanged inventory entered write preparation")
                })?;
                assert!(listing.plugins[0].enabled);
                assert_eq!(listing.plugins[0].revision.as_deref(), Some(pinned));
                assert!(
                    before == stamp(),
                    "polling changed the workspace or held its writer"
                );
                Ok(())
            });
        }
    };
    std::thread::scope(|scope| {
        let (entered, paused) = std::sync::mpsc::channel();
        let (resume, wait) = std::sync::mpsc::channel();
        let capture = scope.spawn(|| {
            BEFORE_RECORDS.set(Some(Box::new(move || {
                entered.send(()).unwrap();
                wait.recv().unwrap();
            })));
            capture_open_workspace(
                state,
                WINDOW,
                &source.authorization,
                || false,
                source.data.path(),
            )
        });
        paused
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(reads));
        resume.send(()).unwrap();
        result.unwrap();
        assert!(
            capture
                .join()
                .unwrap()
                .unwrap()
                .snapshot
                .git
                .export(1024 * 1024)
                .is_ok()
        );
    });
}

#[test]
fn an_external_write_invalidates_an_optimistic_capture_without_changing_the_editor_version() {
    use crate::workspaces::sync_capture_tests::{Source, WINDOW};

    let source = Source::new();
    let file = source.root.path().join("Garden.md");
    let stamp = || {
        source
            .state
            .sync_capture_stamp(WINDOW, &source.authorization, || false)
            .unwrap()
    };
    let before = stamp();
    let changed = file.clone();
    BEFORE_RECORDS.set(Some(Box::new(move || {
        fs::write(changed, "Saved by another editor").unwrap();
    })));
    assert!(matches!(
        capture_open_workspace(
            &source.state,
            WINDOW,
            &source.authorization,
            || false,
            source.data.path(),
        ),
        Err(PrepareError::Content(_))
    ));
    assert!(before == stamp());
    assert_eq!(fs::read(file).unwrap(), b"Saved by another editor");
}

#[test]
fn live_owner_writes_invalidate_an_earlier_capture() {
    use situate_core::content::Draft;

    let source = tempfile::tempdir().unwrap();
    let source = source.path().canonicalize().unwrap();
    let data = tempfile::tempdir().unwrap();
    fs::create_dir(source.join(".situate")).unwrap();
    write_workspace_metadata(&source.join(".situate"));
    let mut store = ContentStore::open(&source).unwrap();
    let scope = "test-workspace";
    let observe = |store: &ContentStore| {
        OpenWorkspaceCapture::observe(&source, scope, store, data.path()).unwrap()
    };
    let capture = observe(&store);
    capture.verify(&source, scope, &store).unwrap();

    let draft = Draft {
        path: "Draft.md".into(),
        base: None,
        text: "Retained text".into(),
    };
    store.stage_draft(&draft).unwrap();
    assert!(matches!(
        capture.verify(&source, scope, &store),
        Err(PrepareError::SourceChanged)
    ));

    let capture = observe(&store);
    let recovery =
        portable_drafts::stage_recovery(&capture.records.file_drafts, data.path()).unwrap();
    assert_eq!(recovery.read().unwrap(), [draft]);
    let storage = Storage::open(&source, scope).unwrap();
    storage
        .create_conversation("planning", "Garden planning")
        .unwrap();
    assert!(matches!(
        capture.verify(&source, scope, &store),
        Err(PrepareError::SourceChanged)
    ));

    let capture = observe(&store);
    let staged = capture.records.conversations.stage(data.path()).unwrap();
    let metadata: serde_json::Value = serde_json::from_slice(
        &fs::read(staged.path().join("conversations/planning/metadata.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(metadata["title"], "Garden planning");
    store.create_text("New.md", "An owner save").unwrap();
    assert!(matches!(
        capture.verify(&source, scope, &store),
        Err(PrepareError::SourceChanged)
    ));
}
