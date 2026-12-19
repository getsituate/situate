use super::history_records::{Envelope, Fact, Operation};
use super::*;
use std::fs;

fn append(store: &ContentStore, tree: Oid, fact: Fact) -> Oid {
    let parent = store.repo.head().unwrap().peel_to_commit().unwrap();
    let record = Envelope {
        version: 1,
        parent_tree: Some(parent.tree_id().to_string()),
        result_tree: tree.to_string(),
        fact,
    };
    let author = Signature::now("Test", "test@example.invalid").unwrap();
    store
        .repo
        .commit(
            Some("HEAD"),
            &author,
            &author,
            &record.message("native.history.externalChanges").unwrap(),
            &store.repo.find_tree(tree).unwrap(),
            &[&parent],
        )
        .unwrap()
}

#[test]
fn cumulative_reconstruction_limits_do_not_cap_workspace_write_or_open_lifetime() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join(".situate")).unwrap();
    fs::write(temp.path().join("a.txt"), "original").unwrap();
    let mut store = ContentStore::open(temp.path()).unwrap();
    let blob = store.repo.blob(b"original").unwrap();
    let mut builder = store.repo.treebuilder(None).unwrap();
    builder.insert("a.txt", blob, 0o100644).unwrap();
    for index in 0..9_999 {
        builder
            .insert(format!("file{index}.txt"), blob, 0o100644)
            .unwrap();
    }
    let mut tree = builder.write().unwrap();
    drop(builder);
    append(&store, tree, Fact::Observation);
    for index in 0..6 {
        let (source, destination) = if index % 2 == 0 {
            ("a.txt", "b.txt")
        } else {
            ("b.txt", "a.txt")
        };
        let mut builder = store
            .repo
            .treebuilder(Some(&store.repo.find_tree(tree).unwrap()))
            .unwrap();
        builder.remove(source).unwrap();
        builder.insert(destination, blob, 0o100644).unwrap();
        let result = builder.write().unwrap();
        let boundary = append(
            &store,
            tree,
            Fact::Boundary {
                operation: Operation::Move {
                    source: source.into(),
                    destination: destination.into(),
                },
                expected_tree: result.to_string(),
                patches: Vec::new(),
            },
        );
        append(
            &store,
            result,
            Fact::Completed {
                boundary: boundary.to_string(),
            },
        );
        tree = result;
    }
    assert!(store.history().is_ok());
    let deleted = store.deleted_files().unwrap();
    assert!(deleted.iter().any(|entry| entry.path == "file0.txt"));
    assert!(!deleted.iter().any(|entry| entry.path == "a.txt"));
    store.record_external_changes().unwrap();
    assert!(store.history().is_ok());
    assert!(
        store
            .deleted_files()
            .unwrap()
            .iter()
            .any(|entry| entry.path == "file9998.txt")
    );
    assert!(matches!(
        store.create_text("later.txt", "later").unwrap(),
        SaveOutcome::Saved { .. }
    ));
    drop(store);
    let mut store = ContentStore::open(temp.path()).unwrap();
    assert_eq!(store.read_text("later.txt").unwrap().text, "later");
    assert!(matches!(
        store.move_entry("later.txt", "moved.txt").unwrap(),
        OperationOutcome::Complete { .. }
    ));
}

#[test]
fn file_history_reuses_unchanged_subtrees_in_one_bounded_reconstruction() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join(".situate")).unwrap();
    let note = crate::metadata::new_document();
    fs::write(temp.path().join("note.md"), &note).unwrap();
    let store = ContentStore::open(temp.path()).unwrap();
    let blob = store.repo.blob(b"original").unwrap();
    let mut builder = store.repo.treebuilder(None).unwrap();
    builder.insert("a.txt", blob, 0o100644).unwrap();
    builder
        .insert(
            "note.md",
            store.repo.blob(note.as_bytes()).unwrap(),
            0o100644,
        )
        .unwrap();
    for index in 0..1_998 {
        builder
            .insert(format!("file{index}.txt"), blob, 0o100644)
            .unwrap();
    }
    let mut tree = builder.write().unwrap();
    drop(builder);
    append(&store, tree, Fact::Observation);
    for index in 0..30 {
        let (source, destination) = if index % 2 == 0 {
            ("a.txt", "b.txt")
        } else {
            ("b.txt", "a.txt")
        };
        let mut builder = store
            .repo
            .treebuilder(Some(&store.repo.find_tree(tree).unwrap()))
            .unwrap();
        builder.remove(source).unwrap();
        builder.insert(destination, blob, 0o100644).unwrap();
        let result = builder.write().unwrap();
        let boundary = append(
            &store,
            tree,
            Fact::Boundary {
                operation: Operation::Move {
                    source: source.into(),
                    destination: destination.into(),
                },
                expected_tree: result.to_string(),
                patches: Vec::new(),
            },
        );
        append(
            &store,
            result,
            Fact::Completed {
                boundary: boundary.to_string(),
            },
        );
        tree = result;
        if index == 11 {
            assert!(store.file_history("note.md").is_ok());
        }
    }
    assert!(store.history().is_ok());
    let history = store.file_history("note.md").unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].message, "native.history.initialContent");
    assert!(store.deleted_files().is_ok());
}

#[test]
fn file_history_follows_moves_across_long_history_and_stops_at_reuse() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join(".situate")).unwrap();
    fs::write(temp.path().join("first.txt"), "original").unwrap();
    let mut store = ContentStore::open(temp.path()).unwrap();
    let initial = store.repo.head().unwrap().target().unwrap().to_string();
    store.move_entry("first.txt", "second.txt").unwrap();
    let moved = store.repo.head().unwrap().target().unwrap().to_string();
    let odb = store.repo.odb().unwrap();
    let _memory = odb.add_new_mempack_backend(100).unwrap();
    let mut parent = store.repo.head().unwrap().peel_to_commit().unwrap();
    let tree = parent.tree().unwrap();
    let author = Signature::now("Test", "test@example.invalid").unwrap();
    let message = Envelope {
        version: 1,
        parent_tree: Some(tree.id().to_string()),
        result_tree: tree.id().to_string(),
        fact: Fact::Observation,
    }
    .message("native.history.externalChanges")
    .unwrap();
    for _ in 0..10_001 {
        let id = store
            .repo
            .commit(None, &author, &author, &message, &tree, &[&parent])
            .unwrap();
        parent = store.repo.find_commit(id).unwrap();
    }
    store
        .repo
        .head()
        .unwrap()
        .set_target(parent.id(), "test")
        .unwrap();
    let history = store.file_history("second.txt").unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].revision, moved);
    assert_eq!(history[1].revision, initial);
    assert_eq!(history[1].path.as_deref(), Some("first.txt"));

    let empty = store.repo.treebuilder(None).unwrap().write().unwrap();
    let deleted = append(&store, empty, Fact::Observation);
    let reused = append(&store, tree.id(), Fact::Observation);
    let current = store.file_history("second.txt").unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].revision, reused.to_string());
    let old = store
        .historical_file_history("first.txt", &initial)
        .unwrap();
    assert_eq!(old[0].revision, deleted.to_string());
    assert!(old[0].deleted);
    assert_eq!(&old[1..], history);
}

#[test]
fn interrupted_move_is_not_a_creation_at_the_destination() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join(".situate")).unwrap();
    fs::write(temp.path().join("source.txt"), "original").unwrap();
    let store = ContentStore::open(temp.path()).unwrap();
    let initial = store.repo.head().unwrap().peel_to_commit().unwrap();
    let mut builder = store.repo.treebuilder(None).unwrap();
    builder
        .insert(
            "destination.txt",
            store.repo.blob(b"original").unwrap(),
            0o100644,
        )
        .unwrap();
    let moved = builder.write().unwrap();
    append(
        &store,
        initial.tree_id(),
        Fact::Boundary {
            operation: Operation::Move {
                source: "source.txt".into(),
                destination: "destination.txt".into(),
            },
            expected_tree: moved.to_string(),
            patches: Vec::new(),
        },
    );
    append(&store, moved, Fact::Interrupted);
    for result in [
        store.file_history("destination.txt"),
        store.historical_file_history("source.txt", &initial.id().to_string()),
    ] {
        assert!(
            matches!(result, Err(ContentError::History(key)) if key == "native.content.reference.moveUncertain")
        );
    }
}

#[test]
fn file_history_rejects_bad_completion_only_when_traversal_reaches_it() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join(".situate")).unwrap();
    fs::write(temp.path().join("old.txt"), "old").unwrap();
    let store = ContentStore::open(temp.path()).unwrap();
    let tree = store.repo.head().unwrap().peel_to_tree().unwrap();
    append(
        &store,
        tree.id(),
        Fact::Completed {
            boundary: "a".repeat(40),
        },
    );
    append(&store, tree.id(), Fact::Observation);
    let mut builder = store.repo.treebuilder(Some(&tree)).unwrap();
    builder
        .insert("new.txt", store.repo.blob(b"new").unwrap(), 0o100644)
        .unwrap();
    let created = append(&store, builder.write().unwrap(), Fact::Observation);

    assert!(store.file_history("old.txt").is_err());
    let history = store.file_history("new.txt").unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].revision, created.to_string());
}
