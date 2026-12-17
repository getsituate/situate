use super::*;
use crate::content::ContentStore;
use git2::{Oid, Repository};

const SOURCE: &str = ".situate/plugins/sample/.situate/history.git";

fn loose(repo: &Path, id: Oid) -> std::path::PathBuf {
    let name = id.to_string();
    repo.join("objects").join(&name[..2]).join(&name[2..])
}

fn shared(root: &Path, path: &Path) -> Oid {
    let repo = Repository::open_bare(path).unwrap();
    let id = repo.head().unwrap().target().unwrap();
    assert!(!repo.odb().unwrap().exists(id));
    let workspace = Repository::open_bare(root.join(".situate/history.git")).unwrap();
    assert_eq!(workspace.find_commit(id).unwrap().id(), id);
    assert!(!path.join("objects/info/alternates").exists());
    id
}

#[test]
fn first_plugin_creates_workspace_history_without_a_file_view() {
    let parent = temp();
    let location = crate::workspaces::create(parent.path(), "Garden").unwrap();
    let root = Path::new(&location.handle);
    let initial = source(root);
    let path = root.join(SOURCE);
    assert_eq!(shared(root, &path).to_string(), initial.revision);
    let next = edit_source(root, "After");
    assert_eq!(shared(root, &path).to_string(), next.revision);
    assert_eq!(
        sources::revision(root, ID, "SKILL.md", &initial.revision).unwrap(),
        b"Before\n"
    );
    assert_eq!(sources::head(root, ID).unwrap(), next);
    let capture = capture_portable(root).unwrap();
    assert_eq!(git::round_trip(&capture), capture);
}

#[test]
fn migration_preserves_pins_drafts_and_unpublished_objects_across_cleanup_retry() {
    let folder = workspace();
    let root = folder.path();
    let pinned = source(root);
    let state = root.join(".situate/plugins/sample/.runtime");
    fs::write(state.join(STATE), activation_record(&pinned)).unwrap();
    fs::write(
        state.join(format!("plugin-publication-{ATTEMPT}.json")),
        format!(r#"{{"status":"published","attempt":"{ATTEMPT}"}}"#),
    )
    .unwrap();
    let next = edit_source(root, "not active yet");
    drafts::create(root, DRAFT, ID).unwrap();
    drafts::write(root, DRAFT, "pending.js", "pending", None).unwrap();
    storage::write(root, ID, storage::Area::Data, "note.txt", "private", None).unwrap();
    let before = capture(root).unwrap();
    let path = root.join(SOURCE);
    let old = Repository::open_bare(&path).unwrap();
    let unreferenced = old.blob(b"unpublished object").unwrap();
    let retained = loose(&path, unreferenced);
    let encoded = fs::read(&retained).unwrap();
    drop(old);
    drop(ContentStore::open(root).unwrap());
    plugins::migrate_workspace_history(root).unwrap();
    assert!(!retained.exists());
    fs::create_dir_all(retained.parent().unwrap()).unwrap();
    fs::write(&retained, encoded).unwrap();
    plugins::migrate_workspace_history(root).unwrap();
    assert!(!retained.exists());
    let repo = Repository::open_bare(root.join(".situate/history.git")).unwrap();
    assert_eq!(
        repo.find_blob(unreferenced).unwrap().content(),
        b"unpublished object"
    );
    assert_eq!(shared(root, &path).to_string(), next.revision);
    shared(
        root,
        &root.join(format!(
            ".situate/plugins/sample/drafts/{DRAFT}/.situate/history.git"
        )),
    );
    shared(
        root,
        &root.join(".situate/plugins/sample/data/.situate/history.git"),
    );
    assert_eq!(capture(root).unwrap(), before);
    let stage = temp();
    let checkpoint = Repository::init_bare(stage.path()).unwrap();
    assert_eq!(
        write_checkpoint(root, &checkpoint).unwrap(),
        write_workspace_tree(&checkpoint, &capture_portable(root).unwrap()).unwrap()
    );
    assert_eq!(runtime::load(root, ID).unwrap().skills[0].text, "Before\n");
    assert_eq!(sources::head(root, ID).unwrap(), next);
    assert_eq!(drafts::inspect(root, DRAFT).unwrap().plugin_id, ID);
    assert_eq!(
        drafts::read(root, DRAFT, "pending.js").unwrap().text,
        "pending"
    );
    storage::write(root, ID, storage::Area::Data, "next.txt", "kept", None).unwrap();
    assert_eq!(
        storage::read(root, ID, storage::Area::Data, "note.txt")
            .unwrap()
            .text,
        "private"
    );
}

#[test]
fn offline_upgrade_and_reopen_keep_large_source_histories_out_of_transport_bundles() {
    use crate::workspace_history::{WorkspaceSnapshot, local_tip, migrate};
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;

    let folder = workspace();
    let root = folder.path();
    let marker = root.join(".situate");
    fs::write(
        marker.join("workspace.json"),
        include_bytes!("../../sync_portable_inventory/fixtures/identity.fixture"),
    )
    .unwrap();
    fs::write(
        marker.join("migrations.json"),
        include_bytes!("../../sync_portable_inventory/fixtures/migrations-2026.11.27.fixture"),
    )
    .unwrap();
    let pinned = source(root);
    let package = marker.join("plugins/sample");
    let state = package.join(".runtime");
    fs::write(state.join(STATE), activation_record(&pinned)).unwrap();
    fs::write(
        state.join(format!("plugin-publication-{ATTEMPT}.json")),
        format!(r#"{{"status":"published","attempt":"{ATTEMPT}"}}"#),
    )
    .unwrap();

    let mut store =
        ContentStore::open_with_history(&package.join("code"), &package.join(".situate")).unwrap();
    let mut text = vec![b'x'; 1024 * 1024];
    let mut retained = String::new();
    for index in 0..65 {
        text[..2].copy_from_slice(format!("{index:02}").as_bytes());
        fs::write(package.join("code/SKILL.md"), &text).unwrap();
        let revision = store.record_external_changes().unwrap();
        if index == 32 {
            retained = revision;
        }
        // Exceed the loose-file budget as well as the inflated closure budget.
        if index < 13 {
            let id = Oid::hash_object(git2::ObjectType::Blob, &text).unwrap();
            let mut raw = ZlibEncoder::new(Vec::new(), Compression::none());
            write!(raw, "blob {}\0", text.len()).unwrap();
            raw.write_all(&text).unwrap();
            let file = loose(&root.join(SOURCE), id);
            fs::remove_file(&file).unwrap();
            fs::write(file, raw.finish().unwrap()).unwrap();
        }
    }
    drop(store);
    let last = edit_source(root, "unpublished");
    assert_eq!(
        capture_portable(root).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    let lease =
        situate_migrations::prepare_with_history(root, sources::migrate_manifest_revision, migrate)
            .unwrap();
    let tip = shared(root, &root.join(SOURCE));
    assert_eq!(tip.to_string(), last.revision);
    drop(lease);

    let _lease =
        situate_migrations::prepare_with_history(root, sources::migrate_manifest_revision, |_| {
            panic!("already migrated")
        })
        .unwrap();
    let repo = Repository::open_bare(marker.join("history.git")).unwrap();
    let checkpoint = local_tip(&repo).unwrap().unwrap();
    let commit = repo.find_commit(checkpoint).unwrap();
    assert_eq!(commit.parent_id(0).unwrap(), tip);
    let private = temp();
    let store = ContentStore::open(root).unwrap();
    let snapshot = WorkspaceSnapshot::capture(root, "sender", private.path()).unwrap();
    assert_eq!(store.record_workspace(&snapshot).unwrap(), checkpoint);
    drop(store);
    assert_eq!(sources::head(root, ID).unwrap(), last);
    assert_eq!(runtime::load(root, ID).unwrap().skills[0].text, "Before\n");
    assert_eq!(
        fs::read(state.join(STATE)).unwrap(),
        activation_record(&pinned)
    );
    text[..2].copy_from_slice(b"32");
    assert_eq!(
        sources::revision(root, ID, "SKILL.md", &retained).unwrap(),
        text
    );
    let tree = commit
        .tree()
        .unwrap()
        .get_path(Path::new(".situate/plugins"))
        .unwrap()
        .id();
    assert_eq!(
        read_workspace_tree(&repo, tree, &[tip]).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(local_tip(&repo).unwrap(), Some(checkpoint));

    // The local selector can move to another branch of the same installation.
    let mirror = Repository::open_bare(root.join(SOURCE)).unwrap();
    plugins::bind_source_history(&mirror, &root.join(SOURCE)).unwrap();
    mirror
        .reference(
            "refs/heads/main",
            Oid::from_str(&pinned.revision).unwrap(),
            true,
            "",
        )
        .unwrap();
    assert_eq!(
        sources::revision(root, ID, "SKILL.md", &retained).unwrap(),
        text
    );
    assert_eq!(sources::head(root, ID).unwrap(), pinned);
}

#[test]
fn incomplete_local_history_cannot_borrow_a_workspace_object_before_binding() {
    let folder = workspace();
    let root = folder.path();
    let first = source(root);
    let last = edit_source(root, "pending");
    drop(ContentStore::open(root).unwrap());
    let path = root.join(SOURCE);
    let id = Oid::from_str(&first.revision).unwrap();
    let original = loose(&path, id);
    let copy = loose(&root.join(".situate/history.git"), id);
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::rename(&original, &copy).unwrap();
    assert!(plugins::migrate_workspace_history(root).is_err());
    assert!(!path.join("workspace-objects").exists());
    assert!(loose(&path, Oid::from_str(&last.revision).unwrap()).is_file());
    fs::copy(&copy, &original).unwrap();
    plugins::migrate_workspace_history(root).unwrap();
    assert_eq!(sources::head(root, ID).unwrap(), last);
    fs::remove_file(copy).unwrap();
    let private = temp();
    let stage = Repository::init_bare(private.path()).unwrap();
    assert!(write_checkpoint(root, &stage).is_err());
}

#[test]
fn corrupt_existing_workspace_object_does_not_consume_the_package_copy() {
    let folder = workspace();
    let root = folder.path();
    let head = source(root);
    drop(ContentStore::open(root).unwrap());
    let id = Oid::from_str(&head.revision).unwrap();
    let original = loose(&root.join(SOURCE), id);
    let data = fs::read(&original).unwrap();
    let damaged = loose(&root.join(".situate/history.git"), id);
    fs::create_dir_all(damaged.parent().unwrap()).unwrap();
    fs::write(&damaged, b"broken").unwrap();
    assert!(plugins::migrate_workspace_history(root).is_err());
    assert_eq!(fs::read(&original).unwrap(), data);
    assert_eq!(sources::head(root, ID).unwrap(), head);
    fs::remove_file(damaged).unwrap();
    plugins::migrate_workspace_history(root).unwrap();
    assert_eq!(shared(root, &root.join(SOURCE)), id);
}

#[test]
fn missing_incoming_object_cannot_be_filled_from_a_workspace_copy() {
    let sender = workspace();
    let head = source(sender.path());
    let bytes = capture_portable(sender.path()).unwrap();
    let folder = workspace();
    let root = folder.path();
    drop(ContentStore::open(root).unwrap());
    let repo = Repository::open_bare(root.join(".situate/history.git")).unwrap();
    write_workspace_tree(&repo, &bytes).unwrap();
    let before = capture_portable(root).unwrap();
    let private = temp();
    let staged = reconstruct(&bytes, private.path()).unwrap();
    let change = staged.plan_portable_change(root, &before).unwrap().unwrap();
    let id = Oid::from_str(&head.revision).unwrap();
    fs::remove_file(loose(
        &staged.path().join("plugins/sample/.situate/history.git"),
        id,
    ))
    .unwrap();
    assert!(change.install(root).is_err());
    assert_eq!(capture_portable(root).unwrap(), before);
    let retry = reconstruct(&bytes, private.path()).unwrap();
    retry
        .plan_portable_change(root, &before)
        .unwrap()
        .unwrap()
        .install(root)
        .unwrap();
    assert_eq!(shared(root, &root.join(SOURCE)), id);
    assert_eq!(sources::head(root, ID).unwrap(), head);
}
