use super::*;
#[path = "ai_connections_failure_tests.rs"]
mod failures;
#[path = "ai_ios_associations_tests.rs"]
mod ios_associations;
use std::cell::{Cell, RefCell};

thread_local! { pub(super) static FAIL_MANIFEST: Cell<bool> = const { Cell::new(false) }; }
fn catalog_path(storage: &Storage, id: &str) -> std::path::PathBuf {
    let workspace = storage.workspace_identity().unwrap();
    storage
        .device()
        .unwrap()
        .location
        .join(format!("catalog-v1-{workspace}-{id}"))
}

#[test]
fn catalog_survives_reopen_renewal_and_rename_without_exposing_its_key() {
    let ws = workspace();
    let device = tempfile::tempdir().unwrap();
    let keys = Keys::default();
    let storage = open(ws.path(), device.path());
    let account = id();
    let key = CatalogKey::new().unwrap();
    let encoded = serde_json::to_value(&key).unwrap();
    assert_eq!(encoded.as_str().unwrap().len(), 43);
    assert!(serde_json::from_str::<CatalogKey>(r#""short""#).is_err());
    let config = config(&account, None);
    let mut secret = serde_json::json!({"config":config,"catalogKey":encoded,"key":"initial"});
    storage
        .save_connection(
            &keys,
            &account,
            config,
            &serde_json::to_vec(&secret).unwrap(),
            false,
        )
        .unwrap();
    let reads = keys.gets.get();
    let data = b"private catalog observation";
    storage
        .save_connection_catalog(&account, &key, data)
        .unwrap();
    assert!(
        storage
            .load_connection_catalog(&account, &CatalogKey::new().unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        *storage
            .load_connection_catalog(&account, &key)
            .unwrap()
            .unwrap(),
        data
    );
    assert_eq!(keys.gets.get(), reads);
    for entry in std::fs::read_dir(device.path()).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes.windows(data.len()).any(|w| w == data));
        assert!(!String::from_utf8_lossy(&bytes).contains(encoded.as_str().unwrap()));
    }
    let manifest = storage.connection_manifest().unwrap().unwrap();
    secret["key"] = "renewed".into();
    storage
        .refresh_connection(
            &keys,
            &manifest,
            &manifest.connections[0],
            &serde_json::to_vec(&secret).unwrap(),
        )
        .unwrap();
    storage.rename_connection(&keys, &account, "Work").unwrap();
    let reopened = open(ws.path(), device.path());
    let saved: Value =
        serde_json::from_slice(&reopened.load_connection(&keys, &account).unwrap().unwrap())
            .unwrap();
    let restored = serde_json::from_value(saved["catalogKey"].clone()).unwrap();
    assert_eq!(
        *reopened
            .load_connection_catalog(&account, &restored)
            .unwrap()
            .unwrap(),
        data
    );
    reopened.forget_connection(&keys, &account).unwrap();
    assert!(
        reopened
            .load_connection_catalog(&account, &key)
            .unwrap()
            .is_none()
    );
}

#[test]
fn reconnect_misses_the_previous_catalog_and_replaces_it_after_publication() {
    let ws = workspace();
    let device = tempfile::tempdir().unwrap();
    let keys = Keys::default();
    let storage = open(ws.path(), device.path());
    let account = id();
    let old = CatalogKey::new().unwrap();
    let new = CatalogKey::new().unwrap();
    let _lease = storage.lock_credentials().unwrap();
    save(&storage, &keys, &account, None, "legacy", false);
    storage
        .save_connection_catalog(&account, &old, b"original")
        .unwrap();
    let config = config(&account, None);
    let publish = |key: &CatalogKey| {
        let secret = serde_json::json!({"config":config,"catalogKey":key});
        storage
            .save_connection(
                &keys,
                &account,
                config.clone(),
                &serde_json::to_vec(&secret).unwrap(),
                true,
            )
            .unwrap();
    };
    publish(&old);
    assert_eq!(
        *storage
            .load_connection_catalog(&account, &old)
            .unwrap()
            .unwrap(),
        b"original"
    );
    publish(&new);
    assert!(
        storage
            .load_connection_catalog(&account, &new)
            .unwrap()
            .is_none()
    );
    storage
        .save_connection_catalog(&account, &new, b"replacement")
        .unwrap();
    assert!(
        storage
            .load_connection_catalog(&account, &old)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        *storage
            .load_connection_catalog(&account, &new)
            .unwrap()
            .unwrap(),
        b"replacement"
    );
    storage.remove_connection(&keys, Some(&account)).unwrap();
    assert!(!catalog_path(&storage, &account).exists());
    assert!(storage.load_connection_catalog(&account, &new).is_err());
}

#[test]
fn inaccessible_catalog_cleanup_does_not_hold_the_publication_journal() {
    let ws = workspace();
    let device = tempfile::tempdir().unwrap();
    let keys = Keys::default();
    let storage = open(ws.path(), device.path());
    let first = id();
    let other = id();
    save(&storage, &keys, &first, None, "first", false);
    save(&storage, &keys, &other, None, "other", false);
    std::fs::create_dir(catalog_path(&storage, &first)).unwrap();
    storage.forget_connection(&keys, &first).unwrap();
    assert!(storage.load_connection(&keys, &first).unwrap().is_none());
    storage.remove_connection(&keys, Some(&first)).unwrap();
    let reopened = open(ws.path(), device.path());
    reopened.recover_connection_publication(&keys).unwrap();
    assert!(!reopened.has_pending_connection_publication().unwrap());
    assert!(reopened.load_connection(&keys, &other).unwrap().is_some());
}

#[test]
fn discarded_removal_cleans_the_catalog_after_the_manifest_was_published() {
    for remove in [false, true] {
        let ws = workspace();
        let device = tempfile::tempdir().unwrap();
        let keys = Keys::default();
        let storage = open(ws.path(), device.path());
        let account = id();
        save(&storage, &keys, &account, None, "legacy", false);
        storage
            .save_connection_catalog(&account, &CatalogKey::new().unwrap(), b"catalog")
            .unwrap();
        keys.fail_delete.set(true);
        assert!(storage.remove_connection(&keys, Some(&account)).is_err());
        assert!(storage.connection_record(&account).is_err());
        keys.fail_delete.set(false);
        if remove {
            storage.remove_connection(&keys, Some(&account)).unwrap();
        } else {
            storage.forget_connection(&keys, &account).unwrap();
        }
        assert!(!catalog_path(&storage, &account).exists());
    }
}

#[test]
fn catalog_rejects_transplants_tampering_and_incomplete_writes() {
    let ws = workspace();
    let other = workspace();
    let device = tempfile::tempdir().unwrap();
    let keys = Keys::default();
    let storage = open(ws.path(), device.path());
    let second = open(other.path(), device.path());
    let account = id();
    let different = id();
    let key = CatalogKey::new().unwrap();
    assert!(
        storage
            .save_connection_catalog(&account, &key, b"unknown")
            .is_err()
    );
    save(&storage, &keys, &account, None, "legacy", false);
    save(&storage, &keys, &different, None, "other", false);
    save(&second, &keys, &account, None, "other", false);
    let data = vec![42; CATALOG_BYTES];
    storage
        .save_connection_catalog(&account, &key, &data)
        .unwrap();
    assert!(
        storage
            .save_connection_catalog(&account, &key, &vec![0; data.len() + 1])
            .is_err()
    );
    assert_eq!(
        storage
            .load_connection_catalog(&account, &key)
            .unwrap()
            .unwrap()
            .as_slice(),
        data
    );
    let path = catalog_path(&storage, &account);
    for (target, id) in [(&storage, &different), (&second, &account)] {
        assert!(target.load_connection_catalog(id, &key).unwrap().is_none());
        std::fs::copy(&path, catalog_path(target, id)).unwrap();
        assert!(target.load_connection_catalog(id, &key).is_err());
    }
    let mut bytes = std::fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    assert!(storage.load_connection_catalog(&account, &key).is_err());
    std::fs::write(&path, &bytes[..12]).unwrap();
    assert!(storage.load_connection_catalog(&account, &key).is_err());
}

#[test]
fn renewal_metadata_does_not_expand_the_base_credential_budget() {
    fn encoded(extra: usize, marker: &str) -> Vec<u8> {
        let mut value = serde_json::json!({"oauth":{"access":""}});
        let size = CONNECTION_BYTES + extra - serde_json::to_vec(&value).unwrap().len();
        value["oauth"]["access"] = Value::String("x".repeat(size));
        value["oauth"]["refreshBlock"] = Value::String(marker.into());
        value["catalogKey"] = serde_json::to_value(CatalogKey::new().unwrap()).unwrap();
        serde_json::to_vec(&value).unwrap()
    }
    for marker in ["unconfirmed", "rejected", "retryable"] {
        assert!(fits_secret(&encoded(0, marker)));
        assert!(!fits_secret(&encoded(1, marker)));
    }
    assert!(!fits_secret(&encoded(0, "unknown")));
    assert!(!fits_secret(&vec![b'x'; CONNECTION_BYTES + 1]));
}

struct ManifestFailure;
impl ManifestFailure {
    fn new() -> Self {
        FAIL_MANIFEST.set(true);
        Self
    }
}
impl Drop for ManifestFailure {
    fn drop(&mut self) {
        FAIL_MANIFEST.set(false);
    }
}
fn manifest_path(storage: &Storage) -> std::path::PathBuf {
    storage.device().unwrap().location.join(format!(
        "{}-{MANIFEST}",
        storage.workspace_identity().unwrap()
    ))
}
type KeyReadHook = (usize, Box<dyn FnOnce()>);

#[derive(Default)]
struct Keys {
    values: RefCell<BTreeMap<String, Vec<u8>>>,
    gets: Cell<usize>,
    fail_get: Cell<Option<usize>>,
    fail_set: Cell<bool>,
    fail_delete: Cell<bool>,
    on_get: RefCell<Option<KeyReadHook>>,
}
impl KeyStore for Keys {
    fn get(&self, account: &str) -> Result<Vec<u8>, String> {
        let count = self.gets.get() + 1;
        self.gets.set(count);
        if self.fail_get.get() == Some(count) {
            return Err("readback failed".into());
        }
        if self
            .on_get
            .borrow()
            .as_ref()
            .is_some_and(|(at, _)| *at == count)
        {
            let (_, action) = self.on_get.borrow_mut().take().unwrap();
            action();
        }
        self.values
            .borrow()
            .get(account)
            .cloned()
            .ok_or_else(|| "missing key".into())
    }
    fn set(&self, account: &str, key: &[u8]) -> Result<(), String> {
        if self.fail_set.get() {
            return Err("write failed".into());
        }
        assert_eq!(key.len(), 32);
        self.values.borrow_mut().insert(account.into(), key.into());
        Ok(())
    }
    fn delete(&self, account: &str) -> Result<(), String> {
        if self.fail_delete.get() {
            return Err("delete failed".into());
        }
        self.values.borrow_mut().remove(account);
        Ok(())
    }
}
#[test]
fn setup_move_keeps_the_saved_secret_and_refuses_another_binding() {
    let base = tempfile::tempdir().unwrap();
    let base = base.path().canonicalize().unwrap();
    let device = tempfile::tempdir().unwrap();
    let keys = Keys::default();
    let from = base.join("Before");
    let to = base.join("After");
    let occupied = base.join("Occupied");
    for path in [&from, &occupied] {
        std::fs::create_dir_all(path.join(".situate")).unwrap();
    }
    let connection = Storage::new_connection_id();
    let source = open(&from, device.path());
    save(&source, &keys, &connection, None, "saved", false);
    let other = open(&occupied, device.path());
    save(
        &other,
        &keys,
        &Storage::new_connection_id(),
        None,
        "other",
        false,
    );
    assert!(source.setup_binding(&from, &occupied).is_err());
    let (lock, id) = source.setup_binding(&from, &to).unwrap();
    drop(lock);
    drop(source);
    std::fs::rename(&from, &to).unwrap();
    let moved = open(&to, device.path());
    for _ in 0..2 {
        moved
            .finish_setup_binding(&from, &to, id.as_deref())
            .unwrap();
    }
    let bytes = moved.load_connection(&keys, &connection).unwrap().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["key"],
        "saved"
    );
    assert_eq!(moved.selected_connection().unwrap().unwrap().id, connection);
    assert!(moved.finish_setup_binding(&from, &to, None).is_err());
    std::fs::create_dir_all(from.join(".situate")).unwrap();
    assert!(
        open(&from, device.path())
            .connection_manifest()
            .unwrap()
            .is_none()
    );
}

fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".situate")).unwrap();
    dir
}
fn open(workspace: &Path, device: &Path) -> Storage {
    Storage::open(&workspace.canonicalize().unwrap(), "window-scope")
        .unwrap()
        .with_device_store(&device.canonicalize().unwrap())
        .unwrap()
}
fn config(id: &str, endpoint: Option<&str>) -> Value {
    serde_json::json!({"provider":if endpoint.is_some() {"custom"} else {"openai"},"connectionId":id,"endpoint":endpoint})
}
fn save(
    storage: &Storage,
    keys: &Keys,
    id: &str,
    endpoint: Option<&str>,
    secret: &str,
    replacing: bool,
) {
    let config = config(id, endpoint);
    let bytes = serde_json::to_vec(&serde_json::json!({"config":config,"key":secret})).unwrap();
    storage
        .save_connection(keys, id, config, &bytes, replacing)
        .unwrap();
}
#[test]
#[cfg(not(target_os = "ios"))]
fn published_pending_secret_survives_upgrade_and_interrupted_key_retirement() {
    let ws = workspace();
    let device = tempfile::tempdir().unwrap();
    let storage = open(ws.path(), device.path());
    let keys = Keys::default();
    let id = Storage::new_connection_id();
    save(&storage, &keys, &id, None, "previous", false);
    let manifest = storage.connection_manifest().unwrap().unwrap();
    let record = &manifest.connections[0];
    let filename = Storage::secret_name(&manifest, record);
    let active: Envelope = serde_json::from_slice(
        &storage
            .device()
            .unwrap()
            .read_named(&filename, 262_144)
            .unwrap()
            .unwrap(),
    )
    .unwrap();

    let expected = serde_json::to_vec(
        &serde_json::json!({"config":record.config,"key":"synthetic rotated grant"}),
    )
    .unwrap();
    let key_id = "ab".repeat(24);
    let account = format!("connection:{key_id}");
    let key = [8; 32];
    let nonce = [4; 24];
    keys.set(&account, &key).unwrap();
    let pending = Publication {
        version: 1,
        phase: PublicationPhase::Prepared,
        before: Some(manifest.clone()),
        after: manifest.clone(),
        secret: Some(PendingSecret {
            record: record.clone(),
            envelope: Envelope {
                version: 1,
                key_id,
                nonce: nonce.to_vec(),
                ciphertext: local_secret::legacy_fixture(
                    &key,
                    &nonce,
                    &Storage::aad(&manifest, record).unwrap(),
                    &expected,
                ),
            },
            previous_key: Some(active.key_id),
        }),
    };
    let pending_name = storage.pending_name().unwrap().unwrap();
    storage.write_publication(&pending_name, &pending).unwrap();
    {
        let _lock = storage.lock_credentials().unwrap();
        storage.recover_connection_publication(&keys).unwrap();
        keys.fail_delete.set(true);
        assert!(
            storage
                .upgrade_connection_for_use(&keys, Some(&id))
                .is_err()
        );
        assert!(!storage.has_pending_connection_publication().unwrap());
        assert!(keys.get(&account).is_ok());
    }
    drop(storage);
    let reopened = open(ws.path(), device.path());
    let _lock = reopened.lock_credentials().unwrap();
    keys.fail_delete.set(false);
    reopened.recover_connection_publication(&keys).unwrap();
    reopened
        .upgrade_connection_for_use(&keys, Some(&id))
        .unwrap();
    assert!(!reopened.has_pending_connection_publication().unwrap());
    let current = reopened
        .device()
        .unwrap()
        .read_named(&filename, 262_144)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Envelope>(&current)
            .unwrap()
            .version,
        2
    );
    assert_eq!(
        reopened.connection_manifest().unwrap().unwrap().connections[0].revision,
        record.revision
    );
    assert_eq!(
        reopened
            .load_connection(&keys, &id)
            .unwrap()
            .unwrap()
            .as_slice(),
        expected
    );
    assert!(keys.get(&account).is_err());
}

#[test]
#[cfg(not(target_os = "ios"))]
fn inaccessible_legacy_connection_does_not_block_another_upgrade_or_removal() {
    let ws = workspace();
    let device = tempfile::tempdir().unwrap();
    let storage = open(ws.path(), device.path());
    let keys = Keys::default();
    let bad = Storage::new_connection_id();
    let good = Storage::new_connection_id();
    save(&storage, &keys, &bad, None, "lost", false);
    save(&storage, &keys, &good, None, "keep", false);
    let manifest = storage.connection_manifest().unwrap().unwrap();
    for record in &manifest.connections {
        let name = Storage::secret_name(&manifest, record);
        let device = storage.device().unwrap();
        let bytes = device.read_named(&name, 262_144).unwrap().unwrap();
        let current: Envelope = serde_json::from_slice(&bytes).unwrap();
        let account = format!("connection:{}", current.key_id);
        let mut key = [0; 32];
        key.copy_from_slice(&keys.get(&account).unwrap());
        let data = Storage::decrypt_bytes(&keys, &manifest, record, &bytes).unwrap();
        let nonce = [6; 24];
        let legacy = Envelope {
            version: 1,
            key_id: current.key_id,
            nonce: nonce.to_vec(),
            ciphertext: local_secret::legacy_fixture(
                &key,
                &nonce,
                &Storage::aad(&manifest, record).unwrap(),
                &data,
            ),
        };
        publish(device, &name, &serde_json::to_vec(&legacy).unwrap()).unwrap();
        if record.id == bad {
            keys.delete(&account).unwrap();
        }
    }
    let _lock = storage.lock_credentials().unwrap();
    assert!(
        storage
            .upgrade_connection_for_use(&keys, Some(&bad))
            .is_err()
    );
    storage
        .upgrade_connection_for_use(&keys, Some(&good))
        .unwrap();
    assert!(storage.load_connection(&keys, &good).unwrap().is_some());
    storage.remove_connection(&keys, Some(&bad)).unwrap();
    assert_eq!(
        storage
            .connection_manifest()
            .unwrap()
            .unwrap()
            .connections
            .len(),
        1
    );
    assert!(storage.load_connection(&keys, &good).unwrap().is_some());
}

#[test]
fn abandoned_provider_key_is_retired_without_touching_the_active_record() {
    let ws = workspace();
    let device = tempfile::tempdir().unwrap();
    let storage = open(ws.path(), device.path());
    let keys = Keys::default();
    let id = Storage::new_connection_id();
    save(&storage, &keys, &id, None, "current", false);
    let manifest = storage.connection_manifest().unwrap().unwrap();
    let record = &manifest.connections[0];
    let account;
    {
        let _lock = storage.lock_credentials().unwrap();
        let prepared = storage
            .prepare_secret(&keys, &manifest, record, b"not published")
            .unwrap();
        account = format!("connection:{}", prepared.envelope.key_id);
        assert!(keys.get(&account).is_ok());
        assert!(storage.has_connection_key_allocation().unwrap());
        assert!(!storage.has_pending_connection_publication().unwrap());
    }
    let reopened = open(ws.path(), device.path());
    let _lock = reopened.lock_credentials().unwrap();
    reopened.recover_connection_publication(&keys).unwrap();
    assert!(!reopened.has_connection_key_allocation().unwrap());
    assert!(keys.get(&account).is_err());
    let current = reopened.load_connection(&keys, &id).unwrap().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&current).unwrap()["key"],
        "current"
    );
}

#[test]
fn independent_accounts_endpoints_selection_and_preferences_reopen_without_workspace_secrets() {
    let ws = workspace();
    let device = tempfile::tempdir().unwrap();
    let keys = Keys::default();
    let storage = open(ws.path(), device.path());
    let ids = [id(), id(), id(), id()];
    for (index, endpoint) in [
        None,
        None,
        Some("https://one.invalid/v1"),
        Some("https://two.invalid/v1"),
    ]
    .into_iter()
    .enumerate()
    {
        save(
            &storage,
            &keys,
            &ids[index],
            endpoint,
            &format!("synthetic-secret-{index}"),
            false,
        );
        storage
            .save_connection_model(&ids[index], format!("model-{index}").as_bytes())
            .unwrap();
    }
    storage.select_connection(&ids[1]).unwrap();
    let reopened = open(ws.path(), device.path());
    let registry_lock = storage
        .device()
        .unwrap()
        .lock_named("associations.lock")
        .unwrap();
    assert_eq!(reopened.selected_connection().unwrap().unwrap().id, ids[1]);
    drop(registry_lock);
    assert_eq!(
        reopened
            .connection_manifest()
            .unwrap()
            .unwrap()
            .connections
            .len(),
        4
    );
    assert_eq!(
        reopened.read_connection_model(&ids[0]).unwrap().unwrap(),
        b"model-0"
    );
    for file in std::fs::read_dir(ws.path().join(".situate")).unwrap() {
        assert!(
            !String::from_utf8_lossy(&std::fs::read(file.unwrap().path()).unwrap())
                .contains("synthetic-secret")
        );
    }
    assert!(
        String::from_utf8_lossy(&reopened.load(&keys).unwrap().unwrap())
            .contains("synthetic-secret-1")
    );
    reopened.forget_connection(&keys, &ids[1]).unwrap();
    assert!(reopened.load(&keys).unwrap().is_none());
    assert_eq!(
        reopened
            .connection_manifest()
            .unwrap()
            .unwrap()
            .connections
            .len(),
        4
    );
    reopened.remove_connection(&keys, Some(&ids[0])).unwrap();
    assert_eq!(
        reopened
            .connection_manifest()
            .unwrap()
            .unwrap()
            .connections
            .len(),
        3
    );
    assert!(reopened.load_connection(&keys, &ids[2]).unwrap().is_some());
    assert_eq!(keys.values.borrow().len(), 2);
}
#[test]
fn rename_preserves_credentials_preferences_and_other_accounts_even_after_forgetting() {
    let ws = workspace();
    let device = tempfile::tempdir().unwrap();
    let keys = Keys::default();
    let storage = open(ws.path(), device.path());
    let first = id();
    let second = id();
    save(&storage, &keys, &first, None, "first-secret", false);
    save(&storage, &keys, &second, None, "second-secret", false);
    storage
        .save_connection_settings(&first, b"preferences")
        .unwrap();
    storage.rename_connection(&keys, &first, "Work").unwrap();
    assert_eq!(
        storage.connection_record(&first).unwrap().config["label"],
        "Work"
    );
    assert!(
        String::from_utf8_lossy(&storage.load_connection(&keys, &first).unwrap().unwrap())
            .contains("first-secret")
    );
    assert!(storage.rename_connection(&keys, &second, " work ").is_err());
    assert!(storage.rename_connection(&keys, &first, "  ").is_err());
    assert_eq!(
        storage.read_connection_settings(&first).unwrap().unwrap(),
        b"preferences"
    );
    storage.forget_connection(&keys, &first).unwrap();
    storage
        .rename_connection(&keys, &first, "Personal")
        .unwrap();
    assert_eq!(
        storage.connection_record(&first).unwrap().config["label"],
        "Personal"
    );
    assert!(storage.load_connection(&keys, &first).unwrap().is_none());
    assert!(storage.load_connection(&keys, &second).unwrap().is_some());
    assert_eq!(storage.selected_connection().unwrap().unwrap().id, first);
    storage.remove_connection(&keys, Some(&first)).unwrap();
    assert!(storage.selected_connection().unwrap().is_none());
    assert!(storage.load_connection(&keys, &second).unwrap().is_some());
}
#[test]
fn devices_and_copied_locations_start_empty_without_transferring_access() {
    let ws = workspace();
    let copy = workspace();
    let device_a = tempfile::tempdir().unwrap();
    let device_b = tempfile::tempdir().unwrap();
    let a = open(ws.path(), device_a.path());
    let b = open(ws.path(), device_b.path());
    let copied = open(copy.path(), device_a.path());
    let ka = Keys::default();
    let kb = Keys::default();
    let account = id();
    save(&a, &ka, &account, None, "device-a", false);
    a.save_connection_settings(&account, b"local-defaults")
        .unwrap();
    a.save_conversation_preferences("chat", b"local-override")
        .unwrap();
    let before = std::fs::read(manifest_path(&a)).unwrap();
    for fresh in [&b, &copied] {
        assert!(fresh.connection_manifest().unwrap().is_none());
        assert!(
            fresh
                .read_conversation_preferences("chat")
                .unwrap()
                .is_none()
        );
    }
    save(
        &b,
        &kb,
        &id(),
        Some("https://device-b.invalid/v1"),
        "device-b",
        false,
    );
    save(&copied, &ka, &id(), None, "copied-location", false);
    assert_eq!(std::fs::read(manifest_path(&a)).unwrap(), before);
    assert!(String::from_utf8_lossy(&a.load(&ka).unwrap().unwrap()).contains("device-a"));
    assert!(String::from_utf8_lossy(&b.load(&kb).unwrap().unwrap()).contains("device-b"));
    assert!(
        String::from_utf8_lossy(&copied.load(&ka).unwrap().unwrap()).contains("copied-location")
    );
    assert!(
        std::fs::read_dir(ws.path().join(".situate"))
            .unwrap()
            .next()
            .is_none()
    );
}
#[test]
fn changed_manifest_destination_or_foreign_identity_cannot_redirect_saved_secret() {
    let ws = workspace();
    let device = tempfile::tempdir().unwrap();
    let keys = Keys::default();
    let storage = open(ws.path(), device.path());
    let account = id();
    save(
        &storage,
        &keys,
        &account,
        Some("https://approved.invalid/v1"),
        "synthetic",
        false,
    );
    let mut manifest = storage.connection_manifest().unwrap().unwrap();
    manifest.connections[0].config["endpoint"] = Value::String("https://other.invalid/v1".into());
    storage.publish_manifest(&manifest).unwrap();
    assert!(storage.load(&keys).is_err());
    assert!(
        storage
            .save_connection(
                &keys,
                &account,
                config(&account, None),
                b"replacement",
                true
            )
            .is_err()
    );
    manifest.workspace_id = id();
    storage.publish_manifest(&manifest).unwrap();
    assert!(storage.load(&keys).unwrap().is_none());
    assert_eq!(keys.values.borrow().len(), 1);
}
#[test]
fn write_and_readback_failures_preserve_prior_secret_and_rotation_retires_only_durable_key() {
    let ws = workspace();
    let device = tempfile::tempdir().unwrap();
    let keys = Keys::default();
    let storage = open(ws.path(), device.path());
    let account = id();
    save(&storage, &keys, &account, None, "old", false);
    let old = storage.load(&keys).unwrap().unwrap();
    let rotated =
        serde_json::to_vec(&serde_json::json!({"config":config(&account,None),"key":"rotated"}))
            .unwrap();
    keys.fail_set.set(true);
    assert!(storage.save(&keys, &rotated).is_err());
    keys.fail_set.set(false);
    assert_eq!(*storage.load(&keys).unwrap().unwrap(), *old);
    // Prior decrypt, wrapping-key readback, then staged ciphertext decryption.
    keys.fail_get.set(Some(keys.gets.get() + 3));
    assert!(storage.save(&keys, &rotated).is_err());
    keys.fail_get.set(None);
    assert_eq!(*storage.load(&keys).unwrap().unwrap(), *old);
    let prior_accounts: Vec<_> = keys.values.borrow().keys().cloned().collect();
    storage.save(&keys, &rotated).unwrap();
    assert_eq!(*storage.load(&keys).unwrap().unwrap(), rotated);
    assert!(
        prior_accounts
            .iter()
            .any(|account| !keys.values.borrow().contains_key(account))
    );
}
#[test]
fn corrupt_manifest_and_old_development_records_are_never_imported_or_reset() {
    let ws = workspace();
    let device = tempfile::tempdir().unwrap();
    let keys = Keys::default();
    let storage = open(ws.path(), device.path());
    std::fs::write(
        ws.path().join(".situate/ai-connection.json"),
        b"old opaque data",
    )
    .unwrap();
    assert!(storage.load(&keys).unwrap().is_none());
    std::fs::write(manifest_path(&storage), b"{").unwrap();
    assert!(storage.load(&keys).is_err());
    assert!(
        storage
            .save_connection(&keys, &id(), Value::Null, b"secret", false)
            .is_err()
    );
    assert_eq!(std::fs::read(manifest_path(&storage)).unwrap(), b"{");
    assert_eq!(
        std::fs::read(ws.path().join(".situate/ai-connection.json")).unwrap(),
        b"old opaque data"
    );
}
