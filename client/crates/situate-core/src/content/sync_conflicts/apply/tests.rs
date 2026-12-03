use super::*;
use crate::content::{
    history_records::Operation,
    sync_conflicts::tests::{Fixture, diverged, moved, plan, repo_bytes},
};
use std::fs;

fn decisions(
    plan: &ConflictPlan,
    choices: impl IntoIterator<Item = (usize, Choice)>,
) -> ConfirmedResolutions {
    ConfirmedResolutions {
        revisions: plan.revisions,
        entries: choices
            .into_iter()
            .map(|(entry, choice)| Resolution { entry, choice })
            .collect(),
    }
}

fn both(name: &str) -> Choice {
    Choice::KeepBoth {
        incoming_name: name.into(),
    }
}

fn prepare(
    local: &Fixture,
    incoming: &Fixture,
    plan: &ConflictPlan,
    decisions: &ConfirmedResolutions,
    stage: &Path,
) -> Result<StagedConflictTree, PreparationError> {
    prepare_conflict_tree(&local.repo, &incoming.repo, plan, decisions, stage)
}

fn files(staged: &StagedConflictTree) -> BTreeMap<String, Vec<u8>> {
    tree_image(&staged.repository, staged.tree().unwrap().id())
        .unwrap()
        .into_iter()
        .filter_map(|(path, entry)| {
            let (id, _) = entry?;
            Some((
                path,
                staged.repository.find_blob(id).unwrap().content().to_vec(),
            ))
        })
        .collect()
}

fn expected(entries: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
    entries
        .iter()
        .map(|(path, bytes)| ((*path).into(), bytes.to_vec()))
        .collect()
}

#[test]
fn mixed_choices_stage_one_complete_tree_without_changing_either_input() {
    let (mut local, mut incoming, _) = diverged(&[
        ("a.txt", b"base a"),
        ("b.txt", b"base b"),
        ("clean.txt", b"first\ncommon\ncommon\nlast\n"),
        ("media/photo", b"\x00base"),
        ("untouched", b"retained"),
    ]);
    local.observe(&[
        ("a.txt", b"left a"),
        ("b.txt", b"left b"),
        ("clean.txt", b"left\ncommon\ncommon\nlast\n"),
        ("media/photo", b"\x00left"),
        ("untouched", b"retained"),
    ]);
    incoming.observe(&[
        ("a.txt", b"right a"),
        ("b.txt", b"right b"),
        ("clean.txt", b"first\ncommon\ncommon\nright\n"),
        ("media/photo", b"\x00right"),
        ("untouched", b"retained"),
        ("new.txt", b"new incoming"),
    ]);
    let reviewed = plan(&local, &incoming);
    let left_before = repo_bytes(local.repo.path());
    let right_before = repo_bytes(incoming.repo.path());
    let stage = tempfile::tempdir().unwrap();
    let partial = decisions(&reviewed, [(0, Choice::Local), (3, both("other"))]);
    assert!(matches!(
        prepare(&local, &incoming, &reviewed, &partial, stage.path()),
        Err(PreparationError::MissingChoice { entry: 1 })
    ));
    assert_eq!(fs::read_dir(stage.path()).unwrap().count(), 0);

    let confirmed = decisions(
        &reviewed,
        [
            (3, both("other")),
            (0, Choice::Local),
            (1, Choice::Incoming),
        ],
    );
    let staged = prepare(&local, &incoming, &reviewed, &confirmed, stage.path()).unwrap();
    assert_eq!(staged.revisions(), reviewed.revisions);
    assert_eq!(
        files(&staged),
        expected(&[
            ("a.txt", b"left a"),
            ("b.txt", b"right b"),
            ("clean.txt", b"left\ncommon\ncommon\nright\n"),
            ("media/photo", b"\x00left"),
            ("media/other", b"\x00right"),
            ("untouched", b"retained"),
            ("new.txt", b"new incoming"),
        ])
    );
    assert_eq!(staged.repository.references().unwrap().count(), 0);
    assert_eq!(repo_bytes(local.repo.path()), left_before);
    assert_eq!(repo_bytes(incoming.repo.path()), right_before);
    drop(staged);
    assert_eq!(fs::read_dir(stage.path()).unwrap().count(), 0);
}

#[test]
fn clean_move_carries_incoming_bytes_and_confirmed_removal_stays_removed() {
    let (mut local, mut incoming, _) = diverged(&[("a", b"base"), ("delete", b"old")]);
    local.complete(
        moved("a", "moved"),
        &[("moved", b"base"), ("delete", b"old")],
    );
    local.complete(
        Operation::Delete {
            source: "delete".into(),
        },
        &[("moved", b"base")],
    );
    incoming.observe(&[("a", b"incoming"), ("delete", b"old")]);
    let reviewed = plan(&local, &incoming);
    let stage = tempfile::tempdir().unwrap();
    let staged = prepare(
        &local,
        &incoming,
        &reviewed,
        &decisions(&reviewed, []),
        stage.path(),
    )
    .unwrap();
    assert_eq!(files(&staged), expected(&[("moved", b"incoming")]));
}

#[test]
fn stale_confirmations_and_tampered_comparisons_produce_no_tree() {
    let (mut local, mut incoming, _) = diverged(&[("note", b"base")]);
    local.observe(&[("note", b"local")]);
    incoming.observe(&[("note", b"incoming")]);
    let mut reviewed = plan(&local, &incoming);
    let mut confirmed = decisions(&reviewed, [(0, Choice::Local)]);
    let stage = tempfile::tempdir().unwrap();
    let current = reviewed.revisions;
    for revisions in [
        ConflictRevisions {
            base: current.local,
            ..current
        },
        ConflictRevisions {
            local: current.base,
            ..current
        },
        ConflictRevisions {
            incoming: current.base,
            ..current
        },
    ] {
        confirmed.revisions = revisions;
        assert!(matches!(
            prepare(&local, &incoming, &reviewed, &confirmed, stage.path()),
            Err(PreparationError::StaleReview)
        ));
    }
    reviewed.revisions.base = current.local;
    confirmed.revisions = reviewed.revisions;
    assert!(matches!(
        prepare(&local, &incoming, &reviewed, &confirmed, stage.path()),
        Err(PreparationError::StaleReview)
    ));
    reviewed.revisions = current;
    confirmed.revisions = current;
    let original = std::mem::replace(&mut reviewed.entries[0].proposal, Proposal::Remove);
    assert!(matches!(
        prepare(&local, &incoming, &reviewed, &confirmed, stage.path()),
        Err(PreparationError::StaleReview)
    ));
    reviewed.entries[0].proposal = original;

    let new_tip = local.observe(&[("note", b"local")]);
    assert_ne!(new_tip, reviewed.revisions.local);
    local.repo.reference(ACTIVE_REF, new_tip, true, "").unwrap();
    assert!(matches!(
        prepare(&local, &incoming, &reviewed, &confirmed, stage.path()),
        Err(PreparationError::StaleReview)
    ));
    assert_eq!(fs::read_dir(stage.path()).unwrap().count(), 0);
}

#[test]
fn only_one_supported_choice_per_blocking_entry_is_accepted() {
    let (mut local, mut incoming, _) = diverged(&[("note", b"base")]);
    local.observe(&[("replacement", b"new independent file")]);
    incoming.observe(&[("note", b"incoming")]);
    let reviewed = plan(&local, &incoming);
    let stage = tempfile::tempdir().unwrap();
    let run = |choices| {
        prepare(
            &local,
            &incoming,
            &reviewed,
            &decisions(&reviewed, choices),
            stage.path(),
        )
    };
    assert!(matches!(
        run(vec![(0, Choice::Incoming), (0, Choice::Incoming)]),
        Err(PreparationError::DuplicateChoice { entry: 0 })
    ));
    assert!(matches!(
        run(vec![(0, Choice::Incoming), (1, Choice::Local)]),
        Err(PreparationError::UnexpectedChoice { entry: 1 })
    ));
    assert!(matches!(
        run(vec![(0, Choice::Local)]),
        Err(PreparationError::UnsupportedChoice { entry: 0 })
    ));
    assert!(matches!(
        run(vec![(0, both("another"))]),
        Err(PreparationError::UnsupportedChoice { entry: 0 })
    ));
    assert_eq!(fs::read_dir(stage.path()).unwrap().count(), 0);
}

#[test]
fn individually_valid_choices_must_coexist_without_case_or_file_directory_collisions() {
    let (mut local, mut incoming, _) = diverged(&[("a.txt", b"original")]);
    local.complete(moved("a.txt", "b.txt"), &[("b.txt", b"original")]);
    local.observe(&[("b.txt", b"original"), ("Folder/local", b"left")]);
    incoming.observe(&[
        ("a.txt", b"original"),
        ("b.txt/child", b"right child"),
        ("folder/incoming", b"right"),
    ]);
    let reviewed = plan(&local, &incoming);
    let stage = tempfile::tempdir().unwrap();
    for (choices, conflict) in [
        (
            [
                Choice::Local,
                Choice::Local,
                Choice::Incoming,
                Choice::Local,
            ],
            "b.txt/child",
        ),
        (
            [
                Choice::Local,
                Choice::Local,
                Choice::Local,
                Choice::Incoming,
            ],
            "folder/incoming",
        ),
    ] {
        assert!(
            matches!(prepare(&local, &incoming, &reviewed, &decisions(&reviewed, choices.into_iter().enumerate()), stage.path()),
            Err(PreparationError::PathCollision { path }) if path == conflict)
        );
    }
    let choices = [
        Choice::Local,
        Choice::Incoming,
        Choice::Local,
        Choice::Incoming,
    ];
    let staged = prepare(
        &local,
        &incoming,
        &reviewed,
        &decisions(&reviewed, choices.into_iter().enumerate()),
        stage.path(),
    )
    .unwrap();
    assert_eq!(
        files(&staged),
        expected(&[("b.txt", b"original"), ("folder/incoming", b"right")])
    );
}

#[test]
fn a_reused_path_does_not_combine_the_old_identity_and_its_replacement() {
    let (mut local, mut incoming, _) = diverged(&[("note", b"base")]);
    local.complete(
        Operation::Delete {
            source: "note".into(),
        },
        &[],
    );
    local.complete(
        Operation::Create {
            destination: "note".into(),
        },
        &[("note", b"replacement")],
    );
    incoming.observe(&[("note", b"incoming edit to original")]);
    let reviewed = plan(&local, &incoming);
    let stage = tempfile::tempdir().unwrap();
    let run = |choices| {
        prepare(
            &local,
            &incoming,
            &reviewed,
            &decisions(&reviewed, choices),
            stage.path(),
        )
    };
    assert!(matches!(
        run([(0, Choice::Incoming), (1, Choice::Local)]),
        Err(PreparationError::PathCollision { path }) if path == "note"
    ));
    let original = run([(0, Choice::Incoming), (1, Choice::Incoming)]).unwrap();
    assert_eq!(
        files(&original),
        expected(&[("note", b"incoming edit to original")])
    );
    let replacement = run([(0, Choice::Local), (1, Choice::Local)]).unwrap();
    assert_eq!(files(&replacement), expected(&[("note", b"replacement")]));
}

#[test]
fn binary_copy_requires_a_portable_unused_name_even_when_an_occupant_is_removed() {
    let (mut local, mut incoming, _) = diverged(&[("copy", b"old"), ("photo", b"\0base")]);
    local.complete(
        Operation::Delete {
            source: "copy".into(),
        },
        &[("photo", b"\0base")],
    );
    local.observe(&[("photo", b"\0local")]);
    incoming.observe(&[("copy", b"old"), ("photo", b"\0incoming")]);
    let reviewed = plan(&local, &incoming);
    let stage = tempfile::tempdir().unwrap();
    let run = |name| {
        prepare(
            &local,
            &incoming,
            &reviewed,
            &decisions(&reviewed, [(1, both(name))]),
            stage.path(),
        )
    };
    for name in [
        "", "../other", "dir/name", "CON.txt", "copy.", "COPY~1", "é",
    ] {
        assert!(
            matches!(
                run(name),
                Err(PreparationError::InvalidCopyName { entry: 1 })
            ),
            "{name}"
        );
    }
    for name in ["COPY", "PHOTO"] {
        assert!(matches!(run(name), Err(PreparationError::PathCollision { path }) if path == name));
    }
    assert_eq!(fs::read_dir(stage.path()).unwrap().count(), 0);
}

#[test]
fn missing_selected_blob_rejects_without_leaving_a_partial_tree() {
    let (mut local, mut incoming, _) = diverged(&[("photo", b"\0base")]);
    local.observe(&[("photo", b"\0base"), ("other", b"must not disappear")]);
    let tip = incoming.observe(&[("photo", b"\0incoming")]);
    let reviewed = plan(&local, &incoming);
    let blob = incoming
        .repo
        .find_commit(tip)
        .unwrap()
        .tree()
        .unwrap()
        .get_name("photo")
        .unwrap()
        .id()
        .to_string();
    fs::remove_file(
        incoming
            .repo
            .path()
            .join("objects")
            .join(&blob[..2])
            .join(&blob[2..]),
    )
    .unwrap();
    let stage = tempfile::tempdir().unwrap();
    assert!(matches!(
        prepare(
            &local,
            &incoming,
            &reviewed,
            &decisions(&reviewed, []),
            stage.path()
        ),
        Err(PreparationError::History(_))
    ));
    assert_eq!(fs::read_dir(stage.path()).unwrap().count(), 0);
}
