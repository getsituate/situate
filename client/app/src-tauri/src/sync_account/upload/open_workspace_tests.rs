use std::fs;

use super::*;

const IDENTITY: &[u8] = br#"{"version":1,"id":"1d44dd21-3194-42cc-bb00-a2a8e77456ca"}"#;
const COMPATIBILITY: &[u8] = br#"{"minimumAppVersion":"2026.11.27","lastAppliedMigration":3}"#;

fn write_workspace_metadata(marker: &Path) {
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
    let staged =
        sync_portable_conversations::reconstruct(&capture.records.conversations, data.path())
            .unwrap();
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
