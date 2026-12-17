use super::*;
use crate::workspaces::sync_capture_tests::{Source, WINDOW};
use situate_core::plugins::sources;
use std::{fs, time::Instant};

fn capture(source: &Source, basis: &mut CaptureBasis) -> Result<WorkspaceRecords, PrepareError> {
    capture_with_history(
        &source.state,
        WINDOW,
        &source.authorization,
        || false,
        source.data.path(),
        Some(basis),
    )
    .map(|capture| capture.snapshot.records)
}

fn add_note(source: &Source) {
    let (_, files) = source.authorization.file_context();
    crate::files::test_editor_store(&files, |store| {
        store.create_text("Later.md", "A later local edit").unwrap();
    });
}

fn plugin(root: &Path) -> String {
    sources::create(root, "sample").unwrap();
    sources::write(root, "sample", "plugin.json", r#"{"id":"sample","schemaVersion":3,"name":"Sample","description":"Sample skill","skills":["SKILL.md"]}"#, None).unwrap();
    sources::write(root, "sample", "SKILL.md", "Start", None).unwrap();
    sources::read(root, "sample", "SKILL.md").unwrap().revision
}

#[test]
fn a_file_save_reuses_both_exports_and_owner_changes_invalidate_them_independently() {
    let source = Source::new();
    let root = source.root.path().canonicalize().unwrap();
    let revision = plugin(&root);
    let mut basis = CaptureBasis::default();
    let first = capture(&source, &mut basis).unwrap();
    add_note(&source);
    let next = capture(&source, &mut basis).unwrap();
    assert_eq!(basis.exports, [1, 1]);
    assert_eq!(first.digests(), next.digests());
    let chat = root.join(".situate/conversations/planning/metadata.json");
    let time = chat.metadata().unwrap().modified().unwrap();
    let text = fs::read_to_string(&chat).unwrap();
    let changed = text.replace("Garden planning", "Garden planting");
    assert_ne!(changed, text);
    fs::write(&chat, changed).unwrap();
    File::open(&chat).unwrap().set_modified(time).unwrap();
    let edited = capture(&source, &mut basis).unwrap();
    assert_ne!(edited.conversations.digest, first.conversations.digest);
    assert_eq!(basis.exports, [2, 1]);
    sources::write(&root, "sample", "SKILL.md", "Later", Some(&revision)).unwrap();
    let changed = capture(&source, &mut basis).unwrap();
    assert_ne!(edited.plugins, changed.plugins);
    assert_eq!(basis.exports, [2, 2]);
    let rev = sources::snapshot(&root, "sample").unwrap().revision;
    let object = root
        .join(".situate/history.git/objects")
        .join(&rev[..2])
        .join(&rev[2..]);
    assert!(object.is_file());
    fs::remove_file(&object).unwrap();
    fs::write(object, b"broken").unwrap();
    assert!(capture(&source, &mut basis).is_err());
}

#[test]
fn local_artifacts_never_force_new_exports_or_change_a_capture() {
    let source = Source::new();
    let root = source.root.path().canonicalize().unwrap();
    plugin(&root);
    let marker = root.join(".situate");
    let objects = marker.join("history.git/objects");
    fs::write(objects.join(".DS_Store"), b"finder").unwrap();
    let mut basis = CaptureBasis::default();
    let original = capture(&source, &mut basis).unwrap().digests();
    let paths = [
        root.join(".Garden.md.swp"),
        marker.join("drafts/Thumbs.db"),
        marker.join("conversations/planning/.metadata.json.swo"),
        marker.join("plugins/sample/code/.SKILL.md.swp"),
        marker.join("plugins/.DS_Store"),
        objects.join("info/.DS_Store"),
    ];
    for path in &paths {
        fs::write(path, b"local only").unwrap();
    }
    add_note(&source);
    for action in ["create", "modify", "remove"] {
        for path in &paths {
            match action {
                "modify" => fs::write(path, b"still local").unwrap(),
                "remove" => fs::remove_file(path).unwrap(),
                _ => assert_eq!(fs::read(path).unwrap(), b"local only"),
            }
        }
        let current = capture(&source, &mut basis).unwrap();
        assert_eq!(current.digests(), original);
        assert_eq!(basis.exports, [1, 1], "{action}");
    }
}

#[test]
fn an_uncacheable_object_store_does_not_evict_verified_conversations() {
    let source = Source::new();
    let root = source.root.path().canonicalize().unwrap();
    plugin(&root);
    fs::write(
        root.join(".situate/history.git/objects/unknown"),
        "not an object",
    )
    .unwrap();
    let mut basis = CaptureBasis::default();
    let first = capture(&source, &mut basis).unwrap();
    add_note(&source);
    let second = capture(&source, &mut basis).unwrap();
    assert_eq!(basis.exports, [1, 2]);
    assert_eq!(first.digests(), second.digests());
}

#[test]
fn a_rejected_capture_does_not_evict_an_earlier_verified_export() {
    let source = std::rc::Rc::new(Source::new());
    let mut basis = CaptureBasis::default();
    let first = capture(&source, &mut basis).unwrap();
    let writer = source.clone();
    open_workspace_tests::BEFORE_RECORDS.set(Some(Box::new(move || writer.complete_operation())));
    assert!(matches!(
        capture(&source, &mut basis),
        Err(PrepareError::SourceBusy)
    ));
    assert_eq!(
        capture(&source, &mut basis).unwrap().digests(),
        first.digests()
    );
    assert_eq!(basis.exports, [1, 1]);
}

#[test]
fn an_overlapping_operation_cannot_seed_the_owner_cache() {
    let source = std::rc::Rc::new(Source::new());
    let writer = source.clone();
    open_workspace_tests::BEFORE_RECORDS.set(Some(Box::new(move || writer.complete_operation())));
    let mut basis = CaptureBasis::default();
    assert!(matches!(
        capture(&source, &mut basis),
        Err(PrepareError::SourceBusy)
    ));
    assert!(basis.owners.is_none());
    capture(&source, &mut basis).unwrap();
    assert_eq!(basis.exports, [2, 2]);
}

#[test]
fn a_damaged_stream_is_rebuilt_and_changes_during_reuse_are_not_accepted() {
    let source = Source::new();
    let mut basis = CaptureBasis::default();
    let first = capture(&source, &mut basis).unwrap();
    first.conversations.file.set_len(0).unwrap();
    let fresh = capture(&source, &mut basis).unwrap();
    assert_eq!(first.digests(), fresh.digests());
    assert_eq!(basis.exports, [2, 1]);
    let chat = source
        .root
        .path()
        .join(".situate/conversations/planning/metadata.json");
    open_workspace_tests::BEFORE_RECORDS.set(Some(Box::new(move || {
        let bytes = fs::read_to_string(&chat).unwrap();
        fs::write(chat, bytes.replace("Garden planning", "Another title")).unwrap();
    })));
    assert!(matches!(
        capture(&source, &mut basis),
        Err(PrepareError::SourceChanged)
    ));
    let changed = capture(&source, &mut basis).unwrap();
    assert_ne!(first.conversations.digest, changed.conversations.digest);
    fs::write(
        source
            .root
            .path()
            .join(".situate/native-conversation-extra.json"),
        b"{}",
    )
    .unwrap();
    assert!(capture(&source, &mut basis).is_err());
}

#[test]
#[ignore = "local timing probe with 72 MiB of synthetic conversation text"]
fn measure_file_save_with_large_conversation_archive() {
    use situate_core::conversation_history::HistoryEntry;
    let source = Source::new();
    let root = source.root.path().canonicalize().unwrap();
    plugin(&root);
    let storage = Storage::open(&root, source.authorization.workspace_id()).unwrap();
    for index in 0..96 {
        let id = format!("archive-{index}");
        let chat = storage.create_conversation(&id, "Archive").unwrap();
        let entries: Vec<_> = (0..32).map(|i| HistoryEntry::new(
            format!("m{i}"), (i > 0).then(|| format!("m{}", i - 1)), "message",
            serde_json::json!({"message":{"role":"user","timestamp":1_609_459_200_000_i64+i64::from(i),
                "content":"abcd".repeat(6144)}}),
        )).collect();
        storage
            .append_conversation_entries(&id, chat.revision, &entries, Some("m31"))
            .unwrap();
    }
    let mut basis = CaptureBasis::default();
    fs::write(
        root.join(".situate/history.git/objects/.DS_Store"),
        "Finder",
    )
    .unwrap();
    let start = Instant::now();
    let cold = capture(&source, &mut basis).unwrap();
    let elapsed = start.elapsed();
    assert!(cold.conversations.file.metadata().unwrap().len() >= 72 << 20);
    add_note(&source);
    fs::write(root.join(".Garden.md.swp"), "Vim").unwrap();
    fs::write(root.join(".situate/conversations/.DS_Store"), "Finder").unwrap();
    let start = Instant::now();
    let uncached = capture_open_workspace(
        &source.state,
        WINDOW,
        &source.authorization,
        || false,
        source.data.path(),
    )
    .unwrap();
    let full = start.elapsed();
    assert_eq!(cold.digests(), uncached.snapshot.records.digests());
    let start = Instant::now();
    let warm = capture(&source, &mut basis).unwrap();
    eprintln!(
        "Cold capture: {elapsed:?}; after file save: uncached {full:?}, warm {:?}",
        start.elapsed()
    );
    assert_eq!(basis.exports, [1, 1]);
    assert_eq!(cold.digests(), warm.digests());
}
