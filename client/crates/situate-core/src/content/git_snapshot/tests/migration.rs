use super::*;

fn migrate_and_reopen(root: &Path, store: ContentStore) -> ContentStore {
    let root = root.canonicalize().unwrap();
    let marker = root.join(".situate");
    fs::write(
        marker.join("workspace.json"),
        include_bytes!("../../../sync_portable_inventory/fixtures/identity.fixture"),
    )
    .unwrap();
    fs::write(
        marker.join("migrations.json"),
        include_bytes!("../../../sync_portable_inventory/fixtures/migrations-2026.11.27.fixture"),
    )
    .unwrap();
    let original = store.repo.head().unwrap().target().unwrap();
    drop(store);
    let prepare = || {
        situate_migrations::prepare_with_history(
            &root,
            crate::plugins::sources::migrate_manifest_revision,
            crate::workspace_history::migrate,
        )
        .unwrap()
    };
    drop(prepare());
    let _lease = prepare();
    let store = ContentStore::open(&root).unwrap();
    let files = store.repo.refname_to_id(FILE_REF).unwrap();
    if files != original {
        let tip = store.repo.find_commit(files).unwrap();
        assert_eq!(tip.parent_id(0).unwrap(), original);
        assert_eq!(Envelope::read(&tip).unwrap().fact, Fact::Interrupted);
    }
    let checkpoint = store.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(checkpoint.parent_count(), 2);
    let previous = checkpoint.parent(0).unwrap();
    assert_eq!(previous.parent_count(), 1);
    assert_eq!(previous.parent_id(0).unwrap(), files);
    assert_eq!(checkpoint.parent_id(1).unwrap(), files);
    drop(previous);
    drop(checkpoint);
    let staging = tempfile::tempdir().unwrap();
    assert!(
        store
            .capture_git_history(&root, staging.path(), LIMIT)
            .is_err()
    );
    store
}

#[test]
fn interrupted_delete_keeps_its_preimage_and_uncertain_reference() {
    let (root, mut store) = fixture(&[("note.md", "retained")]);
    let reference = store.capture_reference("sender", "note.md", None).unwrap();
    live_references::INTERRUPT.set(2);
    assert!(matches!(
        store.delete_entry("note.md").unwrap(),
        OperationOutcome::PartialFailure { .. }
    ));
    let retained = retained_delete(root.path());

    let store = migrate_and_reopen(root.path(), store);
    let tip = git_storage::file_head(&store.repo)
        .unwrap()
        .peel_to_commit()
        .unwrap();
    assert_eq!(Envelope::read(&tip).unwrap().fact, Fact::Interrupted);
    assert!(matches!(
        store.resolve_reference(&reference),
        Err(ContentError::History(reason)) if reason == "native.content.reference.moveUncertain"
    ));
    assert_eq!(fs::read(&retained).unwrap(), b"retained");
    assert!(!root.path().join("note.md").exists());

    let prior = store.migration_files(root.path()).unwrap();
    fs::write(&retained, "changed").unwrap();
    assert!(prior.recheck(&store, root.path()).is_err());
    assert!(store.migration_files(root.path()).is_err());
}

#[test]
fn git_directories_are_left_outside_the_migrated_history() {
    let (root, mut store) = fixture(&[("note.md", "original")]);
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("notes.md"), b"tracked").unwrap();
    store.record_external_changes().unwrap();
    fs::write(project.join(".git"), b"gitdir: elsewhere").unwrap();
    let reference = store.capture_reference("sender", "note.md", None).unwrap();
    let git = root.path().join(".git");
    fs::create_dir(&git).unwrap();
    fs::write(git.join("config"), b"unmanaged").unwrap();
    let store = migrate_and_reopen(root.path(), store);
    assert_eq!(fs::read(git.join("config")).unwrap(), b"unmanaged");
    let tree = store.repo.head().unwrap().peel_to_tree().unwrap();
    assert!(tree.get_name(".git").is_none());
    assert!(tree.get_path(Path::new("project/.git")).is_err());
    assert!(tree.get_path(Path::new("project/notes.md")).is_ok());
    assert_eq!(
        fs::read(project.join(".git")).unwrap(),
        b"gitdir: elsewhere"
    );
    assert_eq!(
        store.resolve_reference(&reference).unwrap().unwrap().2.text,
        "original"
    );
}

#[test]
fn ignoring_root_git_does_not_hide_unrecorded_content() {
    let (root, store) = fixture(&[("note.md", "original")]);
    fs::write(root.path().join(".git"), "gitdir: elsewhere").unwrap();
    let prior = store.migration_files(root.path()).unwrap();
    fs::write(root.path().join("note.md"), "changed").unwrap();
    assert!(prior.recheck(&store, root.path()).is_err());
}

#[test]
fn active_aliases_still_block_migration() {
    let (root, store) = fixture(&[("note.md", "first"), ("no\u{3164}te.md", "second")]);
    assert_eq!(store.list().unwrap().len(), 2);
    assert!(store.migration_files(root.path()).is_err());
}

#[test]
fn resolved_case_collision_preserves_both_historical_blobs() {
    let (root, mut store) = fixture(&[("note.md", "original")]);
    let reference = store.capture_reference("sender", "note.md", None).unwrap();
    let collision = {
        let parent = store.repo.head().unwrap().peel_to_commit().unwrap();
        let mut builder = store
            .repo
            .treebuilder(Some(&parent.tree().unwrap()))
            .unwrap();
        builder
            .insert("Note.md", store.repo.blob(b"distinct").unwrap(), 0o100644)
            .unwrap();
        let tree = store.repo.find_tree(builder.write().unwrap()).unwrap();
        git_storage::commit(
            &store.repo,
            &store.history_dir,
            &tree,
            &[&parent],
            "native.history.externalChanges",
        )
        .unwrap()
    };
    store.record_external_changes().unwrap();
    let store = migrate_and_reopen(root.path(), store);
    assert_eq!(
        store
            .read_revision("Note.md", &collision.to_string())
            .unwrap(),
        b"distinct"
    );
    assert_eq!(
        store
            .read_revision("note.md", &collision.to_string())
            .unwrap(),
        b"original"
    );
    assert_eq!(
        store.resolve_reference(&reference).unwrap().unwrap().2.text,
        "original"
    );
}
