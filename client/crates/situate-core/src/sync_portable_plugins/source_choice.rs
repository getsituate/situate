use super::*;
use crate::plugins::{
    runtime,
    sources::{self, PackageRevision},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceConflict {
    pub local: PackageRevision,
    pub incoming: PackageRevision,
    pub local_version: Option<String>,
    pub incoming_version: Option<String>,
    pub changed_paths: Vec<String>,
    pub changed_count: usize,
}

pub struct SourceChoice {
    marker: same_file::Handle,
    local: PackageRevision,
    original: Vec<u8>,
    stage: StagedPlugins,
}

struct Fork<'a> {
    before: Records,
    incoming: &'a Records,
    ancestry: DetachedSourceAncestry,
    conflict: SourceConflict,
}

impl StagedPlugins {
    fn fork(&self, root: &Path, original: &[u8]) -> io::Result<Option<Fork<'_>>> {
        let Some(incoming) = self.records.as_ref() else {
            return Ok(None);
        };
        let before = decode(original)?.records;
        if capture_portable(root)? != original {
            return Ok(None);
        }
        let mut forks = source_ancestry::forks(&before, incoming)?;
        if forks.len() != 1 {
            return Ok(None);
        }
        let ancestry = forks.pop().ok_or_else(invalid_bundle)?;
        let id = &ancestry.plugin_id;
        let Some(mut changed_paths) = before.source_changes(incoming, id) else {
            return Ok(None);
        };
        let changed_count = changed_paths.len();
        changed_paths.truncate(20);
        if runtime::may_be_active(root, id).map_err(io::Error::other)? {
            return Ok(None);
        }
        let package = open_workspace_marker(root)?
            .open_dir_nofollow("plugins")?
            .open_dir_nofollow(id)?;
        if !before.package_contains_only_portable_entries(&package, id)? {
            return Ok(None);
        }
        let (Some(local), Some(remote)) = (before.clean_source(id)?, incoming.clean_source(id)?)
        else {
            return Ok(None);
        };
        let conflict = SourceConflict {
            local,
            incoming: remote,
            changed_paths,
            changed_count,
            local_version: before.declared_version(id)?,
            incoming_version: incoming.declared_version(id)?,
        };
        Ok(Some(Fork {
            before,
            incoming,
            ancestry,
            conflict,
        }))
    }

    pub fn source_conflict(
        &self,
        root: &Path,
        original: &[u8],
    ) -> io::Result<Option<SourceConflict>> {
        Ok(self.fork(root, original)?.map(|fork| fork.conflict))
    }

    /// The incoming publication remains the peer's base. Selecting local files
    /// records them on that branch without changing either original revision.
    pub fn prepare_source_choice(
        &self,
        root: &Path,
        original: &[u8],
        selection: &PackageRevision,
        private: &Path,
    ) -> io::Result<Vec<u8>> {
        let fork = self
            .fork(root, original)?
            .ok_or(io::ErrorKind::WouldBlock)?;
        if selection == &fork.conflict.incoming {
            return encode(fork.incoming.clone());
        }
        if selection != &fork.conflict.local {
            return Err(invalid_bundle());
        }
        let bytes = append_source(fork.incoming.clone(), &fork.before, selection, private)?;
        if !decode(&bytes)?
            .records
            .is_local_choice(fork.incoming, &fork.ancestry)?
        {
            return Err(invalid_bundle());
        }
        Ok(bytes)
    }

    pub fn plan_source_choice(
        &self,
        root: &Path,
        original: &[u8],
        selected: &[u8],
        private: &Path,
    ) -> io::Result<Option<SourceChoice>> {
        let marker = binding(root)?;
        let Some(fork) = self.fork(root, original)? else {
            return Ok(None);
        };
        if !checkpoint_matches(root, &fork.before, &fork.conflict.local)? {
            return Ok(None);
        }
        let stage = reconstruct(selected, private)?;
        let Some(records) = stage.records.as_ref() else {
            return Ok(None);
        };
        if records != fork.incoming {
            if !records.is_local_choice(fork.incoming, &fork.ancestry)? {
                return Ok(None);
            }
            let package = stage.path().join("plugins").join(&fork.ancestry.plugin_id);
            let history = crate::content::ContentStore::open_existing_history(
                &package.join("code"),
                &package.join(".situate"),
            )
            .and_then(|store| store.history())
            .map_err(io::Error::other)?;
            if !matches!(history.as_slice(), [choice, prior, ..] if choice.message == "native.history.externalChanges" && prior.revision == fork.conflict.incoming.revision)
            {
                return Ok(None);
            }
        }
        Ok(Some(SourceChoice {
            marker,
            local: fork.conflict.local,
            original: original.to_vec(),
            stage,
        }))
    }
}

fn binding(root: &Path) -> io::Result<same_file::Handle> {
    same_file::Handle::from_file(open_workspace_marker(root)?.into_std_file())
}

pub(super) fn checkpoint_matches(
    root: &Path,
    before: &Records,
    local: &PackageRevision,
) -> io::Result<bool> {
    if sources::workspace::checkpoint(root)
        .map_err(io::Error::other)?
        .is_none()
    {
        return Ok(false);
    }
    let (records, _) = sources::workspace::retained(root, &local.plugin_id, &local.revision)
        .map_err(io::Error::other)?;
    Ok(&records == before)
}

impl SourceChoice {
    pub fn id(&self) -> &str {
        &self.local.plugin_id
    }

    /// The caller holds the workspace operation lease and retains the incoming
    /// publication as a parent of the merge. Reconcile uncertain outcomes by
    /// comparing the installed portable bytes, never by replaying the swap.
    pub fn install(mut self, root: &Path) -> io::Result<()> {
        if binding(root)? != self.marker {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let target = self.stage.records.take().ok_or_else(invalid_bundle)?;
        let before = decode(&self.original)?.records;
        PluginChange {
            stage: &self.stage,
            id: self.local.plugin_id.clone(),
            original: &self.original,
            operation: PluginInstall::UpdateSource {
                before,
                checkpoint: Some(self.local),
            },
            target: Cow::Owned(target),
        }
        .install(root)
    }
}
