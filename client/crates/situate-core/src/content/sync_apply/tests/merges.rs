use super::*;

mod offline;

fn integrate(copies: &mut Copies) {
    let parents = [tip(&copies.writer), tip(&copies.other)];
    let stage = stage_pair(copies);
    let active = stage.roots().active;
    let repo = Repository::open_bare(stage.path()).unwrap();
    assert!(stage.roots().retained.is_empty());
    let merge = repo.find_commit(active).unwrap();
    assert_eq!(merge.parent_ids().collect::<Vec<_>>(), parents);
    assert!(matches!(
        Envelope::read(&merge).unwrap().fact,
        Fact::Merge { .. }
    ));
    for parent in parents {
        assert!(repo.graph_descendant_of(merge.id(), parent).unwrap());
    }
    prepare_fast_forward(&copies.local_selection(), &stage)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    let peer = copies
        .other
        .select_git_history(copies.incoming.path(), copies.private.path())
        .unwrap();
    prepare_resolved_addition(&peer, &stage)
        .unwrap()
        .0
        .apply(&mut copies.other)
        .unwrap();
    for (store, root) in [
        (&copies.writer, &copies.local),
        (&copies.other, &copies.incoming),
    ] {
        assert_eq!(tip(store), active);
        assert!(store.repo.find_commit(merge.id()).is_ok());
        let again = store
            .select_git_history(root.path(), copies.private.path())
            .unwrap();
        assert_eq!(again.roots(), stage.roots());
    }
}

#[test]
fn concurrent_saves_merge_disjoint_lines() {
    let mut copies = Copies::new();
    let path = "original.md";
    let common = "first\ncommon\ncommon\nlast\n";
    let base = copies.other.read_text(path).unwrap();
    copies.other.save(path, &base, common).unwrap();
    let selection = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    prepare_copy(&selection, &incoming, &roots)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    for (store, text) in [
        (&mut copies.writer, "one\ncommon\ncommon\nlast\n"),
        (&mut copies.other, "first\ncommon\ncommon\ntwo\n"),
    ] {
        let base = store.read_text(path).unwrap();
        store.save(path, &base, text).unwrap();
    }
    integrate(&mut copies);
    for store in [&copies.writer, &copies.other] {
        assert_eq!(
            store.read_text(path).unwrap().text,
            "one\ncommon\ncommon\ntwo\n"
        );
    }
}

#[test]
fn two_recreations_do_not_inherit_the_deleted_identity() {
    let mut copies = Copies::new();
    let old = copies
        .writer
        .capture_reference("test", "original.md", None)
        .unwrap();
    let mut references = Vec::new();
    for (store, text) in [(&mut copies.writer, "one"), (&mut copies.other, "two")] {
        store.delete_entry("original.md").unwrap();
        store.create_text("original.md", text).unwrap();
        references.push(
            store
                .capture_reference("test", "original.md", None)
                .unwrap(),
        );
    }
    integrate(&mut copies);
    for store in [&copies.writer, &copies.other] {
        assert_eq!(store.resolve_reference_path(&old).unwrap(), None);
        for (reference, expected) in references.iter().zip(["one", "two"]) {
            let path = store.resolve_reference_path(reference).unwrap().unwrap();
            assert_eq!(store.read_text(&path).unwrap().text, expected);
        }
    }
}

#[test]
fn a_long_additive_suffix_keeps_the_first_and_last_entry() {
    let mut copies = Copies::new();
    copies.other.create_text("first.txt", "first").unwrap();
    // Metadata-only snapshots can separate the two actual changes by many windows.
    for _ in 0..129 {
        let repo = &copies.other.repo;
        let parent = repo.head().unwrap().peel_to_commit().unwrap();
        let tree = parent.tree().unwrap();
        let message = Envelope {
            version: 1,
            parent_tree: Some(tree.id().to_string()),
            result_tree: tree.id().to_string(),
            fact: Fact::Observation,
        }
        .message("Observed")
        .unwrap();
        let signature = git2::Signature::now("Fixture", "test@example.invalid").unwrap();
        repo.commit(
            Some(ACTIVE_REF),
            &signature,
            &signature,
            &message,
            &tree,
            &[&parent],
        )
        .unwrap();
    }
    copies.other.create_text("last.txt", "last").unwrap();
    let local = copies.local_selection();
    let (incoming, roots) = copies.stage_incoming();
    prepare_copy(&local, &incoming, &roots)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    for (name, value) in [("first.txt", "first"), ("last.txt", "last")] {
        assert_eq!(copies.writer.read_text(name).unwrap().text, value);
    }
}

#[test]
fn first_parent_can_adopt_a_merge_after_a_further_edit() {
    let (mut copies, stage) = resolved_pair();
    let peer = copies
        .other
        .select_git_history(copies.incoming.path(), copies.private.path())
        .unwrap();
    prepare_resolved_addition(&peer, &stage)
        .unwrap()
        .0
        .apply(&mut copies.other)
        .unwrap();
    let base = copies.other.read_text("original.md").unwrap();
    copies
        .other
        .save("original.md", &base, "after merge")
        .unwrap();
    let latest = stage_projected_addition(
        copies
            .other
            .capture_git_history(copies.incoming.path(), copies.private.path(), LIMIT)
            .unwrap(),
        copies.private.path(),
        LIMIT,
    )
    .unwrap();
    prepare_fast_forward(&copies.local_selection(), &latest)
        .unwrap()
        .apply(&mut copies.writer)
        .unwrap();
    assert_eq!(
        copies.writer.read_text("original.md").unwrap().text,
        "after merge"
    );
    assert_eq!(
        copies
            .writer
            .read_text("original (Conflict copy).md")
            .unwrap()
            .text,
        "Incoming edit"
    );
}

#[test]
fn unchanged_tree_still_joins_two_distinct_histories() {
    let mut copies = Copies::new();
    for (store, text) in [(&mut copies.writer, "one"), (&mut copies.other, "two")] {
        for value in [text, "same bytes"] {
            let base = store.read_text("original.md").unwrap();
            store.save("original.md", &base, value).unwrap();
        }
    }
    integrate(&mut copies);
}

#[test]
fn a_racing_edit_of_a_deletion_target_keeps_the_preimage_and_blocks_publication() {
    let mut copies = Copies::new();
    copies.writer.create_text("ours.md", "local").unwrap();
    copies.other.delete_entry("original.md").unwrap();
    let stage = stage_pair(&copies);
    let local = copies.local_selection();
    let plan = prepare_fast_forward(&local, &stage).unwrap();
    WRITE_AT_RETIREMENT.set(true);
    assert!(matches!(
        plan.apply(&mut copies.writer),
        Err(ApplyError::Interrupted)
    ));
    assert_eq!(tip(&copies.writer), local.roots().active);
    assert_eq!(
        fs::read(retained_version(copies.local.path())).unwrap(),
        b"External save at adoption"
    );
}

#[test]
fn independent_additions_retain_both_live_anchors_after_reopen() {
    let mut copies = Copies::new();
    copies.writer.create_text("ours.md", "local").unwrap();
    copies.other.create_text("theirs.md", "incoming").unwrap();
    let a = copies
        .writer
        .capture_reference("test", "ours.md", None)
        .unwrap();
    let incoming_revision = tip(&copies.other).to_string();
    let b = copies
        .other
        .capture_reference("test", "theirs.md", None)
        .unwrap();
    integrate(&mut copies);
    drop((copies.writer, copies.other));
    for root in [&copies.local, &copies.incoming] {
        let store = ContentStore::open(root.path()).unwrap();
        let history = store
            .historical_file_history("theirs.md", &incoming_revision)
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].revision, incoming_revision);
        for (reference, name) in [(&a, "ours.md"), (&b, "theirs.md")] {
            assert_eq!(
                store.resolve_reference_path(reference).unwrap().as_deref(),
                Some(name)
            );
        }
    }
}

#[test]
fn a_second_parent_anchor_follows_later_merges_until_its_identity_is_deleted() {
    let mut copies = Copies::new();
    copies.writer.create_text("first.txt", "ours").unwrap();
    copies.other.create_text("peer.txt", "same").unwrap();
    let anchor = copies
        .other
        .capture_reference("test", "peer.txt", None)
        .unwrap();
    integrate(&mut copies);

    copies.writer.create_text("second.txt", "ours").unwrap();
    copies.other.move_entry("peer.txt", "moved.txt").unwrap();
    integrate(&mut copies);
    for store in [&copies.writer, &copies.other] {
        assert_eq!(
            store.resolve_reference_path(&anchor).unwrap().as_deref(),
            Some("moved.txt")
        );
    }

    let before = tip(&copies.writer).to_string();
    copies.writer.create_text("third.txt", "ours").unwrap();
    copies.other.delete_entry("moved.txt").unwrap();
    copies.other.create_text("moved.txt", "same").unwrap();
    integrate(&mut copies);
    for store in [&copies.writer, &copies.other] {
        assert_eq!(store.resolve_reference_path(&anchor).unwrap(), None);
        assert_eq!(store.read_text("moved.txt").unwrap().text, "same");
        assert!(store.resolved_revision_path("moved.txt", &before).is_err());
        assert_eq!(store.file_history("moved.txt").unwrap().len(), 1);
        assert!(
            store
                .deleted_files()
                .unwrap()
                .iter()
                .any(|entry| entry.path == "moved.txt")
        );
        assert!(
            store
                .historical_file_history("moved.txt", &before)
                .unwrap()
                .iter()
                .any(|entry| entry.deleted)
        );
    }
}

#[test]
fn managed_move_carries_the_other_branches_edit_and_both_selectors() {
    for local_moves in [true, false] {
        let mut copies = Copies::new();
        let (mover, editor) = if local_moves {
            (&mut copies.writer, &mut copies.other)
        } else {
            (&mut copies.other, &mut copies.writer)
        };
        let base = editor.read_text("original.md").unwrap();
        editor.save("original.md", &base, "edited").unwrap();
        let edit = editor
            .capture_reference("test", "original.md", None)
            .unwrap();
        mover.move_entry("original.md", "moved.md").unwrap();
        let moved = mover.capture_reference("test", "moved.md", None).unwrap();
        integrate(&mut copies);
        for store in [&copies.writer, &copies.other] {
            assert_eq!(store.read_text("moved.md").unwrap().text, "edited");
            assert!(store.read_text("original.md").is_err());
            for reference in [&edit, &moved] {
                assert_eq!(
                    store.resolve_reference_path(reference).unwrap().as_deref(),
                    Some("moved.md")
                );
            }
        }
    }
}

#[test]
fn deletion_survives_independent_work_and_never_adopts_an_equal_byte_replacement() {
    for reuse in [true, false] {
        for local_deletes in [true, false] {
            let mut copies = Copies::new();
            let (deleting, other) = if local_deletes {
                (&mut copies.writer, &mut copies.other)
            } else {
                (&mut copies.other, &mut copies.writer)
            };
            other.create_text("added.md", "local").unwrap();
            let old = other
                .capture_reference("test", "original.md", None)
                .unwrap();
            deleting.delete_entry("original.md").unwrap();
            let new = reuse.then(|| {
                deleting.create_text("original.md", "same bytes").unwrap();
                deleting
                    .capture_reference("test", "original.md", None)
                    .unwrap()
            });
            integrate(&mut copies);
            for store in [&copies.writer, &copies.other] {
                assert_eq!(store.resolve_reference_path(&old).unwrap(), None);
                if let Some(new) = &new {
                    assert_eq!(
                        store.resolve_reference_path(new).unwrap().as_deref(),
                        Some("original.md")
                    );
                } else {
                    assert!(store.read_text("original.md").is_err());
                }
                assert_eq!(store.read_text("added.md").unwrap().text, "local");
            }
        }
    }
}

#[test]
fn an_older_deletion_merge_without_a_move_replays_at_its_original_path() {
    let mut copies = Copies::new();
    copies.writer.delete_entry("original.md").unwrap();
    let old = copies.other.read_text("original.md").unwrap();
    copies.other.save("original.md", &old, "retained").unwrap();
    let stage = stage_pair(&copies);
    let repo = Repository::open_bare(stage.path()).unwrap();
    // Older writers ended at the merge itself, before the move boundary and completion.
    let merge = repo
        .find_commit(stage.roots().active)
        .unwrap()
        .parent(0)
        .unwrap()
        .parent(0)
        .unwrap();
    let roots = GitHistoryRoots {
        active: merge.id(),
        retained: Default::default(),
    };
    let (_, proofs) = crate::content::git_snapshot::validate_closure(&repo, &roots, None).unwrap();
    assert!(proofs.contains_key(&merge.id()));
    let changes =
        prove_changes(&repo, tip(&copies.writer), merge.id(), true, Some(&stage)).unwrap();
    assert!(changes.moves.is_empty() && changes.saved_edits.is_empty());
    let Addition::File(blob) = changes.additions["original.md"] else {
        panic!("expected the original file")
    };
    assert_eq!(repo.find_blob(blob).unwrap().content(), b"retained");
}

#[test]
fn deletion_and_edit_keep_only_the_renamed_edit_on_both_devices() {
    for local_deletes in [true, false] {
        let mut copies = Copies::new();
        let (deleting, editing) = if local_deletes {
            (&mut copies.writer, &mut copies.other)
        } else {
            (&mut copies.other, &mut copies.writer)
        };
        deleting.delete_entry("original.md").unwrap();
        deleting
            .create_text("original (Conflict copy).md", "occupied")
            .unwrap();
        let old = editing.read_text("original.md").unwrap();
        editing.save("original.md", &old, "edit").unwrap();
        let edit = editing
            .capture_reference("test", "original.md", None)
            .unwrap();
        let stage = stage_pair(&copies);
        let destination = "original (Conflict copy 2).md";
        let local = copies.local_selection();
        let plan = prepare_fast_forward(&local, &stage).unwrap();
        assert_eq!(plan.saved_edits(), [destination]);
        plan.apply(&mut copies.writer).unwrap();
        let peer = copies
            .other
            .select_git_history(copies.incoming.path(), copies.private.path())
            .unwrap();
        let (plan, proof) = prepare_resolved_addition(&peer, &stage).unwrap();
        assert!(proof.copies.is_empty());
        assert_eq!(plan.saved_edits(), [destination]);
        plan.apply(&mut copies.other).unwrap();
        for (root, store) in [
            (&copies.local, &copies.writer),
            (&copies.incoming, &copies.other),
        ] {
            assert_eq!(tip(store), stage.roots().active);
            assert!(!root.path().join("original.md").exists());
            assert_eq!(store.read_text(destination).unwrap().text, "edit");
            assert_eq!(
                store.read_text("original (Conflict copy).md").unwrap().text,
                "occupied"
            );
            assert_eq!(
                store.resolve_reference_path(&edit).unwrap().as_deref(),
                Some(destination)
            );
            assert_eq!(
                store
                    .select_git_history(root.path(), copies.private.path())
                    .unwrap()
                    .roots(),
                stage.roots()
            );
        }
    }
}

#[test]
fn replacement_and_concurrent_edit_have_distinct_anchors() {
    let mut copies = Copies::new();
    copies.writer.delete_entry("original.md").unwrap();
    copies.writer.create_text("original.md", "new").unwrap();
    let base = copies.other.read_text("original.md").unwrap();
    copies
        .other
        .save("original.md", &base, "old edited")
        .unwrap();
    let old = copies
        .other
        .capture_reference("test", "original.md", None)
        .unwrap();
    integrate(&mut copies);
    for store in [&copies.writer, &copies.other] {
        let path = store.resolve_reference_path(&old).unwrap().unwrap();
        assert_ne!(path, "original.md");
        assert_eq!(store.read_text(&path).unwrap().text, "old edited");
        assert_eq!(store.read_text("original.md").unwrap().text, "new");
    }
}
