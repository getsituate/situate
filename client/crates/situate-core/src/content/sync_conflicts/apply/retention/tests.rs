use super::*;
use crate::{
    content::{
        history_records::{Envelope, Fact},
        sync_conflicts::{
            apply::{Choice, ConfirmedResolutions, Resolution, prepare_conflict_tree},
            tests::{Fixture, diverged, plan, repo_bytes},
        },
    },
    sync_git_snapshot::{ACTIVE_REF, allows_retained_ref},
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
    let merge = retained.merge().unwrap();
    assert_eq!(merge.parent_ids().collect::<Vec<_>>(), [left, right]);
    assert_eq!(repo.find_commit(left).unwrap().parent_id(0).unwrap(), base);
    assert_eq!(repo.find_commit(right).unwrap().parent_id(0).unwrap(), base);
    assert_eq!(merge.tree_id(), result_tree);
    let tree = merge.tree().unwrap();
    for (path, bytes) in [
        ("note", b"incoming".as_slice()),
        ("local-only", b"clean local addition"),
    ] {
        let id = tree.get_path(Path::new(path)).unwrap().id();
        assert_eq!(repo.find_blob(id).unwrap().content(), bytes);
    }
    assert!(Envelope::read(&merge).is_err());
    let merge_name = format!("refs/situate/sync/merges/{}", merge.id());
    assert_eq!(
        repo.find_reference(&merge_name).unwrap().target(),
        Some(merge.id())
    );
    assert!(!allows_retained_ref(merge_name.as_bytes()));
    assert!(repo.find_reference(ACTIVE_REF).is_err());
    assert!(repo.head().is_err());
    assert_eq!(repo.references().unwrap().count(), 3);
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
    assert!(
        retained
            .historical_blob(merge.id(), "note")
            .unwrap()
            .is_none()
    );
    drop((tree, merge, repo));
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
