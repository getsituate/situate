use super::*;
use std::fs;

fn workspace() -> (tempfile::TempDir, ContentStore) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".situate")).unwrap();
    fs::write(dir.path().join("note.md"), "base").unwrap();
    let store = ContentStore::open(dir.path()).unwrap();
    (dir, store)
}

#[test]
fn one_commit_per_edit_survives_reopen() {
    let (dir, mut store) = workspace();
    let reference = store.capture_reference("test", "note.md", None).unwrap();
    let base = store.read_text("note.md").unwrap();
    let previous = store.repo.head().unwrap().target().unwrap();
    store.save("note.md", &base, "after").unwrap();
    let revision = store.repo.head().unwrap().target().unwrap();
    {
        let commit = store.repo.find_commit(revision).unwrap();
        assert_eq!(commit.parent_ids().collect::<Vec<_>>(), [previous]);
        assert_eq!(
            Envelope::parse(commit.message().unwrap()).unwrap().fact,
            Fact::Change
        );
        assert_eq!(
            lineage::completed_operation(&store.repo, &commit).unwrap(),
            Some(Operation::Write {
                path: "note.md".into()
            })
        );
    }
    let after = store.read_text("note.md").unwrap();
    store.save("note.md", &after, "second edit").unwrap();
    drop(store);
    let reopened = ContentStore::open(dir.path()).unwrap();
    assert_eq!(
        reopened
            .read_revision("note.md", &revision.to_string())
            .unwrap(),
        b"after"
    );
    assert_eq!(
        reopened
            .resolve_reference_path(&reference)
            .unwrap()
            .as_deref(),
        Some("note.md")
    );
    assert_eq!(reopened.file_history("note.md").unwrap().len(), 3);
}

#[test]
fn forged_write_header_cannot_claim_an_unrelated_path_or_multiple_writes() {
    let (_dir, mut store) = workspace();
    let base = store.read_text("note.md").unwrap();
    store.save("note.md", &base, "after").unwrap();
    let id = store.repo.head().unwrap().target().unwrap();
    let odb = store.repo.odb().unwrap();
    let raw = odb.read(id).unwrap();
    let input = std::str::from_utf8(raw.data()).unwrap();
    for header in [
        "situate-write \"other.md\"",
        "situate-write \"note.md\"\nsituate-write \"note.md\"",
    ] {
        let changed = input.replace("situate-write \"note.md\"", header);
        let id = odb
            .write(git2::ObjectType::Commit, changed.as_bytes())
            .unwrap();
        let forged = store.repo.find_commit(id).unwrap();
        assert!(lineage::completed_operation(&store.repo, &forged).is_err());
    }
}

#[test]
fn failed_write_never_replays_even_after_an_observation() {
    for phase in [1, 2, 3, 4, 9] {
        let (dir, mut store) = workspace();
        let anchor = store.capture_reference("test", "note.md", None).unwrap();
        let base = store.read_text("note.md").unwrap();
        INTERRUPT.set(phase);
        let saved = store.save("note.md", &base, "new");
        if phase == 1 {
            assert!(saved.is_err());
        } else {
            assert!(matches!(
                saved.unwrap(),
                SaveOutcome::SavedHistoryFailed { .. }
            ));
        }
        let bytes = fs::read(dir.path().join("note.md")).unwrap();
        if phase == 2 {
            store
                .record_file("note.md", &bytes, "native.history.externalChanges")
                .unwrap();
        }
        let prior = store.repo.head().unwrap().target().unwrap();
        drop(store);
        let recovered = ContentStore::open(dir.path()).unwrap();
        let recovered_tip = recovered.repo.head().unwrap().target().unwrap();
        assert!(!recovered.history_dir.try_exists(INTENT).unwrap());
        drop(recovered);
        let reopened = ContentStore::open(dir.path()).unwrap();
        assert_eq!(reopened.repo.head().unwrap().target(), Some(recovered_tip));
        assert_eq!(fs::read(dir.path().join("note.md")).unwrap(), bytes);
        assert_eq!(reopened.drafts().unwrap()[0].text, "new");
        let head = reopened.repo.head().unwrap().peel_to_commit().unwrap();
        if phase == 4 || phase == 9 {
            assert_eq!(head.id(), prior);
            assert!(reopened.resolve_reference_path(&anchor).unwrap().is_some());
        } else {
            assert_eq!(Envelope::read(&head).unwrap().fact, Fact::Interrupted);
            assert!(reopened.repo.graph_descendant_of(head.id(), prior).unwrap());
            assert!(reopened.resolve_reference_path(&anchor).is_err());
        }
    }
}
