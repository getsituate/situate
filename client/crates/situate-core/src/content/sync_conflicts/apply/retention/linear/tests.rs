use super::*;
use crate::{
    content::{
        ContentStore,
        sync_conflicts::{
            ConflictPlan, Proposal,
            apply::{
                Choice, ConfirmedResolutions, Resolution, prepare_automatic_file_resolution,
                prepare_conflict_tree, retention::retain_reviewed_merge,
            },
            tests::{Fixture, diverged, moved, plan, repo_bytes},
        },
    },
    conversation_runtime::ContentReference,
    sync_git_snapshot::ACTIVE_REF,
};
use std::{fs, path::Path};

#[cfg(target_os = "macos")]
mod publication;

fn choose_all(plan: &ConflictPlan, incoming: bool) -> ConfirmedResolutions {
    ConfirmedResolutions {
        revisions: plan.revisions,
        entries: plan
            .entries
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row.proposal, Proposal::Review(_)))
            .map(|(entry, _)| Resolution {
                entry,
                choice: if incoming {
                    Choice::Incoming
                } else {
                    Choice::Local
                },
            })
            .collect(),
    }
}

fn retain(
    local: &Fixture,
    incoming: &Fixture,
    plan: &ConflictPlan,
    choose_incoming: bool,
    parent: &Path,
) -> StagedRetainedMerge {
    let result = prepare_conflict_tree(
        &local.repo,
        &incoming.repo,
        plan,
        &choose_all(plan, choose_incoming),
        parent,
    )
    .unwrap();
    retain_reviewed_merge(result, &local.repo, &incoming.repo).unwrap()
}

fn anchor(path: &str, id: Oid) -> ContentReference {
    ContentReference::Live {
        workspace_id: "test".into(),
        path: path.into(),
        anchor_revision: id.to_string(),
    }
}

#[test]
fn existing_reader_does_not_reattach_equal_byte_replacement_and_follows_exact_move() {
    let (mut local, mut incoming, _) =
        diverged(&[("note", b"old"), ("original", b"twin"), ("twin", b"twin")]);
    let local_tip = local.complete(
        Operation::Write {
            path: "added".into(),
        },
        &[
            ("note", b"old"),
            ("original", b"twin"),
            ("twin", b"twin"),
            ("added", b"local"),
        ],
    );
    let deleted = incoming.complete(
        Operation::Delete {
            source: "note".into(),
        },
        &[("original", b"twin"), ("twin", b"twin")],
    );
    let recreated = incoming.complete(
        Operation::Create {
            destination: "note".into(),
        },
        &[("note", b"old"), ("original", b"twin"), ("twin", b"twin")],
    );
    let incoming_tip = incoming.complete(
        moved("original", "renamed"),
        &[("note", b"old"), ("renamed", b"twin"), ("twin", b"twin")],
    );
    let review = plan(&local, &incoming);
    let staging = tempfile::tempdir().unwrap();
    let before = [
        repo_bytes(local.repo.path()),
        repo_bytes(incoming.repo.path()),
    ];
    let retained = retain(&local, &incoming, &review, true, staging.path());
    let reviewed_tree = retained.merge().unwrap().tree_id();
    let other_choice = retain(&local, &incoming, &review, false, staging.path());
    assert_eq!(other_choice.merge().unwrap().tree_id(), reviewed_tree);
    assert!(matches!(
        prove_linear_history(other_choice),
        Err(LinearProofError::ReviewDoesNotSelectIncoming)
    ));
    let proof = prove_linear_history(retained).unwrap();
    assert_eq!(repo_bytes(local.repo.path()), before[0]);
    assert_eq!(repo_bytes(incoming.repo.path()), before[1]);

    let tip = proof.tip().unwrap();
    assert_eq!(tip.tree_id(), reviewed_tree);
    assert_eq!(
        proof
            .retained()
            .merge()
            .unwrap()
            .parent_ids()
            .collect::<Vec<_>>(),
        [local_tip, incoming_tip]
    );
    let repo = &proof.retained.stage.repository;
    assert!(repo.head().is_err());
    let mut cursor = tip.clone();
    let mut created_anchor = None;
    for (original, operation) in [
        (incoming_tip, moved("original", "renamed")),
        (
            recreated,
            Operation::Create {
                destination: "note".into(),
            },
        ),
        (
            deleted,
            Operation::Delete {
                source: "note".into(),
            },
        ),
    ] {
        assert_eq!(cursor.parent_count(), 1);
        assert_eq!(
            completed_with_budget(repo, &cursor, &mut 100_000).unwrap(),
            Some(operation)
        );
        let source_tree = incoming.repo.find_commit(original).unwrap().tree().unwrap();
        let tree = cursor.tree().unwrap();
        for entry in source_tree.iter() {
            let projected = tree.get_name_bytes(entry.name_bytes()).unwrap();
            assert_eq!(
                (projected.id(), projected.filemode_raw()),
                (entry.id(), entry.filemode_raw())
            );
        }
        assert_eq!(tree.len(), source_tree.len() + 1);
        if original == recreated {
            created_anchor = Some(cursor.id());
        }
        if original == deleted {
            assert!(tree.get_name("note").is_none());
        }
        cursor = cursor.parent(0).unwrap().parent(0).unwrap();
    }
    assert_eq!(cursor.id(), local_tip);
    let tip_id = tip.id();
    let flattened = record(
        repo,
        &Signature::new("Fixture", "fixture@example.test", &Time::new(1, 0)).unwrap(),
        &cursor,
        &tip.tree().unwrap(),
        "Fixture",
        Fact::Change,
    )
    .unwrap();

    let sandbox = tempfile::tempdir().unwrap();
    let marker = sandbox.path().join(".situate");
    fs::create_dir_all(marker.join("drafts")).unwrap();
    fs::write(marker.join("content.lock"), []).unwrap();
    for (path, bytes) in [
        ("note", b"old".as_slice()),
        ("renamed", b"twin"),
        ("twin", b"twin"),
        ("added", b"local"),
    ] {
        fs::write(sandbox.path().join(path), bytes).unwrap();
    }
    let history = marker.join("history.git");
    fs::rename(repo.path(), &history).unwrap();
    let repo = Repository::open_bare(history).unwrap();
    repo.reference(ACTIVE_REF, tip_id, false, "").unwrap();
    repo.set_head(ACTIVE_REF).unwrap();
    let reader = ContentStore::open_existing_history(sandbox.path(), &marker).unwrap();
    let old = anchor("note", local_tip);
    assert_eq!(reader.resolve_reference_path(&old).unwrap(), None);
    assert_eq!(
        reader
            .resolve_reference_path(&anchor("note", created_anchor.unwrap()))
            .unwrap()
            .as_deref(),
        Some("note")
    );
    assert_eq!(
        reader
            .resolve_reference_path(&anchor("original", local_tip))
            .unwrap()
            .as_deref(),
        Some("renamed")
    );
    assert_eq!(
        reader
            .resolve_reference_path(&anchor("twin", local_tip))
            .unwrap()
            .as_deref(),
        Some("twin")
    );
    assert!(
        reader
            .resolve_reference_path(&anchor("note", recreated))
            .is_err()
    );
    assert_eq!(
        reader
            .read_revision("note", &local_tip.to_string())
            .unwrap(),
        b"old"
    );
    assert_eq!(
        reader
            .read_revision("note", &recreated.to_string())
            .unwrap(),
        b"old"
    );

    repo.reference(ACTIVE_REF, flattened, true, "").unwrap();
    assert_eq!(
        reader.resolve_reference_path(&old).unwrap().as_deref(),
        Some("note")
    );
}

#[test]
fn automatic_copies_project_to_new_paths_on_the_local_line_without_installing_a_ref() {
    let (mut local, mut incoming, _) = diverged(&[("notes/plan.md", b"base")]);
    let local_tip = local.observe(&[("notes/plan.md", b"local plan")]);
    let incoming_tip = incoming.observe(&[
        ("notes/plan.md", b"incoming plan"),
        ("new/extra.txt", b"incoming addition"),
    ]);
    let review = plan(&local, &incoming);
    let parent = tempfile::tempdir().unwrap();
    let stage = prepare_automatic_file_resolution(
        &local.repo,
        &incoming.repo,
        &review,
        "Conflict copy",
        parent.path(),
    )
    .unwrap();
    let retained = retain_reviewed_merge(stage, &local.repo, &incoming.repo).unwrap();
    let projection = prove_additive_resolution(retained).unwrap();
    let tip = projection.tip().unwrap();
    let repo = &projection.retained.stage.repository;
    assert!(repo.find_reference(ACTIVE_REF).is_err());
    let created_directory = tip.parent(0).unwrap().parent(0).unwrap();
    assert_eq!(
        created_directory.parent(0).unwrap().parent_id(0).unwrap(),
        local_tip
    );
    assert_eq!(
        completed_with_budget(repo, &created_directory, &mut 100_000).unwrap(),
        Some(Operation::Create {
            destination: "new".into()
        })
    );
    assert_eq!(
        completed_with_budget(repo, &tip, &mut 100_000).unwrap(),
        Some(Operation::CreateBatch {
            destinations: vec!["notes/plan (Conflict copy).md".into()]
        })
    );
    let tree = tip.tree().unwrap();
    for (path, expected) in [
        ("notes/plan.md", b"local plan".as_slice()),
        ("notes/plan (Conflict copy).md", b"incoming plan"),
        ("new/extra.txt", b"incoming addition"),
    ] {
        let entry = tree.get_path(Path::new(path)).unwrap();
        assert_eq!(repo.find_blob(entry.id()).unwrap().content(), expected);
    }
    let projected_tip = tip.id();
    let projected_tree = tree.id();
    assert_eq!(
        projection.retained.merge().unwrap().tree_id(),
        projected_tree
    );
    assert_eq!(
        projection
            .retained()
            .historical_blob(incoming_tip, "notes/plan.md")
            .unwrap()
            .unwrap()
            .content(),
        b"incoming plan"
    );
    drop((tree, created_directory, tip));
    let staged = projection.into_validated_addition("Conflict copy").unwrap();
    assert_eq!(staged.roots().active, projected_tip);
    assert_eq!(staged.roots().retained.len(), 1);
    let (name, witness) = &staged.roots().retained[0];
    assert_eq!(
        name,
        format!("refs/situate/sync/resolved-additions/{projected_tip}").as_bytes()
    );
    let repo = Repository::open_bare(staged.path()).unwrap();
    let witness = repo.find_commit(*witness).unwrap();
    assert_eq!(
        witness.parent_ids().collect::<Vec<_>>(),
        [local_tip, incoming_tip]
    );
    assert_eq!(witness.tree_id(), projected_tree);
    let evidence = staged.resolved_addition(projected_tip).unwrap();
    assert_eq!(evidence.local_predecessor, local_tip);
    assert_eq!(evidence.incoming_source, incoming_tip);
    assert_eq!(
        evidence.copies,
        [crate::sync_git_snapshot::ResolvedCopy {
            incoming_source_path: "notes/plan.md".into(),
            primary_path: "notes/plan.md".into(),
            copy_path: "notes/plan (Conflict copy).md".into(),
        }]
    );
    assert!(staged.resolved_addition(incoming_tip).is_none());
}

#[test]
fn legacy_witness_with_original_task_bytes_still_replays_without_rewriting() {
    let (mut local, mut incoming, _) = diverged(&[("notes.md", b"base")]);
    let original = b"- [ ] Work <!-- situate-task-id: 83901d28-121a-4f08-a0c5-406aad7c7c17 -->\n";
    local.observe(&[("notes.md", b"local")]);
    incoming.observe(&[("notes.md", original)]);
    let review = plan(&local, &incoming);
    let parent = tempfile::tempdir().unwrap();
    let label = "Conflict copy";
    let tree = prepare_conflict_tree(
        &local.repo,
        &incoming.repo,
        &review,
        &ConfirmedResolutions {
            revisions: review.revisions,
            entries: vec![Resolution {
                entry: 0,
                choice: Choice::KeepBoth {
                    incoming_name: "notes (Conflict copy).md".into(),
                },
            }],
        },
        parent.path(),
    )
    .unwrap();
    let retained = retain_reviewed_merge(tree, &local.repo, &incoming.repo).unwrap();
    let staged = prove_additive_resolution(retained)
        .unwrap()
        .into_validated_addition(label)
        .unwrap();
    let repo = Repository::open_bare(staged.path()).unwrap();
    let roots = staged.roots();
    let evidence = staged.resolved_addition(roots.active).unwrap();
    let blobs = evidence.copy_blobs(&repo, &evidence.copies[0]).unwrap();
    assert_eq!(blobs.source_blob, blobs.copy_blob);
    assert!(blobs.identities.is_empty());
    assert!(evidence.writes.is_empty());
    assert_eq!(repo.find_blob(blobs.copy_blob).unwrap().content(), original);

    let side = repo.find_commit(roots.retained[0].1).unwrap();
    let message = side.message().unwrap();
    assert_eq!(
        message,
        format!(
            "Situate resolved additions v1\n\n{{\"projection\":\"{}\",\"label\":\"Conflict copy\",\"copies\":[{{\"incoming_source_path\":\"notes.md\",\"primary_path\":\"notes.md\",\"copy_path\":\"notes (Conflict copy).md\"}}]}}",
            roots.active,
        )
    );
    let spoofed = format!(
        "{},\"identity_projection\":\"task-ids-v1\"}}",
        message.strip_suffix('}').unwrap()
    );
    let witness = Witness::read(&spoofed, roots.active).unwrap();
    assert!(
        witness
            .verify(
                &repo,
                evidence.local_predecessor,
                evidence.incoming_source,
                side.tree_id(),
                roots.active
            )
            .is_err()
    );
}

#[test]
fn clean_merge_rejects_unproven_transitions_and_paths_that_moved_away_and_back() {
    let base = b"first\ncommon\ncommon\nlast\n";
    for observed in [true, false] {
        let (mut local, mut incoming, _) = diverged(&[("note.md", base)]);
        let write = || Operation::Write {
            path: "note.md".into(),
        };
        local.complete(write(), &[("note.md", b"left\ncommon\ncommon\nlast\n")]);
        if observed {
            incoming.observe(&[("note.md", b"first\ncommon\ncommon\nundocumented\n")]);
        } else {
            incoming.complete(moved("note.md", "elsewhere.md"), &[("elsewhere.md", base)]);
            incoming.complete(moved("elsewhere.md", "note.md"), &[("note.md", base)]);
        }
        incoming.complete(write(), &[("note.md", b"first\ncommon\ncommon\nright\n")]);
        let review = plan(&local, &incoming);
        assert!(matches!(
            review.entries[0].proposal,
            Proposal::MergedText { .. }
        ));
        let parent = tempfile::tempdir().unwrap();
        assert!(
            prepare_automatic_file_resolution(
                &local.repo,
                &incoming.repo,
                &review,
                "Conflict copy",
                parent.path()
            )
            .is_err()
        );
        assert_eq!(parent.path().read_dir().unwrap().count(), 0);
    }
}

#[test]
fn a_proven_peer_write_without_a_local_delta_cannot_create_a_witness() {
    let (mut local, mut incoming, _) = diverged(&[("note.md", b"base"), ("other.md", b"other")]);
    local.complete(
        Operation::Write {
            path: "note.md".into(),
        },
        &[("note.md", b"local"), ("other.md", b"other")],
    );
    for other in [b"temporary".as_slice(), b"other"] {
        incoming.complete(
            Operation::Write {
                path: "other.md".into(),
            },
            &[("note.md", b"base"), ("other.md", other)],
        );
    }
    let review = plan(&local, &incoming);
    let parent = tempfile::tempdir().unwrap();
    let staged = prepare_automatic_file_resolution(
        &local.repo,
        &incoming.repo,
        &review,
        "Conflict copy",
        parent.path(),
    )
    .unwrap();
    let retained = retain_reviewed_merge(staged, &local.repo, &incoming.repo).unwrap();
    assert!(matches!(
        prove_automatic_resolution(retained),
        Err(LinearProofError::UnsupportedHistory)
    ));
}

#[test]
fn additive_projection_rejects_rebinding_an_equal_byte_file_to_a_different_identity() {
    let (mut local, mut incoming, _) = diverged(&[("base", b"base")]);
    local.observe(&[("base", b"base"), ("same.txt", b"same")]);
    incoming.observe(&[
        ("base", b"base"),
        ("same.txt", b"same"),
        ("extra.txt", b"incoming addition"),
    ]);
    let review = plan(&local, &incoming);
    let parent = tempfile::tempdir().unwrap();
    let retained = retain(&local, &incoming, &review, true, parent.path());
    assert!(matches!(
        prove_automatic_resolution(retained),
        Err(LinearProofError::UnsupportedHistory)
    ));
    assert_eq!(parent.path().read_dir().unwrap().count(), 0);
}

#[test]
fn rejects_unproven_changes_and_even_temporary_overlap() {
    for overlap in [false, true] {
        let (mut local, mut incoming, _) = diverged(&[("note", b"base")]);
        local.complete(
            Operation::Create {
                destination: "added".into(),
            },
            &[("note", b"base"), ("added", b"local")],
        );
        if overlap {
            incoming.complete(
                Operation::Create {
                    destination: "added".into(),
                },
                &[("note", b"base"), ("added", b"incoming")],
            );
            incoming.complete(
                Operation::Delete {
                    source: "added".into(),
                },
                &[("note", b"base")],
            );
            incoming.complete(moved("note", "moved"), &[("moved", b"base")]);
        } else {
            incoming.observe(&[("note", b"unproven edit")]);
        }
        let review = plan(&local, &incoming);
        let staging = tempfile::tempdir().unwrap();
        let retained = retain(&local, &incoming, &review, true, staging.path());
        let error = prove_linear_history(retained).err().unwrap();
        if overlap {
            assert!(matches!(error, LinearProofError::OverlappingPaths));
        } else {
            assert!(matches!(error, LinearProofError::UnsupportedHistory));
        }
        assert_eq!(staging.path().read_dir().unwrap().count(), 0);
    }
}
