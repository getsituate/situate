use super::*;
use crate::content::history_records::{Envelope, Fact, MAX_COMMITS, MAX_RECORD_BYTES};
use std::fs;

fn workspace() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join(".situate")).unwrap();
    fs::write(temp.path().join("a.txt"), "original").unwrap();
    temp
}
fn raw_commit(
    store: &ContentStore,
    tree: &git2::Tree<'_>,
    parents: &[&git2::Commit<'_>],
    message: &str,
) -> Oid {
    let author = Signature::now("Test", "test@example.invalid").unwrap();
    let id = store
        .repo
        .commit(None, &author, &author, message, tree, parents)
        .unwrap();
    let name = store.repo.head().unwrap().name().unwrap().to_string();
    store.repo.reference(&name, id, true, "test").unwrap();
    id
}
fn rewrite_head(store: &ContentStore, transform: impl FnOnce(String) -> String) -> Oid {
    let commit = store.repo.head().unwrap().peel_to_commit().unwrap();
    let parent = commit.parent(0).unwrap();
    raw_commit(
        store,
        &commit.tree().unwrap(),
        &[&parent],
        &transform(commit.message().unwrap().into()),
    )
}

#[test]
fn invalid_completed_facts_fail_closed_in_resolution_history_and_reversal() {
    for corruption in ["boundary", "tree", "version", "extra", "missing"] {
        let temp = workspace();
        fs::write(
            temp.path().join("a.md"),
            format!("{}original", crate::metadata::new_document()),
        )
        .unwrap();
        let mut store = ContentStore::open(temp.path()).unwrap();
        let reference = store.capture_reference("test", "a.txt", None).unwrap();
        store.move_entry("a.txt", "b.txt").unwrap();
        let completed = store.repo.head().unwrap().peel_to_commit().unwrap();
        let tree = completed.tree_id().to_string();
        let boundary = completed.parent_id(0).unwrap().to_string();
        drop(completed);
        let bad = rewrite_head(&store, |message| match corruption {
            "boundary" => message.replace(
                &format!("\"boundary\":\"{boundary}\""),
                &format!("\"boundary\":\"{}\"", "a".repeat(40)),
            ),
            "tree" => message.replace(
                &format!("\"result_tree\":\"{tree}\""),
                &format!("\"result_tree\":\"{}\"", "a".repeat(40)),
            ),
            "version" => message.replace("\"version\":1", "\"version\":2"),
            "extra" => message.replace("\"version\":1", "\"version\":1,\"extra\":true"),
            _ => "native.history.moveContent".into(),
        });
        assert!(
            store.resolve_reference_path(&reference).is_err(),
            "{corruption}"
        );
        assert!(store.history().is_err(), "{corruption}");
        assert!(store.file_history("a.md").is_err(), "{corruption}");
        assert!(
            store.reverse_change("a.md", &bad.to_string()).is_err(),
            "{corruption}"
        );
        assert!(
            store
                .reverse_entry_change("b.txt", &bad.to_string())
                .is_err(),
            "{corruption}"
        );
        assert!(
            store
                .historical_copy("b.txt", &bad.to_string(), "copy.txt")
                .is_err(),
            "{corruption}"
        );
        assert!(!temp.path().join("copy.txt").exists());
        assert_eq!(fs::read(temp.path().join("b.txt")).unwrap(), b"original");
        assert!(store.drafts().unwrap().is_empty());
    }
}

#[test]
fn completion_after_an_intervening_observation_cannot_close_an_old_boundary() {
    let temp = workspace();
    let mut store = ContentStore::open(temp.path()).unwrap();
    let reference = store.capture_reference("test", "a.txt", None).unwrap();
    INTERRUPT.set(2);
    store.move_entry("a.txt", "b.txt").unwrap();
    let boundary = store.repo.head().unwrap().target().unwrap().to_string();
    store.record_external_changes().unwrap();
    let observation = store.repo.head().unwrap().peel_to_commit().unwrap();
    let record = Envelope {
        version: 1,
        parent_tree: Some(observation.tree_id().to_string()),
        result_tree: observation.tree_id().to_string(),
        fact: Fact::Completed { boundary },
    };
    raw_commit(
        &store,
        &observation.tree().unwrap(),
        &[&observation],
        &record.message("native.history.moveContent").unwrap(),
    );
    // An earlier gap can return unresolved; malformed metadata must never select b.txt.
    assert!(!matches!(
        store.resolve_reference_path(&reference),
        Ok(Some(_))
    ));
    assert!(store.history().is_err());
}

#[test]
fn matching_declared_trees_do_not_prove_an_impossible_move() {
    let temp = workspace();
    let mut store = ContentStore::open(temp.path()).unwrap();
    let reference = store.capture_reference("test", "a.txt", None).unwrap();
    INTERRUPT.set(1);
    assert!(store.move_entry("a.txt", "b.txt").is_err());
    let boundary = store.repo.head().unwrap().peel_to_commit().unwrap();
    let mut record = Envelope::read(&boundary).unwrap();
    if let Fact::Boundary { expected_tree, .. } = &mut record.fact {
        *expected_tree = boundary.tree_id().to_string();
    }
    let parent = boundary.parent(0).unwrap();
    let bad_boundary = raw_commit(
        &store,
        &boundary.tree().unwrap(),
        &[&parent],
        &record.message("native.history.operationBoundary").unwrap(),
    );
    let bad_boundary = store.repo.find_commit(bad_boundary).unwrap();
    let completed = Envelope {
        version: 1,
        parent_tree: Some(bad_boundary.tree_id().to_string()),
        result_tree: bad_boundary.tree_id().to_string(),
        fact: Fact::Completed {
            boundary: bad_boundary.id().to_string(),
        },
    };
    raw_commit(
        &store,
        &bad_boundary.tree().unwrap(),
        &[&bad_boundary],
        &completed.message("native.history.moveContent").unwrap(),
    );
    assert!(store.resolve_reference_path(&reference).is_err());
    assert!(store.history().is_err());
}

#[test]
fn missing_anchor_merge_and_oversized_envelope_never_return_a_path() {
    let temp = workspace();
    let mut store = ContentStore::open(temp.path()).unwrap();
    let reference = store.capture_reference("test", "a.txt", None).unwrap();
    let mut missing = reference.clone();
    if let ContentReference::Live {
        anchor_revision, ..
    } = &mut missing
    {
        *anchor_revision = "f".repeat(40);
    }
    assert!(store.resolve_reference_path(&missing).is_err());
    let parent = store.repo.head().unwrap().peel_to_commit().unwrap();
    let record = Envelope {
        version: 1,
        parent_tree: Some(parent.tree_id().to_string()),
        result_tree: parent.tree_id().to_string(),
        fact: Fact::Observation,
    };
    let message = record.message("native.history.externalChanges").unwrap();
    raw_commit(
        &store,
        &parent.tree().unwrap(),
        &[&parent, &parent],
        &message,
    );
    assert!(store.resolve_reference_path(&reference).is_err());
    raw_commit(
        &store,
        &parent.tree().unwrap(),
        &[&parent],
        &format!("{}{message}", "x".repeat(MAX_RECORD_BYTES)),
    );
    assert!(store.resolve_reference_path(&reference).is_err());
}

// A single pack creates a long history without thousands of
// individual object and reference flushes. Stored DEFLATE blocks need no codec.
fn append_observation_pack(repo: &git2::Repository, count: usize) {
    let head = repo.head().unwrap();
    let commit = head.peel_to_commit().unwrap();
    let tree = commit.tree_id();
    let mut parent = commit.id();
    let message = Envelope {
        version: 1,
        parent_tree: Some(tree.to_string()),
        result_tree: tree.to_string(),
        fact: Fact::Observation,
    }
    .message("native.history.externalChanges")
    .unwrap();
    let mut pack = b"PACK\0\0\0\x02".to_vec();
    pack.extend_from_slice(&u32::try_from(count).unwrap().to_be_bytes());
    for _ in 0..count {
        let bytes = format!(
            "tree {tree}\nparent {parent}\nauthor Test <test@example.invalid> 0 +0000\ncommitter Test <test@example.invalid> 0 +0000\n\n{message}"
        ).into_bytes();
        parent = Oid::hash_object(git2::ObjectType::Commit, &bytes).unwrap();
        let mut size = bytes.len();
        let mut header = 0x10 | (size & 0x0f) as u8;
        size >>= 4;
        while size != 0 {
            pack.push(header | 0x80);
            header = (size & 0x7f) as u8;
            size >>= 7;
        }
        pack.push(header);
        pack.extend_from_slice(&[0x78, 0x01]);
        let mut chunks = bytes.chunks(u16::MAX as usize).peekable();
        while let Some(chunk) = chunks.next() {
            let length = u16::try_from(chunk.len()).unwrap();
            pack.push(u8::from(chunks.peek().is_none()));
            pack.extend_from_slice(&length.to_le_bytes());
            pack.extend_from_slice(&(!length).to_le_bytes());
            pack.extend_from_slice(chunk);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for byte in &bytes {
            a = (a + u32::from(*byte)) % 65_521;
            b = (b + a) % 65_521;
        }
        pack.extend_from_slice(&((b << 16) | a).to_be_bytes());
    }
    let mut checksum = sha1collisiondetection::Sha1CD::default();
    checksum.update(&pack);
    pack.extend_from_slice(&checksum.finalize_cd().unwrap());
    let database = repo.odb().unwrap();
    let mut writer = database.packwriter().unwrap();
    std::io::Write::write_all(&mut writer, &pack).unwrap();
    writer.commit().unwrap();
    repo.find_commit(parent).unwrap();
    repo.reference(head.name().unwrap(), parent, true, "test")
        .unwrap();
}

#[test]
fn conflict_planning_stops_at_the_common_revision_in_a_long_history() {
    use crate::content::sync_conflicts::apply::retention::{addition, transitions};
    use crate::sync_git_snapshot::ACTIVE_REF;
    let dir = workspace();
    let mut store = ContentStore::open(dir.path()).unwrap();
    append_observation_pack(&store.repo, 100_095);
    let common = store.repo.refname_to_id(ACTIVE_REF).unwrap();
    let original = store.read_text("a.txt").unwrap();
    store.save("a.txt", &original, "edited").unwrap();
    let incoming = store.repo.refname_to_id(ACTIVE_REF).unwrap();

    store
        .repo
        .reference(ACTIVE_REF, common, true, "branch")
        .unwrap();
    fs::write(dir.path().join("a.txt"), "original").unwrap();
    store.create_text("ours.txt", "local").unwrap();
    append_observation_pack(&store.repo, 10_005);
    let local = store.repo.refname_to_id(ACTIVE_REF).unwrap();
    for (a, b) in [(local, incoming), (incoming, local)] {
        let plan =
            crate::content::sync_conflicts::plan_conflicts(&store.repo, a, &store.repo, b).unwrap();
        assert_eq!(plan.revisions.base, common);
        assert_eq!(plan.entries.len(), 2);
        assert!(!plan.requires_review());
    }
    store.save("a.txt", &original, "edited").unwrap();
    let projected = store.repo.head().unwrap().peel_to_commit().unwrap();
    let plan = transitions::plan(&store.repo, local, incoming).unwrap();
    let (copies, writes) =
        addition::replay(&store.repo, &plan, projected.tree_id(), "Copy", &[]).unwrap();
    assert!(copies.is_empty());
    assert_eq!(writes, ["a.txt"]);
}

#[test]
fn packed_observations_preserve_valid_move_history() {
    let temp = workspace();
    let mut store = ContentStore::open(temp.path()).unwrap();
    let reference = store.capture_reference("test", "a.txt", None).unwrap();
    store.move_entry("a.txt", "b.txt").unwrap();
    let before = store.history().unwrap().len();
    append_observation_pack(&store.repo, 3);
    assert_eq!(store.history().unwrap().len(), before + 3);
    assert_eq!(
        store.resolve_reference_path(&reference).unwrap().as_deref(),
        Some("b.txt")
    );
}

#[test]
fn long_history_preserves_moves_deletions_and_exact_historical_references() {
    let temp = workspace();
    let mut store = ContentStore::open(temp.path()).unwrap();
    fs::write(temp.path().join("removed.txt"), "removed").unwrap();
    let reference = store.capture_reference("test", "a.txt", None).unwrap();
    let revision = store.repo.head().unwrap().target().unwrap().to_string();
    store.delete_entry("removed.txt").unwrap();
    let historical = ContentReference::Historical {
        workspace_id: "test".into(),
        path: "a.txt".into(),
        revision: revision.clone(),
    };
    store.move_entry("a.txt", "b.txt").unwrap();
    fs::write(temp.path().join("a.txt"), "replacement").unwrap();
    store.record_external_changes().unwrap();
    let before = store.history().unwrap().len();
    append_observation_pack(&store.repo, MAX_COMMITS + 1);
    assert_eq!(store.history().unwrap().len(), before + MAX_COMMITS + 1);
    assert_eq!(
        store.resolved_revision_path("b.txt", &revision).unwrap(),
        "a.txt"
    );
    let deleted = store.deleted_files().unwrap();
    assert_eq!(deleted.len(), 1);
    assert_eq!(deleted[0].path, "removed.txt");
    assert_eq!(deleted[0].revision, revision);
    assert_eq!(
        store.resolve_reference_path(&reference).unwrap().as_deref(),
        Some("b.txt")
    );
    store.delete_entry("b.txt").unwrap();
    fs::write(temp.path().join("b.txt"), "reused").unwrap();
    store.record_external_changes().unwrap();
    assert!(matches!(
        store.create_text("later.txt", "later").unwrap(),
        SaveOutcome::Saved { .. }
    ));
    drop(store);
    let store = ContentStore::open(temp.path()).unwrap();
    assert_eq!(store.read_text("later.txt").unwrap().text, "later");
    assert_eq!(store.resolve_reference_path(&reference).unwrap(), None);
    let deleted = store.deleted_files().unwrap();
    assert_eq!(deleted.len(), 2);
    assert_eq!(deleted[1].path, "removed.txt");
    assert_eq!(deleted[0].path, "b.txt");
    assert_eq!(
        store.read_revision("b.txt", &deleted[0].revision).unwrap(),
        b"original"
    );
    let (selected, path, version) = store.resolve_reference(&historical).unwrap().unwrap();
    assert_eq!(selected, historical);
    assert_eq!(path, "a.txt");
    assert_eq!(version.revision, revision);
    assert_eq!(version.text, "original");
}

#[test]
fn single_reference_crosses_long_history_without_rebinding_a_deleted_neighbor() {
    let temp = workspace();
    fs::write(temp.path().join("neighbor.txt"), "original").unwrap();
    let mut store = ContentStore::open(temp.path()).unwrap();
    let live = store.capture_reference("test", "a.txt", None).unwrap();
    let neighbor = store
        .capture_reference("test", "neighbor.txt", None)
        .unwrap();
    store.delete_entry("neighbor.txt").unwrap();
    fs::write(temp.path().join("neighbor.txt"), "original").unwrap();
    store.record_external_changes().unwrap();
    store.move_entry("a.txt", "moved.txt").unwrap();
    // Put the move boundary and its completion in separate replay intervals.
    let before = store.history().unwrap().len();
    let revision = store.repo.head().unwrap().target().unwrap().to_string();
    append_observation_pack(&store.repo, 100_095);
    assert_eq!(store.history().unwrap().len(), before + 100_095);
    assert_eq!(
        store
            .resolved_revision_path("moved.txt", &revision)
            .unwrap(),
        "moved.txt"
    );
    assert!(
        store
            .deleted_files()
            .unwrap()
            .iter()
            .any(|entry| entry.path == "neighbor.txt")
    );
    assert_eq!(
        store.resolve_reference_path(&live).unwrap().as_deref(),
        Some("moved.txt")
    );
    assert_eq!(store.resolve_reference_path(&neighbor).unwrap(), None);
}

#[test]
fn reversing_a_directory_move_traces_all_children_across_long_history() {
    let temp = workspace();
    let folder = temp.path().join("folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("first.md"), "one").unwrap();
    fs::write(folder.join("second.md"), "two").unwrap();
    let mut store = ContentStore::open(temp.path()).unwrap();
    store.move_entry("folder", "renamed").unwrap();
    let revision = store.repo.head().unwrap().target().unwrap().to_string();
    store.copy_entry("renamed", "copy").unwrap();
    let copied = store.repo.head().unwrap().target().unwrap().to_string();
    store.delete_entry("copy/second.md").unwrap();
    store.move_entry("renamed/first.md", "aside.md").unwrap();
    append_observation_pack(&store.repo, 100_095);
    fs::write(temp.path().join("copy/second.md"), "two").unwrap();
    store.record_external_changes().unwrap();
    assert!(matches!(
        store.reverse_entry_change("copy", &copied),
        Err(ContentError::InvalidReview)
    ));
    assert_eq!(
        fs::read(temp.path().join("copy/second.md")).unwrap(),
        b"two"
    );
    store.move_entry("aside.md", "renamed/first.md").unwrap();
    store.reverse_entry_change("renamed", &revision).unwrap();
    assert_eq!(fs::read(folder.join("first.md")).unwrap(), b"one");
    assert_eq!(fs::read(folder.join("second.md")).unwrap(), b"two");
    assert!(!temp.path().join("renamed").exists());
}

#[test]
fn invalid_move_evidence_behind_many_observations_is_not_skipped() {
    let temp = workspace();
    let mut store = ContentStore::open(temp.path()).unwrap();
    let reference = store.capture_reference("test", "a.txt", None).unwrap();
    store.move_entry("a.txt", "b.txt").unwrap();
    rewrite_head(&store, |message| {
        let boundary = store
            .repo
            .head()
            .unwrap()
            .peel_to_commit()
            .unwrap()
            .parent_id(0)
            .unwrap();
        message.replace(&boundary.to_string(), &"a".repeat(40))
    });
    append_observation_pack(&store.repo, 2_049);
    assert!(store.resolve_reference_path(&reference).is_err());
}

#[test]
fn traversal_budgets_fail_closed_before_a_decisive_move() {
    let temp = workspace();
    let mut store = ContentStore::open(temp.path()).unwrap();
    append_observation_pack(&store.repo, 3);
    assert!(store.validated_history_with_budget(&mut 2).is_err());
    let revision = store.record_external_changes().unwrap();
    store.move_entry("a.txt", "b.txt").unwrap();
    append_observation_pack(&store.repo, 3);
    for (mut work, mut metadata) in [(2, usize::MAX), (usize::MAX, 1)] {
        assert!(store.resolve_entry_path_with_budget(
            "a.txt", &revision, false, &mut work, &mut metadata,
        ).is_err());
    }
    assert_eq!(
        store
            .resolve_entry_path("a.txt", &revision, false)
            .unwrap()
            .as_deref(),
        Some("b.txt")
    );
}

#[test]
fn tree_validation_rejects_excessive_depth_and_entry_count() {
    let temp = workspace();
    let store = ContentStore::open(temp.path()).unwrap();
    let blob = store.repo.blob(b"content").unwrap();
    let mut builder = store.repo.treebuilder(None).unwrap();
    builder.insert("file.txt", blob, 0o100644).unwrap();
    let mut tree = builder.write().unwrap();
    for _ in 0..65 {
        let mut builder = store.repo.treebuilder(None).unwrap();
        builder.insert("folder", tree, 0o040000).unwrap();
        tree = builder.write().unwrap();
    }
    assert!(crate::content::lineage::tree_image(&store.repo, tree).is_err());
    let mut builder = store.repo.treebuilder(None).unwrap();
    for index in 0..10_001 {
        builder
            .insert(format!("file{index}.txt"), blob, 0o100644)
            .unwrap();
    }
    assert!(crate::content::lineage::tree_image(&store.repo, builder.write().unwrap()).is_err());
}
