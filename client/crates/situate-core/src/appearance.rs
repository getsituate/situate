use crate::ai_storage::StorageLock;
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha1collisiondetection::Sha1CD;
use std::{
    io::{Read, Write},
    path::Path,
};

#[cfg(test)]
mod tests;

pub(crate) const FILE: &str = "appearance.json";
pub(crate) const LOCK: &str = "appearance.lock";
const STORAGE: &str = "native.appearance.storage";
const INVALID: &str = "native.appearance.invalid";
pub(crate) const LIMIT: u64 = 65_536;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Accent {
    Violet,
    Cobalt,
    Sky,
    Tangerine,
    Peach,
    Lemon,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Snapshot {
    pub accent: Accent,
    pub theme: Option<String>,
    pub writable: bool,
    pub revision: Option<String>,
}
impl Default for Snapshot {
    fn default() -> Self {
        Self {
            accent: Accent::Violet,
            theme: None,
            writable: false,
            revision: None,
        }
    }
}

pub struct Storage {
    dir: Dir,
}
impl Storage {
    pub fn open(root: &Path) -> Result<Self, String> {
        let dir = crate::durable_storage::open_workspace_marker(root).map_err(|_| STORAGE)?;
        Ok(Self { dir })
    }
    pub fn bytes(&self) -> Result<Option<Vec<u8>>, String> {
        self.read_named(FILE)
    }
    pub(crate) fn read_named(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        match self.dir.symlink_metadata(name) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(STORAGE.into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(STORAGE.into()),
        }
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        situate_host::fs::nonblocking_file_options(&mut options);
        let file = match self.dir.open_with(name, &options) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(STORAGE.into()),
        };
        if !file.metadata().map_err(|_| STORAGE)?.is_file() {
            return Err(STORAGE.into());
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| STORAGE)?;
        if bytes.len() as u64 > LIMIT {
            return Err(INVALID.into());
        }
        Ok(Some(bytes))
    }
    fn lock(&self) -> Result<StorageLock, String> {
        self.lock_named(LOCK)
    }
    pub(crate) fn lock_named(&self, name: &str) -> Result<StorageLock, String> {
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
            .map_err(|_| STORAGE)?
            .into_std();
        if !file.metadata().map_err(|_| STORAGE)?.is_file() {
            return Err(STORAGE.into());
        }
        file.try_lock().map_err(|_| "native.appearance.busy")?;
        Ok(StorageLock(file))
    }
    pub fn writable(&self) -> bool {
        self.writable_named(FILE)
    }
    pub(crate) fn writable_named(&self, name: &str) -> bool {
        let directory = self
            .dir
            .dir_metadata()
            .is_ok_and(|m| !m.permissions().readonly());
        let file = match self.dir.symlink_metadata(name) {
            Ok(m) => m.is_file() && !m.permissions().readonly(),
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        };
        directory && file
    }
    pub fn snapshot(&self) -> Result<Snapshot, String> {
        let (_, mut snapshot) = decode(self.bytes()?.as_deref())?;
        snapshot.writable = self.writable();
        Ok(snapshot)
    }
    pub fn update(
        &self,
        accent: Accent,
        expected_revision: Option<&str>,
    ) -> Result<Snapshot, String> {
        self.write(accent, None, expected_revision)
    }

    pub fn select(
        &self,
        accent: Accent,
        theme: Option<&str>,
        expected_revision: Option<&str>,
    ) -> Result<Snapshot, String> {
        let selection = theme.map(parse_theme).transpose()?;
        self.write(accent, Some(json!(selection)), expected_revision)
    }

    fn write(
        &self,
        accent: Accent,
        selection: Option<Value>,
        expected_revision: Option<&str>,
    ) -> Result<Snapshot, String> {
        if !self.writable() {
            return Err("native.appearance.readOnly".into());
        }
        let _lock = self.lock()?;
        let original = self.bytes()?;
        let (mut document, current) = decode(original.as_deref())?;
        if current.revision.as_deref() != expected_revision {
            return Err("native.appearance.changed".into());
        }
        document["accent"] = json!(accent);
        // Setup edits only change the accent. An explicit built-in choice records null
        // so an older device-local theme cannot be imported again.
        if let Some(selection) = selection {
            document["pluginTheme"] = selection;
        }
        document["generation"] = json!(uuid::Uuid::new_v4().to_string());
        let bytes = serde_json::to_vec_pretty(&document).map_err(|_| STORAGE)?;
        let (_, mut saved) = decode(Some(&bytes))?;
        self.save_named(FILE, &bytes, original.as_deref())?;
        saved.writable = self.writable();
        Ok(saved)
    }
    pub(crate) fn save_named(
        &self,
        name: &str,
        bytes: &[u8],
        expected: Option<&[u8]>,
    ) -> Result<(), String> {
        if bytes.len() as u64 > LIMIT {
            return Err(INVALID.into());
        }
        let temp = format!("{name}-{}.tmp", uuid::Uuid::new_v4());
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        situate_host::fs::private_file_options(&mut options);
        let mut file = self.dir.open_with(&temp, &options).map_err(|_| STORAGE)?;
        let result = (|| {
            file.write_all(bytes).map_err(|_| STORAGE)?;
            file.sync_all().map_err(|_| STORAGE)?;
            if self.read_named(name)?.as_deref() != expected {
                return Err("native.appearance.changed".into());
            }
            self.dir
                .rename(&temp, &self.dir, name)
                .map_err(|_| STORAGE)?;
            crate::durable_storage::sync_directory(&self.dir)
                .map_err(|_| "native.appearance.durability")?;
            Ok(())
        })();
        if result.is_err() {
            let _ = self.dir.remove_file(&temp);
        }
        result
    }
}

pub fn parse_theme(key: &str) -> Result<[String; 3], String> {
    let parts: [String; 3] = serde_json::from_str(key).map_err(|_| INVALID)?;
    if !parts.iter().all(|part| {
        !part.is_empty()
            && part.len() <= 128
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    }) {
        return Err(INVALID.into());
    }
    Ok(parts)
}

pub fn decode(bytes: Option<&[u8]>) -> Result<(Value, Snapshot), String> {
    let Some(bytes) = bytes else {
        return Ok((json!({"version":1,"accent":"violet"}), Snapshot::default()));
    };
    if bytes.len() as u64 > LIMIT {
        return Err(INVALID.into());
    }
    let document: Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if document.get("version").and_then(Value::as_u64) != Some(1) {
        return Err(INVALID.into());
    }
    let accent = serde_json::from_value(document["accent"].clone()).map_err(|_| INVALID)?;
    let theme = match &document["pluginTheme"] {
        Value::Null => None,
        value => {
            let key = value.to_string();
            parse_theme(&key)?;
            Some(key)
        }
    };
    let mut hash = Sha1CD::default();
    hash.update(bytes);
    let digest = hash.finalize_cd().map_err(|_| INVALID)?;
    let revision = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok((
        document,
        Snapshot {
            accent,
            theme,
            writable: false,
            revision: Some(revision),
        },
    ))
}
