use super::*;
use crate::content::git_snapshot::basis::{BEFORE_RECHECK, HASH_READS, VISITS};

fn select(
    workspace: &Path,
    stage: &Path,
    basis: &mut GitHistoryBasis,
) -> Result<GitHistorySelection> {
    VISITS.set(0);
    HASH_READS.set(0);
    GitHistoryReader::open(workspace)?.select_git_history_with_basis(stage, basis)
}

fn extension(selection: &GitHistorySelection, previous: &GitHistoryRoots) -> Vec<u8> {
    let GitPackExtension::AddedObjects(mut pack) = selection.export_after(previous, LIMIT).unwrap()
    else {
        panic!("expected a Git range");
    };
    let mut bytes = Vec::new();
    pack.read_to_end(&mut bytes).unwrap();
    bytes
}

#[test]
fn local_artifacts_do_not_invalidate_verified_objects_or_become_refs() {
    let (root, mut store) = fixture(&[("note.md", "old")]);
    let staging = tempfile::tempdir().unwrap();
    let mut basis = GitHistoryBasis::default();
    let read = |basis: &mut GitHistoryBasis| select(root.path(), staging.path(), basis);
    let initial = read(&mut basis).unwrap();
    let git = store.repo.path().to_owned();
    let loose = format!(
        "objects/{}/.object.swp",
        &initial.roots().active.to_string()[..2]
    );
    for path in [
        "objects/.DS_Store",
        "objects/pack/Thumbs.db",
        "objects/info/Desktop.ini",
        &loose,
        "refs/heads/.main.swo",
    ] {
        let path = git.join(path);
        fs::write(&path, "local").unwrap();
        let same = read(&mut basis).unwrap();
        assert_eq!(HASH_READS.get(), 0, "{}", path.display());
        assert_eq!(VISITS.get(), 0);
        assert!(Arc::ptr_eq(&initial.range, &same.range));
        fs::write(&path, "modified").unwrap();
        assert!(store.git_selection_is_current(&same).unwrap());
        assert_eq!(fs::read(path).unwrap(), b"modified");
    }
    fs::write(root.path().join(".note.md.swp"), "not portable").unwrap();
    fs::write(root.path().join("note.md"), "edited").unwrap();
    store.record_external_changes().unwrap();
    read(&mut basis).unwrap();
    assert_eq!(VISITS.get(), 1);
    fs::write(git.join("refs/heads/main.lock"), "busy").unwrap();
    assert!(read(&mut basis).is_err());
}

#[test]
fn ignored_names_never_hide_unsupported_object_layouts() {
    let (root, store) = fixture(&[("note.md", "old")]);
    let stage = tempfile::tempdir().unwrap();
    let mut basis = GitHistoryBasis::default();
    let read = |basis: &mut GitHistoryBasis| select(root.path(), stage.path(), basis);
    let objects = store.repo.path().join("objects");
    read(&mut basis).unwrap();
    for file in ["unknown", "._main.lock"] {
        fs::write(objects.join(file), "unexpected").unwrap();
        assert!(read(&mut basis).unwrap().storage.is_none());
        fs::remove_file(objects.join(file)).unwrap();
    }
    fs::create_dir(objects.join(".DS_Store")).unwrap();
    assert!(read(&mut basis).unwrap().storage.is_none());
    fs::remove_dir(objects.join(".DS_Store")).unwrap();
    situate_host::unix_test_support::symlink("info", objects.join(".DS_Store")).unwrap();
    assert!(!matches!(read(&mut basis), Ok(selection) if selection.storage.is_some()));
}

#[test]
fn staging_reads_selected_history_without_copying_it_or_persisting_an_alternate() {
    let (workspace, store) = fixture(&[("note.md", "original")]);
    let stage = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(scratch.path()).unwrap();
    let selection = store
        .select_git_history(workspace.path(), stage.path())
        .unwrap();
    let tip = selection.roots().active;
    selection.stage_workspace_files(&repo, None).unwrap();
    assert!(repo.find_commit(tip).is_ok());
    drop(repo);
    let reopened = Repository::open_bare(scratch.path()).unwrap();
    assert!(!reopened.odb().unwrap().exists(tip));
    assert!(!scratch.path().join("objects/info/alternates").exists());
    let review = selection.stage_for_review().unwrap();
    let review = review.repository();
    assert_eq!(review.head().unwrap().target(), Some(tip));
    assert!(
        review
            .find_commit(tip)
            .unwrap()
            .tree()
            .unwrap()
            .get_name("note.md")
            .is_some()
    );
    assert!(!review.path().join("objects/info/alternates").exists());
}

#[test]
fn returning_reader_visits_only_the_suffix_and_keeps_each_selection_independent() {
    let (workspace, mut store) = fixture(&[("note.md", "original")]);
    let stage = tempfile::tempdir().unwrap();
    let mut basis = GitHistoryBasis::default();
    let capture =
        |basis: &mut GitHistoryBasis| select(workspace.path(), stage.path(), basis).unwrap();
    for i in 0..8 {
        fs::write(workspace.path().join("note.md"), i.to_string()).unwrap();
        store.record_external_changes().unwrap();
    }
    let first = capture(&mut basis);
    assert_eq!(VISITS.get(), 9);
    for _ in 0..3 {
        let unchanged = capture(&mut basis);
        assert_eq!(VISITS.get(), 0);
        assert_eq!(HASH_READS.get(), 0);
        assert!(Arc::ptr_eq(&first.range, &unchanged.range));
    }
    fs::write(workspace.path().join("note.md"), "original").unwrap();
    store.record_external_changes().unwrap();
    let edit = capture(&mut basis);
    assert_eq!(VISITS.get(), 1);
    let added = extension(&edit, first.roots());
    assert_eq!(&added[8..12], &1u32.to_be_bytes());
    store.create_text("next.md", "new").unwrap();
    let current = capture(&mut basis);
    assert_eq!(VISITS.get(), 1);
    let full = GitHistoryReader::open(workspace.path())
        .unwrap()
        .select_git_history(stage.path())
        .unwrap();
    assert_eq!(
        extension(&current, edit.roots()),
        extension(&full, edit.roots())
    );
    assert_eq!(
        extension(&current, first.roots()),
        extension(&full, first.roots())
    );
    let staged = stage_local_history(current.export(LIMIT).unwrap(), stage.path(), LIMIT).unwrap();
    assert_eq!(
        staged.repository().head().unwrap().target(),
        Some(current.roots().active)
    );
    assert_eq!(extension(&edit, first.roots()), added);
}

#[test]
#[ignore = "Creates more than 100,000 loose objects in a local workspace"]
fn loose_history_reuses_the_prefix_beyond_a_network_pack() {
    let (workspace, mut store) = fixture(&[("note.md", "old")]);
    let staging = tempfile::tempdir().unwrap();
    let old = {
        let repo = &store.repo;
        let author = Signature::now("Synthetic", "fixture@invalid.test").unwrap();
        let mut parent = repo.head().unwrap().peel_to_commit().unwrap();
        let old = parent.tree().unwrap().get_name("note.md").unwrap().id();
        let mut builder = repo.treebuilder(None).unwrap();
        for i in 1..=33_334 {
            let blob = repo.blob(i.to_string().as_bytes()).unwrap();
            builder.insert("note.md", blob, 0o100644).unwrap();
            let tree = repo.find_tree(builder.write().unwrap()).unwrap();
            let message = Envelope {
                version: 1,
                parent_tree: Some(parent.tree_id().to_string()),
                result_tree: tree.id().to_string(),
                fact: Fact::Observation,
            }
            .message("native.history.externalChanges")
            .unwrap();
            let id = repo
                .commit(None, &author, &author, &message, &tree, &[&parent])
                .unwrap();
            parent = repo.find_commit(id).unwrap();
        }
        repo.reference(ACTIVE_REF, parent.id(), true, "").unwrap();
        fs::write(workspace.path().join("note.md"), "33334").unwrap();
        old
    };
    let mut basis = GitHistoryBasis::default();
    let capture = |basis: &mut GitHistoryBasis| select(workspace.path(), staging.path(), basis);
    let initial = capture(&mut basis).unwrap();
    assert!(initial.range.ids.len() > 100_000);
    assert_eq!(VISITS.get(), 33_335);
    assert_eq!(HASH_READS.get(), initial.range.ids.len());
    fs::write(workspace.path().join("note.md"), "latest").unwrap();
    store.record_external_changes().unwrap();
    let edit = capture(&mut basis).unwrap();
    assert_eq!(VISITS.get(), 1);
    assert_eq!(HASH_READS.get(), 3);
    assert_eq!(edit.range.ids.len(), initial.range.ids.len() + 3);
    assert!(edit.range.ids.starts_with(&initial.range.ids));
    // The single-pack profile still cannot carry the whole closure.
    assert!(matches!(
        edit.export_after(initial.roots(), LIMIT),
        Err(ContentError::Io(error)) if error.kind() == io::ErrorKind::FileTooLarge
    ));
    let hex = old.to_string();
    let loose = store
        .repo
        .path()
        .join("objects")
        .join(&hex[..2])
        .join(&hex[2..]);
    fs::remove_file(&loose).unwrap();
    fs::write(loose, b"broken").unwrap();
    assert!(!matches!(store.git_selection_is_current(&edit), Ok(true)));
    assert!(capture(&mut basis).is_err());
}

#[test]
fn importing_new_objects_does_not_invalidate_the_reviewed_preimage() {
    let (workspace, store) = fixture(&[("note.md", "local")]);
    let staging = tempfile::tempdir().unwrap();
    let mut basis = GitHistoryBasis::default();
    let initial = select(workspace.path(), staging.path(), &mut basis).unwrap();
    store.repo.blob(b"incoming").unwrap();
    assert!(store.git_selection_is_current(&initial).unwrap());
    std::fs::write(workspace.path().join("note.md"), "edited").unwrap();
    assert!(!matches!(
        store.git_selection_is_current(&initial),
        Ok(true)
    ));
}

#[test]
fn unchanged_working_files_skip_hashing_but_restoring_mtime_cannot_hide_edits() {
    let (workspace, mut store) = fixture(&[("a.md", "first"), ("b.md", "second")]);
    let stage = tempfile::tempdir().unwrap();
    let mut basis = GitHistoryBasis::default();
    let capture = |basis: &mut GitHistoryBasis| select(workspace.path(), stage.path(), basis);
    capture(&mut basis).unwrap();
    fs::write(workspace.path().join("b.md"), "edited").unwrap();
    store.record_external_changes().unwrap();
    basis::WORKING_READS.set(0);
    let current = capture(&mut basis).unwrap();
    assert_eq!(basis::WORKING_READS.get(), 1);
    assert!(store.git_selection_is_current(&current).unwrap());
    assert_eq!(basis::WORKING_READS.get(), 1);

    let path = workspace.path().join("a.md");
    let file = fs::File::options().write(true).open(&path).unwrap();
    let time = file.metadata().unwrap().modified().unwrap();
    fs::write(&path, "other").unwrap();
    file.set_modified(time).unwrap();
    assert!(store.git_selection_is_current(&current).is_err());
    assert!(capture(&mut basis).is_err());
}

#[test]
fn unobserved_edit_and_save_between_selection_and_recheck_cannot_escape() {
    let (workspace, mut store) = fixture(&[("note.md", "before")]);
    let stage = tempfile::tempdir().unwrap();
    let mut basis = GitHistoryBasis::default();
    let capture = |basis: &mut GitHistoryBasis| select(workspace.path(), stage.path(), basis);
    let initial = capture(&mut basis).unwrap();
    let path = workspace.path().join("note.md");
    fs::write(&path, "outside").unwrap();
    assert!(capture(&mut basis).is_err());
    assert_eq!(VISITS.get(), 0);
    fs::write(&path, "before").unwrap();
    capture(&mut basis).unwrap();
    BEFORE_RECHECK.set(Some(Box::new(move || {
        fs::write(path, "during").unwrap();
        store.record_external_changes().unwrap();
    })));
    assert!(capture(&mut basis).is_err());
    assert_eq!(VISITS.get(), 0);
    let saved = capture(&mut basis).unwrap();
    assert_ne!(saved.roots(), initial.roots());
    assert_eq!(VISITS.get(), 2);
}

#[test]
fn replacement_of_a_historical_blob_with_restored_mtime_is_rejected() {
    let (workspace, mut store) = fixture(&[("note.md", "first")]);
    let stage = tempfile::tempdir().unwrap();
    let mut basis = GitHistoryBasis::default();
    let old = store
        .repo
        .head()
        .unwrap()
        .peel_to_tree()
        .unwrap()
        .get_name("note.md")
        .unwrap()
        .id();
    fs::write(workspace.path().join("note.md"), "other").unwrap();
    store.record_external_changes().unwrap();
    let replacement = store
        .repo
        .head()
        .unwrap()
        .peel_to_tree()
        .unwrap()
        .get_name("note.md")
        .unwrap()
        .id();
    let initial = select(workspace.path(), stage.path(), &mut basis).unwrap();
    let loose = |id: Oid| {
        let hex = id.to_string();
        store
            .repo
            .path()
            .join("objects")
            .join(&hex[..2])
            .join(&hex[2..])
    };
    let target = loose(old);
    let time = fs::metadata(&target).unwrap().modified().unwrap();
    fs::remove_file(&target).unwrap();
    let mut file = fs::File::create(&target).unwrap();
    file.write_all(&fs::read(loose(replacement)).unwrap())
        .unwrap();
    file.set_modified(time).unwrap();
    drop(file);
    let reader = GitHistoryReader::open(workspace.path()).unwrap();
    assert!(!reader.git_selection_is_current(&initial).unwrap());
    assert!(select(workspace.path(), stage.path(), &mut basis).is_err());
    assert!(initial.export(LIMIT).is_err());
}

#[test]
fn suffix_cannot_report_an_interrupted_operation_without_a_boundary() {
    let (workspace, store) = fixture(&[]);
    let stage = tempfile::tempdir().unwrap();
    let mut basis = GitHistoryBasis::default();
    let previous = select(workspace.path(), stage.path(), &mut basis).unwrap();
    let parent = store.repo.find_commit(previous.roots().active).unwrap();
    git_storage::commit_fact(
        &store.repo,
        &store.history_dir,
        &parent.tree().unwrap(),
        &[&parent],
        "interrupted",
        Fact::Interrupted,
    )
    .unwrap();
    assert!(select(workspace.path(), stage.path(), &mut basis).is_err());
    assert_eq!(VISITS.get(), 1);
}

#[test]
fn rollback_and_object_directory_replacement_require_fresh_validation() {
    let (workspace, mut store) = fixture(&[("note.md", "first")]);
    let stage = tempfile::tempdir().unwrap();
    let mut basis = GitHistoryBasis::default();
    let capture =
        |basis: &mut GitHistoryBasis| select(workspace.path(), stage.path(), basis).unwrap();
    let first = capture(&mut basis);
    fs::write(workspace.path().join("note.md"), "second").unwrap();
    store.record_external_changes().unwrap();
    let later = capture(&mut basis);
    assert_eq!(VISITS.get(), 1);
    store
        .repo
        .reference(ACTIVE_REF, first.roots().active, true, "rollback")
        .unwrap();
    fs::write(workspace.path().join("note.md"), "first").unwrap();
    let rollback = capture(&mut basis);
    assert_eq!(VISITS.get(), 1);
    assert!(matches!(
        rollback.export_after(later.roots(), LIMIT).unwrap(),
        GitPackExtension::NeedsFullPack
    ));
    let objects = store.repo.path().join("objects");
    let previous = store.repo.path().join("previous-objects");
    fs::rename(&objects, &previous).unwrap();
    fs::create_dir(&objects).unwrap();
    for entry in previous.read_dir().unwrap() {
        let entry = entry.unwrap();
        fs::rename(entry.path(), objects.join(entry.file_name())).unwrap();
    }
    capture(&mut basis);
    assert_eq!(VISITS.get(), 1);
    capture(&mut basis);
    assert_eq!(VISITS.get(), 0);
}
