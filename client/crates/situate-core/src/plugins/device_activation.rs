use super::*;
use crate::durable_storage::{
    device_store_location, open_storage_dir, open_workspace_marker, sync_directory,
};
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
        Self::open(workspace, profile, false)
    }

    /// Only for a known local installation under the exclusive upgrade lease.
    /// Legacy activation records alone cannot distinguish the original from a copy.
    pub fn prepare_upgrade(workspace: &Path, profile: &Path) -> Result<Self, String> {
        Self::open(workspace, profile, true)
    }

    fn open(workspace: &Path, profile: &Path, upgrade: bool) -> Result<Self, String> {
        let root = workspace.canonicalize().map_err(|_| INVALID)?;
        let profile = profile.canonicalize().map_err(|_| INVALID)?;
        if profile.starts_with(&root) || root.starts_with(profile.join("plugin-activation-v1")) {
            return Err(INVALID.into());
        }
        let marker = open_workspace_marker(&root).map_err(|_| INVALID)?;
        let identity = LocalDirectory::read(&marker).map_err(|_| INVALID)?;
        let open = || OPEN.lock().map_err(|_| INVALID.to_owned());
        let legacy = runtime::storage(&root)?.ok_or(INVALID)?;
        let _lock = legacy
            .lock_named("plugin-state.lock")
            .map_err(|_| "native.plugins.stateBusy")?;
        if open()?.get(&root).and_then(Weak::upgrade).is_some() {
            return Err(CONFLICT.into());
        }
        let mut hash = Context::new(&SHA256);
        hash.update(b"situate-plugin-device-location-v1");
        hash.update(&identity.inode.to_be_bytes());
        hash.update(&identity.created.as_secs().to_be_bytes());
        hash.update(&identity.created.subsec_nanos().to_be_bytes());
        let location = device_store_location(&root).map_err(|_| INVALID)?;
        hash.update(location.as_os_str().as_encoded_bytes());
        let id = hash
            .finish()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let profile_dir = open_storage_dir(&profile).map_err(|_| INVALID)?;
        let stores = ensure_private(&profile_dir, "plugin-activation-v1")?;
        let activation = ensure_private(&stores, &id)?;
        const PENDING: &str = "upgrade-pending";
        match folder::read(&activation, PENDING)?.as_deref() {
            None if upgrade => {
                if !folder::replace(&activation, PENDING, b"pending")? {
                    return Err(UNCERTAIN.into());
                }
            }
            None => (),
            Some(b"pending") if upgrade => (),
            Some(_) => return Err(CONFLICT.into()),
        }
        // Pre-incarnation releases already have a recovery path into package metadata.
        runtime::prepare_legacy_metadata(&root, &legacy)?;
        let store = Arc::new(Store {
            root,
            identity,
            activation,
        });
        sync_directory(&stores).map_err(|_| UNCERTAIN)?;
        sync_directory(&profile_dir).map_err(|_| UNCERTAIN)?;
        migrate(&store, &marker, upgrade)?;
        if !upgrade {
            mail_retirement::retire(&store.root, &marker, &store.activation)?;
        }
        if upgrade {
            store
                .activation
                .remove_file(PENDING)
                .map_err(|_| UNCERTAIN)?;
            sync_directory(&store.activation).map_err(|_| UNCERTAIN)?;
        }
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

pub(super) fn owner(
    parent: &Dir,
    id: &str,
    incarnation: &str,
    create: bool,
) -> Result<Option<Dir>, String> {
    if !valid_id(id) || !canonical_uuid(incarnation) {
        return Err(INVALID.into());
    }
    let name = format!("{id}-{incarnation}");
    if create {
        ensure_private(parent, &name).map(Some)
    } else {
        optional_child(parent, &name).map_err(|e| e.to_string())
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
        .map(|id_key| owner(&store.activation, id, id_key, create))
        .transpose()
        .map(Option::flatten)
}

pub(super) fn forget(workspace: &Path, id: &str, incarnation: &str) -> Result<(), String> {
    if let Some(store) = bound_store(workspace)?
        && let Some(directory) = owner(&store.activation, id, incarnation, false)?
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

pub(super) fn local_root(workspace: &Path) -> Result<Option<Dir>, String> {
    bound_store(workspace)?
        .map(|store| store.activation.try_clone().map_err(|_| INVALID.into()))
        .transpose()
}

pub(super) fn local_metadata(
    workspace: &Path,
    id: &str,
    marker: &Dir,
    create: bool,
) -> Result<Option<Dir>, String> {
    records_root(
        workspace,
        id,
        marker,
        folder::read_identity(marker)?.as_deref(),
        create,
    )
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

fn migration_bytes(dir: &Dir, name: &str) -> Result<Vec<u8>, String> {
    read_source_bytes(dir, name, scheduling::store::LIMIT).map_err(|e| e.to_string())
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
            let bytes = migration_bytes(&source, &name)?;
            match target.symlink_metadata(&name) {
                Ok(_) if migration_bytes(&target, &name)? == bytes => (),
                Ok(_) => return Err(CONFLICT.into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if !folder::replace(&target, &name, &bytes)? {
                        return Err(UNCERTAIN.into());
                    }
                }
                Err(_) => return Err(INVALID.into()),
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
                Ok(digest(&SHA256, &migration_bytes(directory, name)?).as_ref()
                    == expected.as_ref())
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

fn migrate(store: &Store, marker: &Dir, upgrade: bool) -> Result<(), String> {
    let mut copied = Vec::new();
    let mut retired_dirs = Vec::new();
    let destination_root = || {
        if upgrade {
            store.activation.try_clone().map_err(|_| INVALID.to_owned())
        } else {
            ensure_private(&store.activation, "detached")
        }
    };
    let devices = scheduling::store::DEVICES_DIR;
    if let Some(source) = optional_child(marker, devices).map_err(|e| e.to_string())? {
        let files = names(&source, |_| true)?;
        copied.push(Migration::copy(
            source,
            ensure_private(&destination_root()?, devices)?,
            files,
        )?);
        retired_dirs.push((marker.try_clone().map_err(|_| INVALID)?, devices));
    }
    if let Some(inventory) = optional_child(marker, "plugins").map_err(|e| e.to_string())? {
        for (id, legacy) in folder::records_in(&inventory)? {
            let files = names(&legacy, |name| {
                matches!(
                    name,
                    folder::STATE | "credentials.json" | "credential-migration"
                ) || publication::is_record(name)
                    || name
                        .strip_prefix("state-")
                        .and_then(|tail| tail.strip_suffix(".tmp"))
                        .is_some_and(canonical_uuid)
            })?;
            let origins = scheduling::store::ORIGINS_DIR;
            let source = optional_child(&legacy, origins).map_err(|e| e.to_string())?;
            if files.is_empty() && source.is_none() {
                continue;
            }
            let incarnation = folder::read_identity(&legacy)?.ok_or(INVALID)?;
            let destination =
                owner(&destination_root()?, &id, &incarnation, true)?.ok_or(INVALID)?;
            if let Some(source) = source {
                let records = names(&source, |_| true)?;
                copied.push(Migration::copy(
                    source,
                    ensure_private(&destination, origins)?,
                    records,
                )?);
                retired_dirs.push((legacy.try_clone().map_err(|_| INVALID)?, origins));
            }
            copied.push(Migration::copy(legacy, destination, files)?);
        }
    }
    let archive_name = "plugin-metadata-legacy";
    if let Some(archive) = optional_child(marker, archive_name).map_err(|e| e.to_string())? {
        let files = names(&archive, |_| true)?;
        let target = ensure_private(&store.activation, "legacy-metadata")?;
        copied.push(Migration::copy(archive, target, files)?);
        retired_dirs.push((marker.try_clone().map_err(|_| INVALID)?, archive_name));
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
    for (parent, name) in retired_dirs {
        parent.remove_dir(name).map_err(|_| UNCERTAIN)?;
        sync_directory(&parent).map_err(|_| UNCERTAIN)?;
    }
    Ok(())
}
