use super::*;
use crate::{
    content::{
        git_snapshot::install_staged_refs,
        history_records::{Envelope, Operation},
        lineage::{TreeImage, write_image},
    },
    sync_git_snapshot::GitHistoryRoots,
};
use std::{fs, path::Path};

pub(super) struct Fixture {
    pub(super) repo: Repository,
    _dir: tempfile::TempDir,
    pub(super) tip: Option<Oid>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self {
            repo: Repository::init_bare(dir.path()).unwrap(),
            _dir: dir,
            tip: None,
        }
    }

    fn tree(&self, files: &[(&str, &[u8])]) -> Oid {
        let mut image = TreeImage::new();
        for (path, bytes) in files {
            let mut parent = *path;
            while let Some((dir, _)) = parent.rsplit_once('/') {
                image.insert(dir.into(), None);
                parent = dir;
            }
            image.insert(
                (*path).into(),
                Some((self.repo.blob(bytes).unwrap(), 0o100644)),
            );
        }
        write_image(&self.repo, &image).unwrap()
    }

    pub(super) fn record(&mut self, tree: Oid, fact: Fact) -> Oid {
        let parent = self.tip.map(|id| self.repo.find_commit(id).unwrap());
        let message = Envelope {
            version: 1,
            parent_tree: parent.as_ref().map(|commit| commit.tree_id().to_string()),
            result_tree: tree.to_string(),
            fact,
        }
        .message("Fixture")
        .unwrap();
        let signature =
            git2::Signature::new("Fixture", "fixture@example.test", &git2::Time::new(1, 0))
                .unwrap();
        let id = self
            .repo
            .commit(
                None,
                &signature,
                &signature,
                &message,
                &self.repo.find_tree(tree).unwrap(),
                &parent.iter().collect::<Vec<_>>(),
            )
            .unwrap();
        self.tip = Some(id);
        id
    }

    pub(super) fn observe(&mut self, files: &[(&str, &[u8])]) -> Oid {
        self.record(
            self.tree(files),
            if self.tip.is_some() {
                Fact::Observation
            } else {
                Fact::Change
            },
        )
    }

    fn boundary(&mut self, operation: Operation, expected_tree: Oid) -> Oid {
        let tree = self.repo.find_commit(self.tip.unwrap()).unwrap().tree_id();
        self.record(
            tree,
            Fact::Boundary {
                operation,
                expected_tree: expected_tree.to_string(),
                patches: Vec::new(),
            },
        )
    }

    pub(super) fn complete(&mut self, operation: Operation, files: &[(&str, &[u8])]) -> Oid {
        let tree = self.tree(files);
        let boundary = self.boundary(operation, tree);
        self.record(
            tree,
            Fact::Completed {
                boundary: boundary.to_string(),
            },
        )
    }

    fn validate(&self) {
        install_staged_refs(
            &self.repo,
            &GitHistoryRoots {
                active: self.tip.unwrap(),
                retained: vec![],
            },
        )
        .unwrap();
    }
}

pub(super) fn diverged(base: &[(&str, &[u8])]) -> (Fixture, Fixture, Oid) {
    let (mut local, mut incoming) = (Fixture::new(), Fixture::new());
    let id = local.observe(base);
    assert_eq!(id, incoming.observe(base));
    (local, incoming, id)
}

pub(super) fn plan(local: &Fixture, incoming: &Fixture) -> ConflictPlan {
    local.validate();
    incoming.validate();
    let left_before = repo_bytes(local.repo.path());
    let right_before = repo_bytes(incoming.repo.path());
    let planned = plan_conflicts(
        &local.repo,
        local.tip.unwrap(),
        &incoming.repo,
        incoming.tip.unwrap(),
    )
    .unwrap();
    assert_eq!(repo_bytes(local.repo.path()), left_before);
    assert_eq!(repo_bytes(incoming.repo.path()), right_before);
    planned
}

pub(super) fn repo_bytes(root: &Path) -> BTreeMap<std::path::PathBuf, Vec<u8>> {
    fn visit(root: &Path, path: &Path, files: &mut BTreeMap<std::path::PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                visit(root, &entry.path(), files);
            } else {
                files.insert(
                    entry.path().strip_prefix(root).unwrap().to_path_buf(),
                    fs::read(entry.path()).unwrap(),
                );
            }
        }
    }
    let mut files = BTreeMap::new();
    visit(root, root, &mut files);
    files
}

fn file(path: &str, bytes: &[u8]) -> EntryVersion {
    EntryVersion {
        path: path.into(),
        kind: EntryKind::File {
            blob: Oid::hash_object(git2::ObjectType::Blob, bytes).unwrap(),
            mode: 0o100644,
        },
    }
}

pub(super) fn moved(source: &str, destination: &str) -> Operation {
    Operation::Move {
        source: source.into(),
        destination: destination.into(),
    }
}

#[test]
fn a_completed_directory_move_carries_the_other_side_edit_to_the_proven_path() {
    let original = b"original\n";
    let changed = b"incoming edit\n";
    let (mut local, mut incoming, base) = diverged(&[("notes/a.txt", original)]);
    let local_id = local.complete(moved("notes", "archive"), &[("archive/a.txt", original)]);
    let incoming_id = incoming.observe(&[("notes/a.txt", changed)]);
    assert_eq!(
        plan(&local, &incoming),
        ConflictPlan {
            revisions: ConflictRevisions {
                base,
                local: local_id,
                incoming: incoming_id
            },
            entries: vec![EntryComparison {
                base: Some(file("notes/a.txt", original)),
                local: ComparedEntry::Present(file("archive/a.txt", original)),
                incoming: ComparedEntry::Present(file("notes/a.txt", changed)),
                proposal: Proposal::Reuse(file("archive/a.txt", changed)),
            }],
        }
    );
    let swapped = plan_conflicts(&incoming.repo, incoming_id, &local.repo, local_id).unwrap();
    assert!(!swapped.requires_review());
    assert_eq!(
        swapped.entries[0].proposal,
        Proposal::Reuse(file("archive/a.txt", changed))
    );
}

#[test]
fn a_new_child_has_no_base_identity_to_carry_across_a_directory_move() {
    let (mut local, mut incoming, _) = diverged(&[("notes/a.txt", b"base")]);
    local.complete(moved("notes", "archive"), &[("archive/a.txt", b"base")]);
    incoming.observe(&[("notes/a.txt", b"edited"), ("notes/new.txt", b"new")]);
    let planned = plan(&local, &incoming);
    assert!(planned.requires_review());
    assert_eq!(
        planned.entries[0].proposal,
        Proposal::Reuse(file("archive/a.txt", b"edited"))
    );
    assert_eq!(
        planned.entries[1],
        EntryComparison {
            base: None,
            local: ComparedEntry::Absent,
            incoming: ComparedEntry::Present(file("notes/new.txt", b"new")),
            proposal: Proposal::Review(ReviewReason::Structural),
        }
    );
}

#[test]
fn disjoint_text_edits_propose_bytes_but_overlapping_text_and_binary_retain_both_versions() {
    let left_text = b"left\ncommon\ncommon\nlast\n";
    let right_text = b"first\ncommon\ncommon\nright\n";
    let base_text = b"first\ncommon\ncommon\nlast\n";
    let (mut local, mut incoming, _) = diverged(&[
        ("clean.txt", base_text),
        ("overlap.txt", b"base\n"),
        ("photo.txt", b"%PDF-original"),
    ]);
    local.observe(&[
        ("clean.txt", left_text),
        ("overlap.txt", b"local\n"),
        ("photo.txt", b"%PDF-local"),
    ]);
    incoming.observe(&[
        ("clean.txt", right_text),
        ("overlap.txt", b"incoming\n"),
        ("photo.txt", b"%PDF-incoming"),
    ]);
    let planned = plan(&local, &incoming);
    assert!(planned.requires_review());
    assert_eq!(
        planned.entries,
        vec![
            EntryComparison {
                base: Some(file("clean.txt", base_text)),
                local: ComparedEntry::Present(file("clean.txt", left_text)),
                incoming: ComparedEntry::Present(file("clean.txt", right_text)),
                proposal: Proposal::MergedText {
                    path: "clean.txt".into(),
                    mode: 0o100644,
                    bytes: b"left\ncommon\ncommon\nright\n".to_vec()
                }
            },
            EntryComparison {
                base: Some(file("overlap.txt", b"base\n")),
                local: ComparedEntry::Present(file("overlap.txt", b"local\n")),
                incoming: ComparedEntry::Present(file("overlap.txt", b"incoming\n")),
                proposal: Proposal::Review(ReviewReason::Text)
            },
            EntryComparison {
                base: Some(file("photo.txt", b"%PDF-original")),
                local: ComparedEntry::Present(file("photo.txt", b"%PDF-local")),
                incoming: ComparedEntry::Present(file("photo.txt", b"%PDF-incoming")),
                proposal: Proposal::Review(ReviewReason::Binary)
            },
        ]
    );
}

#[test]
fn confirmed_deletion_is_not_rebound_even_to_a_byte_identical_replacement() {
    let (mut local, mut incoming, _) = diverged(&[("a.txt", b"original\n")]);
    local.complete(
        Operation::Delete {
            source: "a.txt".into(),
        },
        &[],
    );
    local.complete(
        Operation::Create {
            destination: "a.txt".into(),
        },
        &[("a.txt", b"original\n")],
    );
    incoming.observe(&[("a.txt", b"edited\n")]);
    assert_eq!(
        plan(&local, &incoming).entries,
        vec![
            EntryComparison {
                base: Some(file("a.txt", b"original\n")),
                local: ComparedEntry::Absent,
                incoming: ComparedEntry::Present(file("a.txt", b"edited\n")),
                proposal: Proposal::Review(ReviewReason::Structural)
            },
            EntryComparison {
                base: None,
                local: ComparedEntry::Present(file("a.txt", b"original\n")),
                incoming: ComparedEntry::Absent,
                proposal: Proposal::Review(ReviewReason::PathCollision)
            },
        ]
    );
}

#[test]
fn a_shared_boundary_requires_two_independently_verified_completions() {
    let (mut local, mut incoming, _) = diverged(&[("a", b"before")]);
    let operation = Operation::Delete { source: "a".into() };
    let boundary = local.boundary(operation.clone(), local.tree(&[]));
    assert_eq!(incoming.boundary(operation, incoming.tree(&[])), boundary);
    let completed = Fact::Completed {
        boundary: boundary.to_string(),
    };
    let left = local.record(local.tree(&[]), completed.clone());
    let interrupted = incoming.observe(&[]);
    assert!(plan_conflicts(&local.repo, left, &incoming.repo, interrupted).is_err());
    incoming.tip = Some(boundary);
    let right = incoming.record(incoming.tree(&[]), completed);
    let commit = incoming.repo.find_commit(right).unwrap();
    let later =
        git2::Signature::new("Fixture", "fixture@example.test", &git2::Time::new(2, 0)).unwrap();
    let right = commit
        .amend(None, None, Some(&later), None, None, None)
        .unwrap();
    assert_ne!(left, right);
    let plan = plan_conflicts(&local.repo, left, &incoming.repo, right).unwrap();
    assert_eq!(plan.revisions.base, boundary);
    assert!(matches!(plan.entries[0].proposal, Proposal::Remove));
}

#[test]
fn neither_external_rename_similarity_nor_an_unpaired_boundary_proves_identity() {
    for interrupted in [false, true] {
        let (mut local, mut incoming, _) = diverged(&[("a.txt", b"base\n")]);
        let renamed = [("b.txt", b"base\n".as_slice())];
        if interrupted {
            local.boundary(moved("a.txt", "b.txt"), local.tree(&renamed));
            local.record(local.tree(&renamed), Fact::Interrupted);
        } else {
            local.observe(&renamed);
        }
        incoming.observe(&[("a.txt", b"incoming edit\n")]);
        assert_eq!(
            plan(&local, &incoming).entries,
            vec![
                EntryComparison {
                    base: Some(file("a.txt", b"base\n")),
                    local: ComparedEntry::Unproven,
                    incoming: ComparedEntry::Present(file("a.txt", b"incoming edit\n")),
                    proposal: Proposal::Review(ReviewReason::UnprovenIdentity)
                },
                EntryComparison {
                    base: None,
                    local: ComparedEntry::Present(file("b.txt", b"base\n")),
                    incoming: ComparedEntry::Absent,
                    proposal: Proposal::Reuse(file("b.txt", b"base\n"))
                },
            ]
        );
    }
}

#[test]
fn observation_of_absence_is_not_proof_of_deletion_and_an_interrupted_write_is_not_an_edit() {
    for interrupted in [false, true] {
        let original: &[(&str, &[u8])] = &[("a.txt", b"base")];
        let (mut local, mut incoming, _) = diverged(original);
        if interrupted {
            let unchanged = local.tree(original);
            local.boundary(
                Operation::Write {
                    path: "a.txt".into(),
                },
                unchanged,
            );
            local.record(unchanged, Fact::Interrupted);
        } else {
            local.observe(&[]);
            local.observe(original);
        }
        incoming.observe(&[("a.txt", b"incoming")]);
        let planned = plan(&local, &incoming);
        assert_eq!(
            planned.entries,
            vec![
                EntryComparison {
                    base: Some(file("a.txt", b"base")),
                    local: ComparedEntry::Unproven,
                    incoming: ComparedEntry::Present(file("a.txt", b"incoming")),
                    proposal: Proposal::Review(ReviewReason::UnprovenIdentity)
                },
                EntryComparison {
                    base: None,
                    local: ComparedEntry::Present(file("a.txt", b"base")),
                    incoming: ComparedEntry::Absent,
                    proposal: Proposal::Review(ReviewReason::PathCollision)
                },
            ]
        );
    }
}

#[test]
fn confirmed_deletion_and_an_unrelated_binary_edit_need_no_conflict() {
    let (mut local, mut incoming, _) = diverged(&[("a.txt", b"original"), ("b", b"\x00original")]);
    local.complete(
        Operation::Delete {
            source: "a.txt".into(),
        },
        &[("b", b"\x00original")],
    );
    incoming.observe(&[("a.txt", b"original"), ("b", b"\x00incoming")]);
    let planned = plan(&local, &incoming);
    assert!(!planned.requires_review());
    assert_eq!(
        planned
            .entries
            .into_iter()
            .map(|entry| entry.proposal)
            .collect::<Vec<_>>(),
        vec![
            Proposal::Remove,
            Proposal::Reuse(file("b", b"\x00incoming"))
        ]
    );
}

#[test]
fn completed_moves_to_an_occupied_target_and_case_aliases_require_review() {
    let (mut local, mut incoming, _) = diverged(&[("a.txt", b"original")]);
    local.complete(moved("a.txt", "b.txt"), &[("b.txt", b"original")]);
    local.observe(&[("b.txt", b"original"), ("Folder/local", b"local")]);
    incoming.observe(&[
        ("a.txt", b"original"),
        ("b.txt/child", b"independent"),
        ("folder/incoming", b"incoming"),
    ]);
    let result = plan(&local, &incoming);
    assert_eq!(
        result
            .entries
            .iter()
            .map(|entry| (
                &entry.proposal,
                entry
                    .local
                    .version()
                    .or(entry.incoming.version())
                    .unwrap()
                    .path
                    .as_str()
            ))
            .collect::<Vec<_>>(),
        vec![
            (&Proposal::Review(ReviewReason::PathCollision), "b.txt"),
            (
                &Proposal::Review(ReviewReason::PathCollision),
                "Folder/local"
            ),
            (
                &Proposal::Review(ReviewReason::PathCollision),
                "b.txt/child"
            ),
            (
                &Proposal::Review(ReviewReason::PathCollision),
                "folder/incoming"
            ),
        ]
    );
}

#[test]
fn identical_additions_do_not_establish_shared_identity_and_revisions_bind_even_same_tree_review() {
    let (mut local, mut incoming, base) = diverged(&[]);
    let first_local = local.observe(&[("new.txt", b"same"), ("local.txt", b"local only")]);
    let incoming_id = incoming.observe(&[("new.txt", b"same")]);
    let latest = local.observe(&[("local.txt", b"local only"), ("new.txt", b"same")]);
    let planned = plan(&local, &incoming);
    assert_eq!(
        planned.revisions,
        ConflictRevisions {
            base,
            local: latest,
            incoming: incoming_id
        }
    );
    assert_eq!(
        planned.entries[1],
        EntryComparison {
            base: None,
            local: ComparedEntry::Present(file("new.txt", b"same")),
            incoming: ComparedEntry::Present(file("new.txt", b"same")),
            proposal: Proposal::Review(ReviewReason::UnprovenIdentity),
        }
    );
    let before = plan_conflicts(&local.repo, first_local, &incoming.repo, incoming_id).unwrap();
    assert_eq!(planned.entries, before.entries);
    assert_ne!(planned.revisions, before.revisions);
    assert!(plan_conflicts(&local.repo, base, &incoming.repo, incoming_id).is_err());
    let mut unrelated = Fixture::new();
    let unrelated_id = unrelated.observe(&[("unrelated", b"origin")]);
    unrelated.validate();
    assert!(plan_conflicts(&local.repo, latest, &unrelated.repo, unrelated_id).is_err());
}
