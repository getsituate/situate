use super::*;
use crate::{ai_storage::Storage, conversation_history::portable, plugins::portable::Records};
use cap_fs_ext::DirExt;
use std::time::SystemTime;

// The cache is optional. Large or unusual directory layouts still go through
// the ordinary owner readers, including their own size and type checks.
const MAX_ENTRIES: usize = 100_000;
const MAX_PATH_BYTES: usize = 16 << 20;
const MAX_DEPTH: usize = 128;

#[derive(PartialEq, Eq)]
enum Stamp {
    Directory {
        device: u64,
        inode: u64,
        mode: u32,
    },
    File {
        identity: (u64, u64, i64, i64, u32),
        modified: SystemTime,
        length: u64,
    },
}

#[derive(Default, PartialEq, Eq)]
struct Inventory {
    entries: BTreeMap<PathBuf, Stamp>,
    path_bytes: usize,
}

impl Inventory {
    fn add(&mut self, parent: &Dir, path: PathBuf, depth: usize) -> io::Result<()> {
        self.path_bytes = self.path_bytes.saturating_add(path.as_os_str().len());
        if depth > MAX_DEPTH
            || self.entries.len() >= MAX_ENTRIES
            || self.path_bytes > MAX_PATH_BYTES
        {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let name = path.file_name().ok_or(io::ErrorKind::InvalidData)?;
        let metadata = parent.symlink_metadata(name)?;
        if !metadata.is_file() && !metadata.is_dir() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let identity =
            situate_host::fs::file_change_identity(&metadata).ok_or(io::ErrorKind::Unsupported)?;
        // Adding a swap file changes the parent timestamps. Compare the full
        // filtered membership instead, keeping the directory identity and mode.
        let stamp = if metadata.is_dir() {
            let (device, inode, _, _, mode) = identity;
            Stamp::Directory {
                device,
                inode,
                mode,
            }
        } else {
            Stamp::File {
                identity,
                modified: metadata.modified()?.into_std(),
                length: metadata.len(),
            }
        };
        if self.entries.insert(path.clone(), stamp).is_some() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if metadata.is_dir() {
            let child = parent.open_dir_nofollow(name)?;
            for entry in child.entries()? {
                let entry = entry?;
                if !crate::ignored_files::git_artifact(&entry)? {
                    self.add(&child, path.join(entry.file_name()), depth + 1)?;
                }
            }
            if situate_host::fs::file_change_identity(&child.dir_metadata()?) != Some(identity)
                || situate_host::fs::file_change_identity(&parent.symlink_metadata(name)?)
                    != Some(identity)
            {
                return Err(io::ErrorKind::WouldBlock.into());
            }
        }
        Ok(())
    }

    fn conversations(storage: &Storage) -> io::Result<Self> {
        let mut inventory = Self::default();
        if portable::portable_root(storage)?.is_some() {
            inventory.add(&storage.dir, "conversations".into(), 0)?;
            for entry in storage.dir.entries()? {
                let name = entry?.file_name();
                if name
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .starts_with("attachment-")
                {
                    inventory.add(&storage.dir, name.into(), 0)?;
                }
            }
        }
        Ok(inventory)
    }

    fn plugins(marker: &Dir) -> io::Result<Self> {
        let mut inventory = Self::default();
        if Records::has_packages(marker)? {
            inventory.add(marker, "plugins".into(), 0)?;
        }
        Ok(inventory)
    }
}

/// Physical inputs of the two expensive exports. The ordinary readers remain
/// authoritative when a complete, no-follow change stamp cannot be obtained.
pub struct OwnerInputs {
    binding: Arc<CaptureBinding>,
    conversations: Option<Inventory>,
    plugins: Option<Inventory>,
}

impl OwnerInputs {
    pub fn same_conversations(&self, other: &Self) -> bool {
        self.binding == other.binding
            && self.conversations.is_some()
            && self.conversations == other.conversations
    }

    pub fn same_plugins(&self, other: &Self) -> bool {
        self.binding == other.binding && self.plugins.is_some() && self.plugins == other.plugins
    }
}

#[derive(Clone)]
pub struct PluginBasis {
    storage: Arc<basis::Storage>,
    objects: Arc<[Oid]>,
}

impl GitHistorySelection {
    pub fn owner_inputs(
        &self,
        storage: &Storage,
        include_conversation_stream: bool,
    ) -> Result<OwnerInputs> {
        if dir_identity(&storage.dir)? != self.binding.marker {
            return Err(ContentError::Busy);
        }
        Ok(OwnerInputs {
            binding: self.binding.clone(),
            conversations: if include_conversation_stream {
                Inventory::conversations(storage).ok()
            } else {
                None
            },
            plugins: Inventory::plugins(&storage.dir).ok(),
        })
    }

    pub fn capture_plugins(&mut self) -> io::Result<(Vec<u8>, Option<PluginBasis>)> {
        let mut ids = Vec::new();
        let bytes = crate::sync_portable_plugins::capture_tracking(&self.workspace, false, |id| {
            ids.push(id)
        })?;
        self.plugin_objects = ids.into();
        let basis = self.storage.as_ref().map(|storage| PluginBasis {
            storage: storage.clone(),
            objects: self.plugin_objects.clone(),
        });
        Ok((bytes, basis))
    }

    /// The caller separately compares package files and selectors. In a shared
    /// ODB a new loose copy must not shadow a previously verified packed object.
    pub fn reuse_plugin_objects(&mut self, basis: &PluginBasis) -> bool {
        if !self
            .storage
            .as_ref()
            .is_some_and(|storage| storage.extends(&basis.storage, basis.objects.iter()))
        {
            return false;
        }
        self.plugin_objects = basis.objects.clone();
        true
    }
}
