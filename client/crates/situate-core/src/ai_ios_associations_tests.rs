use super::*;
use std::{fs, path::PathBuf};

const CONTAINERS: &str = "Containers/Data/Application";
const OLD: &str = "e70f6b3b-c3ef-414d-965c-c0aa2d9d2d2e";
const CURRENT: &str = "f00bdd0e-5cd9-4c28-9a7f-d3547aa021a2";
const NEXT: &str = "da6a81b2-dbb3-4c23-8fee-7f6d929bddf2";
const WORKSPACE: &str = "Projects/Example";

fn documents(container: &Path) -> PathBuf {
    container.join("Documents")
}

fn device(container: &Path) -> PathBuf {
    container.join("Library/Application Support/provider-credentials")
}

fn prepare(container: &Path) {
    fs::create_dir_all(documents(container).join(WORKSPACE).join(".situate")).unwrap();
    fs::create_dir_all(device(container)).unwrap();
}

fn ios(container: &Path, workspace: &str) -> Result<Storage, String> {
    let root = documents(container);
    Storage::open(&root.join(workspace), &format!("ios-documents:{workspace}"))?
        .with_ios_device_store(&device(container), &root)
}

#[test]
fn setup_move_rejects_a_legacy_destination_before_migrating_its_connection() {
    let temp = tempfile::tempdir().unwrap();
    let container = temp
        .path()
        .canonicalize()
        .unwrap()
        .join(CONTAINERS)
        .join(CURRENT);
    prepare(&container);
    let target = documents(&container).join("Archive");
    fs::create_dir_all(target.join(".situate")).unwrap();
    let old = open(&target, &device(&container));
    old.workspace_identity().unwrap();
    drop(old);
    fs::rename(&target, documents(&container).join("Prior")).unwrap();
    let source = ios(&container, WORKSPACE).unwrap();
    assert!(
        matches!(source.setup_binding(source.association_location(), Path::new("ios-documents/Archive")), Err(key) if key == "native.workspace.move.assigned")
    );
    assert!(source.connection_manifest().unwrap().is_none());
}

#[test]
fn oauth_connection_and_preferences_survive_container_relocation_and_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let containers = temp.path().canonicalize().unwrap().join(CONTAINERS);
    let (old, current, next) = (
        containers.join(OLD),
        containers.join(CURRENT),
        containers.join(NEXT),
    );
    prepare(&old);
    let keys = Keys::default();
    let old_storage = open(&documents(&old).join(WORKSPACE), &device(&old));
    let connection = id();
    let config = serde_json::json!({"provider":"openai", "auth":"oauth", "connectionId":connection, "endpoint":null});
    let payload = serde_json::to_vec(&serde_json::json!({
        "config": config, "key": "",
        "oauth": {"access":"fixture-access", "refresh":"fixture-refresh", "expires":4_102_444_800_000_u64,
                  "clientId":"fixture-client", "subject":"fixture-subject", "scopes":["fixture-scope"]},
    })).unwrap();
    old_storage
        .save_connection(&keys, &connection, config, &payload, false)
        .unwrap();
    old_storage
        .save_connection_settings(&connection, b"workspace model")
        .unwrap();
    old_storage
        .save_conversation_preferences("chat", b"chat model")
        .unwrap();
    let legacy = old_storage.connection_manifest().unwrap().unwrap();
    let manifest = fs::read(manifest_path(&old_storage)).unwrap();
    let secret = Storage::secret_name(&legacy, &legacy.connections[0]);
    let ciphertext = fs::read(device(&old).join(&secret)).unwrap();
    let keys_before = keys.values.borrow().clone();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(device(&old).join("associations.json")).unwrap())
            .unwrap(),
        serde_json::json!({"version":1,"locations":{legacy.workspace_id.clone():documents(&old).join(WORKSPACE)}}),
    );
    drop(old_storage);

    fs::rename(old, &current).unwrap();
    for container in [&current, &next] {
        if container == &next {
            fs::rename(&current, &next).unwrap();
        }
        let storage = ios(container, WORKSPACE).unwrap();
        let reopened = storage.connection_manifest().unwrap().unwrap();
        assert_eq!(reopened.workspace_id, legacy.workspace_id);
        assert_eq!(
            storage.selected_connection().unwrap().unwrap().id,
            connection
        );
        assert_eq!(
            &*storage
                .load_connection(&keys, &connection)
                .unwrap()
                .unwrap(),
            &payload
        );
        assert_eq!(
            storage
                .read_connection_settings(&connection)
                .unwrap()
                .unwrap(),
            b"workspace model"
        );
        assert_eq!(
            storage
                .read_conversation_preferences("chat")
                .unwrap()
                .unwrap(),
            b"chat model"
        );
        assert_eq!(fs::read(manifest_path(&storage)).unwrap(), manifest);
        assert_eq!(
            fs::read(device(container).join(&secret)).unwrap(),
            ciphertext
        );
        assert_eq!(*keys.values.borrow(), keys_before);
        assert_eq!(
            serde_json::from_slice::<Value>(
                &fs::read(device(container).join("associations.json")).unwrap()
            )
            .unwrap(),
            serde_json::json!({"version":2,"locations":{
                legacy.workspace_id.clone(): Path::new("ios-documents").join("Projects").join("Example")
            }}),
        );
    }
}

#[test]
fn existing_connection_at_current_path_wins_without_merging_older_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let containers = temp.path().canonicalize().unwrap().join(CONTAINERS);
    let (old, current) = (containers.join(OLD), containers.join(CURRENT));
    prepare(&old);
    let keys = Keys::default();
    let first = id();
    save(
        &open(&documents(&old).join(WORKSPACE), &device(&old)),
        &keys,
        &first,
        None,
        "old",
        false,
    );
    fs::rename(&old, &current).unwrap();
    let legacy = open(&documents(&current).join(WORKSPACE), &device(&current));
    let added = id();
    save(&legacy, &keys, &added, None, "new", false);
    let bindings_before = legacy.bindings().unwrap().locations;
    let workspace_id = legacy.connection_manifest().unwrap().unwrap().workspace_id;
    drop(legacy);

    let migrated = ios(&current, WORKSPACE).unwrap();
    let manifest = migrated.connection_manifest().unwrap().unwrap();
    assert_eq!(manifest.selected.as_deref(), Some(added.as_str()));
    assert_eq!(manifest.connections.len(), 1);
    let mut expected = bindings_before;
    expected.insert(workspace_id, Path::new("ios-documents").join(WORKSPACE));
    assert_eq!(migrated.bindings().unwrap().locations, expected);
}

#[cfg(target_os = "macos")]
fn var_alias(path: &Path) -> PathBuf {
    Path::new("/").join(path.strip_prefix("/private").unwrap())
}

#[cfg(target_os = "macos")]
#[test]
fn ios_container_aliases_share_an_association_but_do_not_adopt_sibling_workspaces() {
    let temp = tempfile::tempdir_in("/private/var/tmp").unwrap();
    let containers = temp.path().join(CONTAINERS);
    let (old, current) = (containers.join(OLD), containers.join(CURRENT));
    prepare(&old);
    let keys = Keys::default();
    let stored = open(&documents(&old).join(WORKSPACE), &device(&old));
    let connection = id();
    save(&stored, &keys, &connection, None, "saved", false);
    drop(stored);
    fs::rename(old, &current).unwrap();

    let elsewhere = current.join("Documents-copy").join(WORKSPACE);
    fs::create_dir_all(elsewhere.join(".situate")).unwrap();
    assert_eq!(
        Storage::open(&elsewhere, "outside")
            .unwrap()
            .with_ios_device_store(&device(&current), &var_alias(&documents(&current)))
            .err()
            .as_deref(),
        Some(ASSOCIATION_REQUIRED)
    );
    let storage = Storage::open(&documents(&current).join(WORKSPACE), "inside")
        .unwrap()
        .with_ios_device_store(&device(&current), &var_alias(&documents(&current)))
        .unwrap();
    assert_eq!(
        storage.selected_connection().unwrap().unwrap().id,
        connection
    );
    assert!(
        storage
            .load_connection(&keys, &connection)
            .unwrap()
            .is_some()
    );
}

#[cfg(target_os = "macos")]
#[test]
fn ambiguous_aliases_in_the_current_container_are_left_unbound() {
    let temp = tempfile::tempdir_in("/private/var/tmp").unwrap();
    let current = temp.path().join(CONTAINERS).join(CURRENT);
    prepare(&current);
    let workspace = documents(&current).join(WORKSPACE);
    let legacy = serde_json::json!({"version":1,"locations":{
        id(): &workspace,
        id(): var_alias(&workspace),
    }})
    .to_string();
    let path = device(&current).join("associations.json");
    fs::write(&path, &legacy).unwrap();

    let storage = ios(&current, WORKSPACE).unwrap();
    assert!(storage.connection_manifest().unwrap().is_none());
    assert_eq!(fs::read_to_string(path).unwrap(), legacy);
}

#[test]
fn a_new_connection_does_not_replace_ambiguous_legacy_associations() {
    let temp = tempfile::tempdir().unwrap();
    let containers = temp.path().canonicalize().unwrap().join(CONTAINERS);
    let (old, current) = (containers.join(OLD), containers.join(CURRENT));
    prepare(&old);
    let keys = Keys::default();
    let stored = open(&documents(&old).join(WORKSPACE), &device(&old));
    let original = id();
    save(&stored, &keys, &original, None, "original sign-in", false);
    let manifest = stored.connection_manifest().unwrap().unwrap();
    let secret = Storage::secret_name(&manifest, &manifest.connections[0]);
    let ciphertext = fs::read(device(&old).join(&secret)).unwrap();
    let mut bindings = stored.bindings().unwrap();
    for container in [NEXT, "cfbee5b8-2190-4b37-a0bf-c427b7fda815"] {
        let empty = id();
        bindings.locations.insert(
            empty.clone(),
            documents(&containers.join(container)).join(WORKSPACE),
        );
        fs::write(
            device(&old).join(format!("{empty}-{MANIFEST}")),
            serde_json::to_vec(&Manifest {
                version: 1,
                workspace_id: empty,
                selected: None,
                connections: vec![],
            })
            .unwrap(),
        )
        .unwrap();
    }
    stored.save_bindings(bindings).unwrap();
    let legacy = fs::read_to_string(device(&old).join("associations.json")).unwrap();
    drop(stored);
    fs::rename(old, &current).unwrap();
    let path = device(&current).join("associations.json");

    let storage = ios(&current, WORKSPACE).unwrap();
    assert!(storage.connection_manifest().unwrap().is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), legacy);
    let connection = id();
    save(
        &storage,
        &keys,
        &connection,
        None,
        "explicit new sign-in",
        false,
    );
    let reopened = ios(&current, WORKSPACE).unwrap();
    assert_eq!(
        reopened.selected_connection().unwrap().unwrap().id,
        connection
    );
    let mut retained = reopened.bindings().unwrap().locations;
    retained.remove(
        &reopened
            .connection_manifest()
            .unwrap()
            .unwrap()
            .workspace_id,
    );
    assert_eq!(
        retained,
        serde_json::from_str::<Binding>(&legacy).unwrap().locations
    );
    assert_eq!(fs::read(device(&current).join(secret)).unwrap(), ciphertext);
}

#[test]
fn unmatched_paths_neither_adopt_nor_modify_legacy_associations() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let containers = root.join(CONTAINERS);
    let current = containers.join(CURRENT);
    prepare(&current);
    let path = device(&current).join("associations.json");
    let legacy = serde_json::json!({"version":1,"locations":{
        id(): documents(&containers.join(OLD)).join("Copy/Example"),
        id(): documents(&root.join("Other").join(CONTAINERS).join(OLD)).join(WORKSPACE),
        id(): documents(&containers.join("other-app")).join(WORKSPACE),
    }})
    .to_string();
    fs::write(&path, &legacy).unwrap();

    assert!(
        ios(&current, WORKSPACE)
            .unwrap()
            .connection_manifest()
            .unwrap()
            .is_none()
    );
    assert_eq!(fs::read_to_string(path).unwrap(), legacy);
}

#[test]
fn interrupted_migration_retries_from_the_intact_registry() {
    let temp = tempfile::tempdir().unwrap();
    let containers = temp.path().canonicalize().unwrap().join(CONTAINERS);
    let (old, current) = (containers.join(OLD), containers.join(CURRENT));
    prepare(&old);
    let keys = Keys::default();
    let connection = id();
    save(
        &open(&documents(&old).join(WORKSPACE), &device(&old)),
        &keys,
        &connection,
        None,
        "saved",
        false,
    );
    fs::rename(&old, &current).unwrap();
    let device_dir = device(&current);
    let path = device_dir.join("associations.json");
    let legacy = fs::read(&path).unwrap();
    fs::write(
        device_dir.join(format!("associations.json-{}.tmp", id())),
        b"incomplete",
    )
    .unwrap();
    let legacy_storage = open(&documents(&current).join(WORKSPACE), &device_dir);
    let lock = legacy_storage
        .device()
        .unwrap()
        .lock_named("associations.lock")
        .unwrap();

    assert_eq!(
        ios(&current, WORKSPACE).err().as_deref(),
        Some("native.ai.storage.busy")
    );
    assert_eq!(fs::read(&path).unwrap(), legacy);
    drop(lock);
    let start = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                start.wait();
                assert_eq!(
                    ios(&current, WORKSPACE)
                        .unwrap()
                        .selected_connection()
                        .unwrap()
                        .unwrap()
                        .id,
                    connection
                );
            });
        }
    });
    let migrated = fs::read(&path).unwrap();
    assert_eq!(
        ios(&current, WORKSPACE)
            .unwrap()
            .selected_connection()
            .unwrap()
            .unwrap()
            .id,
        connection
    );
    assert_eq!(fs::read(path).unwrap(), migrated);
}
