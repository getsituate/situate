use super::*;
use crate::{
    content::{
        ContentStore,
        sync_conflicts::{
            ConflictPlan, Proposal,
            apply::{
                Choice, ConfirmedResolutions, Resolution, prepare_conflict_tree,
                retention::retain_reviewed_merge,
            },
            tests::{Fixture, diverged, moved, plan, repo_bytes},
        },
    },
    conversation_runtime::ContentReference,
    sync_git_snapshot::ACTIVE_REF,
};
use std::{fs, path::Path};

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
