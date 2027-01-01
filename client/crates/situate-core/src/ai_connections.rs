use super::*;

#[path = "ai_connection_catalog.rs"]
mod catalog;
pub use catalog::{CATALOG_BYTES, CatalogKey};

#[cfg(any(target_os = "ios", test))]
#[path = "ai_ios_associations.rs"]
mod ios_associations;
#[cfg(test)]
#[path = "ai_connections_tests.rs"]
mod tests;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

const MANIFEST: &str = "ai-connections.json";
pub const ASSOCIATION_REQUIRED: &str = "native.ai.storage.associationRequired";
const INVALID: &str = "native.ai.storage.invalid";
const MISSING: &str = "native.ai.access.required";

const CONNECTION_BYTES: usize = 65_536;

fn fits_secret(data: &[u8]) -> bool {
    if data.len() <= CONNECTION_BYTES {
        return true;
    }
    // Reserve only the new metadata when upgrading a full credential record.
    if data.len() > CONNECTION_BYTES + 96 {
        return false;
    }
    let Ok(Value::Object(mut record)) = serde_json::from_slice(data) else {
        return false;
    };
    if let Some(key) = record.remove("catalogKey")
        && serde_json::from_value::<CatalogKey>(key).is_err()
    {
        return false;
    }
    if let Some(block) = record
        .get_mut("oauth")
        .and_then(Value::as_object_mut)
        .and_then(|oauth| oauth.remove("refreshBlock"))
        && !matches!(
            block.as_str(),
            Some("retryable" | "unconfirmed" | "rejected")
        )
    {
        return false;
    }
    serde_json::to_vec(&record).is_ok_and(|base| base.len() <= CONNECTION_BYTES)
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Record {
    pub id: String,
    pub revision: String,
    pub config: Value,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub version: u8,
    pub workspace_id: String,
    pub selected: Option<String>,
    pub connections: Vec<Record>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    version: u8,
    locations: BTreeMap<String, std::path::PathBuf>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    version: u8,
    phase: PublicationPhase,
    before: Option<Manifest>,
    after: Manifest,
    secret: Option<PendingSecret>,
}
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PublicationPhase {
    Prepared,
    Publishing,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingSecret {
    record: Record,
    envelope: Envelope,
    previous_key: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyAllocation {
    connection: String,
    revision: String,
    key: String,
}
use crate::local_secret::id;

pub(super) fn valid_id(id: &str) -> bool {
    id.len() == 48
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn check_id(id: &str) -> Result<(), String> {
    if valid_id(id) {
        Ok(())
    } else {
        Err(INVALID.into())
    }
}
fn publish(storage: &Storage, name: &str, bytes: &[u8]) -> Result<(), String> {
    if !storage.replace(name, &format!("{}-{}.tmp", name, id()), bytes)? {
        return Err("native.ai.access.durability".into());
    }
    Ok(())
}
impl Storage {
    // Standalone envelopes predate the profile's connection manifest. Keep them
    // recoverable without selecting a provider from an imported directory.
    pub(crate) fn retire_workspace_credentials(&self) -> Result<(), String> {
        for (name, limit) in [
            (FILE, 262_144),
            (KEY_TRANSITION, 262_144),
            ("ai-settings.json", 65_536),
            ("chat-model.json", 4096),
        ] {
            let Some(bytes) = self.read_named(name, limit)? else {
                continue;
            };
            let directory =
                ConversationDevice::directory(&self.location, &self.dir)?.ok_or(ERROR)?;
            let archived = format!("legacy-{name}");
            match Self::read_in(&directory, &archived, limit)? {
                Some(existing) if existing != bytes => return Err(INVALID.into()),
                Some(_) => crate::durable_storage::sync_directory(&directory).map_err(|_| ERROR)?,
                None => {
                    let temporary = format!("{}.tmp", uuid::Uuid::new_v4());
                    if !Self::replace_in(&directory, &archived, &temporary, &bytes)? {
                        return Err(ERROR.into());
                    }
                }
            }
            if Self::read_in(&directory, &archived, limit)?.as_ref() != Some(&bytes)
                || self.read_named(name, limit)?.as_ref() != Some(&bytes)
            {
                return Err(INVALID.into());
            }
            self.dir.remove_file(name).map_err(|_| ERROR)?;
            crate::durable_storage::sync_directory(&self.dir).map_err(|_| ERROR)?;
        }
        Ok(())
    }

    pub(super) fn lock_device_credentials(&self) -> Result<StorageLock, String> {
        let manifest = match self.connection_manifest()? {
            Some(manifest) => manifest,
            None => {
                let _initialization = self.device()?.lock_named("initialization.lock")?;
                match self.connection_manifest()? {
                    Some(manifest) => manifest,
                    None => {
                        let manifest = Manifest {
                            version: 1,
                            workspace_id: self.workspace_identity()?,
                            selected: None,
                            connections: vec![],
                        };
                        self.bind(&manifest)?;
                        self.publish_manifest(&manifest)?;
                        manifest
                    }
                }
            }
        };
        self.device()?
            .lock_named(&format!("credentials-{}.lock", manifest.workspace_id))
    }
    pub fn with_device_store(mut self, path: &Path) -> Result<Self, String> {
        if path.starts_with(&self.location) {
            return Err(ERROR.into());
        }
        let dir = crate::durable_storage::open_storage_dir(path).map_err(|_| ERROR)?;
        self.device = Some(Box::new(Storage {
            dir,
            scope: String::new(),
            conversation_indexes: Default::default(),
            location: path.to_owned(),
            ios_association: None,
            device: None,
            access_guard: None,
            conversation_lock_wait: Default::default(),
        }));
        Ok(self)
    }
    fn device(&self) -> Result<&Storage, String> {
        self.device.as_deref().ok_or_else(|| ERROR.into())
    }
    fn association_location(&self) -> &Path {
        self.ios_association.as_deref().unwrap_or(&self.location)
    }
    fn save_bindings(&self, mut bindings: Binding) -> Result<(), String> {
        if self.ios_association.is_some() {
            bindings.version = 2;
        }
        publish(
            self.device()?,
            "associations.json",
            &serde_json::to_vec(&bindings).map_err(|_| ERROR)?,
        )
    }
    pub(crate) fn setup_binding(
        &self,
        source: &Path,
        target: &Path,
    ) -> Result<(StorageLock, Option<String>), String> {
        let lock = self.device()?.lock_named("associations.lock")?;
        let bindings = self.bindings()?;
        if self.association_location() != source {
            return Err(ASSOCIATION_REQUIRED.into());
        }
        // Older iOS installations used absolute container paths. Opening the target
        // must not migrate a previous occupant's credentials to the moved workspace.
        let legacy = target
            .strip_prefix("ios-documents")
            .ok()
            .map(|relative| Path::new("Documents").join(relative));
        if bindings.locations.values().any(|path| {
            path == target
                || (path.is_absolute() && legacy.as_ref().is_some_and(|tail| path.ends_with(tail)))
        }) {
            return Err("native.workspace.move.assigned".into());
        }
        let mut matches = bindings
            .locations
            .iter()
            .filter(|(_, path)| *path == source);
        let id = matches.next().map(|(id, _)| id.clone());
        if matches.next().is_some() {
            return Err(INVALID.into());
        }
        Ok((lock, id))
    }

    pub(crate) fn finish_setup_binding(
        &self,
        source: &Path,
        target: &Path,
        id: Option<&str>,
    ) -> Result<(), String> {
        if self.association_location() != target {
            return Err(ASSOCIATION_REQUIRED.into());
        }
        let _lock = self.device()?.lock_named("associations.lock")?;
        let mut bindings = self.bindings()?;
        if bindings
            .locations
            .iter()
            .any(|(key, path)| (path == source || path == target) && Some(key.as_str()) != id)
        {
            return Err("native.workspace.move.assigned".into());
        }
        let Some(id) = id else { return Ok(()) };
        let path = bindings.locations.get_mut(id).ok_or(INVALID)?;
        if path == target {
            return Ok(());
        }
        if path != source {
            return Err(INVALID.into());
        }
        *path = target.to_owned();
        self.save_bindings(bindings)
    }

    fn existing_workspace_identity(&self) -> Result<Option<String>, String> {
        Ok(self
            .bindings()?
            .locations
            .into_iter()
            .find(|(_, location)| location == self.association_location())
            .map(|(id, _)| id))
    }
    fn workspace_identity(&self) -> Result<String, String> {
        if let Some(identity) = self.existing_workspace_identity()? {
            return Ok(identity);
        }
        let _lock = self.device()?.lock_named("associations.lock")?;
        let mut bindings = self.bindings()?;
        if let Some((id, _)) = bindings
            .locations
            .iter()
            .find(|(_, location)| *location == self.association_location())
        {
            return Ok(id.clone());
        }
        let identity = id();
        bindings
            .locations
            .insert(identity.clone(), self.association_location().to_owned());
        self.save_bindings(bindings)?;
        Ok(identity)
    }
    pub fn connection_manifest(&self) -> Result<Option<Manifest>, String> {
        if self.device.is_none() {
            return Ok(None);
        }
        let Some(identity) = self.existing_workspace_identity()? else {
            return Ok(None);
        };
        let name = format!("{identity}-{MANIFEST}");
        let Some(bytes) = self.device()?.read_named(&name, 262_144)? else {
            return Ok(None);
        };
        let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        check_id(&manifest.workspace_id)?;
        if manifest.version != 1 || manifest.connections.len() > 100 {
            return Err(INVALID.into());
        }
        let mut seen = HashSet::new();
        for record in &manifest.connections {
            check_id(&record.id)?;
            check_id(&record.revision)?;
            if !seen.insert(&record.id) || record.config["connectionId"] != record.id {
                return Err(INVALID.into());
            }
        }
        if manifest
            .selected
            .as_ref()
            .is_some_and(|id| !seen.contains(id))
        {
            return Err(INVALID.into());
        }
        Ok(Some(manifest))
    }
    fn bindings(&self) -> Result<Binding, String> {
        let Some(bytes) = self.device()?.read_named("associations.json", 1_048_576)? else {
            return Ok(Binding {
                version: 1,
                locations: BTreeMap::new(),
            });
        };
        let binding: Binding = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if !matches!(binding.version, 1 | 2)
            || binding.locations.iter().any(|(id, path)| {
                !valid_id(id)
                    || !(path.is_absolute()
                        || (binding.version == 2
                            && path.starts_with("ios-documents")
                            && path
                                .components()
                                .all(|part| matches!(part, std::path::Component::Normal(_)))))
            })
        {
            return Err(INVALID.into());
        }
        Ok(binding)
    }
    fn authorize(&self, manifest: &Manifest) -> Result<(), String> {
        if self
            .bindings()?
            .locations
            .get(&manifest.workspace_id)
            .map(|location| location.as_path())
            != Some(self.association_location())
        {
            return Err(ASSOCIATION_REQUIRED.into());
        }
        Ok(())
    }
    fn publish_manifest(&self, manifest: &Manifest) -> Result<(), String> {
        let bytes = serde_json::to_vec(manifest).map_err(|_| ERROR)?;
        if bytes.len() > 262_144 {
            return Err(ERROR.into());
        }
        #[cfg(test)]
        if tests::FAIL_MANIFEST.with(std::cell::Cell::get) {
            return Err(ERROR.into());
        }
        publish(
            self.device()?,
            &format!("{}-{}", self.workspace_identity()?, MANIFEST),
            &bytes,
        )
    }
    fn pending_name(&self) -> Result<Option<String>, String> {
        Ok(self
            .connection_manifest()?
            .map(|m| format!("publication-{}.json", m.workspace_id)))
    }
    pub fn has_pending_connection_publication(&self) -> Result<bool, String> {
        let Some(name) = self.pending_name()? else {
            return Ok(false);
        };
        Ok(self.device()?.read_named(&name, 1_048_576)?.is_some())
    }
    pub fn conflicting_connection_publication(&self) -> Result<Option<Record>, String> {
        let Some(name) = self.pending_name()? else {
            return Ok(None);
        };
        let Some(bytes) = self.device()?.read_named(&name, 1_048_576)? else {
            return Ok(None);
        };
        let pending: Publication = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        match self.merge_publication(&pending, pending.phase == PublicationPhase::Prepared) {
            Ok(_) => Ok(None),
            Err(error) if error == "native.ai.storage.publicationConflict" => {
                Ok(pending.secret.map(|s| s.record).or_else(|| {
                    pending.before.and_then(|before| {
                        before
                            .connections
                            .into_iter()
                            .find(|r| !pending.after.connections.iter().any(|next| r.id == next.id))
                    })
                }))
            }
            Err(error) => Err(error),
        }
    }
    pub fn recover_connection_publication(&self, keys: &impl KeyStore) -> Result<(), String> {
        let Some(name) = self.pending_name()? else {
            return Ok(());
        };
        if let Some(bytes) = self.device()?.read_named(&name, 1_048_576)? {
            let pending: Publication = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
            self.finish_publication(keys, &name, pending)?;
        }
        if let Some(manifest) = self.connection_manifest()? {
            self.recover_allocation(keys, &manifest)?;
        }
        Ok(())
    }
    fn finish_publication(
        &self,
        keys: &impl KeyStore,
        name: &str,
        mut pending: Publication,
    ) -> Result<(), String> {
        let allow_additions = pending.phase == PublicationPhase::Prepared;
        self.merge_publication(&pending, allow_additions)?;
        self.authorize(&pending.after)?;
        if let Some(secret) = &pending.secret {
            if !pending.after.connections.contains(&secret.record) {
                return Err(INVALID.into());
            }
            let bytes = serde_json::to_vec(&secret.envelope).map_err(|_| ERROR)?;
            Self::decrypt_bytes(keys, &pending.after, &secret.record, &bytes)?;
            let device = self.device()?;
            let name = Self::secret_name(&pending.after, &secret.record);
            if !Self::replace_verified(&device.dir, &name, &bytes, |readback| {
                Self::decrypt_bytes(keys, &pending.after, &secret.record, readback).map(|_| ())
            })? {
                return Err("native.ai.access.durability".into());
            }
        }
        let (mut current, mut merged) = self.merge_publication(&pending, allow_additions)?;
        if current != merged && pending.phase == PublicationPhase::Prepared {
            // Persist intent before rename: an interrupted publication cannot prove
            // whether a missing new record was never published or later removed.
            pending.phase = PublicationPhase::Publishing;
            pending = self.write_publication(name, &pending)?;
            (current, merged) = self.merge_publication(&pending, allow_additions)?;
        }
        if current != merged {
            self.publish_manifest(&merged)?;
        }
        if !self.device()?.sync_directory() {
            return Err("native.ai.access.durability".into());
        }
        if self.connection_manifest()?.as_ref() != Some(&merged) {
            return Err("native.ai.storage.publicationConflict".into());
        }
        if let Some(before) = &pending.before {
            for old in &before.connections {
                let next = pending.after.connections.iter().find(|r| r.id == old.id);
                if !next.is_some_and(|r| r.revision == old.revision) {
                    self.forget_record(keys, before, old)?;
                }
                if next.is_none() {
                    // Once the key is gone, an orphaned cache must not block other credentials.
                    let _ = self.remove_catalog(&merged.workspace_id, &old.id);
                }
            }
        }
        if let Some(previous) = pending
            .secret
            .as_ref()
            .and_then(|s| s.previous_key.as_ref())
        {
            check_id(previous)?;
            keys.delete(&format!("connection:{previous}"))?;
        }
        self.device()?.dir.remove_file(name).map_err(|_| ERROR)?;
        if !self.device()?.sync_directory() {
            return Err(ERROR.into());
        }
        Ok(())
    }
    fn merge_publication(
        &self,
        pending: &Publication,
        allow_additions: bool,
    ) -> Result<(Manifest, Manifest), String> {
        let conflict = "native.ai.storage.publicationConflict";
        let mut current = self.connection_manifest()?.ok_or(conflict)?;
        let original = current.clone();
        let before = pending.before.as_ref().ok_or(conflict)?;
        if pending.version != 1
            || current.workspace_id != before.workspace_id
            || current.workspace_id != pending.after.workspace_id
        {
            return Err(conflict.into());
        }
        for old in &before.connections {
            let next = pending.after.connections.iter().find(|r| r.id == old.id);
            let is_secret = pending
                .secret
                .as_ref()
                .is_some_and(|s| s.record.id == old.id);
            if next == Some(old) && !is_secret {
                continue;
            }
            let found = current.connections.iter().find(|r| r.id == old.id);
            if found != Some(old) && found != next {
                return Err(conflict.into());
            }
            if found == Some(old) && next != Some(old) {
                current.connections.retain(|r| r.id != old.id);
                if let Some(next) = next {
                    current.connections.push(next.clone());
                }
            }
        }
        for next in &pending.after.connections {
            if !before.connections.iter().any(|r| r.id == next.id) {
                match current.connections.iter().find(|r| r.id == next.id) {
                    Some(found) if found != next => return Err(conflict.into()),
                    Some(_) => (),
                    None if allow_additions => current.connections.push(next.clone()),
                    None => return Err(conflict.into()),
                }
            }
        }
        if before.selected != pending.after.selected && current.selected == before.selected {
            current.selected = pending.after.selected.clone();
        }
        if current
            .selected
            .as_ref()
            .is_some_and(|id| !current.connections.iter().any(|r| &r.id == id))
        {
            current.selected = None;
        }
        Ok((original, current))
    }
    pub fn discard_connection_publication(
        &self,
        keys: &impl KeyStore,
        id: &str,
    ) -> Result<bool, String> {
        let Some(name) = self.pending_name()? else {
            return Ok(false);
        };
        let Some(bytes) = self.device()?.read_named(&name, 1_048_576)? else {
            return Ok(false);
        };
        let pending: Publication = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        self.authorize(&pending.after)?;
        if let Some(secret) = &pending.secret {
            if secret.record.id != id {
                return Ok(false);
            }
            check_id(&secret.envelope.key_id)?;
            keys.delete(&format!("connection:{}", secret.envelope.key_id))?;
            if let Some(previous) = &secret.previous_key {
                check_id(previous)?;
                keys.delete(&format!("connection:{previous}"))?;
            }
            self.forget_record(keys, &pending.after, &secret.record)?;
            if let Some(old) = pending
                .before
                .as_ref()
                .and_then(|before| before.connections.iter().find(|r| r.id == id))
            {
                self.forget_record(keys, pending.before.as_ref().ok_or(INVALID)?, old)?;
            }
        } else {
            let Some(before) = pending.before.as_ref() else {
                return Err(INVALID.into());
            };
            let Some(old) = before.connections.iter().find(|r| r.id == id) else {
                return Ok(false);
            };
            if pending.after.connections.iter().any(|r| r.id == id) {
                return Ok(false);
            }
            self.forget_record(keys, before, old)?;
        }
        self.device()?.dir.remove_file(&name).map_err(|_| ERROR)?;
        if !self.device()?.sync_directory() {
            return Err(ERROR.into());
        }
        Ok(true)
    }
    fn commit_connections(
        &self,
        keys: &impl KeyStore,
        before: Option<Manifest>,
        after: Manifest,
        secret: Option<PendingSecret>,
    ) -> Result<(), String> {
        let name = format!("publication-{}.json", after.workspace_id);
        if self.device()?.read_named(&name, 1_048_576)?.is_some() {
            return Err("native.ai.storage.publicationPending".into());
        }
        let pending = Publication {
            version: 1,
            phase: PublicationPhase::Prepared,
            before,
            after,
            secret,
        };
        let recovered = self.write_publication(&name, &pending)?;
        self.finish_publication(keys, &name, recovered)?;
        self.recover_allocation(keys, &pending.after)
    }
    fn write_publication(&self, name: &str, pending: &Publication) -> Result<Publication, String> {
        let bytes = serde_json::to_vec(pending).map_err(|_| ERROR)?;
        if bytes.len() > 1_048_576 {
            return Err(ERROR.into());
        }
        publish(self.device()?, name, &bytes)?;
        let readback = self.device()?.read_named(name, 1_048_576)?.ok_or(ERROR)?;
        if readback != bytes {
            return Err(INVALID.into());
        }
        serde_json::from_slice(&readback).map_err(|_| INVALID.into())
    }
    fn bind(&self, manifest: &Manifest) -> Result<(), String> {
        let _transaction = self.device()?.lock_named("associations.lock")?;
        let mut bindings = self.bindings()?;
        bindings.locations.insert(
            manifest.workspace_id.clone(),
            self.association_location().to_owned(),
        );
        self.save_bindings(bindings)
    }
    pub fn new_connection_id() -> String {
        id()
    }
    pub fn connection_record(&self, id: &str) -> Result<Record, String> {
        check_id(id)?;
        self.connection_manifest()?
            .ok_or(MISSING)?
            .connections
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| MISSING.into())
    }
    pub fn selected_connection(&self) -> Result<Option<Record>, String> {
        let Some(manifest) = self.connection_manifest()? else {
            return Ok(None);
        };
        Ok(manifest
            .connections
            .into_iter()
            .find(|r| Some(&r.id) == manifest.selected.as_ref()))
    }
    pub fn select_connection(&self, id: &str) -> Result<(), String> {
        let mut manifest = self.connection_manifest()?.ok_or(MISSING)?;
        self.authorize(&manifest)?;
        if !manifest.connections.iter().any(|r| r.id == id) {
            return Err(MISSING.into());
        }
        manifest.selected = Some(id.into());
        self.publish_manifest(&manifest)
    }
    fn aad(manifest: &Manifest, record: &Record) -> Result<Vec<u8>, String> {
        serde_json::to_vec(&(
            "situate-device-connection-v1",
            &manifest.workspace_id,
            record,
        ))
        .map_err(|_| ERROR.into())
    }
    fn secret_name(manifest: &Manifest, record: &Record) -> String {
        format!(
            "{}-{}-{}.json",
            manifest.workspace_id, record.id, record.revision
        )
    }
    fn decrypt_record(
        &self,
        keys: &impl KeyStore,
        manifest: &Manifest,
        record: &Record,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        if !self
            .bindings()?
            .locations
            .contains_key(&manifest.workspace_id)
        {
            return Ok(None);
        }
        self.authorize(manifest)?;
        let Some(bytes) = self
            .device()?
            .read_named(&Self::secret_name(manifest, record), 262_144)?
        else {
            return Ok(None);
        };
        Self::decrypt_bytes(keys, manifest, record, &bytes).map(Some)
    }
    fn decrypt_bytes(
        keys: &impl KeyStore,
        manifest: &Manifest,
        record: &Record,
        bytes: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, String> {
        let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        if !local_secret::supported(envelope.version, &envelope.nonce)
            || !valid_id(&envelope.key_id)
        {
            return Err(INVALID.into());
        }
        let key = Zeroizing::new(keys.get(&format!("connection:{}", envelope.key_id))?);
        local_secret::open(
            envelope.version,
            &key,
            &envelope.nonce,
            &Self::aad(manifest, record)?,
            &envelope.ciphertext,
        )
        .map_err(|_| LOCKED.into())
    }
    /// Call with the credential lock held. Migration never touches another connection.
    pub fn upgrade_connection_for_use(
        &self,
        keys: &impl KeyStore,
        id: Option<&str>,
    ) -> Result<(), String> {
        #[cfg(target_os = "ios")]
        let _ = (keys, id);
        #[cfg(not(target_os = "ios"))]
        if let Some(manifest) = self.connection_manifest()? {
            self.authorize(&manifest)?;
            let id = id.or(manifest.selected.as_deref());
            if let Some(record) = manifest
                .connections
                .iter()
                .find(|r| Some(r.id.as_str()) == id)
            {
                let name = Self::secret_name(&manifest, record);
                let marker = format!("upgrade-{name}");
                let device = self.device()?;
                self.recover_record_keys(keys, &manifest, record, &marker)?;
                if let Some(bytes) = device.read_named(&name, 262_144)? {
                    let old: Envelope = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
                    if old.version == 1 {
                        let data = Self::decrypt_bytes(keys, &manifest, record, &bytes)?;
                        let (envelope, key) = Self::seal_secret(&manifest, record, &data)?;
                        let transition = KeyTransition {
                            previous: Some(old.key_id),
                            next: Some(envelope.key_id.clone()),
                        };
                        let account = format!("connection:{}", envelope.key_id);
                        let bytes = serde_json::to_vec(&envelope).map_err(|_| ERROR)?;
                        device.record_key_transition(&marker, &transition)?;
                        let result = keys.set(&account, &*key).and_then(|()| {
                            Self::replace_verified(&device.dir, &name, &bytes, |readback| {
                                Self::decrypt_bytes(keys, &manifest, record, readback).map(|_| ())
                            })
                        });
                        match result {
                            Ok(true) => {
                                self.recover_record_keys(keys, &manifest, record, &marker)?
                            }
                            Ok(false) => return Err("native.ai.access.durability".into()),
                            Err(error) => {
                                let _ = self.recover_record_keys(keys, &manifest, record, &marker);
                                return Err(error);
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
    #[cfg(not(target_os = "ios"))]
    fn recover_record_keys(
        &self,
        keys: &impl KeyStore,
        manifest: &Manifest,
        record: &Record,
        marker: &str,
    ) -> Result<(), String> {
        let device = self.device()?;
        let Some(transition) = device.read_key_transition(marker)? else {
            return Ok(());
        };
        let current = device
            .read_named(&Self::secret_name(manifest, record), 262_144)?
            .ok_or(INVALID)?;
        let active = key_id_from(&current)?;
        let retired = if Some(&active) == transition.next.as_ref() {
            Self::decrypt_bytes(keys, manifest, record, &current)?;
            transition.previous
        } else if Some(active) == transition.previous {
            transition.next
        } else {
            return Err(INVALID.into());
        };
        if !device.sync_directory() {
            return Err("native.ai.access.durability".into());
        }
        if let Some(retired) = retired {
            keys.delete(&format!("connection:{retired}"))?;
        }
        device.clear_key_transition(marker)
    }
    pub fn load_connection(
        &self,
        keys: &impl KeyStore,
        id: &str,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        let manifest = self.connection_manifest()?.ok_or(MISSING)?;
        let record = manifest
            .connections
            .iter()
            .find(|r| r.id == id)
            .ok_or(MISSING)?;
        self.decrypt_record(keys, &manifest, record)
    }
    pub fn load_captured_connection(
        &self,
        keys: &impl KeyStore,
        captured: &Manifest,
        record: &Record,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        if captured.version != 1 || !captured.connections.contains(record) {
            return Err(INVALID.into());
        }
        check_id(&captured.workspace_id)?;
        check_id(&record.id)?;
        check_id(&record.revision)?;
        self.decrypt_record(keys, captured, record)
    }
    pub(super) fn load_selected_connection(
        &self,
        keys: &impl KeyStore,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        let Some(record) = self.selected_connection()? else {
            return Ok(None);
        };
        self.load_connection(keys, &record.id)
    }
    fn seal_secret(
        manifest: &Manifest,
        record: &Record,
        data: &[u8],
    ) -> Result<(Envelope, Zeroizing<[u8; 32]>), String> {
        if !fits_secret(data) {
            return Err(ERROR.into());
        }
        let key = Zeroizing::new(local_secret::random::<32>().map_err(|_| ERROR)?);
        let nonce = local_secret::random().map_err(|_| ERROR)?;
        let ciphertext = local_secret::seal(&*key, nonce, &Self::aad(manifest, record)?, data)
            .map_err(|_| ERROR)?;
        Ok((
            Envelope {
                version: local_secret::VERSION,
                key_id: id(),
                nonce: nonce.to_vec(),
                ciphertext,
            },
            key,
        ))
    }
    fn allocation_name(workspace: &str) -> String {
        format!("connection-allocation-{workspace}.json")
    }
    pub fn has_connection_key_allocation(&self) -> Result<bool, String> {
        let Some(manifest) = self.connection_manifest()? else {
            return Ok(false);
        };
        Ok(self
            .device()?
            .read_named(&Self::allocation_name(&manifest.workspace_id), 1024)?
            .is_some())
    }
    fn recover_allocation(&self, keys: &impl KeyStore, manifest: &Manifest) -> Result<(), String> {
        let device = self.device()?;
        let name = Self::allocation_name(&manifest.workspace_id);
        let Some(bytes) = device.read_named(&name, 1024)? else {
            return Ok(());
        };
        self.authorize(manifest)?;
        let allocation: KeyAllocation = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        check_id(&allocation.connection)?;
        check_id(&allocation.revision)?;
        check_id(&allocation.key)?;
        let target = format!(
            "{}-{}-{}.json",
            manifest.workspace_id, allocation.connection, allocation.revision
        );
        let active = device
            .read_named(&target, 262_144)?
            .as_deref()
            .map(key_id_from)
            .transpose()?;
        if !device.sync_directory() {
            return Err("native.ai.access.durability".into());
        }
        if active.as_ref() != Some(&allocation.key) {
            keys.delete(&format!("connection:{}", allocation.key))?;
        }
        device.clear_key_transition(&name)
    }
    fn prepare_secret(
        &self,
        keys: &impl KeyStore,
        manifest: &Manifest,
        record: &Record,
        data: &[u8],
    ) -> Result<PendingSecret, String> {
        #[cfg(not(target_os = "ios"))]
        self.recover_record_keys(
            keys,
            manifest,
            record,
            &format!("upgrade-{}", Self::secret_name(manifest, record)),
        )?;
        let device = self.device()?;
        let allocation_name = Self::allocation_name(&manifest.workspace_id);
        if device.read_named(&allocation_name, 1024)?.is_some() {
            return Err("native.ai.storage.publicationPending".into());
        }
        let previous_key = device
            .read_named(&Self::secret_name(manifest, record), 262_144)?
            .as_deref()
            .map(key_id_from)
            .transpose()?;
        let (envelope, key) = Self::seal_secret(manifest, record, data)?;
        let account = format!("connection:{}", envelope.key_id);
        let allocation = KeyAllocation {
            connection: record.id.clone(),
            revision: record.revision.clone(),
            key: envelope.key_id.clone(),
        };
        publish(
            device,
            &allocation_name,
            &serde_json::to_vec(&allocation).map_err(|_| ERROR)?,
        )?;
        let stored = keys.set(&account, &*key).and_then(|()| {
            if Zeroizing::new(keys.get(&account)?).as_slice() != key.as_slice() {
                return Err(LOCKED.into());
            }
            Ok(())
        });
        if let Err(error) = stored {
            let _ = self.recover_allocation(keys, manifest);
            return Err(error);
        }
        Ok(PendingSecret {
            record: record.clone(),
            envelope,
            previous_key,
        })
    }
    pub fn save_connection(
        &self,
        keys: &impl KeyStore,
        id: &str,
        config: Value,
        data: &[u8],
        replace: bool,
    ) -> Result<(), String> {
        check_id(id)?;
        if config["connectionId"] != id {
            return Err(INVALID.into());
        }
        self.recover_connection_publication(keys)?;
        let mut manifest = match self.connection_manifest()? {
            Some(manifest) => {
                if !self
                    .bindings()?
                    .locations
                    .contains_key(&manifest.workspace_id)
                {
                    self.bind(&manifest)?;
                }
                self.authorize(&manifest)?;
                manifest
            }
            None => {
                let manifest = Manifest {
                    version: 1,
                    workspace_id: self.workspace_identity()?,
                    selected: None,
                    connections: vec![],
                };
                self.bind(&manifest)?;
                self.publish_manifest(&manifest)?;
                manifest
            }
        };
        let before = manifest.clone();
        let position = manifest.connections.iter().position(|r| r.id == id);
        if replace != position.is_some()
            || (position.is_none() && manifest.connections.len() >= 100)
        {
            return Err(INVALID.into());
        }
        if let Some(index) = position {
            // An unreadable previous record is never silently replaced.
            self.decrypt_record(keys, &manifest, &manifest.connections[index])?;
        }
        let revision = position
            .and_then(|i| {
                let old = &manifest.connections[i];
                (old.config == config).then(|| old.revision.clone())
            })
            .unwrap_or_else(self::id);
        let record = Record {
            id: id.into(),
            revision,
            config,
        };
        let secret = self.prepare_secret(keys, &manifest, &record, data)?;
        match position {
            Some(i) => manifest.connections[i] = record,
            None => manifest.connections.push(record),
        }
        if !replace && manifest.selected.is_none() {
            manifest.selected = Some(id.into());
        }
        self.commit_connections(keys, Some(before), manifest, Some(secret))
    }
    pub(super) fn refresh_selected_connection(
        &self,
        keys: &impl KeyStore,
        data: &[u8],
    ) -> Result<(), String> {
        self.recover_connection_publication(keys)?;
        let manifest = self.connection_manifest()?.ok_or(MISSING)?;
        self.authorize(&manifest)?;
        let record = manifest
            .connections
            .iter()
            .find(|r| Some(&r.id) == manifest.selected.as_ref())
            .ok_or(MISSING)?;
        self.refresh_connection(keys, &manifest, record, data)
    }
    /// The caller resolves pending publication before renewal and holds the credential
    /// lock from the authenticated snapshot read through this save. A reconciliation
    /// conflict retains the returned grant in the device journal.
    pub fn refresh_connection(
        &self,
        keys: &impl KeyStore,
        captured: &Manifest,
        record: &Record,
        data: &[u8],
    ) -> Result<(), String> {
        self.load_captured_connection(keys, captured, record)?
            .ok_or(MISSING)?;
        let value: Value = serde_json::from_slice(data).map_err(|_| INVALID)?;
        if value["config"] != record.config {
            return Err(INVALID.into());
        }
        let secret = self.prepare_secret(keys, captured, record, data)?;
        self.commit_connections(keys, Some(captured.clone()), captured.clone(), Some(secret))
    }
    /// Hold the credential lock until the request result has been persisted.
    pub fn prepare_connection_refresh(
        &self,
        keys: &impl KeyStore,
        captured: &Manifest,
        record: &Record,
        prepared: &[u8],
        marker: &[u8],
    ) -> Result<(), String> {
        if !fits_secret(marker) {
            return Err(ERROR.into());
        }
        self.refresh_connection(keys, captured, record, prepared)?;
        if self.connection_record(&record.id)? != *record {
            return Err("native.ai.storage.publicationConflict".into());
        }
        let device = self.device()?;
        let name = Self::secret_name(captured, record);
        let bytes = device.read_named(&name, 262_144)?.ok_or(MISSING)?;
        if Self::decrypt_bytes(keys, captured, record, &bytes)?.as_slice() != prepared {
            return Err(INVALID.into());
        }
        // Only the marker changes. Reuse the verified key with a fresh nonce so there
        // is no key retirement or journal cleanup between arming and dispatch.
        let key_id = key_id_from(&bytes)?;
        let key = Zeroizing::new(keys.get(&format!("connection:{key_id}"))?);
        let nonce = local_secret::random().map_err(|_| ERROR)?;
        let envelope = Envelope {
            version: local_secret::VERSION,
            key_id,
            nonce: nonce.to_vec(),
            ciphertext: local_secret::seal(&key, nonce, &Self::aad(captured, record)?, marker)
                .map_err(|_| ERROR)?,
        };
        let armed = serde_json::to_vec(&envelope).map_err(|_| ERROR)?;
        let verify = |data: &[u8]| Self::decrypt_bytes(keys, captured, record, data).map(|_| ());
        if !Self::replace_verified(&device.dir, &name, &armed, verify)? {
            Self::replace_verified(&device.dir, &name, &bytes, verify)?;
            return Err("native.ai.access.durability".into());
        }
        Ok(())
    }

    pub fn rename_connection(
        &self,
        keys: &impl KeyStore,
        id: &str,
        label: &str,
    ) -> Result<(), String> {
        let label = label.trim();
        if label.is_empty() || label.len() > 256 || label.chars().any(char::is_control) {
            return Err("native.ai.connection.labelInvalid".into());
        }
        self.recover_connection_publication(keys)?;
        let mut manifest = self.connection_manifest()?.ok_or(MISSING)?;
        self.authorize(&manifest)?;
        if manifest.connections.iter().any(|record| {
            record.id != id
                && record.config["label"]
                    .as_str()
                    .is_some_and(|other| other.eq_ignore_ascii_case(label))
        }) {
            return Err("native.ai.connection.labelInvalid".into());
        }
        let index = manifest
            .connections
            .iter()
            .position(|record| record.id == id)
            .ok_or(MISSING)?;
        let record = &manifest.connections[index];
        let mut config = record.config.clone();
        config["label"] = Value::String(label.into());
        if let Some(bytes) = self.decrypt_record(keys, &manifest, record)? {
            let mut connection: Value = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
            connection["config"] = config.clone();
            return self.save_connection(
                keys,
                id,
                config,
                &serde_json::to_vec(&connection).map_err(|_| ERROR)?,
                true,
            );
        }
        let before = manifest.clone();
        manifest.connections[index].config = config;
        manifest.connections[index].revision = self::id();
        self.commit_connections(keys, Some(before), manifest, None)
    }
    pub fn forget_connection(&self, keys: &impl KeyStore, id: &str) -> Result<(), String> {
        let discarded = self.discard_connection_publication(keys, id)?;
        let manifest = self.connection_manifest()?.ok_or(MISSING)?;
        self.authorize(&manifest)?;
        let Some(record) = manifest.connections.iter().find(|r| r.id == id) else {
            return if discarded {
                let _ = self.remove_catalog(&manifest.workspace_id, id);
                Ok(())
            } else {
                Err(MISSING.into())
            };
        };
        self.forget_record(keys, &manifest, record)?;
        let _ = self.remove_catalog(&manifest.workspace_id, id);
        Ok(())
    }
    fn forget_record(
        &self,
        keys: &impl KeyStore,
        manifest: &Manifest,
        record: &Record,
    ) -> Result<(), String> {
        if let Some(bytes) = self
            .device()?
            .read_named(&Self::secret_name(manifest, record), 262_144)?
        {
            let envelope: Envelope = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
            check_id(&envelope.key_id)?;
            keys.delete(&format!("connection:{}", envelope.key_id))?;
        }
        let device = self.device()?;
        let name = Self::secret_name(manifest, record);
        let marker = format!("upgrade-{name}");
        if let Some(transition) = device.read_key_transition(&marker)? {
            for id in transition.previous.iter().chain(transition.next.iter()) {
                keys.delete(&format!("connection:{id}"))?;
            }
            device.clear_key_transition(&marker)?;
        }
        match device.dir.remove_file(&name) {
            Ok(()) => {
                if self.device()?.sync_directory() {
                    Ok(())
                } else {
                    Err(ERROR.into())
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(ERROR.into()),
        }
    }
    pub fn remove_connection(&self, keys: &impl KeyStore, id: Option<&str>) -> Result<(), String> {
        let Some(mut manifest) = self.connection_manifest()? else {
            return Ok(());
        };
        self.authorize(&manifest)?;
        let Some(id) = id.or(manifest.selected.as_deref()).map(str::to_owned) else {
            return Ok(());
        };
        let discarded = self.discard_connection_publication(keys, &id)?;
        if !manifest.connections.iter().any(|r| r.id == id) {
            return if discarded {
                let _ = self.remove_catalog(&manifest.workspace_id, &id);
                Ok(())
            } else {
                Err(MISSING.into())
            };
        }
        let before = manifest.clone();
        manifest.connections.retain(|r| r.id != id);
        if manifest.selected.as_ref() == Some(&id) {
            manifest.selected = None;
        }
        self.commit_connections(keys, Some(before), manifest, None)
    }
    pub(crate) fn read_workspace_preference(
        &self,
        name: &str,
        limit: u64,
    ) -> Result<Option<Vec<u8>>, String> {
        self.device()?.read_named(
            &format!("{}-{name}.json", self.workspace_identity()?),
            limit,
        )
    }
    pub(crate) fn save_workspace_preference(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        publish(
            self.device()?,
            &format!("{}-{name}.json", self.workspace_identity()?),
            bytes,
        )
    }
    fn conversation_preferences_name(&self, conversation: &str) -> Result<String, String> {
        if conversation.is_empty()
            || conversation.len() > 128
            || !conversation
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(INVALID.into());
        }
        Ok(format!(
            "conversation-{}-{conversation}.json",
            self.workspace_identity()?
        ))
    }
    pub fn read_conversation_preferences(
        &self,
        conversation: &str,
    ) -> Result<Option<Vec<u8>>, String> {
        if self.existing_workspace_identity()?.is_none() {
            return Ok(None);
        }
        self.device()?
            .read_named(&self.conversation_preferences_name(conversation)?, 65_536)
    }
    pub fn save_conversation_preferences(
        &self,
        conversation: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        if bytes.len() > 65_536 {
            return Err(ERROR.into());
        }
        publish(
            self.device()?,
            &self.conversation_preferences_name(conversation)?,
            bytes,
        )
    }
    pub fn lock_preferences(&self) -> Result<StorageLock, String> {
        self.device()?
            .lock_named(&format!("preferences-{}.lock", self.workspace_identity()?))
    }
    pub fn read_connection_model(&self, id: &str) -> Result<Option<Vec<u8>>, String> {
        check_id(id)?;
        self.device()?.read_named(&format!("model-{id}.json"), 4096)
    }
    pub fn save_connection_model(&self, id: &str, bytes: &[u8]) -> Result<(), String> {
        check_id(id)?;
        if bytes.len() > 4096 {
            return Err(ERROR.into());
        }
        publish(self.device()?, &format!("model-{id}.json"), bytes)
    }
    pub fn read_connection_settings(&self, id: &str) -> Result<Option<Vec<u8>>, String> {
        check_id(id)?;
        self.device()?
            .read_named(&format!("settings-{id}.json"), 65_536)
    }
    pub fn save_connection_settings(&self, id: &str, bytes: &[u8]) -> Result<(), String> {
        check_id(id)?;
        if bytes.len() > 65_536 {
            return Err(ERROR.into());
        }
        publish(self.device()?, &format!("settings-{id}.json"), bytes)
    }
}
