use super::*;
use crate::{
    content::{
        history_records::Fact,
        sync_conflicts::{
            apply::{Choice, ConfirmedResolutions, Resolution, prepare_conflict_tree},
            tests::{Fixture, diverged, plan, repo_bytes},
        },
    },
    sync_git_snapshot::ACTIVE_REF,
};

fn reviewed_stage(local: &Fixture, incoming: &Fixture, parent: &Path) -> StagedConflictTree {
    let reviewed = plan(local, incoming);
    prepare_conflict_tree(
        &local.repo,
        &incoming.repo,
        &reviewed,
        &ConfirmedResolutions {
            revisions: reviewed.revisions,
            entries: vec![Resolution {
                entry: 0,
                choice: Choice::Incoming,
            }],
        },
        parent,
    )
    .unwrap()
}

fn migration(fixture: &mut Fixture, value: &[u8]) -> (String, Oid) {
    let source = fixture.tip.unwrap();
    let mut image = crate::content::lineage::tree_image(
        &fixture.repo,
        fixture.repo.find_commit(source).unwrap().tree_id(),
    )
    .unwrap();
    image.insert(
        "plugin.json".into(),
        Some((fixture.repo.blob(value).unwrap(), 0o100644)),
    );
    let tree = crate::content::lineage::write_image(&fixture.repo, &image).unwrap();
    let target = fixture.record(tree, Fact::Change);
    fixture.tip = Some(source);
    let name = format!("refs/situate/migrations/plugin-manifests/{source}");
    fixture.repo.reference(&name, target, false, "").unwrap();
    (name, target)
}

#[test]
fn retains_exact_review_tree_and_original_history_without_an_active_ref() {
    let (mut local, mut incoming, base) = diverged(&[("note", b"base"), ("plugin.json", b"{}")]);
    let left = local.observe(&[
        ("note", b"local"),
        ("plugin.json", b"{}"),
        ("local-only", b"clean local addition"),
    ]);
    let right = incoming.observe(&[("note", b"incoming"), ("plugin.json", b"{}")]);
    let parent = tempfile::tempdir().unwrap();
    let stage = reviewed_stage(&local, &incoming, parent.path());
    let result_tree = stage.tree().unwrap().id();
    let left_migration = migration(&mut local, b"{\"left\":true}");
    let right_migration = migration(&mut incoming, b"{\"right\":true}");
    let left_tree = local.repo.find_commit(left).unwrap().tree_id();
    let unrelated = local.record(left_tree, Fact::Change);
    let before = [
        repo_bytes(local.repo.path()),
        repo_bytes(incoming.repo.path()),
    ];

    let retained = retain_reviewed_merge(stage, &local.repo, &incoming.repo).unwrap();
    assert_eq!(repo_bytes(local.repo.path()), before[0]);
    assert_eq!(repo_bytes(incoming.repo.path()), before[1]);
    drop((local, incoming));

    assert_eq!(
        retained.revisions(),
        ConflictRevisions {
            base,
            local: left,
            incoming: right
        }
    );
    let repo = Repository::open_bare(retained.stage.repository.path()).unwrap();

    assert_eq!(repo.find_commit(left).unwrap().parent_id(0).unwrap(), base);
    assert_eq!(repo.find_commit(right).unwrap().parent_id(0).unwrap(), base);
    let tree = repo.find_tree(result_tree).unwrap();
    for (path, bytes) in [
        ("note", b"incoming".as_slice()),
        ("local-only", b"clean local addition"),
    ] {
        let id = tree.get_path(Path::new(path)).unwrap().id();
        assert_eq!(repo.find_blob(id).unwrap().content(), bytes);
    }
    assert!(repo.find_reference(ACTIVE_REF).is_err());
    assert!(repo.head().is_err());
    assert_eq!(repo.references().unwrap().count(), 2);
    for ((name, id), bytes) in [
        (left_migration, b"{\"left\":true}".as_slice()),
        (right_migration, b"{\"right\":true}"),
    ] {
        assert_eq!(repo.find_reference(&name).unwrap().target(), Some(id));
        assert_eq!(
            retained
                .historical_blob(id, "plugin.json")
                .unwrap()
                .unwrap()
                .content(),
            bytes,
        );
    }
    for (revision, bytes) in [
        (base, b"base".as_slice()),
        (left, b"local"),
        (right, b"incoming"),
    ] {
        assert_eq!(
            retained
                .historical_blob(revision, "note")
                .unwrap()
                .unwrap()
                .content(),
            bytes
        );
    }
    assert!(
        retained
            .historical_blob(right, "missing")
            .unwrap()
            .is_none()
    );
    assert!(
        retained
            .historical_blob(unrelated, "note")
            .unwrap()
            .is_none()
    );
    drop(tree);
    drop(repo);
    drop(retained);
    assert_eq!(parent.path().read_dir().unwrap().count(), 0);
}

#[test]
fn rejects_two_valid_migration_refs_with_the_same_name_and_different_targets() {
    let (mut local, mut incoming, base) = diverged(&[("note", b"base"), ("plugin.json", b"{}")]);
    let left = local.observe(&[("note", b"local"), ("plugin.json", b"{}")]);
    let right = incoming.observe(&[("note", b"incoming"), ("plugin.json", b"{}")]);
    let parent = tempfile::tempdir().unwrap();
    let stage = reviewed_stage(&local, &incoming, parent.path());
    local.tip = Some(base);
    incoming.tip = Some(base);
    let (name, left_migration) = migration(&mut local, b"{\"left\":true}");
    let (_, right_migration) = migration(&mut incoming, b"{\"right\":true}");
    assert!(retention_input(&local.repo, left).is_ok());
    assert!(retention_input(&incoming.repo, right).is_ok());

    assert!(retain_reviewed_merge(stage, &local.repo, &incoming.repo).is_err());
    for (fixture, expected) in [(local, left_migration), (incoming, right_migration)] {
        assert_eq!(
            fixture.repo.find_reference(&name).unwrap().target(),
            Some(expected)
        );
    }
    assert_eq!(parent.path().read_dir().unwrap().count(), 0);
}

#[test]
fn rejects_a_changed_input_tip_an_unvalidated_root_or_missing_history() {
    for failure in ["stale tip", "invalid root", "missing blob"] {
        let (mut local, mut incoming, base) = diverged(&[("note", b"base")]);
        let left = local.observe(&[("note", b"local")]);
        incoming.observe(&[("note", b"incoming")]);
        let parent = tempfile::tempdir().unwrap();
        let stage = reviewed_stage(&local, &incoming, parent.path());
        match failure {
            "stale tip" => {
                local.repo.reference(ACTIVE_REF, base, true, "").unwrap();
            }
            "invalid root" => {
                let name = format!("refs/situate/migrations/plugin-manifests/{base}");
                local.repo.reference(&name, left, false, "").unwrap();
            }
            "missing blob" => {
                let blob = Oid::hash_object(ObjectType::Blob, b"local")
                    .unwrap()
                    .to_string();
                std::fs::remove_file(
                    local
                        .repo
                        .path()
                        .join("objects")
                        .join(&blob[..2])
                        .join(&blob[2..]),
                )
                .unwrap();
            }
            _ => unreachable!(),
        }
        let before = [
            repo_bytes(local.repo.path()),
            repo_bytes(incoming.repo.path()),
        ];
        let local = Repository::open_bare(local.repo.path()).unwrap();
        assert!(
            retain_reviewed_merge(stage, &local, &incoming.repo).is_err(),
            "{failure}"
        );
        assert_eq!(repo_bytes(local.path()), before[0]);
        assert_eq!(repo_bytes(incoming.repo.path()), before[1]);
        assert_eq!(parent.path().read_dir().unwrap().count(), 0);
    }
}

#[cfg(target_os = "macos")]
mod publication;

use crate::content::{
    history_records::Operation,
    sync_conflicts::{Proposal, apply::prepare_automatic_file_resolution, tests::moved},
};

#[test]
fn one_merge_records_twenty_independent_writes() {
    let names: Vec<_> = (0..20).map(|i| format!("file-{i:02}")).collect();
    let mut files: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), b"old".as_slice()))
        .collect();
    let (mut local, mut incoming, _) = diverged(&files);
    let mut left = files.clone();
    left.push(("independent", b"local"));
    local.observe(&left);
    for index in 0..files.len() {
        files[index].1 = b"new";
        incoming.complete(
            Operation::Write {
                path: names[index].clone(),
            },
            &files,
        );
    }
    let review = plan(&local, &incoming);
    let staging = tempfile::tempdir().unwrap();
    let staged = prepare_automatic_file_resolution(
        &local.repo,
        &incoming.repo,
        &review,
        "Copy",
        staging.path(),
    )
    .unwrap();
    let retained = retain_reviewed_merge(staged, &local.repo, &incoming.repo).unwrap();
    let resolved = retained.into_validated("Copy").unwrap();
    let proof = resolved.resolved_addition(resolved.roots().active).unwrap();
    assert_eq!(proof.writes, names);
    let repo = Repository::open_bare(resolved.path()).unwrap();
    let tree = repo.find_commit(proof.projection).unwrap().tree().unwrap();
    for path in &names {
        assert_eq!(
            repo.find_blob(tree.get_name(path).unwrap().id())
                .unwrap()
                .content(),
            b"new"
        );
    }
    assert!(tree.get_name("independent").is_some());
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
