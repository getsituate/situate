use super::*;

#[cfg(test)]
mod tests;
use crate::{ai_storage::Storage, appearance, workspace_registry::Registry};
use cap_fs_ext::MetadataExt;
use std::{io::Write, path::PathBuf};

const FAILED: &str = "native.workspace.move.failed";
const RECOVERY: &str = "native.workspace.move.recovery";
const ASSIGNED: &str = "native.workspace.move.assigned";

// Only the directory rename commits the move. The device records can be replayed
// after interruption, but only for the same directory and workspace marker.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupMove {
    source: Location,
    target: Location,
    identity: [(u64, u64); 2],
    binding: Option<String>,
    accent: appearance::Accent,
    revision: Option<String>,
}

fn identity(root: &Path) -> Result<[(u64, u64); 2], String> {
    let dir = crate::durable_storage::open_storage_dir(root).map_err(|_| RECOVERY)?;
    let marker = open_child_directory(&dir, ".situate").map_err(|_| RECOVERY)?;
    let id = |dir: &Dir| -> Result<_, String> {
        let metadata = dir.dir_metadata().map_err(|_| RECOVERY)?;
        Ok((metadata.dev(), metadata.ino()))
    };
    Ok([id(&dir)?, id(&marker)?])
}

impl Location {
    fn association(&self) -> Result<PathBuf, String> {
        let path = Path::new(&self.handle);
        match self.kind.as_str() {
            "path" if path.is_absolute() && self.id == format!("path:{}", self.handle) => {
                Ok(path.into())
            }
            "ios-documents"
                if self.id == format!("ios-documents:{}", self.handle)
                    && path
                        .components()
                        .all(|c| matches!(c, std::path::Component::Normal(_))) =>
            {
                Ok(Path::new("ios-documents").join(path))
            }
            _ => Err(FAILED.into()),
        }
    }
}

impl SetupMove {
    fn journal(registry: &Path) -> PathBuf {
        registry.with_file_name("setup-move-v1.json")
    }

    pub fn pending(registry: &Path) -> Result<Option<Self>, String> {
        match fs::read(Self::journal(registry)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| RECOVERY.into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(RECOVERY.into()),
        }
    }

    fn record(&self, registry: &Path) -> Result<(), String> {
        let parent = registry.parent().ok_or(FAILED)?;
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| FAILED)?;
        file.write_all(&serde_json::to_vec(self).map_err(|_| FAILED)?)
            .map_err(|_| FAILED)?;
        file.as_file().sync_all().map_err(|_| FAILED)?;
        file.persist_noclobber(Self::journal(registry))
            .map_err(|_| RECOVERY)?;
        situate_host::fs::sync_registry_parent(parent).map_err(|_| RECOVERY.into())
    }

    fn forget(registry: &Path) -> Result<(), String> {
        fs::remove_file(Self::journal(registry)).map_err(|_| RECOVERY)?;
        situate_host::fs::sync_registry_parent(registry.parent().ok_or(RECOVERY)?)
            .map_err(|_| RECOVERY.into())
    }

    pub fn locations(&self) -> (&Location, &Location) {
        (&self.source, &self.target)
    }

    pub fn plan(
        source: &Location,
        target: &Location,
        root: &Path,
        accent: appearance::Accent,
        revision: Option<String>,
    ) -> Result<Self, String> {
        validate_name(&target.name)?;
        if source.kind != target.kind || source.id == target.id {
            return Err(FAILED.into());
        }
        let current = appearance::Storage::open(root)?.snapshot()?;
        if current.revision != revision {
            return Err("native.appearance.changed".into());
        }
        if current.accent != accent && !current.writable {
            return Err("native.appearance.readOnly".into());
        }
        Ok(Self {
            source: source.clone(),
            target: target.clone(),
            identity: identity(root)?,
            binding: None,
            accent,
            revision,
        })
    }

    pub fn publish(
        &mut self,
        root: &Path,
        parent: &Path,
        storage: Storage,
        registry: &Path,
    ) -> Result<(), String> {
        let new = &self.target.name;
        let old = root.file_name().and_then(|n| n.to_str()).ok_or(FAILED)?;
        let from = root.parent().ok_or(FAILED)?;
        let parent = parent.canonicalize().map_err(|_| FAILED)?;
        if parent.starts_with(root) || root.file_name() != Some(self.source.name.as_ref()) {
            return Err(FAILED.into());
        }
        let from = crate::durable_storage::open_storage_dir(from).map_err(|_| FAILED)?;
        let to = crate::durable_storage::open_storage_dir(&parent).map_err(|_| FAILED)?;
        check_target(&to, new)?;
        #[cfg(windows)]
        if !crate::content::workspace_history_path_fits(&parent.join(new)) {
            return Err("native.workspace.create.pathTooLong".into());
        }
        let (_lock, binding) =
            storage.setup_binding(&self.source.association()?, &self.target.association()?)?;
        self.binding = binding;
        drop(storage);
        if identity(root)? != self.identity {
            return Err(FAILED.into());
        }
        self.record(registry)?;
        if let Err(error) = crate::durable_storage::rename_noreplace(&from, old, &to, new) {
            Self::forget(registry)?;
            return Err(match error.kind() {
                std::io::ErrorKind::AlreadyExists => "native.workspace.folder.exists",
                std::io::ErrorKind::CrossesDevices => "native.workspace.move.volume",
                _ => FAILED,
            }
            .into());
        }
        for dir in [&to, &from] {
            crate::durable_storage::sync_directory(dir).map_err(|_| RECOVERY)?;
        }
        Ok(())
    }

    pub fn committed(&self, root: &Path, destination: &Path) -> Result<bool, String> {
        if identity(destination).is_ok_and(|id| id == self.identity) {
            return Ok(true);
        }
        if identity(root)? == self.identity {
            return Ok(false);
        }
        Err(RECOVERY.into())
    }

    pub fn reconcile(
        &self,
        root: &Path,
        destination: &Path,
        registry: &mut Registry,
        path: &Path,
        open: impl FnOnce() -> Result<Storage, String>,
    ) -> Result<(), String> {
        if !self.committed(root, destination)? {
            return Self::forget(path);
        }
        let mut next = registry.clone();
        for list in [&mut next.known, &mut next.restore] {
            if list.iter().any(|l| l.id == self.source.id)
                && list.iter().any(|l| l.id == self.target.id)
            {
                return Err(ASSIGNED.into());
            }
            for item in list.iter_mut().filter(|l| l.id == self.source.id) {
                *item = self.target.clone();
            }
        }
        open()?.finish_setup_binding(
            &self.source.association()?,
            &self.target.association()?,
            self.binding.as_deref(),
        )?;
        let appearance = appearance::Storage::open(destination)?;
        let current = appearance.snapshot()?;
        if current.accent != self.accent && current.revision == self.revision {
            appearance.update(self.accent, self.revision.as_deref())?;
        }
        next.save(path)?;
        *registry = next;
        Self::forget(path)
    }
}
