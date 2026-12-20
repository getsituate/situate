use super::*;
use crate::{ai_storage::Storage, local_secret};
use zeroize::Zeroizing;

pub type Secret = Zeroizing<Vec<u8>>;

const ERROR: &str = "native.plugins.hostFailed";
#[cfg(not(target_os = "ios"))]
const LEGACY_FILE: &str = "credentials.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    salt: Option<[u8; 32]>,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}

pub fn new_key() -> Result<Secret, String> {
    local_secret::random::<32>()
        .map(|key| Zeroizing::new(key.to_vec()))
        .map_err(|_| ERROR.into())
}

fn owner(root: &Path, id: &str, expected: &str) -> Result<Dir, String> {
    let plugin = folder::plugin(root, id)?;
    let marker = child(&plugin, ".runtime").map_err(|e| e.to_string())?;
    if folder::read(&marker, "identity")?.as_deref() != Some(expected.as_bytes()) {
        return Err("native.plugins.stateConflict".into());
    }
    device_activation::records_root(root, id, &marker, Some(expected), true)?.ok_or(ERROR.into())
}

pub struct CredentialStore<'a> {
    local: &'a Storage,
    name: String,
    aad: Vec<u8>,
    #[cfg(not(target_os = "ios"))]
    legacy: Dir,
}

impl<'a> CredentialStore<'a> {
    /// The caller holds the master store's credential lock for this store's lifetime.
    pub fn new(
        local: &'a Storage,
        root: &Path,
        id: &str,
        scope: &str,
        expected: &str,
    ) -> Result<Self, String> {
        let marker = owner(root, id, expected)?;
        #[cfg(target_os = "ios")]
        drop(marker);
        Ok(Self {
            local,
            name: private_record_name(scope, id, expected)?,
            aad: format!("plugin:{scope}:{id}:{expected}").into_bytes(),
            #[cfg(not(target_os = "ios"))]
            legacy: marker,
        })
    }

    pub fn load(&self, key: &[u8]) -> Result<Option<Secret>, String> {
        if let Some(bytes) = self
            .local
            .read_named(&self.name, MAX_TEXT)
            .map_err(|_| ERROR)?
        {
            let (version, data) = open(key, &self.aad, &bytes)?;
            if version != local_secret::VERSION {
                return Err(ERROR.into());
            }
            #[cfg(not(target_os = "ios"))]
            if let Ok(Some(legacy)) = folder::read(&self.legacy, LEGACY_FILE)
                && let Ok((_, old)) = open(key, &self.aad, &legacy)
                && *old == *data
            {
                self.retire_legacy()?;
            }
            return Ok(Some(data));
        }
        #[cfg(not(target_os = "ios"))]
        if let Some(bytes) = folder::read(&self.legacy, LEGACY_FILE)? {
            let (_, data) = open(key, &self.aad, &bytes)?;
            self.save(key, &data)?;
            self.retire_legacy()?;
            return Ok(Some(data));
        }
        Ok(None)
    }

    #[cfg(not(target_os = "ios"))]
    fn retire_legacy(&self) -> Result<(), String> {
        self.confirm_durable()?;
        match self.legacy.remove_file(LEGACY_FILE) {
            Ok(()) => crate::durable_storage::sync_directory(&self.legacy)
                .map_err(|_| "native.plugins.stateOutcomeUnknown".into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("native.plugins.stateOutcomeUnknown".into()),
        }
    }

    pub fn confirm_durable(&self) -> Result<(), String> {
        if self.local.sync_directory() {
            Ok(())
        } else {
            Err("native.plugins.stateOutcomeUnknown".into())
        }
    }

    pub fn save(&self, key: &[u8], data: &[u8]) -> Result<(), String> {
        save_to(&self.local.dir, &self.name, key, &self.aad, data)
    }
}

fn private_record_name(scope: &str, id: &str, incarnation: &str) -> Result<String, String> {
    let identity = serde_json::to_vec(&(scope, id, incarnation)).map_err(|_| ERROR)?;
    let digest = ring::digest::digest(&ring::digest::SHA256, &identity);
    let hash: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("plugin-{hash}.json"))
}

/// Remove credentials for a durably uninstalled incarnation under the master store's lock.
pub fn forget(local: &Storage, scope: &str, id: &str, incarnation: &str) -> Result<(), String> {
    let name = private_record_name(scope, id, incarnation)?;
    match local.dir.remove_file(&name) {
        Ok(()) if local.sync_directory() => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err("native.plugins.stateOutcomeUnknown".into()),
    }
}

fn open(master: &[u8], aad: &[u8], bytes: &[u8]) -> Result<(u8, Secret), String> {
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| ERROR)?;
    if master.len() != 32 {
        return Err(ERROR.into());
    }
    let derived;
    let key = match (envelope.version, envelope.salt) {
        (local_secret::VERSION, Some(salt)) => {
            derived = local_secret::plugin_key(master, &salt).map_err(|_| ERROR)?;
            &*derived
        }
        (1, None) => master,
        _ => return Err(ERROR.into()),
    };
    let plaintext = local_secret::open(
        envelope.version,
        key,
        &envelope.nonce,
        aad,
        &envelope.ciphertext,
    )
    .map_err(|_| ERROR)?;
    Ok((envelope.version, plaintext))
}

fn save_to(
    dir: &Dir,
    name: &str,
    master: &[u8],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<(), String> {
    if plaintext.len() > 65_536 {
        return Err("native.plugins.tooLarge".into());
    }
    if master.len() != 32 {
        return Err(ERROR.into());
    }
    let salt = local_secret::random().map_err(|_| ERROR)?;
    let key = local_secret::plugin_key(master, &salt).map_err(|_| ERROR)?;
    let nonce = local_secret::random().map_err(|_| ERROR)?;
    let ciphertext = local_secret::seal(&*key, nonce, aad, plaintext).map_err(|_| ERROR)?;
    let bytes = serde_json::to_vec(&Envelope {
        version: local_secret::VERSION,
        salt: Some(salt),
        nonce: nonce.to_vec(),
        ciphertext,
    })
    .map_err(|_| ERROR)?;
    if !Storage::replace_verified(dir, name, &bytes, |readback| {
        let (_, recovered) = open(master, aad, readback)?;
        if *recovered != plaintext {
            return Err(ERROR.into());
        }
        Ok(())
    })
    .map_err(|_| ERROR)?
    {
        return Err("native.plugins.stateOutcomeUnknown".into());
    }
    Ok(())
}

#[cfg(all(test, not(target_os = "ios")))]
mod tests {
    use super::*;

    #[test]
    fn published_plugin_secret_upgrades_and_repeated_writes_keep_fresh_salts() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(".situate/plugins/demo/.runtime");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("identity"), "fixture-installation").unwrap();
        let master = [9; 32];
        let nonce = [5; 24];
        let expected = br#"{"service":"synthetic"}"#;
        let old = serde_json::to_vec(&Envelope {
            version: 1,
            salt: None,
            nonce: nonce.to_vec(),
            ciphertext: local_secret::legacy_fixture(
                &master,
                &nonce,
                b"plugin:scope:demo:fixture-installation",
                expected,
            ),
        })
        .unwrap();
        std::fs::write(path.join(LEGACY_FILE), &old).unwrap();
        let private_dir = tempfile::tempdir().unwrap();
        let private = private_dir.path().canonicalize().unwrap();
        std::fs::create_dir(private.join(".situate")).unwrap();
        let local = Storage::open(&private, "test-master").unwrap();
        let _lock = local.lock_credentials().unwrap();
        let store = |scope| {
            CredentialStore::new(&local, root.path(), "demo", scope, "fixture-installation")
                .unwrap()
        };
        assert!(store("different").load(&master).is_err());
        assert_eq!(std::fs::read(path.join(LEGACY_FILE)).unwrap(), old);
        let store = store("scope");
        assert_eq!(store.load(&master).unwrap().unwrap().as_slice(), expected);
        assert!(!path.join(LEGACY_FILE).exists());
        let sealed = private.join(".situate").join(&store.name);
        let current: Envelope = serde_json::from_slice(&std::fs::read(&sealed).unwrap()).unwrap();
        assert_eq!((current.version, current.nonce.len()), (2, 12));
        store.save(&master, expected).unwrap();
        let next: Envelope = serde_json::from_slice(&std::fs::read(sealed).unwrap()).unwrap();
        assert!(current.salt.is_some() && next.salt.is_some());
        assert_ne!(current.salt, next.salt);
        std::fs::write(path.join(LEGACY_FILE), &old).unwrap();
        assert_eq!(store.load(&master).unwrap().unwrap().as_slice(), expected);
        assert!(!path.join(LEGACY_FILE).exists());
        forget(&local, "scope", "demo", "different-installation").unwrap();
        assert_eq!(store.load(&master).unwrap().unwrap().as_slice(), expected);
        forget(&local, "scope", "demo", "fixture-installation").unwrap();
        assert!(store.load(&master).unwrap().is_none());
    }
}

pub fn pending_migration(root: &Path) -> Result<Vec<String>, String> {
    let mut pending = vec![];
    for (id, marker) in folder::records(root)? {
        if let Some(local) = device_activation::local_metadata(root, &id, &marker, false)?
            && folder::read(&local, "credential-migration")?.as_deref() == Some(b"pending")
        {
            pending.push(id);
        }
    }
    Ok(pending)
}

pub fn finish_migration(root: &Path, id: &str) -> Result<(), String> {
    let marker = folder::metadata(&folder::plugin(root, id)?)?;
    let local = device_activation::local_metadata(root, id, &marker, true)?.ok_or(ERROR)?;
    if !folder::replace(&local, "credential-migration", b"complete")? {
        return Err("native.plugins.stateOutcomeUnknown".into());
    }
    Ok(())
}
