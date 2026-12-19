use super::*;
use std::fs;

fn workspace() -> (tempfile::TempDir, ContentStore) {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join(".situate")).unwrap();
    fs::write(root.path().join("note.md"), "original").unwrap();
    let store = ContentStore::open(root.path()).unwrap();
    (root, store)
}

fn observe(worker: &mut ExternalObservation, path: &Path, store: &mut ContentStore) -> bool {
    store
        .record_observation(worker.prepare(path).unwrap())
        .unwrap()
}

#[test]
fn discarded_scan_writes_nothing_and_a_retry_survives_reopen() {
    let (root, mut store) = workspace();
    let path = root.path();
    let mut worker = ExternalObservation::default();
    assert!(!observe(&mut worker, path, &mut store));
    fs::write(path.join(".gitignore"), "*.md\n").unwrap();
    fs::write(path.join("added.md"), b"new data").unwrap();
    fs::create_dir(path.join("empty")).unwrap();
    fs::write(path.join("empty.md"), b"sibling").unwrap();
    fs::create_dir(path.join("nested")).unwrap();
    fs::write(path.join("nested/new.bin"), [0, 0xff]).unwrap();
    fs::write(path.join(".situate/private"), "private").unwrap();
    fs::write(path.join(WORKING_METHOD_PATH), "method").unwrap();
    fs::remove_file(path.join("note.md")).unwrap();
    let candidate = worker.prepare(path).unwrap();
    let odb = store.repo.odb().unwrap();
    assert!(!odb.exists(candidate.tree));
    assert!(!odb.exists(Oid::hash_object(git2::ObjectType::Blob, b"new data").unwrap()));
    drop(odb);
    drop(candidate);
    assert!(observe(&mut worker, path, &mut store));
    assert!(!observe(&mut worker, path, &mut store));
    let head = store.history().unwrap()[0].revision.clone();
    drop(store);
    let store = ContentStore::open(path).unwrap();
    assert_eq!(store.history().unwrap()[0].revision, head);
    assert_eq!(store.read_revision("added.md", &head).unwrap(), b"new data");
    assert_eq!(
        store.read_revision(WORKING_METHOD_PATH, &head).unwrap(),
        b"method"
    );
    let tree = git_storage::file_head(&store.repo)
        .unwrap()
        .peel_to_tree()
        .unwrap();
    assert_eq!(tree.get_name("empty").unwrap().filemode(), 0o040000);
    assert_eq!(
        store.read_revision("nested/new.bin", &head).unwrap(),
        [0, 0xff]
    );
    assert!(tree.get_name("note.md").is_none());
    assert!(tree.get_path(Path::new(".situate/private")).is_err());
}

#[test]
fn a_local_save_invalidates_the_candidate_without_losing_either_edit() {
    let (root, mut store) = workspace();
    let path = root.path();
    let base = store.read_text("note.md").unwrap();
    let mut worker = ExternalObservation::default();
    fs::write(path.join("external.txt"), "external").unwrap();
    let candidate = std::thread::scope(|scope| {
        scope
            .spawn(|| worker.prepare(path))
            .join()
            .unwrap()
            .unwrap()
    });
    store.save("note.md", &base, "local").unwrap();
    let local = store.history().unwrap()[0].revision.clone();
    assert!(matches!(
        store.record_observation(candidate),
        Err(ContentError::Busy)
    ));
    assert_eq!(store.history().unwrap()[0].revision, local);
    observe(&mut worker, path, &mut store);
    let head = store.history().unwrap()[0].revision.clone();
    assert_eq!(store.read_revision("note.md", &head).unwrap(), b"local");
    assert_eq!(
        store.read_revision("external.txt", &head).unwrap(),
        b"external"
    );
}

#[test]
fn changing_a_pending_file_rejects_the_scan_and_retries_with_current_bytes() {
    let (root, mut store) = workspace();
    let path = root.path();
    let mut worker = ExternalObservation::default();
    fs::write(path.join("note.md"), "first").unwrap();
    let candidate = worker.prepare(path).unwrap();
    fs::write(path.join("note.md"), "second").unwrap();
    assert!(matches!(
        store.record_observation(candidate),
        Err(ContentError::Busy)
    ));
    assert_eq!(store.history().unwrap().len(), 1);
    assert!(observe(&mut worker, path, &mut store));
    let head = store.history().unwrap()[0].revision.clone();
    assert_eq!(store.read_revision("note.md", &head).unwrap(), b"second");
    fs::write(path.join(".gitattributes"), "*.md text\n").unwrap();
    fs::write(path.join("note.md"), b"raw\r\n").unwrap();
    git_storage::FAIL_REF_SYNC.set(Some(0));
    assert!(
        store
            .record_observation(worker.prepare(path).unwrap())
            .is_err()
    );
    assert!(!observe(&mut worker, path, &mut store));
    let head = store.history().unwrap()[0].revision.clone();
    assert_eq!(store.read_revision("note.md", &head).unwrap(), b"raw\r\n");
    assert_eq!(
        store.observations.durable_head.get().unwrap().to_string(),
        head
    );
}

#[test]
fn an_interrupted_move_is_sealed_even_when_the_files_have_not_changed() {
    let (root, mut store) = workspace();
    let mut worker = ExternalObservation::default();
    assert!(!observe(&mut worker, root.path(), &mut store));
    live_references::INTERRUPT.set(1);
    assert!(store.move_entry("note.md", "other.md").is_err());
    assert!(observe(&mut worker, root.path(), &mut store));
    let head = git_storage::file_head(&store.repo)
        .unwrap()
        .peel_to_commit()
        .unwrap();
    assert!(matches!(
        history_records::Envelope::read(&head).unwrap().fact,
        history_records::Fact::Interrupted
    ));
    assert_eq!(fs::read(root.path().join("note.md")).unwrap(), b"original");
    assert!(!root.path().join("other.md").exists());
}

#[cfg(unix)]
#[test]
fn pending_bytes_cannot_be_substituted_through_a_symlink() {
    let (root, mut store) = workspace();
    let mut worker = ExternalObservation::default();
    let path = root.path().join("note.md");
    fs::write(&path, "pending").unwrap();
    let candidate = worker.prepare(root.path()).unwrap();
    fs::remove_file(&path).unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    fs::write(outside.path(), "pending").unwrap();
    situate_host::unix_test_support::symlink(outside.path(), &path).unwrap();
    assert!(store.record_observation(candidate).is_err());
    assert_eq!(store.history().unwrap().len(), 1);
    assert!(observe(&mut worker, root.path(), &mut store));
    assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
}

// Windows can prevent renaming the workspace while its children are open.
#[cfg(unix)]
#[test]
fn replacing_the_workspace_even_with_the_same_history_invalidates_the_scan() {
    let (root, store) = workspace();
    let path = root.path();
    let mut worker = ExternalObservation::default();
    fs::write(path.join("note.md"), "old workspace").unwrap();
    let candidate = worker.prepare(path).unwrap();
    drop(store);
    let old = tempfile::tempdir().unwrap();
    fs::rename(path, old.path().join("previous")).unwrap();
    fs::create_dir(path).unwrap();
    fs::rename(old.path().join("previous/.situate"), path.join(".situate")).unwrap();
    fs::write(path.join("note.md"), "replacement").unwrap();
    let mut replacement =
        ContentStore::open_existing_history(path, &path.join(".situate")).unwrap();
    assert!(matches!(
        replacement.record_observation(candidate),
        Err(ContentError::Busy)
    ));
    assert!(observe(&mut worker, path, &mut replacement));
    let head = replacement.history().unwrap()[0].revision.clone();
    assert_eq!(
        replacement.read_revision("note.md", &head).unwrap(),
        b"replacement"
    );
}
