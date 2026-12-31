use super::*;
use crate::durable_storage::{
    device_store_location, open_storage_dir, open_workspace_marker, sync_directory,
};
use cap_fs_ext::{DirExt, MetadataExt};
use ring::digest::{Context, SHA256};
use std::{
    io::{BufRead, BufReader, BufWriter, ErrorKind},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
    time::{Duration, UNIX_EPOCH},
};

const DIRECTORY: &str = "conversation-runtime-v1";
static OPEN: LazyLock<Mutex<HashMap<PathBuf, Weak<Registration>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(PartialEq)]
struct Marker {
    device: u64,
    inode: u64,
    created: Duration,
}

impl Marker {
    fn read(dir: &Dir) -> Result<Self, String> {
        let metadata = dir.dir_metadata().map_err(|_| STORAGE)?;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            created: metadata
                .created()
                .map_err(|_| STORAGE)?
                .into_std()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| STORAGE)?,
        })
    }
}

struct Registration {
    root: PathBuf,
    stores: Dir,
    #[cfg(any(target_vendor = "apple", windows))]
    changes: Mutex<Changes>,
    binding: Mutex<Option<(Marker, Arc<Dir>)>>,
}

/// Retain this guard from before workspace migration until all conversation writers stop.
pub struct ConversationDevice(Arc<Registration>);

impl ConversationDevice {
    pub fn prepare(root: &Path, profile: &Path) -> Result<Self, String> {
        let root = root.canonicalize().map_err(|_| STORAGE)?;
        let profile = profile.canonicalize().map_err(|_| STORAGE)?;
        if profile.starts_with(&root) || root.starts_with(profile.join(DIRECTORY)) {
            return Err(STORAGE.into());
        }
        let marker = match open_workspace_marker(&root) {
            Ok(dir) => Some(Marker::read(&dir)?),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(_) => return Err(STORAGE.into()),
        };
        let profile = open_storage_dir(&profile).map_err(|_| STORAGE)?;
        let stores = open_dir(&profile, DIRECTORY, true)?.ok_or(STORAGE)?;
        sync_directory(&profile).map_err(|_| DURABILITY)?;
        let registration = Arc::new(Registration {
            root,
            stores,
            #[cfg(any(target_vendor = "apple", windows))]
            changes: Mutex::default(),
            binding: Mutex::new(None),
        });
        if let Some(marker) = marker {
            registration.bind(marker)?;
        }
        let mut open = OPEN.lock().map_err(|_| STORAGE)?;
        if open.contains_key(&registration.root) {
            return Err("native.workspace.open.inUse".into());
        }
        open.insert(registration.root.clone(), Arc::downgrade(&registration));
        Ok(Self(registration))
    }

    pub(crate) fn directory(path: &Path, dir: &Dir) -> Result<Option<Arc<Dir>>, String> {
        Self::registration(path)?
            .map(|registration| registration.bind(Marker::read(dir)?))
            .transpose()
    }

    fn registration(path: &Path) -> Result<Option<Arc<Registration>>, String> {
        let root = path.canonicalize().map_err(|_| STORAGE)?;
        let registration = OPEN
            .lock()
            .map_err(|_| STORAGE)?
            .get(&root)
            .and_then(Weak::upgrade);
        Ok(registration)
    }
}

#[cfg(any(target_vendor = "apple", windows))]
use std::collections::BTreeSet;

#[cfg(any(target_vendor = "apple", windows))]
#[derive(Default)]
struct Changes {
    writing: bool,
    readers: Vec<Weak<Mutex<BTreeSet<String>>>>,
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) struct ChatWrite(Arc<Registration>);

#[cfg(any(target_vendor = "apple", windows))]
impl Drop for ChatWrite {
    fn drop(&mut self) {
        self.0
            .changes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .writing = false;
    }
}

#[cfg(any(target_vendor = "apple", windows))]
impl Storage {
    // Writers already hold the exclusive conversation lock. Only the handoff
    // of IDs is shared with projection; never wait for Git while writing.
    pub(crate) fn begin_chat_write(&self, id: &str) -> Result<Option<ChatWrite>, String> {
        let Some(registration) = ConversationDevice::registration(&self.location)? else {
            return Ok(None);
        };
        let mut changes = registration.changes.lock().map_err(|_| STORAGE)?;
        changes.readers.retain(|reader| {
            let Some(ids) = reader.upgrade() else {
                return false;
            };
            ids.lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id.to_owned());
            true
        });
        changes.writing = true;
        drop(changes);
        Ok(Some(ChatWrite(registration)))
    }
}

#[cfg(any(target_vendor = "apple", windows))]
#[derive(Clone)]
pub(crate) struct Cursor {
    session: Weak<Registration>,
    ids: Arc<Mutex<BTreeSet<String>>>,
}

#[cfg(any(target_vendor = "apple", windows))]
impl Cursor {
    pub(crate) fn take(
        storage: &Storage,
        previous: &mut Option<Self>,
    ) -> std::io::Result<Option<BTreeSet<String>>> {
        use std::io;
        let Some(registration) =
            ConversationDevice::registration(&storage.location).map_err(io::Error::other)?
        else {
            *previous = None;
            return Ok(None);
        };
        let marker = Marker::read(&storage.dir).map_err(io::Error::other)?;
        registration.bind(marker).map_err(io::Error::other)?;
        let session = Arc::downgrade(&registration);
        let mut state = registration
            .changes
            .lock()
            .map_err(|_| io::Error::other(STORAGE))?;
        if state.writing {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if let Some(old) = previous
            && old.session.ptr_eq(&session)
        {
            let mut ids = old.ids.lock().map_err(|_| io::Error::other(STORAGE))?;
            return Ok(Some(std::mem::take(&mut *ids)));
        }
        // Each projection consumes its own hints, including when a background
        // scan and a local checkpoint use separate Git indexes.
        let ids = Arc::default();
        state.readers.retain(|reader| reader.strong_count() > 0);
        state.readers.push(Arc::downgrade(&ids));
        *previous = Some(Self { session, ids });
        Ok(None)
    }

    pub(crate) fn current(&self) -> bool {
        self.session.strong_count() > 0 && self.ids.lock().is_ok_and(|ids| ids.is_empty())
    }
}

impl Registration {
    fn bind(&self, current: Marker) -> Result<Arc<Dir>, String> {
        let mut binding = self.binding.lock().map_err(|_| STORAGE)?;
        if let Some((expected, directory)) = binding.as_ref() {
            if *expected != current {
                return Err(CONFLICT.into());
            }
            return Ok(directory.clone());
        }
        let location = device_store_location(&self.root).map_err(|_| STORAGE)?;
        let id = key(&[
            location.as_os_str().as_encoded_bytes(),
            &current.inode.to_be_bytes(),
            &current.created.as_nanos().to_be_bytes(),
        ]);
        let store = Arc::new(open_dir(&self.stores, &id, true)?.ok_or(STORAGE)?);
        sync_directory(&self.stores).map_err(|_| DURABILITY)?;
        *binding = Some((current, store.clone()));
        Ok(store)
    }
}

impl Drop for ConversationDevice {
    fn drop(&mut self) {
        if let Ok(mut open) = OPEN.lock() {
            open.remove(&self.0.root);
        }
    }
}

fn key(parts: &[&[u8]]) -> String {
    let mut hash = Context::new(&SHA256);
    for part in parts {
        hash.update(&(part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    hash.finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// A copy can be installed and then deleted offline before the receive cursor
// commits. The portable tree alone then looks exactly like a failed install.
const COPY_RECEIPT: &str = "received-copy-v1";

// A continuation replaces the directory atomically. Its identity survives
// the swap and later edits, unlike the metadata and history fingerprints.
pub(crate) fn update_receipt(dir: &Dir) -> Result<[u8; 32], String> {
    let marker = Marker::read(dir)?;
    let mut hash = Context::new(&SHA256);
    hash.update(b"chat-directory-v1");
    hash.update(&marker.device.to_le_bytes());
    hash.update(&marker.inode.to_le_bytes());
    hash.update(&marker.created.as_nanos().to_le_bytes());
    hash.finish()
        .as_ref()
        .try_into()
        .map_err(|_| INVALID.into())
}

fn copy_deletion_name(id: &str) -> Option<String> {
    let uuid = uuid::Uuid::parse_str(id).ok()?;
    (uuid.get_version_num() == 8).then(|| format!("deleted-copy-{}", key(&[id.as_bytes()])))
}

pub(crate) fn deleted_copy(dir: &Dir, id: &str) -> Result<Option<[u8; 32]>, String> {
    let Some(name) = copy_deletion_name(id) else {
        return Ok(None);
    };
    let Some(mut input) = file(dir, &name, false, false)? else {
        return Ok(None);
    };
    let mut record = [0; 64];
    input.read_exact(&mut record).map_err(|_| INVALID)?;
    if &record[..32] != ring::digest::digest(&SHA256, id.as_bytes()).as_ref() {
        return Err(INVALID.into());
    }
    Ok(Some(record[32..].try_into().map_err(|_| INVALID)?))
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn installed_copy(dir: &Dir, id: &str) -> Result<Option<[u8; 32]>, String> {
    if copy_deletion_name(id).is_none() {
        return Ok(None);
    }
    let name = format!("installed-copy-{}", key(&[id.as_bytes()]));
    let Some(mut input) = file(dir, &name, false, false)? else {
        return Ok(None);
    };
    let mut stored = [0; 32];
    input.read_exact(&mut stored).map_err(|_| INVALID)?;
    Ok(Some(stored))
}

fn write_receipt(dir: &Dir, digest: &[u8; 32], observed: bool) -> Result<(), String> {
    let mut record = [0; 33];
    record[..32].copy_from_slice(digest);
    record[32] = u8::from(observed);
    if !Storage::replace_in(
        dir,
        COPY_RECEIPT,
        &uuid::Uuid::new_v4().to_string(),
        &record,
    )? {
        return Err(DURABILITY.into());
    }
    Ok(())
}

fn matches_receipt(dir: &Dir, digest: &[u8; 32], observed: bool) -> Result<bool, String> {
    let Some(mut input) = file(dir, COPY_RECEIPT, false, false)? else {
        return Ok(false);
    };
    let mut record = [0; 33];
    input.read_exact(&mut record).map_err(|_| INVALID)?;
    Ok(&record[..32] == digest && record[32] == u8::from(observed))
}

impl Storage {
    pub fn watch_received_copy(&self, digest: &[u8; 32]) -> Result<(), String> {
        if let Some(dir) = ConversationDevice::directory(&self.location, &self.dir)? {
            write_receipt(&dir, digest, false)?;
        }
        Ok(())
    }

    pub fn observed_chat_install(&self, digest: &[u8; 32]) -> Result<bool, String> {
        let _lock = self.lock_conversation(false)?;
        if let Some(dir) = ConversationDevice::directory(&self.location, &self.dir)?
            && matches_receipt(&dir, digest, true)?
        {
            return Ok(true);
        }
        if let Some(root) = self.conversations_directory(false)? {
            for entry in root.entries().map_err(|_| STORAGE)? {
                let entry = entry.map_err(|_| STORAGE)?;
                if entry.file_type().map_err(|_| STORAGE)?.is_dir() {
                    let chat = root
                        .open_dir_nofollow(entry.file_name())
                        .map_err(|_| STORAGE)?;
                    if update_receipt(&chat)? == *digest {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn record_installed_copy(&self, source: &Dir, id: &str) -> Result<(), String> {
        if copy_deletion_name(id).is_none() {
            return Ok(());
        }
        self.record_copy_base(id, || {
            let ids = portable::identities::for_directory(source).map_err(|_| INVALID)?;
            portable::stream::copy_digest(source, ids.physical(id), &ids)
                .map_err(|_| INVALID.into())
        })
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) fn has_copy_base(&self, id: &str, digest: [u8; 32]) -> Result<bool, String> {
        let Some(dir) = ConversationDevice::directory(&self.location, &self.dir)? else {
            return Ok(false);
        };
        Ok(installed_copy(&dir, id)? == Some(digest))
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) fn record_copy_base(
        &self,
        id: &str,
        digest: impl FnOnce() -> Result<[u8; 32], String>,
    ) -> Result<(), String> {
        let Some(dir) = ConversationDevice::directory(&self.location, &self.dir)? else {
            return Ok(());
        };
        let name = format!("installed-copy-{}", key(&[id.as_bytes()]));
        let digest = digest()?;
        if !Storage::replace_in(&dir, &name, &uuid::Uuid::new_v4().to_string(), &digest)? {
            return Err(DURABILITY.into());
        }
        Ok(())
    }

    pub(super) fn record_copy_deletion(&self, id: &str) -> Result<(), String> {
        let Some(dir) = ConversationDevice::directory(&self.location, &self.dir)? else {
            return Ok(());
        };
        let digest = ring::digest::digest(&SHA256, id.as_bytes());
        // A second receiver can publish the same deterministic copy long
        // after the batch cursor and its short-lived receipt have advanced.
        #[cfg(any(target_vendor = "apple", windows))]
        if let Some(root) = self.conversations_directory(false)? {
            let identities = portable::identities::for_directory(&root).map_err(|_| INVALID)?;
            let wire = identities.wire(id);
            if let Some(name) = copy_deletion_name(wire) {
                let content =
                    portable::stream::copy_digest(&root, id, &identities).map_err(|_| INVALID)?;
                let mut record = [0; 64];
                record[..32]
                    .copy_from_slice(ring::digest::digest(&SHA256, wire.as_bytes()).as_ref());
                record[32..].copy_from_slice(&content);
                if !Storage::replace_in(&dir, &name, &uuid::Uuid::new_v4().to_string(), &record)? {
                    return Err(DURABILITY.into());
                }
            }
        }
        let hash = digest.as_ref().try_into().map_err(|_| INVALID)?;
        if matches_receipt(&dir, hash, false)? {
            write_receipt(&dir, hash, true)?;
        } else if let Some(chat) = self.conversation_dir(id, false)? {
            let update = update_receipt(&chat)?;
            if matches_receipt(&dir, &update, false)? {
                write_receipt(&dir, &update, true)?;
            }
        }
        Ok(())
    }
}

pub(super) struct Runtime {
    pub(super) dir: Arc<Dir>,
    chat: String,
}

impl Storage {
    pub(crate) fn requires_runtime(&self) -> Result<bool, String> {
        let Some(bytes) = self.read_named("migrations.json", 65536)? else {
            return Ok(false);
        };
        let metadata = crate::reference_storage_json::decode_unique(&bytes).map_err(|_| INVALID)?;
        Ok(metadata["lastAppliedMigration"].as_u64().ok_or(INVALID)? >= 4)
    }

    pub(super) fn runtime(&self, chat: &str) -> Result<Option<Runtime>, String> {
        Ok(
            ConversationDevice::directory(&self.location, &self.dir)?.map(|dir| Runtime {
                dir,
                chat: chat.to_owned(),
            }),
        )
    }
}

pub(super) fn project(original: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let mut value = crate::reference_storage_json::decode_unique(original).map_err(|_| INVALID)?;
    if !value["data"].is_object() && matches!(value["type"].as_str(), Some("message" | "event")) {
        return Err(INVALID.into());
    }
    if !portable::checkpoint(&mut value).map_err(|_| INVALID)? {
        return Ok(None);
    }
    let mut bytes = serde_json::to_vec(&value).map_err(|_| INVALID)?;
    bytes.push(b'\n');
    Ok(Some(bytes))
}

impl Runtime {
    fn name(&self, line: &[u8]) -> String {
        // The complete line includes the entry ID, parent and all portable fields.
        key(&[self.chat.as_bytes(), line])
    }

    pub(super) fn load(&self, line: &[u8]) -> Result<Option<Vec<u8>>, String> {
        let name = self.name(line);
        let Some(mut input) = file(&self.dir, &name, false, false)? else {
            return Ok(None);
        };
        let mut checksum = [0; 64];
        input.read_exact(&mut checksum).map_err(|_| INVALID)?;
        let mut bytes = Vec::new();
        input.read_to_end(&mut bytes).map_err(|_| STORAGE)?;
        if key(&[name.as_bytes(), &bytes]).as_bytes() != checksum
            || project(&bytes)?.as_deref() != Some(line)
        {
            return Err(INVALID.into());
        }
        Ok(Some(bytes))
    }

    pub(super) fn restore(&self, line: &[u8]) -> Result<HistoryEntry, String> {
        match self.load(line)? {
            Some(original) => decode_entry(&original),
            None => decode_entry(line),
        }
    }

    // Commit private data first. An interrupted append may leave an unreferenced
    // record; only an identical retry may claim it.
    pub(super) fn stage(&self, original: &[u8], line: &[u8]) -> Result<(), String> {
        if let Some(previous) = self.load(line)? {
            if previous != original {
                return Err(CONFLICT.into());
            }
            sync_directory(&self.dir).map_err(|_| DURABILITY)?;
        } else {
            let name = self.name(line);
            let mut record = key(&[name.as_bytes(), original]).into_bytes();
            record.extend_from_slice(original);
            let temp = format!("{}.tmp", uuid::Uuid::new_v4());
            if !Storage::replace_in(&self.dir, &name, &temp, &record)? {
                return Err(DURABILITY.into());
            }
        }
        Ok(())
    }
}

/// Run under the migration lease and backup, before opening the workspace to writers.
pub fn migrate_conversations(root: &Path) -> Result<(), String> {
    migrate_for_installation(root, true)
}

pub(crate) fn migrate_for_installation(root: &Path, known_local: bool) -> Result<(), String> {
    let root = root.canonicalize().map_err(|_| STORAGE)?;
    let storage = Storage::open(&root, "migration")?;
    let Some(chats) = storage.conversations_directory(false)? else {
        return Ok(());
    };
    let mut detached: Option<Arc<Dir>> = None;
    for entry in chats.entries().map_err(|_| STORAGE)? {
        let entry = entry.map_err(|_| STORAGE)?;
        if entry.file_type().map_err(|_| STORAGE)?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(id) = name.to_str().filter(|id| validate_id(id).is_ok()) else {
            continue;
        };
        let dir = open_dir(&chats, id, false)?.ok_or(STORAGE)?;
        let mut runtime = storage.runtime(id)?.ok_or(STORAGE)?;
        if let Some(archive) = &detached {
            runtime.dir = archive.clone();
        } else if !known_local {
            let archive = open_dir(&runtime.dir, "detached", true)?.ok_or(STORAGE)?;
            sync_directory(&runtime.dir).map_err(|_| DURABILITY)?;
            runtime.dir = Arc::new(archive);
            detached = Some(runtime.dir.clone());
        }
        migrate_chat(&dir, runtime)?;
    }
    Ok(())
}

fn migrate_chat(dir: &Dir, runtime: Runtime) -> Result<(), String> {
    let metadata = metadata(dir, &runtime.chat)?.ok_or(INVALID)?;
    let history = file(dir, "history.jsonl", true, false)?.ok_or(INVALID)?;
    let mut index = HistoryIndex::default();
    index.refresh(&history)?;
    index.counts(&history, metadata.selected_entry_id.as_deref())?;
    migrate_partials(dir, &runtime)?;
    let temp = format!("history-{}.tmp", uuid::Uuid::new_v4());
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    situate_host::fs::private_file_options(&mut options);
    let mut output = BufWriter::new(dir.open_with(&temp, &options).map_err(|_| STORAGE)?);
    let result = (|| {
        let mut reader = BufReader::new(&history);
        reader.rewind().map_err(|_| STORAGE)?;
        let mut changed = false;
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line).map_err(|_| STORAGE)? != 0 {
            if line.last() != Some(&b'\n') {
                runtime.preserve_partial("history.jsonl", &line)?;
                changed = true;
                break;
            }
            if let Some(portable) = project(&line)? {
                runtime.stage(&line, &portable)?;
                output.write_all(&portable).map_err(|_| STORAGE)?;
                changed = true;
            } else {
                runtime.load(&line)?;
                output.write_all(&line).map_err(|_| STORAGE)?;
            }
            line.clear();
        }
        if reader.stream_position().map_err(|_| STORAGE)? != index.length + index.partial_length
            || !index.matches(&history)?
        {
            return Err(CONFLICT.into());
        }
        if changed {
            output.flush().map_err(|_| STORAGE)?;
            output.get_ref().sync_all().map_err(|_| DURABILITY)?;
            dir.rename(&temp, dir, "history.jsonl")
                .map_err(|_| STORAGE)?;
        } else {
            dir.remove_file(&temp).map_err(|_| STORAGE)?;
        }
        sync_directory(dir).map_err(|_| DURABILITY.into())
    })();
    if result.is_err() {
        let _ = dir.remove_file(temp);
    }
    result
}

impl Runtime {
    fn preserve_partial(&self, source: &str, bytes: &[u8]) -> Result<(), String> {
        let id = key(&[self.chat.as_bytes(), source.as_bytes(), bytes]);
        let name = format!("partial-{id}.bin");
        if let Some(mut previous) = file(&self.dir, &name, false, false)? {
            let mut existing = Vec::new();
            previous.read_to_end(&mut existing).map_err(|_| STORAGE)?;
            if existing != bytes {
                return Err(CONFLICT.into());
            }
            sync_directory(&self.dir).map_err(|_| DURABILITY)?;
        } else if !Storage::replace_in(
            &self.dir,
            &name,
            &format!("{}.tmp", uuid::Uuid::new_v4()),
            bytes,
        )? {
            return Err(DURABILITY.into());
        }
        Ok(())
    }
}

fn migrate_partials(dir: &Dir, runtime: &Runtime) -> Result<(), String> {
    let mut preserved = Vec::new();
    for entry in dir.entries().map_err(|_| STORAGE)? {
        let entry = entry.map_err(|_| STORAGE)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name
            .strip_prefix("partial-")
            .and_then(|s| s.strip_suffix(".bin"))
            .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s))
        {
            continue;
        }
        let mut bytes = Vec::new();
        file(dir, name, true, false)?
            .ok_or(STORAGE)?
            .read_to_end(&mut bytes)
            .map_err(|_| STORAGE)?;
        runtime.preserve_partial(name, &bytes)?;
        preserved.push(name.to_owned());
    }
    for name in preserved {
        dir.remove_file(name).map_err(|_| STORAGE)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "conversation_history_device_tests.rs"]
mod tests;
