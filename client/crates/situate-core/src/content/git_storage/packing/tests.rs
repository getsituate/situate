use super::*;
use std::{fs, path::PathBuf};

impl PreparedHistoryPack {
    fn install(mut self, root: &Path, store: &mut ContentStore) -> Result<()> {
        while !self.install_step(root, store)? {}
        Ok(())
    }
}

struct Workspace {
    packing: HistoryPacking,
    root: PathBuf,
    objects: PathBuf,
    _dir: tempfile::TempDir,
    data: tempfile::TempDir,
}

impl Workspace {
    fn new(count: usize) -> (Self, ContentStore) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let marker = root.join(".situate");
        fs::create_dir(&marker).unwrap();
        fs::write(root.join("note.md"), "first").unwrap();
        let store = ContentStore::open(&root).unwrap();
        for i in 0..count {
            store
                .repo
                .blob(format!("unreferenced {i}").as_bytes())
                .unwrap();
        }
        (
            Self {
                packing: store.history_packing(),
                root,
                objects: marker.join("history.git/objects"),
                _dir: dir,
                data: tempfile::tempdir().unwrap(),
            },
            store,
        )
    }

    fn loose(&self, id: Oid) -> PathBuf {
        let id = id.to_string();
        self.objects.join(&id[..2]).join(&id[2..])
    }

    fn prepare(&self) -> Result<Option<PreparedHistoryPack>> {
        self.packing.prepare(&self.root, self.data.path())
    }

    fn batch(&self) -> PreparedHistoryPack {
        self.prepare().unwrap().unwrap()
    }
}

#[test]
fn live_writer_reader_and_alternate_keep_every_object_across_install_and_reopen() {
    let (ws, mut store) = Workspace::new(MIN_LOOSE);
    let root = &ws.root;
    let git = store.repo.path().to_owned();
    let reader = Repository::open_bare(&git).unwrap();
    let db = reader.odb().unwrap();
    let alternate = Odb::new().unwrap();
    alternate
        .add_disk_alternate(ws.objects.to_str().unwrap())
        .unwrap();
    let mut before = BTreeMap::new();
    let source = store.repo.odb().unwrap();
    source
        .foreach(|id| {
            let raw = source.read(*id).unwrap();
            before.insert(*id, (raw.kind(), raw.data().to_owned()));
            true
        })
        .unwrap();
    drop(source);
    let head = fs::read(git.join("refs/heads/main")).unwrap();
    let config = fs::read(git.join("config")).unwrap();
    let inventory = GitHistoryReader::open(root).unwrap();
    let mut basis = GitHistoryBasis::default();
    let select = |basis: &mut GitHistoryBasis| {
        inventory
            .select_git_history_with_basis(ws.data.path(), basis)
            .unwrap()
    };
    let old = select(&mut basis);
    let batch = ws.batch();
    assert!(db.exists(old.roots().active));
    assert!(alternate.exists(old.roots().active));
    batch.install(root, &mut store).unwrap();
    assert_eq!(fs::read(git.join("refs/heads/main")).unwrap(), head);
    assert_eq!(fs::read(git.join("config")).unwrap(), config);
    assert!(!git.join("index").exists());
    assert!(!inventory.git_selection_is_current(&old).unwrap());
    let new = select(&mut basis);
    assert_eq!(old.roots(), new.roots());
    assert!(inventory.git_selection_is_current(&new).unwrap());
    assert!(ws.prepare().unwrap().is_none());
    for (id, (kind, data)) in &before {
        assert!(!ws.loose(*id).exists());
        assert_eq!(db.read_header(*id).unwrap(), (data.len(), *kind));
        assert_eq!(db.read(*id).unwrap().data(), data);
        assert_eq!(alternate.read(*id).unwrap().data(), data);
    }
    let initial = old.roots().active;
    drop(store);
    let mut store = ContentStore::open(root).unwrap();
    for (id, (_, data)) in before {
        assert_eq!(store.repo.odb().unwrap().read(id).unwrap().data(), data);
    }
    for text in ["second", "first"] {
        fs::write(root.join("note.md"), text).unwrap();
        store.record_external_changes().unwrap();
    }
    assert_eq!(
        store
            .read_revision("note.md", &initial.to_string())
            .unwrap(),
        b"first"
    );
    assert_eq!(store.history().unwrap().len(), 3);
}

#[test]
fn packed_checkpoints_keep_plugin_revisions_and_conversations() {
    use crate::{
        ai_storage::Storage, plugins::sources, sync_portable_conversations as chats,
        workspace_history::WorkspaceSnapshot,
    };
    let (ws, mut store) = Workspace::new(MIN_LOOSE);
    let root = &ws.root;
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
    sources::create(root, "sample").unwrap();
    sources::write(root, "sample", "plugin.json", r#"{"description":"Garden","id":"sample","schemaVersion":3,"name":"Sample","skills":["SKILL.md"]}"#, None).unwrap();
    sources::write(root, "sample", "SKILL.md", "Before", None).unwrap();
    let plugin = sources::head(root, "sample").unwrap().revision;
    let storage = Storage::open(root, "sender").unwrap();
    storage.create_conversation("garden", "Seeds").unwrap();
    let mut expected = Vec::new();
    chats::capture_stream(&storage, &mut expected, 65536).unwrap();
    let capture = || WorkspaceSnapshot::capture(root, "sender", ws.data.path()).unwrap();
    let tip = store.record_workspace(&capture()).unwrap();
    let head = fs::read(store.repo.path().join("refs/situate/files")).unwrap();
    ws.batch().install(root, &mut store).unwrap();
    assert!(!ws.loose(tip).exists());
    assert!(!ws.loose(Oid::from_str(&plugin).unwrap()).exists());
    drop(store);
    let store = ContentStore::open(root).unwrap();
    assert_eq!(
        fs::read(store.repo.path().join("refs/situate/files")).unwrap(),
        head
    );
    assert_eq!(
        sources::revision(root, "sample", "SKILL.md", &plugin).unwrap(),
        b"Before"
    );
    let tree = store.repo.find_commit(tip).unwrap().tree().unwrap();
    let chat = tree
        .get_path(Path::new(".situate/conversations"))
        .unwrap()
        .id();
    let mut actual = Vec::new();
    chats::read_git_tree(&store.repo, chat, &mut actual, 65536).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(store.record_workspace(&capture()).unwrap(), tip);
}

#[test]
fn bounded_passes_preserve_existing_packs_and_skip_large_objects() {
    let (ws, mut store) = Workspace::new(BATCH + MIN_LOOSE);
    let large = store.repo.blob(&vec![42; SMALL * 10]).unwrap();
    let first = ws.batch();
    assert!(first.loose.len() <= BATCH);
    let pack = ws.objects.join("pack").join(&first.pack.name);
    let bytes = first.pack.bytes.clone();
    first.install(&ws.root, &mut store).unwrap();
    let identity = same_file::Handle::from_path(&pack).unwrap();
    ws.batch().install(&ws.root, &mut store).unwrap();
    assert!(ws.prepare().unwrap().is_none());
    assert_eq!(same_file::Handle::from_path(&pack).unwrap(), identity);
    assert_eq!(fs::read(pack).unwrap(), bytes);
    assert!(ws.loose(large).exists());
    assert_eq!(
        store.repo.find_blob(large).unwrap().content().len(),
        SMALL * 10
    );
}

#[test]
fn interrupted_publication_reuses_only_an_identical_pair() {
    let (mut ws, mut store) = Workspace::new(MIN_LOOSE);
    let batch = ws.batch();
    let dir = child_dir(&child_dir(&store.history_dir, "objects").unwrap(), "pack").unwrap();
    let mut flush = durable_storage::SyncBatch::default();
    batch.pack.publish(&dir, &mut flush).unwrap();
    flush.finish().unwrap();
    let pack_path = ws.objects.join("pack").join(&batch.pack.name);
    let identity = same_file::Handle::from_path(&pack_path).unwrap();
    let index = ws.objects.join("pack").join(&batch.index.name);
    let ids = batch.loose.keys().copied().collect::<Vec<_>>();
    fs::write(&index, b"corrupt").unwrap();
    assert!(ws.batch().install(&ws.root, &mut store).is_err());
    assert_eq!(fs::read(&index).unwrap(), b"corrupt");
    assert!(ids.iter().all(|id| ws.loose(*id).exists()));
    fs::remove_file(index).unwrap();
    drop(store);
    let mut store = ContentStore::open(&ws.root).unwrap();
    assert!(!ws.packing.is_open());
    assert!(batch.install(&ws.root, &mut store).is_err());
    ws.packing = store.history_packing();
    ws.batch().install(&ws.root, &mut store).unwrap();
    assert_eq!(same_file::Handle::from_path(pack_path).unwrap(), identity);
    assert!(ids.iter().all(|id| !ws.loose(*id).exists()));
}

#[cfg(target_vendor = "apple")]
#[test]
fn failed_durability_barrier_leaves_all_originals_until_retry() {
    let (ws, mut store) = Workspace::new(MIN_LOOSE);
    let batch = ws.batch();
    let ids = batch.loose.keys().copied().collect::<Vec<_>>();
    let recording = durable_storage::testing::start();
    recording.fail_after(0);
    assert!(batch.install(&ws.root, &mut store).is_err());
    assert!(ids.iter().all(|id| ws.loose(*id).exists()));
    drop(recording);
    ws.batch().install(&ws.root, &mut store).unwrap();
    assert!(ids.iter().all(|id| !ws.loose(*id).exists()));
}

#[test]
fn corruption_between_publication_and_cleanup_preserves_every_original() {
    let (ws, mut store) = Workspace::new(MIN_LOOSE);
    let mut batch = ws.batch();
    assert!(!batch.install_step(&ws.root, &mut store).unwrap());
    let path = ws.objects.join("pack").join(&batch.pack.name);
    let mut broken = batch.pack.bytes.clone();
    broken[12] ^= 1;
    fs::write(&path, &broken).unwrap();
    assert!(batch.install_step(&ws.root, &mut store).is_err());
    assert!(ws.batch().install(&ws.root, &mut store).is_err());
    assert_eq!(fs::read(path).unwrap(), broken);
    for (id, loose) in batch.loose {
        assert_eq!(fs::read(ws.loose(id)).unwrap(), loose.compressed);
    }
}

#[test]
fn a_save_between_cleanup_steps_stops_retirement_and_reopens_with_both_versions() {
    let (ws, mut store) = Workspace::new(MIN_LOOSE);
    let first = store.history().unwrap()[0].revision.clone();
    let mut batch = ws.batch();
    let ids = batch.loose.keys().copied().collect::<Vec<_>>();
    assert!(!batch.install_step(&ws.root, &mut store).unwrap());
    assert!(ids.iter().all(|id| ws.loose(*id).exists()));
    assert!(!batch.install_step(&ws.root, &mut store).unwrap());
    let retired = || ids.iter().filter(|id| !ws.loose(**id).exists()).count();
    assert_eq!(retired(), RETIRE_PER_LEASE);
    let base = store.read_text("note.md").unwrap();
    assert!(matches!(
        store.save("note.md", &base, "second").unwrap(),
        SaveOutcome::Saved { .. }
    ));
    assert!(batch.install_step(&ws.root, &mut store).is_err());
    assert_eq!(retired(), RETIRE_PER_LEASE);
    drop(store);
    let store = ContentStore::open(&ws.root).unwrap();
    assert_eq!(store.read_revision("note.md", &first).unwrap(), b"first");
    assert_eq!(store.read_text("note.md").unwrap().text, "second");
    for id in ids {
        assert!(store.repo.odb().unwrap().read(id).is_ok());
    }
}

#[test]
fn changed_head_and_replaced_object_directory_reject_prepared_work() {
    let (ws, mut store) = Workspace::new(MIN_LOOSE);
    let batch = ws.batch();
    fs::write(ws.root.join("note.md"), "later").unwrap();
    let revision = store.record_external_changes().unwrap();
    assert!(batch.install(&ws.root, &mut store).is_err());
    assert_eq!(store.history().unwrap()[0].revision, revision);
    let batch = ws.batch();
    fs::rename(ws.objects.join("pack"), ws.objects.join("old-pack")).unwrap();
    fs::create_dir(ws.objects.join("pack")).unwrap();
    assert!(batch.install(&ws.root, &mut store).is_err());
    assert_eq!(fs::read_dir(ws.objects.join("pack")).unwrap().count(), 0);
}

#[test]
fn replaced_or_corrupt_loose_file_is_never_unlinked_or_borrowed_from_cache() {
    let (ws, mut store) = Workspace::new(MIN_LOOSE);
    let batch = ws.batch();
    let id = *batch.loose.keys().next().unwrap();
    let path = ws.loose(id);
    let old = fs::read(&path).unwrap();
    fs::rename(&path, ws.data.path().join("original")).unwrap();
    fs::write(&path, &old).unwrap();
    assert!(batch.install(&ws.root, &mut store).is_err());
    assert_eq!(fs::read(&path).unwrap(), old);
    let other = store.repo.blob(b"different content").unwrap();
    fs::write(&path, fs::read(ws.loose(other)).unwrap()).unwrap();
    assert!(ws.prepare().is_err());
    fs::write(&path, b"broken").unwrap();
    assert!(ws.prepare().is_err());
    assert_eq!(fs::read(path).unwrap(), b"broken");
}

#[test]
fn swapped_loose_symlink_and_alternate_never_supply_input() {
    let (ws, mut store) = Workspace::new(MIN_LOOSE);
    let batch = ws.batch();
    let path = ws.loose(*batch.loose.keys().next().unwrap());
    let external = ws.data.path().join("outside");
    fs::rename(&path, &external).unwrap();
    let bytes = fs::read(&external).unwrap();
    situate_host::unix_test_support::symlink(&external, &path).unwrap();
    assert!(batch.install(&ws.root, &mut store).is_err());
    assert!(path.is_symlink());
    assert_eq!(fs::read(&external).unwrap(), bytes);
    assert!(ws.prepare().is_err());
    fs::remove_file(&path).unwrap();
    fs::rename(external, path).unwrap();
    fs::write(ws.objects.join("info/alternates"), "outside\n").unwrap();
    assert!(ws.prepare().is_err());
}
