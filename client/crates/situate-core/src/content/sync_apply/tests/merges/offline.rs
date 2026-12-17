use super::*;

fn adopt_on_writer(copies: &mut Copies) -> Oid {
    let first = stage_pair(copies);
    prepare_fast_forward(&copies.local_selection(), &first)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    first.roots().active
}

fn switch_devices(copies: &mut Copies) {
    std::mem::swap(&mut copies.writer, &mut copies.other);
    std::mem::swap(&mut copies.local, &mut copies.incoming);
}

#[test]
fn offline_edit_after_the_second_parent_merges_again_and_round_trips() {
    let mut copies = Copies::new();
    copies.writer.move_entry("original.md", "moved.md").unwrap();
    let a = tip(&copies.writer);
    let moved = copies
        .writer
        .capture_reference("test", "moved.md", None)
        .unwrap();
    copies.other.create_text("peer.txt", "first").unwrap();
    let b = tip(&copies.other);
    let peer = copies
        .other
        .capture_reference("test", "peer.txt", None)
        .unwrap();
    let original = copies
        .other
        .capture_reference("test", "original.md", None)
        .unwrap();
    let m = adopt_on_writer(&mut copies);
    let third = tempfile::tempdir().unwrap();
    let root = third.path().join("replica");
    copy_directory(copies.local.path(), &root);

    let base = copies.other.read_text("peer.txt").unwrap();
    copies.other.save("peer.txt", &base, "offline").unwrap();
    let b2 = tip(&copies.other);
    let edited = copies
        .other
        .capture_reference("test", "peer.txt", None)
        .unwrap();
    switch_devices(&mut copies);
    integrate(&mut copies);

    let private = copies.private.path();
    let latest = stage_projected_addition(
        copies
            .writer
            .capture_git_history(copies.local.path(), private, LIMIT)
            .unwrap(),
        private,
        LIMIT,
    )
    .unwrap();
    let repo = Repository::open_bare(latest.path()).unwrap();
    assert_eq!(repo.merge_base(b2, m).unwrap(), b);
    for id in [m, latest.roots().active] {
        assert!(latest.resolved_addition(id).unwrap().copies.is_empty());
    }
    let mut replica = ContentStore::open(&root).unwrap();
    assert_eq!(tip(&replica), m);
    let selection = replica.select_git_history(&root, private).unwrap();
    prepare_resolved_addition(&selection, &latest)
        .unwrap()
        .0
        .apply(&mut replica)
        .unwrap();
    drop(replica);
    let replica = ContentStore::open(&root).unwrap();
    for store in [&copies.writer, &copies.other, &replica] {
        assert_eq!(tip(store), latest.roots().active);
        assert_eq!(store.read_text("peer.txt").unwrap().text, "offline");
        assert_eq!(store.read_text("moved.md").unwrap().text, "same bytes");
        assert!(store.read_text("original.md").is_err());
        for id in [a, b, m, b2] {
            assert!(store.repo.graph_descendant_of(tip(store), id).unwrap());
        }
        assert_eq!(
            store.read_revision("peer.txt", &b.to_string()).unwrap(),
            b"first"
        );
        for (reference, path) in [
            (&moved, "moved.md"),
            (&original, "moved.md"),
            (&peer, "peer.txt"),
            (&edited, "peer.txt"),
        ] {
            assert_eq!(
                store.resolve_reference_path(reference).unwrap().as_deref(),
                Some(path)
            );
        }
    }
}

#[test]
fn incomparable_merge_bases_do_not_select_an_arbitrary_identity() {
    let mut copies = Copies::new();
    copies.writer.create_text("first.txt", "a").unwrap();
    copies.other.create_text("second.txt", "b").unwrap();
    let left = stage_pair(&copies);
    switch_devices(&mut copies);
    let right = stage_pair(&copies);
    let a = Repository::open_bare(left.path()).unwrap();
    let b = Repository::open_bare(right.path()).unwrap();
    assert!(
        crate::content::sync_conflicts::plan_conflicts(
            &a,
            left.roots().active,
            &b,
            right.roots().active,
        )
        .is_err()
    );
}

#[test]
fn offline_edit_follows_the_conflict_copy_not_the_primary_file() {
    for peer_first in [false, true] {
        check_conflict_copy(peer_first);
    }
}

fn check_conflict_copy(peer_first: bool) {
    let (mut copies, first) = resolved_pair();
    let path = "original.md";
    let copy = "original (Conflict copy).md";
    let a = tip(&copies.writer).to_string();
    let b = tip(&copies.other).to_string();
    let local = copies.writer.capture_reference("test", path, None).unwrap();
    let peer = copies.other.capture_reference("test", path, None).unwrap();
    prepare_fast_forward(&copies.local_selection(), &first)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    let base = copies.other.read_text(path).unwrap();
    copies.other.save(path, &base, "second edit").unwrap();
    if peer_first {
        switch_devices(&mut copies);
    }
    integrate(&mut copies);
    for store in [&copies.writer, &copies.other] {
        assert_eq!(
            store.resolve_reference_path(&local).unwrap().as_deref(),
            Some(path)
        );
        assert_eq!(
            store.resolve_reference_path(&peer).unwrap().as_deref(),
            Some(copy)
        );
        assert_eq!(store.read_text(path).unwrap().text, "Local edit");
        assert_eq!(store.read_text(copy).unwrap().text, "second edit");
        assert_eq!(
            store.read_file_revision(copy, &b).unwrap(),
            b"Incoming edit"
        );
        assert!(store.read_file_revision(path, &b).is_err());
        assert_eq!(store.read_file_revision(path, &a).unwrap(), b"Local edit");
        let history = store.historical_file_history(path, &b).unwrap();
        assert_eq!(history.first().unwrap().path.as_deref(), Some(copy));
        assert!(history.iter().any(|entry| entry.revision == b));
    }
}

#[test]
fn successive_offline_saves_keep_the_second_parents_replacement() {
    let mut copies = Copies::new();
    let path = "original.md";
    copies.writer.create_text("first.txt", "local").unwrap();
    let old = copies.writer.capture_reference("test", path, None).unwrap();
    copies.other.delete_entry(path).unwrap();
    copies.other.create_text(path, "same bytes").unwrap();
    let new = copies.other.capture_reference("test", path, None).unwrap();
    adopt_on_writer(&mut copies);

    // Only the first parent lost an identity at the first merge. Replaying
    // that deletion on the other edge would reject these two saves.
    let base = copies.other.read_text(path).unwrap();
    copies.other.save(path, &base, "second").unwrap();
    let b2 = tip(&copies.other).to_string();
    adopt_on_writer(&mut copies);
    let base = copies.other.read_text(path).unwrap();
    copies.other.save(path, &base, "third").unwrap();
    integrate(&mut copies);
    for store in [&copies.writer, &copies.other] {
        assert_eq!(store.read_text(path).unwrap().text, "third");
        assert_eq!(store.read_file_revision(path, &b2).unwrap(), b"second");
        assert_eq!(store.resolve_reference_path(&old).unwrap(), None);
        assert_eq!(
            store.resolve_reference_path(&new).unwrap().as_deref(),
            Some(path)
        );
    }
}

#[test]
fn offline_branch_never_rebinds_an_anchor_to_an_equal_byte_replacement() {
    for reuse in [false, true] {
        let mut copies = Copies::new();
        let path = "original.md";
        copies.writer.delete_entry(path).unwrap();
        let replacement = reuse.then(|| {
            copies.writer.create_text(path, "same bytes").unwrap();
            copies.writer.capture_reference("test", path, None).unwrap()
        });
        copies.other.create_text("first.txt", "first").unwrap();
        let b = tip(&copies.other).to_string();
        let old = copies.other.capture_reference("test", path, None).unwrap();
        adopt_on_writer(&mut copies);
        copies.other.create_text("second.txt", "second").unwrap();
        switch_devices(&mut copies);
        integrate(&mut copies);
        if reuse {
            reject_omitted_deletion(&copies);
        }
        for store in [&copies.writer, &copies.other] {
            assert_eq!(store.resolve_reference_path(&old).unwrap(), None);
            assert_eq!(store.read_revision(path, &b).unwrap(), b"same bytes");
            assert!(store.historical_file_history(path, &b).unwrap()[0].deleted);
            if let Some(new) = &replacement {
                assert_eq!(
                    store.resolve_reference_path(new).unwrap().as_deref(),
                    Some(path)
                );
                assert!(store.read_file_revision(path, &b).is_err());
            } else {
                assert!(store.read_text(path).is_err());
            }
        }
    }
}

fn reject_omitted_deletion(copies: &Copies) {
    use crate::content::{git_snapshot, sync_conflicts::apply::retention::addition};
    let repo = &copies.writer.repo;
    let merge = repo.find_commit(tip(&copies.writer)).unwrap();
    let mut envelope = Envelope::read(&merge).unwrap();
    let Fact::Merge { operations, .. } = &mut envelope.fact else {
        panic!("expected merge");
    };
    assert_eq!(merge.tree_id(), merge.parent(0).unwrap().tree_id());
    assert_eq!(operations.len(), 1);
    operations.clear();
    let body = addition::commit_body(
        &envelope,
        merge.parent_id(0).unwrap(),
        merge.parent_id(1).unwrap(),
    )
    .unwrap();
    let active = repo
        .odb()
        .unwrap()
        .write(git2::ObjectType::Commit, body.as_bytes())
        .unwrap();
    let roots = GitHistoryRoots {
        active,
        retained: vec![],
    };
    assert!(git_snapshot::validate_closure(repo, &roots, None).is_err());
}
