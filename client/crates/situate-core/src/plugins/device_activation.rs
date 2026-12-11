use super::*;
use crate::durable_storage::{open_storage_dir, open_workspace_marker, sync_directory};
use crate::sync_portable_plugins::{self, PluginProjection};
use cap_fs_ext::MetadataExt;
use ring::digest::{Context, SHA256, digest};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, Weak},
    time::UNIX_EPOCH,
};

const INVALID: &str = "native.plugins.stateInvalid";
const CONFLICT: &str = "native.plugins.stateConflict";
const UNCERTAIN: &str = "native.plugins.stateOutcomeUnknown";

static OPEN: LazyLock<Mutex<HashMap<PathBuf, Weak<Store>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

struct Store {
    root: PathBuf,
    identity: LocalDirectory,
    activation: Dir,
    legacy_projection: Option<PluginProjection>,
}

const PROJECTION: &str = "legacy-projection.json";

pub fn legacy_projection(root: &Path) -> Result<Option<PluginProjection>, String> {
    Ok(bound_store(root)?.and_then(|store| store.legacy_projection))
}

#[derive(PartialEq, Eq)]
struct LocalDirectory {
    device: u64,
    inode: u64,
    created: std::time::Duration,
}

impl LocalDirectory {
    fn read(dir: &Dir) -> io::Result<Self> {
        let metadata = dir.dir_metadata()?;
        let created = metadata
            .created()?
            .into_std()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            created,
        })
    }
}

/// Routes activation for a prepared workspace to this profile until its last
/// retained session is dropped. It never adopts detached evidence from a restore.
pub struct DeviceActivation(Arc<Store>);

impl DeviceActivation {
    pub fn prepare(workspace: &Path, profile: &Path) -> Result<Self, String> {
        let root = workspace.canonicalize().map_err(|_| INVALID)?;
        let profile = profile.canonicalize().map_err(|_| INVALID)?;
        if profile.starts_with(&root) || root.starts_with(profile.join("plugin-activation-v1")) {
            return Err(INVALID.into());
        }
        let marker = open_workspace_marker(&root).map_err(|_| INVALID)?;
        let identity = LocalDirectory::read(&marker).map_err(|_| INVALID)?;
        let open = || OPEN.lock().map_err(|_| INVALID.to_owned());
        if open()?.get(&root).and_then(Weak::upgrade).is_some() {
            return Err(CONFLICT.into());
        }
        let legacy = runtime::storage(&root)?.ok_or(INVALID)?;
        let _lock = legacy
            .lock_named("plugin-state.lock")
            .map_err(|_| "native.plugins.stateBusy")?;
        let mut hash = Context::new(&SHA256);
        hash.update(b"situate-plugin-device-location-v1");
        hash.update(&identity.inode.to_be_bytes());
        hash.update(&identity.created.as_secs().to_be_bytes());
        hash.update(&identity.created.subsec_nanos().to_be_bytes());
        hash.update(root.as_os_str().as_encoded_bytes());
        let id = hash
            .finish()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let profile_dir = open_storage_dir(&profile).map_err(|_| INVALID)?;
        let stores = ensure_private(&profile_dir, "plugin-activation-v1")?;
        let activation = ensure_private(&stores, &id)?;
        // Pre-incarnation releases already have a recovery path into package metadata.
        runtime::prepare_legacy_metadata(&root, &legacy)?;
        let legacy_projection = projection(&root, &activation)?;
        let store = Arc::new(Store {
            root,
            identity,
            activation,
            legacy_projection,
        });
        sync_directory(&stores).map_err(|_| UNCERTAIN)?;
        sync_directory(&profile_dir).map_err(|_| UNCERTAIN)?;
        migrate(&store, &marker)?;
        open()?.insert(store.root.clone(), Arc::downgrade(&store));
        Ok(Self(store))
    }
}

impl Drop for DeviceActivation {
    fn drop(&mut self) {
        if let Ok(mut open) = OPEN.lock() {
            open.remove(&self.0.root);
        }
    }
}

fn owner(store: &Store, id: &str, incarnation: &str, create: bool) -> Result<Option<Dir>, String> {
    if !valid_id(id) || !canonical_uuid(incarnation) {
        return Err(INVALID.into());
    }
    let name = format!("{id}-{incarnation}");
    if create {
        ensure_private(&store.activation, &name).map(Some)
    } else {
        optional_child(&store.activation, &name).map_err(|e| e.to_string())
    }
}

pub(super) fn records_root(
    workspace: &Path,
    id: &str,
    marker: &Dir,
    incarnation: Option<&str>,
    create: bool,
) -> Result<Option<Dir>, String> {
    let Some(store) = bound_store(workspace)? else {
        return marker.try_clone().map(Some).map_err(|_| INVALID.into());
    };
    incarnation
        .map(|id_key| owner(&store, id, id_key, create))
        .transpose()
        .map(Option::flatten)
}

pub(super) fn forget(workspace: &Path, id: &str, incarnation: &str) -> Result<(), String> {
    if let Some(store) = bound_store(workspace)?
        && let Some(directory) = owner(&store, id, incarnation, false)?
    {
        directory.remove_open_dir_all().map_err(|_| UNCERTAIN)?;
        sync_directory(&store.activation).map_err(|_| UNCERTAIN)?;
    }
    Ok(())
}

fn bound_store(workspace: &Path) -> Result<Option<Arc<Store>>, String> {
    let root = workspace.canonicalize().map_err(|_| INVALID)?;
    let store = {
        let open = OPEN.lock().map_err(|_| INVALID)?;
        open.get(workspace)
            .or_else(|| open.get(&root))
            .and_then(Weak::upgrade)
    };
    if let Some(store) = &store {
        let current = open_workspace_marker(&root)
            .and_then(|marker| LocalDirectory::read(&marker))
            .map_err(|_| INVALID)?;
        if root != store.root || store.identity != current {
            return Err(CONFLICT.into());
        }
    }
    Ok(store)
}

fn projection(root: &Path, activation: &Dir) -> Result<Option<PluginProjection>, String> {
    if let Some(retained) = folder::read(activation, PROJECTION)? {
        return serde_json::from_slice(&retained).map_err(|_| INVALID.into());
    }
    let has_legacy = folder::records(root)?
        .iter()
        .try_fold(false, |found, (_, marker)| {
            if found {
                return Ok(true);
            }
            for entry in marker.entries().map_err(|_| INVALID)? {
                let name = entry.map_err(|_| INVALID)?.file_name();
                if name
                    .to_str()
                    .is_some_and(|name| name == folder::STATE || publication::is_record(name))
                {
                    return Ok(true);
                }
            }
            Ok::<bool, &str>(false)
        })?;
    if !has_legacy {
        return Ok(None);
    }
    let projection = sync_portable_plugins::capture(root)
        .and_then(|legacy| sync_portable_plugins::projection_digests(&legacy))
        .ok();
    // A non-exportable workspace can still retain its local activation. Only
    // an exact legacy digest may authorize a receive cursor's projection.
    let bytes = serde_json::to_vec(&projection).map_err(|_| INVALID)?;
    if !folder::replace(activation, PROJECTION, &bytes)? {
        return Err(UNCERTAIN.into());
    }
    Ok(projection)
}

fn ensure_private(parent: &Dir, name: &str) -> Result<Dir, String> {
    let mut builder = cap_std::fs::DirBuilder::new();
    situate_host::fs::private_dir_builder(&mut builder);
    match parent.create_dir_with(name, &builder) {
        Ok(()) => sync_directory(parent).map_err(|_| UNCERTAIN)?,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(_) => return Err(INVALID.into()),
    }
    child(parent, name).map_err(|e| e.to_string())
}

struct Migration {
    source: Dir,
    target: Dir,
    copies: Vec<(String, ring::digest::Digest)>,
}

impl Migration {
    fn copy(source: Dir, target: Dir, names: Vec<String>) -> Result<Self, String> {
        let mut copies = Vec::new();
        for name in names {
            let bytes = folder::read(&source, &name)?.ok_or(INVALID)?;
            match folder::read(&target, &name)? {
                Some(existing) if existing == bytes => (),
                Some(_) => return Err(CONFLICT.into()),
                None if folder::replace(&target, &name, &bytes)? => (),
                None => return Err(UNCERTAIN.into()),
            }
            copies.push((name, digest(&SHA256, &bytes)));
        }
        folder::sync_metadata(&target)?;
        Ok(Self {
            source,
            target,
            copies,
        })
    }

    fn retire(self) -> Result<(), String> {
        for (name, expected) in &self.copies {
            let same = |directory: &Dir| -> Result<bool, String> {
                Ok(folder::read(directory, name)?
                    .is_some_and(|bytes| digest(&SHA256, &bytes).as_ref() == expected.as_ref()))
            };
            if !same(&self.source)? || !same(&self.target)? {
                return Err(CONFLICT.into());
            }
            self.source.remove_file(name).map_err(|_| UNCERTAIN)?;
        }
        sync_directory(&self.source).map_err(|_| UNCERTAIN.into())
    }
}

fn names(source: &Dir, include: impl Fn(&str) -> bool) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for entry in source.entries().map_err(|_| INVALID)? {
        let name = entry
            .map_err(|_| INVALID)?
            .file_name()
            .into_string()
            .map_err(|_| INVALID)?;
        if include(&name) {
            if names.len() == MAX_FILES {
                return Err(INVALID.into());
            }
            names.push(name);
        }
    }
    Ok(names)
}

fn migrate(store: &Store, marker: &Dir) -> Result<(), String> {
    let mut copied = Vec::new();
    if let Some(inventory) = optional_child(marker, "plugins").map_err(|e| e.to_string())? {
        for (id, legacy) in folder::records_in(&inventory)? {
            let files = names(&legacy, |name| {
                name == folder::STATE
                    || publication::is_record(name)
                    || name
                        .strip_prefix("state-")
                        .and_then(|tail| tail.strip_suffix(".tmp"))
                        .is_some_and(canonical_uuid)
            })?;
            if files.is_empty() {
                continue;
            }
            let incarnation = folder::read_identity(&legacy)?.ok_or(INVALID)?;
            let destination = owner(store, &id, &incarnation, true)?.ok_or(INVALID)?;
            copied.push(Migration::copy(legacy, destination, files)?);
        }
    }
    let archive_name = "plugin-metadata-legacy";
    let archive = optional_child(marker, archive_name).map_err(|e| e.to_string())?;
    let has_archive = archive.is_some();
    if let Some(archive) = archive {
        let files = names(&archive, |_| true)?;
        let target = ensure_private(&store.activation, "legacy-metadata")?;
        copied.push(Migration::copy(archive, target, files)?);
    }
    if copied.is_empty() {
        return Ok(());
    }
    sync_directory(&store.activation).map_err(|_| UNCERTAIN)?;
    #[cfg(test)]
    publication::fail_at("activation-before-retire").map_err(|_| UNCERTAIN)?;
    for directory in copied {
        directory.retire()?;
    }
    if has_archive {
        marker.remove_dir(archive_name).map_err(|_| UNCERTAIN)?;
        sync_directory(marker).map_err(|_| UNCERTAIN)?;
    }
    Ok(())
}
