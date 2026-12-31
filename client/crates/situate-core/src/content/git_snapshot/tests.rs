use super::*;
use crate::{
    sync_git_snapshot::{allows_retained_ref, stage_local_history},
    sync_pack::{StagedPack, export_commits},
};
use std::fs;

const LIMIT: u64 = 1024 * 1024;

fn fixture(files: &[(&str, &str)]) -> (tempfile::TempDir, ContentStore) {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join(".situate")).unwrap();
    for (path, text) in files {
        fs::write(root.path().join(path), text).unwrap();
    }
    let store = ContentStore::open(root.path()).unwrap();
    (root, store)
}

fn stage(root: &Path, store: &ContentStore, staging: &Path) -> StagedPack {
    let capture = store.capture_git_history(root, staging, LIMIT).unwrap();
    let expected = store.repo.head().unwrap().target().unwrap();
    assert_eq!(capture.roots.active, expected);
    let stage = stage_local_history(capture, staging, LIMIT).unwrap();
    assert_eq!(stage.repository().head().unwrap().target(), Some(expected));
    stage
}

fn reader(staged: &StagedPack, files: &[(&str, &str)]) -> (tempfile::TempDir, ContentStore) {
    let (root, mut reader) = fixture(files);
    let path = staged.repository().path();
    reader.repo = git_storage::History::ordinary(Repository::open_bare(path).unwrap());
    reader.history_dir = Dir::open_ambient_dir(path, ambient_authority()).unwrap();
    (root, reader)
}

#[cfg(any(target_os = "macos", windows))]
mod authenticated;
#[cfg(any(target_os = "macos", windows))]
pub(crate) use authenticated::receive;
mod migration;
#[cfg(unix)]
mod reuse;

#[test]
fn long_wide_history_round_trips_and_stages_only_new_objects() {
    let (workspace, store) = fixture(&[]);
    let repo = &store.repo;
    let staging = tempfile::tempdir().unwrap();
    let author = Signature::now("Synthetic", "fixture@invalid.test").unwrap();
    let mut parent = repo.head().unwrap().peel_to_commit().unwrap();
    let empty = parent.tree().unwrap();
    let message = Envelope {
        version: 1,
        parent_tree: Some(empty.id().to_string()),
        result_tree: empty.id().to_string(),
        fact: Fact::Observation,
    }
    .message(&"x".repeat(1800))
    .unwrap();
    let odb = repo.odb().unwrap();
    let memory = odb.add_new_mempack_backend(100).unwrap();
    for _ in 0..9000 {
        let id = repo
            .commit(None, &author, &author, &message, &empty, &[&parent])
            .unwrap();
        parent = repo.find_commit(id).unwrap();
    }
    let mut builder = repo.treebuilder(None).unwrap();
    let stable = repo.blob(b"stable").unwrap();
    for i in 0..1001 {
        let name = format!("file-{i}.md");
        builder.insert(&name, stable, 0o100644).unwrap();
        fs::write(workspace.path().join(name), b"stable").unwrap();
    }
    let mut base = GitHistoryRoots {
        active: parent.id(),
        retained: vec![],
    };
    for i in 0..1000 {
        let text = if i == 999 { 0 } else { i }.to_string();
        let blob = repo.blob(text.as_bytes()).unwrap();
        builder.insert("changing.md", blob, 0o100644).unwrap();
        let tree = repo.find_tree(builder.write().unwrap()).unwrap();
        let message = Envelope {
            version: 1,
            parent_tree: Some(parent.tree_id().to_string()),
            result_tree: tree.id().to_string(),
            fact: Fact::Change,
        }
        .message("edit")
        .unwrap();
        let id = repo
            .commit(None, &author, &author, &message, &tree, &[&parent])
            .unwrap();
        parent = repo.find_commit(id).unwrap();
        if i == 997 {
            base.active = id;
        }
    }
    {
        use std::io::Write;
        let mut pack = git2::Buf::new();
        memory.dump(repo, &mut pack).unwrap();
        memory.reset().unwrap();
        let mut writer = odb.packwriter().unwrap();
        writer.write_all(&pack).unwrap();
        writer.commit().unwrap();
    }
    repo.reference(ACTIVE_REF, parent.id(), true, "").unwrap();
    fs::write(workspace.path().join("changing.md"), b"0").unwrap();
    let mut basis = GitHistoryBasis::default();
    let reader = GitHistoryReader::open(workspace.path()).unwrap();
    let selection = reader
        .select_git_history_with_basis(staging.path(), &mut basis)
        .unwrap();
    #[cfg(unix)]
    {
        basis::VISITS.set(0);
        let unchanged = reader
            .select_git_history_with_basis(staging.path(), &mut basis)
            .unwrap();
        assert_eq!(basis::VISITS.get(), 0);
        assert!(Arc::ptr_eq(&selection.range, &unchanged.range));
    }
    let stage = Repository::init_bare(staging.path().join("review")).unwrap();
    // Two commits, one new tree and one new blob; the last edit restores the first tree.
    assert_eq!(
        selection
            .stage_workspace_files(&stage, Some(&base))
            .unwrap()
            .len(),
        4
    );
    assert!(
        selection
            .stage_workspace_files(&stage, Some(selection.roots()))
            .unwrap()
            .is_empty()
    );
    let capture = selection.export(NETWORK_PREFLIGHT_CAPS.pack_bytes).unwrap();
    #[cfg(any(target_os = "macos", windows))]
    let staged = receive(capture, staging.path());
    #[cfg(not(any(target_os = "macos", windows)))]
    let staged =
        stage_local_history(capture, staging.path(), NETWORK_PREFLIGHT_CAPS.pack_bytes).unwrap();
    #[cfg(any(target_os = "macos", windows))]
    let restored = Repository::open_bare(staged.path()).unwrap();
    #[cfg(not(any(target_os = "macos", windows)))]
    let restored = staged.repository();
    assert_eq!(restored.head().unwrap().target(), Some(parent.id()));
    let mut walk = restored.revwalk().unwrap();
    walk.push_head().unwrap();
    assert_eq!(
        walk.collect::<std::result::Result<Vec<_>, _>>()
            .unwrap()
            .len(),
        10_001
    );
    let prior = restored.find_commit(base.active).unwrap().tree().unwrap();
    assert_eq!(prior.len(), 1002);
    let file = prior.get_name("changing.md").unwrap().id();
    assert_eq!(restored.find_blob(file).unwrap().content(), b"997");
}

#[test]
fn independent_reader_selects_and_revalidates_while_writer_is_held() {
    let (workspace, store) = fixture(&[("note.md", "original")]);
    let staging = tempfile::tempdir().unwrap();
    let reader = GitHistoryReader::open(workspace.path()).unwrap();
    let selection = reader.select_git_history(staging.path()).unwrap();
    let expected = store.repo.head().unwrap().target().unwrap();
    assert_eq!(selection.roots().active, expected);
    assert!(reader.git_selection_is_current(&selection).unwrap());
    assert!(store.git_selection_is_current(&selection).unwrap());
    assert!(store.git_selection_roots_match(&selection).unwrap());
    let staged =
        stage_local_history(selection.export(LIMIT).unwrap(), staging.path(), LIMIT).unwrap();
    assert_eq!(staged.repository().head().unwrap().target(), Some(expected));
}

#[test]
fn recorded_selection_exports_only_committed_files_and_rechecks_the_same_version() {
    let (workspace, mut store) = fixture(&[("note.md", "original")]);
    let staging = tempfile::tempdir().unwrap();
    let reader = GitHistoryReader::open(workspace.path()).unwrap();
    let mut basis = GitHistoryBasis::default();
    let strict = reader
        .select_git_history_with_basis(staging.path(), &mut basis)
        .unwrap();
    fs::write(workspace.path().join("note.md"), "external").unwrap();
    fs::write(workspace.path().join("unknown.md"), "private").unwrap();
    basis::WORKING_READS.set(0);
    let recorded = reader
        .select_recorded_history_with_basis(staging.path(), &mut basis)
        .unwrap();
    assert_eq!(recorded.roots(), strict.roots());
    assert!(reader.git_selection_is_current(&recorded).unwrap());
    assert!(store.git_selection_is_current(&recorded).unwrap());
    assert_eq!(basis::WORKING_READS.get(), 0);
    let pack = stage_local_history(recorded.export(LIMIT).unwrap(), staging.path(), LIMIT).unwrap();
    let repo = pack.repository();
    let tree = repo
        .find_commit(recorded.roots().active)
        .unwrap()
        .tree()
        .unwrap();
    assert!(tree.get_name("unknown.md").is_none());
    assert_eq!(
        repo.find_blob(tree.get_name("note.md").unwrap().id())
            .unwrap()
            .content(),
        b"original"
    );
    assert!(
        reader
            .select_git_history_with_basis(staging.path(), &mut basis)
            .is_err()
    );
    assert!(store.git_selection_is_current(&strict).is_err());
    store.record_external_changes().unwrap();
    assert!(!reader.git_selection_is_current(&recorded).unwrap());
    assert!(!store.git_selection_is_current(&recorded).unwrap());
}

#[test]
fn independent_reader_rejects_unobserved_changes_and_old_git_roots() {
    let (workspace, mut store) = fixture(&[("note.md", "original")]);
    let staging = tempfile::tempdir().unwrap();
    let reader = GitHistoryReader::open(workspace.path()).unwrap();
    let selection = reader.select_git_history(staging.path()).unwrap();
    let previous = selection.roots().active;

    fs::write(workspace.path().join("note.md"), "unobserved").unwrap();
    assert!(reader.select_git_history(staging.path()).is_err());
    assert!(reader.git_selection_is_current(&selection).is_err());
    assert!(store.git_selection_is_current(&selection).is_err());
    assert!(store.git_selection_roots_match(&selection).unwrap());
    assert_eq!(store.repo.head().unwrap().target(), Some(previous));

    store.record_external_changes().unwrap();
    assert!(!reader.git_selection_is_current(&selection).unwrap());
    assert!(!store.git_selection_roots_match(&selection).unwrap());
    let current = reader.select_git_history(staging.path()).unwrap();
    assert_ne!(current.roots().active, previous);
    assert!(store.git_selection_roots_match(&current).unwrap());
}

#[test]
fn roots_check_includes_retained_refs_even_when_head_is_unchanged() {
    let (workspace, store) = fixture(&[("plugin.json", "old")]);
    let staging = tempfile::tempdir().unwrap();
    let reader = GitHistoryReader::open(workspace.path()).unwrap();
    let mut basis = GitHistoryBasis::default();
    let selection = reader
        .select_git_history_with_basis(staging.path(), &mut basis)
        .unwrap();
    let original = selection.roots().active;

    store
        .retain_revision_edit(
            &original.to_string(),
            "plugin.json",
            b"migrated",
            &format!("refs/situate/migrations/plugin-manifests/{original}"),
        )
        .unwrap();
    assert_eq!(store.repo.head().unwrap().target(), Some(original));
    assert!(!reader.git_selection_is_current(&selection).unwrap());
    assert!(!store.git_selection_roots_match(&selection).unwrap());
    basis::VISITS.set(0);
    let current = reader
        .select_git_history_with_basis(staging.path(), &mut basis)
        .unwrap();
    assert!(basis::VISITS.get() > 0);
    assert_eq!(current.roots().retained.len(), 1);
    if current.storage.is_some() {
        basis::VISITS.set(0);
        let same = reader
            .select_git_history_with_basis(staging.path(), &mut basis)
            .unwrap();
        assert_eq!(same.roots(), current.roots());
        assert_eq!(basis::VISITS.get(), 0);
    }
}

#[test]
fn independent_reader_and_roots_check_reject_interrupted_apply() {
    let (workspace, store) = fixture(&[]);
    let staging = tempfile::tempdir().unwrap();
    let reader = GitHistoryReader::open(workspace.path()).unwrap();
    let selection = reader.select_git_history(staging.path()).unwrap();
    let intent = store.repo.path().join("sync-apply-v1");
    fs::write(&intent, b"interrupted").unwrap();

    assert!(GitHistoryReader::open(workspace.path()).is_err());
    assert!(reader.select_git_history(staging.path()).is_err());
    assert!(reader.git_selection_is_current(&selection).is_err());
    assert!(store.git_selection_roots_match(&selection).is_err());
    assert_eq!(fs::read(intent).unwrap(), b"interrupted");
}

#[test]
fn independent_reader_protects_the_drafts_binding_even_with_unchanged_refs() {
    let (workspace, store) = fixture(&[]);
    let staging = tempfile::tempdir().unwrap();
    let reader = GitHistoryReader::open(workspace.path()).unwrap();
    let selection = reader.select_git_history(staging.path()).unwrap();
    let drafts = workspace.path().join(".situate/drafts");
    let replacement = fs::rename(&drafts, drafts.with_file_name("original-drafts"));
    if cfg!(windows) {
        assert_eq!(replacement.unwrap_err().raw_os_error(), Some(32));
        assert!(reader.git_selection_is_current(&selection).unwrap());
        assert!(store.git_selection_roots_match(&selection).unwrap());
        return;
    }
    replacement.unwrap();
    fs::create_dir(&drafts).unwrap();

    assert!(reader.select_git_history(staging.path()).is_err());
    assert!(reader.git_selection_is_current(&selection).is_err());
    assert!(selection.export(LIMIT).is_err());
    assert!(store.git_selection_roots_match(&selection).is_err());

    let reopened = GitHistoryReader::open(workspace.path()).unwrap();
    assert!(!reopened.git_selection_is_current(&selection).unwrap());
}

#[cfg(unix)]
#[test]
fn independent_reader_rejects_a_link_added_inside_history_after_open() {
    let (workspace, store) = fixture(&[]);
    let staging = tempfile::tempdir().unwrap();
    let reader = GitHistoryReader::open(workspace.path()).unwrap();
    let selection = reader.select_git_history(staging.path()).unwrap();
    std::os::unix::fs::symlink(staging.path(), store.repo.path().join("linked")).unwrap();

    assert!(reader.select_git_history(staging.path()).is_err());
    assert!(reader.git_selection_is_current(&selection).is_err());
}

#[test]
fn independent_reader_does_not_initialize_or_repair_history() {
    let empty = tempfile::tempdir().unwrap();
    let marker = empty.path().join(".situate");
    fs::create_dir(&marker).unwrap();
    assert!(GitHistoryReader::open(empty.path()).is_err());
    assert_eq!(fs::read_dir(marker).unwrap().count(), 0);

    let (workspace, store) = fixture(&[]);
    let head = store.repo.path().join("HEAD");
    drop(store);
    fs::write(&head, b"ref: refs/heads/not-present\n").unwrap();
    assert!(GitHistoryReader::open(workspace.path()).is_err());
    assert_eq!(fs::read(head).unwrap(), b"ref: refs/heads/not-present\n");
}

#[test]
fn move_then_edit_keeps_live_and_historical_anchors_in_a_separate_repository() {
    let (source, mut store) = fixture(&[("note.md", "original")]);
    let anchor = store
        .capture_reference("synthetic", "note.md", None)
        .unwrap();
    let revision = store.repo.head().unwrap().target().unwrap().to_string();
    store.move_entry("note.md", "moved.md").unwrap();
    let base = store.read_text("moved.md").unwrap();
    store.save("moved.md", &base, "edited").unwrap();
    let staging = tempfile::tempdir().unwrap();
    let staged = stage(source.path(), &store, staging.path());
    drop(store);
    source.close().unwrap();

    let (_replica, reader) = reader(&staged, &[("moved.md", "edited")]);
    let (_, path, current) = reader.resolve_reference(&anchor).unwrap().unwrap();
    assert_eq!(path, "moved.md");
    assert_eq!(current.text, "edited");
    assert_eq!(
        reader.read_revision("note.md", &revision).unwrap(),
        b"original"
    );
}

#[test]
fn delete_and_reuse_does_not_rebind_the_original_anchor() {
    let (source, mut store) = fixture(&[("note.md", "first")]);
    let first = store
        .capture_reference("synthetic", "note.md", None)
        .unwrap();
    let original = store.repo.head().unwrap().target().unwrap().to_string();
    assert!(matches!(
        store.delete_entry("note.md").unwrap(),
        OperationOutcome::Complete { .. }
    ));
    store.create_text("note.md", "replacement").unwrap();
    let replacement = store
        .capture_reference("synthetic", "note.md", None)
        .unwrap();
    let staging = tempfile::tempdir().unwrap();
    let staged = stage(source.path(), &store, staging.path());
    let (_replica, reader) = reader(&staged, &[("note.md", "replacement")]);
    assert_eq!(
        reader.read_revision("note.md", &original).unwrap(),
        b"first"
    );
    assert_eq!(fs::read(retained_delete(source.path())).unwrap(), b"first");
    assert!(reader.resolve_reference(&first).unwrap().is_none());
    assert_eq!(
        reader
            .resolve_reference(&replacement)
            .unwrap()
            .unwrap()
            .2
            .text,
        "replacement"
    );
}

fn retained_delete(root: &Path) -> PathBuf {
    root.join(".situate")
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap())
        .find(|entry| is_retained_delete_name(entry.file_name().to_str().unwrap()))
        .unwrap()
        .path()
}

#[test]
fn retained_delete_directory_requires_exact_original_contents() {
    let (source, mut store) = fixture(&[]);
    let work = source.path().join("work");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("note.md"), b"original bytes").unwrap();
    fs::create_dir(work.join("empty")).unwrap();
    assert!(matches!(
        store.delete_entry("work").unwrap(),
        OperationOutcome::Complete { .. }
    ));
    let staging = tempfile::tempdir().unwrap();
    stage(source.path(), &store, staging.path());
    let reader = GitHistoryReader::open(source.path()).unwrap();
    let selection = reader.select_git_history(staging.path()).unwrap();

    let retained = retained_delete(source.path()).join("note.md");
    fs::write(&retained, b"retained bytes").unwrap();
    let tip = store.repo.head().unwrap().target();
    assert!(
        store
            .capture_git_history(source.path(), staging.path(), LIMIT)
            .is_err()
    );
    assert_eq!(store.repo.head().unwrap().target(), tip);
    assert!(reader.select_git_history(staging.path()).is_err());
    assert!(reader.git_selection_is_current(&selection).is_err());
    assert!(store.git_selection_roots_match(&selection).unwrap());
    assert_eq!(fs::read(retained).unwrap(), b"retained bytes");
    assert!(!work.exists());
}

#[test]
fn an_interrupted_delete_is_not_a_completed_preimage_proof() {
    let (source, mut store) = fixture(&[("note.md", "retained")]);
    live_references::INTERRUPT.set(2);
    assert!(matches!(
        store.delete_entry("note.md").unwrap(),
        OperationOutcome::PartialFailure { .. }
    ));
    store.record_external_changes().unwrap();
    let staging = tempfile::tempdir().unwrap();
    assert!(
        store
            .capture_git_history(source.path(), staging.path(), LIMIT)
            .is_err()
    );
    assert_eq!(
        fs::read(retained_delete(source.path())).unwrap(),
        b"retained"
    );
    assert!(!source.path().join("note.md").exists());
}

#[test]
fn expanded_active_tree_charges_each_path_to_a_shared_blob() {
    let source = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(source.path()).unwrap();
    let blob = repo.blob(&vec![0; 1024 * 1024]).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    for i in 0..256 {
        builder.insert(format!("note-{i}"), blob, 0o100644).unwrap();
    }
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    validate_active_tree_size(&repo, &tree).unwrap();
    builder.insert("one-more", blob, 0o100644).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    assert!(matches!(
        validate_active_tree_size(&repo, &tree),
        Err(ContentError::Io(error)) if error.kind() == io::ErrorKind::FileTooLarge
    ));
}

#[test]
fn writer_retained_ref_keeps_original_and_off_branch_migration_commit() {
    let (source, mut store) = fixture(&[("plugin.json", "old")]);
    let original = store.repo.head().unwrap().target().unwrap();
    let name = format!("refs/situate/migrations/plugin-manifests/{original}");
    let retained = store
        .retain_revision_edit(&original.to_string(), "plugin.json", b"migrated", &name)
        .unwrap();
    store.create_text("note.md", "active").unwrap();
    let staging = tempfile::tempdir().unwrap();
    let capture = store
        .capture_git_history(source.path(), staging.path(), LIMIT)
        .unwrap();
    assert!(allows_retained_ref(name.as_bytes()));
    assert!(!allows_retained_ref(name.to_ascii_uppercase().as_bytes()));
    assert!(!allows_retained_ref(format!("{name}/child").as_bytes()));
    assert_eq!(
        capture.roots.retained,
        vec![(name.as_bytes().to_vec(), Oid::from_str(&retained).unwrap())]
    );
    let staged = stage_local_history(capture, staging.path(), LIMIT).unwrap();
    assert_eq!(
        staged
            .repository()
            .refname_to_id(&name)
            .unwrap()
            .to_string(),
        retained
    );
    let (_replica, reader) = reader(&staged, &[]);
    assert_eq!(
        reader.read_revision("plugin.json", &retained).unwrap(),
        b"migrated"
    );
    assert_eq!(
        reader
            .read_revision("plugin.json", &original.to_string())
            .unwrap(),
        b"old"
    );
}

#[test]
fn undispatched_write_blocks_capture_without_recording_or_replacing_it() {
    let (source, store) = fixture(&[("note.md", "head")]);
    let head = store.repo.head().unwrap().target().unwrap();
    let staging = tempfile::tempdir().unwrap();
    let path = source.path().join("note.md");
    fs::write(&path, "edit").unwrap();
    assert!(
        store
            .capture_git_history(source.path(), staging.path(), LIMIT)
            .is_err()
    );
    assert_eq!(store.repo.head().unwrap().target(), Some(head));
    assert_eq!(fs::read_to_string(path).unwrap(), "edit");
    assert!(matches!(
        ContentStore::open_existing_history(source.path(), &source.path().join(".situate")),
        Err(ContentError::Busy)
    ));
}

#[test]
fn interrupted_operation_keeps_the_gap_without_replaying_or_packing_its_intent() {
    let (source, mut store) = fixture(&[("note.md", "original")]);
    let old = store
        .capture_reference("synthetic", "note.md", None)
        .unwrap();
    live_references::INTERRUPT.set(1);
    assert!(store.move_entry("note.md", "other.md").is_err());
    let staging = tempfile::tempdir().unwrap();
    assert!(
        store
            .capture_git_history(source.path(), staging.path(), LIMIT)
            .is_err()
    );

    let boundary = store.repo.head().unwrap().peel_to_commit().unwrap();
    let Fact::Boundary { expected_tree, .. } = Envelope::read(&boundary).unwrap().fact else {
        panic!("expected a persisted operation boundary");
    };
    let expected_tree = Oid::from_str(&expected_tree).unwrap();
    drop(boundary);
    store.record_external_changes().unwrap();
    let staged = stage(source.path(), &store, staging.path());
    assert!(!staged.repository().odb().unwrap().exists(expected_tree));
    let (_replica, reader) = reader(&staged, &[("note.md", "original")]);
    assert_eq!(
        reader.resolve_reference(&old).unwrap_err().to_string(),
        "native.content.reference.moveUncertain"
    );
    assert!(!source.path().join("other.md").exists());
}

#[test]
fn an_ignored_editor_filename_cannot_hide_a_directory_from_the_snapshot() {
    let (root, store) = fixture(&[("Note.md", "visible")]);
    let staging = tempfile::tempdir().unwrap();
    let ignored = root.path().join(".Note.md.swp");
    fs::write(&ignored, "editor state").unwrap();
    assert!(
        store
            .capture_git_history(root.path(), staging.path(), LIMIT)
            .is_ok()
    );
    fs::remove_file(&ignored).unwrap();
    fs::create_dir(&ignored).unwrap();
    fs::write(ignored.join("Retained.md"), "not editor state").unwrap();
    assert!(
        store
            .capture_git_history(root.path(), staging.path(), LIMIT)
            .is_err()
    );
    assert_eq!(
        fs::read_to_string(ignored.join("Retained.md")).unwrap(),
        "not editor state"
    );
    assert_eq!(staging.path().read_dir().unwrap().count(), 0);
}

#[test]
fn working_file_hardlink_cannot_alias_a_path_outside_the_workspace() {
    let (source, store) = fixture(&[("note.md", "linked")]);
    let staging = tempfile::tempdir().unwrap();
    let outside = staging.path().join("outside.txt");
    fs::hard_link(source.path().join("note.md"), &outside).unwrap();
    assert!(
        store
            .capture_git_history(source.path(), staging.path(), LIMIT)
            .is_err()
    );
    assert_eq!(fs::read_to_string(outside).unwrap(), "linked");
}

#[test]
fn directory_operations_keep_local_artifacts_out_of_copies_and_retained_trees() {
    let (root, mut store) = fixture(&[]);
    let stage = tempfile::tempdir().unwrap();
    let dir = root.path().join("notes");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("note.md"), "real").unwrap();
    fs::write(dir.join(".note.md.swp"), "local").unwrap();
    fs::write(dir.join(".DS_Store"), "metadata").unwrap();
    store.record_external_changes().unwrap();
    store.copy_entry("notes", "copy").unwrap();
    assert_eq!(fs::read_dir(root.path().join("copy")).unwrap().count(), 1);
    store.move_entry("notes", "moved").unwrap();
    assert_eq!(
        fs::read(root.path().join("moved/.note.md.swp")).unwrap(),
        b"local"
    );
    store.delete_entry("moved").unwrap();
    let retained = fs::read_dir(root.path().join(".situate"))
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("deleted-"))
        .unwrap();
    assert_eq!(
        fs::read(retained.path().join(".DS_Store")).unwrap(),
        b"metadata"
    );
    store.select_git_history(root.path(), stage.path()).unwrap();
}

#[test]
fn working_method_is_captured_without_other_marker_records() {
    let (source, mut store) = fixture(&[]);
    let marker = source.path().join(".situate");
    fs::write(marker.join("working-method.md"), "method").unwrap();
    fs::write(marker.join("layout.json"), "device-local").unwrap();
    store.record_external_changes().unwrap();
    let staging = tempfile::tempdir().unwrap();
    let staged = stage(source.path(), &store, staging.path());
    let tree = staged.repository().head().unwrap().peel_to_tree().unwrap();
    assert!(tree.get_path(Path::new(WORKING_METHOD_PATH)).is_ok());
    assert!(tree.get_path(Path::new(".situate/layout.json")).is_err());
}

#[test]
fn finder_metadata_beside_loose_refs_is_neither_a_root_nor_removed() {
    let (source, store) = fixture(&[("note.md", "preserved")]);
    let staging = tempfile::tempdir().unwrap();
    for directory in ["refs", "refs/heads"] {
        fs::write(
            store.repo.path().join(directory).join(".DS_Store"),
            b"Finder metadata",
        )
        .unwrap();
    }
    let staged = stage(source.path(), &store, staging.path());
    assert_eq!(
        staged.repository().head().unwrap().target(),
        store.repo.head().unwrap().target()
    );
    for directory in ["refs", "refs/heads"] {
        let meta = Path::new(directory).join(".DS_Store");
        assert_eq!(
            fs::read(store.repo.path().join(&meta)).unwrap(),
            b"Finder metadata"
        );
        assert!(!staged.repository().path().join(meta).exists());
    }
    fs::remove_file(store.repo.path().join("refs/.DS_Store")).unwrap();
    fs::create_dir(store.repo.path().join("refs/.DS_Store")).unwrap();
    assert!(
        store
            .capture_git_history(source.path(), staging.path(), LIMIT)
            .is_err()
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn windows_path_check_applies_to_the_tip_without_rewriting_packed_history() {
    let (source, store) = fixture(&[("Frage.md", "old"), ("Überblick.md", "keep")]);
    let staging = tempfile::tempdir().unwrap();
    let tip = store.repo.head().unwrap().peel_to_tree().unwrap();
    // Only the historical Git tree can contain this name on Windows.
    let mut builder = store.repo.treebuilder(Some(&tip)).unwrap();
    builder.remove("Frage.md").unwrap();
    let blob = tip.get_name("Frage.md").unwrap().id();
    builder.insert("Frage?.md", blob, 0o100644).unwrap();
    let tree = store.repo.find_tree(builder.write().unwrap()).unwrap();
    let original =
        git_storage::commit(&store.repo, &store.history_dir, &tree, &[], "synthetic").unwrap();
    assert!(matches!(
        validate_windows_tree(&store.repo, &tree, ""),
        Err(ContentError::UnsupportedCheckoutPath { path }) if path == "Frage?.md"
    ));
    git_storage::commit(
        &store.repo,
        &store.history_dir,
        &tip,
        &[&store.repo.find_commit(original).unwrap()],
        "native.history.externalChanges",
    )
    .unwrap();
    let staged = stage(source.path(), &store, staging.path());
    let repo = staged.repository();
    validate_windows_tree(repo, &repo.head().unwrap().peel_to_tree().unwrap(), "").unwrap();
    assert!(
        repo.find_commit(original)
            .unwrap()
            .tree()
            .unwrap()
            .get_name("Frage?.md")
            .is_some()
    );
    assert!(
        repo.head()
            .unwrap()
            .peel_to_tree()
            .unwrap()
            .get_name("Frage.md")
            .is_some()
    );
}

#[test]
fn malformed_or_unknown_loose_refs_and_symbolic_aliases_block_capture() {
    let (source, store) = fixture(&[]);
    let staging = tempfile::tempdir().unwrap();
    let unexpected = store.repo.path().join("refs/heads/extra");
    fs::write(&unexpected, "invalid but not ignorable\n").unwrap();
    assert!(
        store
            .capture_git_history(source.path(), staging.path(), LIMIT)
            .is_err()
    );
    fs::remove_file(unexpected).unwrap();
    store
        .repo
        .reference_symbolic("refs/heads/main", "refs/heads/alias", true, "")
        .unwrap();
    assert!(
        store
            .capture_git_history(source.path(), staging.path(), LIMIT)
            .is_err()
    );
}

#[test]
fn restoring_a_tree_does_not_hide_a_missing_blob_at_an_unchanged_path() {
    let (source, store) = fixture(&[("note.md", "original")]);
    let repo = &store.repo;
    let original = repo.head().unwrap().peel_to_commit().unwrap();
    let mut bytes = b"100644 note.md\0".to_vec();
    bytes.extend([1; 20]);
    let id = repo.odb().unwrap().write(ObjectType::Tree, &bytes).unwrap();
    let broken = git_storage::commit(
        repo,
        &store.history_dir,
        &repo.find_tree(id).unwrap(),
        &[&original],
        "edit",
    )
    .unwrap();
    git_storage::commit(
        repo,
        &store.history_dir,
        &original.tree().unwrap(),
        &[&repo.find_commit(broken).unwrap()],
        "restore",
    )
    .unwrap();
    let staging = tempfile::tempdir().unwrap();
    assert!(
        store
            .select_git_history(source.path(), staging.path())
            .is_err()
    );
}

#[test]
fn excluded_paths_and_case_collisions_in_ancestry_block_capture() {
    for paths in [
        &[".DS_Store"][..],
        &["Note.md", "note.md"][..],
        &["Über.md", "u\u{308}ber.md"][..],
    ] {
        let (source, store) = fixture(&[]);
        let mut builder = store.repo.treebuilder(None).unwrap();
        let blob = store.repo.blob(b"excluded").unwrap();
        for path in paths {
            builder.insert(path, blob, 0o100644).unwrap();
        }
        let old = store.repo.find_tree(builder.write().unwrap()).unwrap();
        let invented =
            git_storage::commit(&store.repo, &store.history_dir, &old, &[], "synthetic").unwrap();
        let current = store
            .repo
            .find_tree(store.repo.treebuilder(None).unwrap().write().unwrap())
            .unwrap();
        git_storage::commit(
            &store.repo,
            &store.history_dir,
            &current,
            &[&store.repo.find_commit(invented).unwrap()],
            "native.history.externalChanges",
        )
        .unwrap();
        let st = tempfile::tempdir().unwrap();
        assert!(
            store
                .capture_git_history(source.path(), st.path(), LIMIT)
                .is_err()
        );
    }
}

#[test]
fn staging_rejects_mismatched_closure_and_cleans_up_without_touching_source() {
    let (source, mut store) = fixture(&[("note.md", "first")]);
    let old = store.repo.head().unwrap().target().unwrap();
    store.create_text("next.md", "next").unwrap();
    let current = store.repo.head().unwrap().target();
    let st = tempfile::tempdir().unwrap();
    let mut capture = store
        .capture_git_history(source.path(), st.path(), LIMIT)
        .unwrap();
    capture.roots.active = old;
    assert!(stage_local_history(capture, st.path(), LIMIT).is_err());
    assert!(fs::read_dir(st.path()).unwrap().next().is_none());
    assert_eq!(store.repo.head().unwrap().target(), current);
    assert_eq!(
        fs::read_to_string(source.path().join("next.md")).unwrap(),
        "next"
    );
}

#[test]
fn a_later_observation_cannot_hide_a_false_move_completion() {
    let (source, store) = fixture(&[("note.md", "original")]);
    let repo = &store.repo;
    let original = repo.head().unwrap().peel_to_commit().unwrap();
    let tree = original.tree().unwrap();
    let boundary = git_storage::commit_fact(
        repo,
        &store.history_dir,
        &tree,
        &[&original],
        "synthetic move",
        Fact::Boundary {
            operation: Operation::Move {
                source: "note.md".into(),
                destination: "other.md".into(),
            },
            expected_tree: tree.id().to_string(),
            patches: vec![],
        },
    )
    .unwrap();
    let false_completion = git_storage::commit_fact(
        repo,
        &store.history_dir,
        &tree,
        &[&repo.find_commit(boundary).unwrap()],
        "synthetic completion",
        Fact::Completed {
            boundary: boundary.to_string(),
        },
    )
    .unwrap();
    git_storage::commit(
        repo,
        &store.history_dir,
        &tree,
        &[&repo.find_commit(false_completion).unwrap()],
        "native.history.externalChanges",
    )
    .unwrap();
    let staging = tempfile::tempdir().unwrap();
    assert!(
        store
            .capture_git_history(source.path(), staging.path(), LIMIT)
            .is_err()
    );
}

#[test]
fn staging_rejects_a_pack_with_a_corrupt_ancestor_fact_even_if_the_tip_is_valid() {
    let (source, store) = fixture(&[]);
    let repo = &store.repo;
    let tip = repo.head().unwrap().peel_to_commit().unwrap();
    let tree = tip.tree().unwrap();
    let sig = Signature::now("Synthetic", "fixture@invalid.test").unwrap();
    let invalid = tip
        .message()
        .unwrap()
        .replace("\"version\":1", "\"version\":2");
    let old = repo.commit(None, &sig, &sig, &invalid, &tree, &[]).unwrap();
    let current = git_storage::commit(
        repo,
        &store.history_dir,
        &tree,
        &[&repo.find_commit(old).unwrap()],
        "native.history.externalChanges",
    )
    .unwrap();
    let st = tempfile::tempdir().unwrap();
    assert!(
        store
            .capture_git_history(source.path(), st.path(), LIMIT)
            .is_err()
    );
    assert!(
        store
            .verify_sync_history(source.path(), |roots| roots.active == current)
            .is_err()
    );
    let pack = export_commits(repo, source.path(), &[current], st.path(), LIMIT).unwrap();
    let capture = CapturedGitHistory {
        roots: GitHistoryRoots {
            active: current,
            retained: vec![],
        },
        pack,
    };
    assert!(stage_local_history(capture, st.path(), LIMIT).is_err());
    assert!(fs::read_dir(st.path()).unwrap().next().is_none());
}
