use crate::local_secret;
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use serde::{Deserialize, Serialize};
use std::{
    fs::TryLockError,
    io::{Read, Write},
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[path = "ai_connections.rs"]
pub mod connections;

const FILE: &str = "ai-connection.json";
const KEY_TRANSITION: &str = "ai-connection-keys.json";
const ERROR: &str = "native.ai.storage.failed";
const LOCKED: &str = "native.ai.storage.locked";
pub const CONVERSATION_BUSY: &str = "native.ai.conversation.busy";
pub const CONVERSATION_STORAGE_UNAVAILABLE: &str = "native.ai.conversation.storageUnavailable";
const CONVERSATION_LOCK: &str = "conversations.lock";
const CONVERSATION_LOCK_TIMEOUT: Duration = Duration::from_secs(1);
const CONVERSATION_LOCK_POLL: Duration = Duration::from_millis(5);

pub trait KeyStore {
    fn get(&self, account: &str) -> Result<Vec<u8>, String>;
    fn set(&self, account: &str, key: &[u8]) -> Result<(), String>;
    fn delete(&self, account: &str) -> Result<(), String>;
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyTransition {
    previous: Option<String>,
    next: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u8,
    key_id: String,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}

/// Shares rebuildable lookup hints without retaining workspace access or execution state.
#[derive(Clone, Default)]
pub struct ConversationCache {
    indexes: std::sync::Arc<
        std::sync::Mutex<
            std::collections::HashMap<String, crate::conversation_history::HistoryIndex>,
        >,
    >,
    pub(crate) navigation: crate::conversation_navigation::Navigation,
}

impl ConversationCache {
    pub fn with_navigation_directory(mut self, directory: std::path::PathBuf) -> Self {
        self.navigation.directory = Some(directory);
        self
    }

    pub(crate) fn lock(
        &self,
    ) -> std::sync::LockResult<
        std::sync::MutexGuard<
            '_,
            std::collections::HashMap<String, crate::conversation_history::HistoryIndex>,
        >,
    > {
        self.indexes.lock()
    }
}

pub use crate::conversation_history::device::{ConversationDevice, migrate_conversations};

pub struct Storage {
    pub(crate) dir: Dir,
    pub(crate) scope: String,
    pub(crate) conversation_indexes: ConversationCache,
    pub(crate) location: std::path::PathBuf,
    ios_association: Option<std::path::PathBuf>,
    pub(crate) device: Option<Box<Storage>>,
    access_guard: Option<Box<dyn Send + Sync>>,
    conversation_lock_wait: Mutex<Option<Duration>>,
}

#[derive(Debug)]
pub struct StorageLock(pub(crate) std::fs::File);
impl Drop for StorageLock {
    fn drop(&mut self) {
        // Closing alone leaves flock held by unrelated forked children until exec.
        // Release ownership explicitly before closing the shared file description.
        let _ = self.0.unlock();
    }
}
impl Storage {
    pub fn open(path: &Path, scope: &str) -> Result<Self, String> {
        let dir = crate::durable_storage::open_workspace_marker(path).map_err(|_| ERROR)?;
        Ok(Self::from_dir(dir, path, scope))
    }

    pub(crate) fn from_dir(dir: Dir, path: &Path, scope: &str) -> Self {
        Self {
            dir,
            scope: scope.into(),
            conversation_indexes: Default::default(),
            location: path.to_owned(),
            ios_association: None,
            device: None,
            access_guard: None,
            conversation_lock_wait: Mutex::default(),
        }
    }
    pub fn with_conversation_cache(mut self, cache: ConversationCache) -> Self {
        self.conversation_indexes = cache;
        self
    }
    pub fn with_access_guard(mut self, guard: impl Send + Sync + 'static) -> Self {
        self.access_guard = Some(Box::new(guard));
        self
    }
    /// Hold the returned file across credential read, provider refresh and durable save.
    /// Contention fails rather than replaying a rotating token from a stale read.
    pub fn lock_credentials(&self) -> Result<StorageLock, String> {
        match &self.device {
            Some(_) => self.lock_device_credentials(),
            None => self.lock_named("ai-connection.lock"),
        }
    }
    fn lock_file(&self, name: &str) -> Result<std::fs::File, String> {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .write(true)
            .create(true)
            .follow(FollowSymlinks::No);
        situate_host::fs::private_file_options(&mut options);
        situate_host::fs::nonblocking_file_options(&mut options);
        let file = self
            .dir
            .open_with(name, &options)
            .map_err(|_| ERROR)?
            .into_std();
        if !file.metadata().map_err(|_| ERROR)?.is_file() {
            return Err(ERROR.into());
        }
        Ok(file)
    }
    pub(crate) fn lock_named(&self, name: &str) -> Result<StorageLock, String> {
        let file = self.lock_file(name)?;
        file.try_lock()
            .map_err(|_| "native.ai.storage.busy".to_owned())?;
        Ok(StorageLock(file))
    }
    pub(crate) fn lock_named_shared(&self, name: &str) -> Result<StorageLock, String> {
        let file = self.lock_file(name)?;
        file.try_lock_shared()
            .map_err(|_| "native.ai.storage.busy".to_owned())?;
        Ok(StorageLock(file))
    }
    /// Time spent waiting for conversation locks since this storage handle was opened.
    /// `None` means no conversation acquisition encountered contention.
    pub fn conversation_lock_wait(&self) -> Option<Duration> {
        self.conversation_lock_wait
            .lock()
            .ok()
            .and_then(|wait| *wait)
    }

    // Callers run conversation I/O on blocking workers. Only acquisition of the
    // existing lock is retried, never an operation that could have changed data.
    pub(crate) fn lock_conversation(&self, exclusive: bool) -> Result<StorageLock, String> {
        let file = self
            .lock_file(CONVERSATION_LOCK)
            .map_err(|_| CONVERSATION_STORAGE_UNAVAILABLE)?;
        let try_lock = || {
            if exclusive {
                file.try_lock()
            } else {
                file.try_lock_shared()
            }
        };
        match try_lock() {
            Ok(()) => return Ok(StorageLock(file)),
            Err(TryLockError::Error(_)) => return Err(CONVERSATION_STORAGE_UNAVAILABLE.into()),
            Err(TryLockError::WouldBlock) => (),
        }
        let start = Instant::now();
        if let Ok(mut wait) = self.conversation_lock_wait.lock() {
            wait.get_or_insert(Duration::ZERO);
        }
        let result = loop {
            let remaining = CONVERSATION_LOCK_TIMEOUT.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                break Err(CONVERSATION_BUSY.into());
            }
            std::thread::sleep(CONVERSATION_LOCK_POLL.min(remaining));
            match try_lock() {
                Ok(()) => break Ok(StorageLock(file)),
                Err(TryLockError::Error(_)) => break Err(CONVERSATION_STORAGE_UNAVAILABLE.into()),
                Err(TryLockError::WouldBlock) => (),
            }
        };
        if let Ok(mut wait) = self.conversation_lock_wait.lock() {
            *wait = Some(wait.unwrap_or_default().saturating_add(start.elapsed()));
        }
        result
    }

    fn require_standalone(&self) -> Result<(), String> {
        if self.requires_runtime()?
            || ConversationDevice::directory(&self.location, &self.dir)?.is_some()
        {
            return Err(ERROR.into());
        }
        Ok(())
    }

    pub fn read_model(&self) -> Result<Option<Vec<u8>>, String> {
        if self.device.is_some() {
            return self.read_workspace_preference("chat-model", 4096);
        }
        self.require_standalone()?;
        self.read_named("chat-model.json", 4096)
    }
    pub fn save_model(&self, data: &[u8]) -> Result<(), String> {
        if data.len() > 4096 {
            return Err("native.ai.model.preferenceTooLarge".into());
        }
        if self.device.is_some() {
            return self.save_workspace_preference("chat-model", data);
        }
        self.require_standalone()?;
        let id = local_secret::id();
        if !self.replace("chat-model.json", &format!("chat-model-{id}.tmp"), data)? {
            return Err("native.ai.model.durability".into());
        }
        Ok(())
    }
    fn read_file(&self) -> Result<Option<Vec<u8>>, String> {
        self.require_standalone()?;
        self.read_named(FILE, 262_144)
    }
    pub fn read_settings(&self) -> Result<Option<Vec<u8>>, String> {
        if self.device.is_some() {
            return self.read_workspace_preference("ai-settings", 65_536);
        }
        self.require_standalone()?;
        self.read_named("ai-settings.json", 64 * 1024)
    }

    pub fn save_settings(&self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > 64 * 1024 {
            return Err("native.ai.storage.failed".into());
        }
        if self.device.is_some() {
            return self.save_workspace_preference("ai-settings", bytes);
        }
        self.require_standalone()?;
        let _lock = self.lock_named("ai-settings.lock")?;
        if !self.replace("ai-settings.json", "ai-settings.tmp", bytes)? {
            return Err("native.ai.conversation.durability".into());
        }
        Ok(())
    }

    pub(crate) fn read_named(&self, name: &str, limit: u64) -> Result<Option<Vec<u8>>, String> {
        Self::read_in(&self.dir, name, limit)
    }
    fn read_in(dir: &Dir, name: &str, limit: u64) -> Result<Option<Vec<u8>>, String> {
        Self::read_bounded(dir, name, limit, ERROR)
    }
    fn read_bounded(
        dir: &Dir,
        name: &str,
        limit: u64,
        oversized: &str,
    ) -> Result<Option<Vec<u8>>, String> {
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        situate_host::fs::nonblocking_file_options(&mut options);
        let file = match dir.open_with(name, &options) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(ERROR.into()),
        };
        if !file.metadata().map_err(|_| ERROR)?.is_file() {
            return Err(ERROR.into());
        }
        let mut bytes = Vec::new();
        file.take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ERROR)?;
        if bytes.len() as u64 > limit {
            return Err(oversized.into());
        }
        Ok(Some(bytes))
    }
    pub fn load(&self, keys: &impl KeyStore) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        if self.device.is_some() {
            return self.load_selected_connection(keys);
        }
        self.read_file()?
            .map(|bytes| self.open_envelope(keys, &bytes).map(|(_, data)| data))
            .transpose()
    }
    /// Call while holding the standalone store's credential lock.
    pub fn load_and_upgrade(
        &self,
        keys: &impl KeyStore,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        if self.device.is_some() {
            return self.load(keys);
        }
        self.recover_standalone_keys(keys)?;
        let Some(bytes) = self.read_file()? else {
            return Ok(None);
        };
        let (envelope, data) = self.open_envelope(keys, &bytes)?;
        if envelope.version == 1 {
            self.save_envelope(keys, &data, Some(envelope))?;
        }
        Ok(Some(data))
    }
    fn open_envelope(
        &self,
        keys: &impl KeyStore,
        bytes: &[u8],
    ) -> Result<(Envelope, Zeroizing<Vec<u8>>), String> {
        let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| ERROR)?;
        if !local_secret::supported(envelope.version, &envelope.nonce)
            || !connections::valid_id(&envelope.key_id)
        {
            return Err(ERROR.into());
        }
        let key = Zeroizing::new(
            keys.get(&self.account(&envelope.key_id))
                .map_err(|_| LOCKED)?,
        );
        let data = local_secret::open(
            envelope.version,
            &key,
            &envelope.nonce,
            self.scope.as_bytes(),
            &envelope.ciphertext,
        )
        .map_err(|_| LOCKED)?;
        Ok((envelope, data))
    }
    fn account(&self, id: &str) -> String {
        format!("{}:{id}", self.scope)
    }
    pub fn save(&self, keys: &impl KeyStore, data: &[u8]) -> Result<(), String> {
        if self.device.is_some() {
            return self.refresh_selected_connection(keys, data);
        }
        self.recover_standalone_keys(keys)?;
        let old = self
            .read_file()?
            .map(|bytes| {
                self.open_envelope(keys, &bytes)
                    .map(|(envelope, _)| envelope)
            })
            .transpose()?;
        self.save_envelope(keys, data, old)
    }
    fn save_envelope(
        &self,
        keys: &impl KeyStore,
        data: &[u8],
        old: Option<Envelope>,
    ) -> Result<(), String> {
        if data.len() > 65_536 {
            return Err(ERROR.into());
        }
        let key = Zeroizing::new(local_secret::random::<32>().map_err(|_| ERROR)?);
        let nonce = local_secret::random().map_err(|_| ERROR)?;
        let key_id = local_secret::id();
        let account = self.account(&key_id);
        let ciphertext =
            local_secret::seal(&*key, nonce, self.scope.as_bytes(), data).map_err(|_| ERROR)?;
        let bytes = serde_json::to_vec(&Envelope {
            version: local_secret::VERSION,
            key_id: key_id.clone(),
            nonce: nonce.to_vec(),
            ciphertext,
        })
        .map_err(|_| ERROR)?;
        let transition = KeyTransition {
            previous: old.map(|old| old.key_id),
            next: Some(key_id),
        };
        self.record_key_transition(KEY_TRANSITION, &transition)?;
        let result = keys.set(&account, &*key).and_then(|()| {
            Self::replace_verified(&self.dir, FILE, &bytes, |readback| {
                let (_, recovered) = self.open_envelope(keys, readback)?;
                if *recovered != data {
                    return Err(LOCKED.into());
                }
                Ok(())
            })
        });
        match result {
            Ok(true) => self.recover_standalone_keys(keys),
            Ok(false) => Err("native.ai.access.durability".into()),
            Err(error) => {
                let _ = self.recover_standalone_keys(keys);
                Err(error)
            }
        }
    }
    fn record_key_transition(&self, name: &str, transition: &KeyTransition) -> Result<(), String> {
        let bytes = serde_json::to_vec(transition).map_err(|_| ERROR)?;
        if !self.replace(name, &format!("key-{}.tmp", local_secret::id()), &bytes)? {
            return Err("native.ai.access.durability".into());
        }
        Ok(())
    }
    fn read_key_transition(&self, name: &str) -> Result<Option<KeyTransition>, String> {
        self.read_named(name, 1024)?
            .map(|bytes| {
                let transition: KeyTransition =
                    serde_json::from_slice(&bytes).map_err(|_| ERROR)?;
                if transition.previous == transition.next
                    || transition
                        .previous
                        .iter()
                        .chain(transition.next.iter())
                        .any(|id| !connections::valid_id(id))
                {
                    return Err(ERROR.into());
                }
                Ok(transition)
            })
            .transpose()
    }
    fn clear_key_transition(&self, name: &str) -> Result<(), String> {
        self.dir.remove_file(name).map_err(|_| ERROR)?;
        if !self.sync_directory() {
            return Err("native.ai.access.durability".into());
        }
        Ok(())
    }
    /// Reconcile an interrupted standalone write or deletion under the credential lock.
    pub fn recover_standalone_keys(&self, keys: &impl KeyStore) -> Result<(), String> {
        self.require_standalone()?;
        let Some(transition) = self.read_key_transition(KEY_TRANSITION)? else {
            return Ok(());
        };
        let current = self.read_file()?;
        let active = current.as_deref().map(key_id_from).transpose()?;
        let retired = if active == transition.next {
            if let Some(bytes) = current.as_deref() {
                self.open_envelope(keys, bytes)?;
            }
            transition.previous
        } else if active == transition.previous {
            transition.next
        } else {
            return Err(ERROR.into());
        };
        if !self.sync_directory() {
            return Err("native.ai.access.durability".into());
        }
        if let Some(retired) = retired {
            keys.delete(&self.account(&retired))?;
        }
        self.clear_key_transition(KEY_TRANSITION)
    }
    pub fn remove(&self, keys: &impl KeyStore) -> Result<(), String> {
        if self.device.is_some() {
            return self.remove_connection(keys, None);
        }
        self.recover_standalone_keys(keys)?;
        let Some(bytes) = self.read_file()? else {
            return Ok(());
        };
        self.record_key_transition(
            KEY_TRANSITION,
            &KeyTransition {
                previous: Some(key_id_from(&bytes)?),
                next: None,
            },
        )?;
        self.dir.remove_file(FILE).map_err(|_| ERROR)?;
        self.recover_standalone_keys(keys)
    }
    pub(crate) fn sync_directory(&self) -> bool {
        crate::durable_storage::sync_directory(&self.dir).is_ok()
    }
    pub(crate) fn replace(&self, name: &str, temp: &str, bytes: &[u8]) -> Result<bool, String> {
        Self::replace_in(&self.dir, name, temp, bytes)
    }
    // Leave the active record in place until the staged replacement can be authenticated.
    // A successful rename with an uncertain directory sync must keep both keys.
    pub(crate) fn replace_verified(
        dir: &Dir,
        name: &str,
        bytes: &[u8],
        verify: impl FnOnce(&[u8]) -> Result<(), String>,
    ) -> Result<bool, String> {
        let id = local_secret::id();
        let staged = format!("secret-{id}.staged");
        let result = (|| {
            if !Self::replace_in(dir, &staged, &format!("secret-{id}.tmp"), bytes)? {
                return Err("native.ai.access.durability".into());
            }
            let readback = Self::read_in(dir, &staged, bytes.len() as u64)?.ok_or(ERROR)?;
            if readback != bytes {
                return Err(ERROR.into());
            }
            verify(&readback)?;
            dir.rename(&staged, dir, name).map_err(|_| ERROR)?;
            Ok(crate::durable_storage::sync_directory(dir).is_ok())
        })();
        if result.is_err() {
            let _ = dir.remove_file(&staged);
        }
        result
    }
    pub(crate) fn replace_in(
        dir: &Dir,
        name: &str,
        temp: &str,
        bytes: &[u8],
    ) -> Result<bool, String> {
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        situate_host::fs::private_file_options(&mut options);
        let mut file = dir.open_with(temp, &options).map_err(|_| ERROR)?;
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            dir.rename(temp, dir, name)
        })();
        if result.is_err() {
            let _ = dir.remove_file(temp);
        }
        // A failed directory sync is after the rename commit.
        result
            .map(|_| crate::durable_storage::sync_directory(dir).is_ok())
            .map_err(|_| ERROR.into())
    }
}

fn key_id_from(bytes: &[u8]) -> Result<String, String> {
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| ERROR)?;
    if !connections::valid_id(&envelope.key_id) {
        return Err(ERROR.into());
    }
    Ok(envelope.key_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};
    #[derive(Default)]
    struct Keys(RefCell<HashMap<String, Vec<u8>>>);
    impl KeyStore for Keys {
        fn get(&self, id: &str) -> Result<Vec<u8>, String> {
            self.0.borrow().get(id).cloned().ok_or("locked".into())
        }
        fn set(&self, id: &str, key: &[u8]) -> Result<(), String> {
            self.0.borrow_mut().insert(id.into(), key.into());
            Ok(())
        }
        fn delete(&self, id: &str) -> Result<(), String> {
            self.0.borrow_mut().remove(id);
            Ok(())
        }
    }
    struct Unavailable;
    impl KeyStore for Unavailable {
        fn get(&self, _: &str) -> Result<Vec<u8>, String> {
            Err("unavailable".into())
        }
        fn set(&self, _: &str, _: &[u8]) -> Result<(), String> {
            Err("unavailable".into())
        }
        fn delete(&self, _: &str) -> Result<(), String> {
            Err("unavailable".into())
        }
    }
    fn workspace() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".situate")).unwrap();
        dir
    }
    #[test]
    #[cfg(not(target_os = "ios"))]
    fn published_standalone_secret_upgrades_after_a_failed_readback() {
        struct DeniedReadback<'a>(&'a Keys, &'a str);
        impl KeyStore for DeniedReadback<'_> {
            fn get(&self, account: &str) -> Result<Vec<u8>, String> {
                if account != self.1 {
                    return Err("new key unavailable".into());
                }
                self.0.get(account)
            }
            fn set(&self, account: &str, key: &[u8]) -> Result<(), String> {
                self.0.set(account, key)
            }
            fn delete(&self, account: &str) -> Result<(), String> {
                self.0.delete(account)
            }
        }
        let workspace = workspace();
        let path = workspace.path().canonicalize().unwrap();
        let storage = Storage::open(&path, "published-scope").unwrap();
        let keys = Keys::default();
        let key_id = "12".repeat(24);
        let account = storage.account(&key_id);
        let key = [7; 32];
        let nonce = [3; 24];
        let expected = b"synthetic published secret";
        let old = serde_json::to_vec(&Envelope {
            version: 1,
            key_id,
            nonce: nonce.to_vec(),
            ciphertext: local_secret::legacy_fixture(&key, &nonce, b"published-scope", expected),
        })
        .unwrap();
        keys.set(&account, &key).unwrap();
        assert!(storage.replace(FILE, "fixture.tmp", &old).unwrap());
        {
            let _lock = storage.lock_credentials().unwrap();
            assert!(
                storage
                    .load_and_upgrade(&DeniedReadback(&keys, &account))
                    .is_err()
            );
            assert_eq!(storage.read_file().unwrap().unwrap(), old);
            assert_eq!(keys.0.borrow().len(), 1);
            assert_eq!(
                storage.load_and_upgrade(&keys).unwrap().unwrap().as_slice(),
                expected
            );
        }
        let reopened = Storage::open(&path, "published-scope").unwrap();
        assert_eq!(reopened.load(&keys).unwrap().unwrap().as_slice(), expected);
        let current: Envelope =
            serde_json::from_slice(&reopened.read_file().unwrap().unwrap()).unwrap();
        assert_eq!((current.version, current.nonce.len()), (2, 12));
        assert!(keys.get(&account).is_err());
    }

    #[test]
    fn encrypts_reopens_and_requires_separate_workspace_key() {
        let dir = workspace();
        let path = dir.path().canonicalize().unwrap();
        let keys = Keys::default();
        Storage::open(&path, "one")
            .unwrap()
            .save(&keys, b"private-token")
            .unwrap();
        let saved = std::fs::read(path.join(".situate").join(FILE)).unwrap();
        assert!(!String::from_utf8_lossy(&saved).contains("private-token"));
        assert_eq!(
            &**Storage::open(&path, "one")
                .unwrap()
                .load(&keys)
                .unwrap()
                .as_ref()
                .unwrap(),
            b"private-token"
        );
        assert!(Storage::open(&path, "two").unwrap().load(&keys).is_err());
        assert!(
            Storage::open(&path, "one")
                .unwrap()
                .load(&Keys::default())
                .is_err()
        );
    }
    #[cfg(unix)]
    #[test]
    fn atomic_saves_keep_the_open_marker_after_rename_and_symlink_replacement() {
        let directory = workspace();
        let other = workspace();
        let path = directory.path().canonicalize().unwrap();
        let storage = Storage::open(&path, "one").unwrap();
        let keys = Keys::default();
        storage.save(&keys, b"old").unwrap();
        std::fs::rename(path.join(".situate"), path.join("moved")).unwrap();
        situate_host::unix_test_support::symlink(
            other.path().join(".situate"),
            path.join(".situate"),
        )
        .unwrap();

        storage.save(&keys, b"replacement").unwrap();
        storage.create_conversation("chat", "").unwrap();
        storage.save_model(br#"{"model":"one"}"#).unwrap();
        assert_eq!(
            &**storage.load(&keys).unwrap().as_ref().unwrap(),
            b"replacement"
        );
        assert_eq!(keys.0.borrow().len(), 1);
        assert_eq!(
            storage.read_conversation("chat").unwrap().unwrap().messages,
            serde_json::json!([])
        );
        assert_eq!(
            storage.read_model().unwrap().unwrap(),
            br#"{"model":"one"}"#
        );
        for name in [
            FILE,
            "conversations/chat/metadata.json",
            "conversations/chat/history.jsonl",
            "chat-model.json",
        ] {
            assert!(path.join("moved").join(name).is_file());
            assert!(!other.path().join(".situate").join(name).exists());
        }
        assert!(Storage::open(&path, "one").is_err());
        storage.remove(&keys).unwrap();
        assert!(keys.0.borrow().is_empty());
        assert!(!path.join("moved").join(FILE).exists());
    }

    #[cfg(windows)]
    #[test]
    fn unc_roots_parse_without_accessing_a_network_share() {
        use situate_host::fs::storage_root;

        for (input, expected_root, expected_tail) in [
            (r"\\server\share", r"\\server\share\", ""),
            (r"\\server\share\", r"\\server\share\", ""),
            (r"\\?\UNC\server\share", r"\\?\UNC\server\share\", ""),
            (r"\\?\UNC\server\share\", r"\\?\UNC\server\share\", ""),
            (r"\\server\share\folder", r"\\server\share\", "folder"),
            (
                r"\\?\UNC\server\share\folder",
                r"\\?\UNC\server\share\",
                "folder",
            ),
        ] {
            let (root, tail) = storage_root(Path::new(input)).unwrap();
            assert_eq!(
                root.as_os_str(),
                std::ffi::OsStr::new(expected_root),
                "{input}"
            );
            assert_eq!(tail.as_path(), Path::new(expected_tail), "{input}");
        }
        for input in [
            r"C:relative",
            r"\root-relative",
            r"\\.\C:\workspace",
            r"\\?\C:",
        ] {
            assert!(storage_root(Path::new(input)).is_err(), "{input}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn drive_and_verbatim_paths_reopen_the_same_storage() {
        let directory = workspace();
        let verbatim = directory.path().canonicalize().unwrap();
        let drive =
            std::path::PathBuf::from(verbatim.to_str().unwrap().strip_prefix(r"\\?\").unwrap());
        let keys = Keys::default();
        Storage::open(&drive, "one")
            .unwrap()
            .save(&keys, b"token")
            .unwrap();
        let reopened = Storage::open(&verbatim, "one").unwrap();
        assert_eq!(&**reopened.load(&keys).unwrap().as_ref().unwrap(), b"token");
        reopened.create_conversation("chat", "").unwrap();
        reopened.save_model(b"{}").unwrap();
        assert_eq!(
            Storage::open(&drive, "one")
                .unwrap()
                .read_conversation("chat")
                .unwrap()
                .unwrap()
                .messages,
            serde_json::json!([])
        );
        assert!(Storage::open(Path::new(r"C:relative"), "one").is_err());
        assert!(Storage::open(Path::new(r"\root-relative"), "one").is_err());
        assert!(Storage::open(Path::new(r"\\.\C:\workspace"), "one").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn junctions_are_rejected_and_do_not_redirect_held_storage() {
        let directory = workspace();
        let other = workspace();
        let path = directory.path().canonicalize().unwrap();
        let storage = Storage::open(&path, "one").unwrap();
        let keys = Keys::default();
        storage.save(&keys, b"old").unwrap();
        assert_eq!(
            std::fs::rename(path.join(".situate"), path.join("moved"))
                .unwrap_err()
                .raw_os_error(),
            Some(32)
        );
        assert!(!path.join("moved").exists());
        std::fs::create_dir(path.join("redirected")).unwrap();
        for (link, target) in [
            (
                path.join("redirected/.situate"),
                other.path().join(".situate"),
            ),
            (path.join("alias"), other.path().to_path_buf()),
        ] {
            let output = std::process::Command::new("cmd")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&link)
                .arg(&target)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        assert!(Storage::open(&path.join("redirected"), "one").is_err());
        assert!(Storage::open(&path.join("alias"), "one").is_err());
        storage.save(&keys, b"replacement").unwrap();
        storage.create_conversation("chat", "").unwrap();
        storage.save_model(b"{}").unwrap();
        assert_eq!(
            &**storage.load(&keys).unwrap().as_ref().unwrap(),
            b"replacement"
        );
        for name in [
            FILE,
            "conversations/chat/metadata.json",
            "conversations/chat/history.jsonl",
            "chat-model.json",
        ] {
            assert!(path.join(".situate").join(name).is_file());
            assert!(!other.path().join(".situate").join(name).exists());
        }
        storage.remove(&keys).unwrap();
        assert!(keys.0.borrow().is_empty());
        std::fs::remove_dir(path.join("redirected/.situate")).unwrap();
        std::fs::remove_dir(path.join("alias")).unwrap();
    }

    #[test]
    fn failed_key_storage_preserves_old_connection() {
        let dir = workspace();
        let path = dir.path().canonicalize().unwrap();
        let storage = Storage::open(&path, "one").unwrap();
        let keys = Keys::default();
        storage.save(&keys, b"old").unwrap();
        assert!(storage.save(&Unavailable, b"replacement").is_err());
        assert_eq!(&**storage.load(&keys).unwrap().as_ref().unwrap(), b"old");
        storage.save(&keys, b"replacement").unwrap();
        assert_eq!(keys.0.borrow().len(), 1);
        storage.remove(&keys).unwrap();
        assert!(keys.0.borrow().is_empty());
        assert!(storage.load(&keys).unwrap().is_none());
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlink_directories_and_credential_files() {
        let dir = workspace();
        let other = workspace();
        let path = dir.path().canonicalize().unwrap();
        situate_host::unix_test_support::symlink(other.path(), path.join("alias")).unwrap();
        assert!(Storage::open(&path.join("alias"), "one").is_err());
        situate_host::unix_test_support::symlink(
            other.path().join("missing"),
            path.join(".situate").join(FILE),
        )
        .unwrap();
        assert!(
            Storage::open(&path, "one")
                .unwrap()
                .load(&Keys::default())
                .is_err()
        );
    }
    #[cfg(unix)]
    #[test]
    fn fifo_is_rejected_without_waiting_for_a_writer() {
        let dir = workspace();
        let path = dir.path().canonicalize().unwrap();
        let storage = Storage::open(&path, "one").unwrap();
        std::fs::create_dir_all(path.join(".situate/conversations/chat")).unwrap();
        for name in [FILE, "conversations/chat/metadata.json", "chat-model.json"] {
            situate_host::unix_test_support::make_fifo(&path.join(".situate").join(name)).unwrap();
        }
        assert!(storage.load(&Keys::default()).is_err());
        assert!(storage.read_conversation("chat").is_err());
        assert!(storage.read_model().is_err());
    }
    #[test]
    fn model_metadata_is_bounded_atomic_and_separate_from_chat_and_credentials() {
        let directory = workspace();
        let path = directory.path().canonicalize().unwrap();
        let storage = Storage::open(&path, "one").unwrap();
        let keys = Keys::default();
        storage.save(&keys, b"synthetic-credential").unwrap();
        let encrypted = std::fs::read(path.join(".situate").join(FILE)).unwrap();
        storage.create_conversation("chat", "").unwrap();
        assert!(storage.read_model().unwrap().is_none());
        storage.save_model(br#"{"model":"one"}"#).unwrap();
        storage.save_model(br#"{"model":"two"}"#).unwrap();
        assert!(storage.save_model(&vec![0; 4097]).is_err());
        assert_eq!(
            storage.read_model().unwrap().unwrap(),
            br#"{"model":"two"}"#
        );
        assert_eq!(
            storage.read_conversation("chat").unwrap().unwrap().messages,
            serde_json::json!([])
        );
        assert_eq!(
            std::fs::read(path.join(".situate").join(FILE)).unwrap(),
            encrypted
        );
        assert_eq!(
            &**storage.load(&keys).unwrap().as_ref().unwrap(),
            b"synthetic-credential"
        );
        std::fs::write(path.join(".situate/chat-model.json"), vec![0; 4097]).unwrap();
        assert!(storage.read_model().is_err());
    }
    #[cfg(unix)]
    #[test]
    fn model_metadata_never_follows_a_symlink_and_can_replace_invalid_local_metadata() {
        let directory = workspace();
        let path = directory.path().canonicalize().unwrap();
        let external = path.join("external");
        std::fs::write(&external, b"external contents").unwrap();
        let preference = path.join(".situate/chat-model.json");
        situate_host::unix_test_support::symlink(&external, &preference).unwrap();
        let storage = Storage::open(&path, "one").unwrap();
        assert!(storage.read_model().is_err());
        storage.save_model(b"{}").unwrap();
        assert_eq!(storage.read_model().unwrap().unwrap(), b"{}");
        assert_eq!(std::fs::read(external).unwrap(), b"external contents");
    }
    #[test]
    fn credential_lock_serializes_rotating_refresh_and_reload_without_cross_workspace_mutation() {
        let one = workspace();
        let two = workspace();
        let path = one.path().canonicalize().unwrap();
        let storage = Storage::open(&path, "one").unwrap();
        let competing = Storage::open(&path, "one").unwrap();
        let other = Storage::open(&two.path().canonicalize().unwrap(), "two").unwrap();
        let keys = Keys::default();
        storage
            .save(&keys, br#"{"refresh":"old","expires":0}"#)
            .unwrap();
        other.save(&keys, b"other-workspace").unwrap();
        let first = storage.lock_credentials().unwrap();
        assert!(competing.lock_credentials().is_err());
        let other_lock = other.lock_credentials().unwrap();
        storage
            .save(&keys, br#"{"refresh":"rotated","expires":999999}"#)
            .unwrap();
        drop(first);
        let second = competing.lock_credentials().unwrap();
        assert_eq!(
            &**competing.load(&keys).unwrap().as_ref().unwrap(),
            br#"{"refresh":"rotated","expires":999999}"#
        );
        assert_eq!(
            &**other.load(&keys).unwrap().as_ref().unwrap(),
            b"other-workspace"
        );
        drop((second, other_lock));
    }
    #[cfg(unix)]
    #[test]
    fn owner_drop_unlocks_while_an_unrelated_fork_still_holds_the_descriptor() {
        let directory = workspace();
        let storage = Storage::open(&directory.path().canonicalize().unwrap(), "one").unwrap();
        for name in ["ai-connection.lock", "conversations.lock"] {
            let lock = storage.lock_named(name).unwrap();
            let worker = situate_host::unix_test_support::PausedChild::spawn();
            let while_owned = storage.lock_named(name);
            drop(lock);
            let after_drop = storage.lock_named(name);
            worker.resume();
            assert!(
                while_owned.is_err(),
                "the owner must retain cross-process exclusion"
            );
            assert!(
                after_drop.is_ok(),
                "an unrelated child must not extend the owner's lock: {:?}",
                after_drop.err()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn credential_lock_rejects_symlinks_and_non_regular_files() {
        let directory = workspace();
        let path = directory.path().canonicalize().unwrap();
        let lock = path.join(".situate/ai-connection.lock");
        situate_host::unix_test_support::symlink(path.join("outside"), &lock).unwrap();
        let storage = Storage::open(&path, "one").unwrap();
        assert!(storage.lock_credentials().is_err());
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
        assert!(storage.lock_credentials().is_err());
    }
    #[test]
    fn modified_ciphertext_is_not_accepted() {
        let dir = workspace();
        let path = dir.path().canonicalize().unwrap();
        let keys = Keys::default();
        let storage = Storage::open(&path, "one").unwrap();
        storage.save(&keys, b"token").unwrap();
        let file = path.join(".situate").join(FILE);
        let mut envelope: Envelope =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        envelope.ciphertext[0] ^= 1;
        std::fs::write(file, serde_json::to_vec(&envelope).unwrap()).unwrap();
        assert!(storage.load(&keys).is_err());
    }
}
