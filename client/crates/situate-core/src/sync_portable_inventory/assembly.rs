use super::*;
use crate::{
    content::{
        ContentStore, Result, git_snapshot::restore_history, portable_drafts::StagedDraftRecovery,
    },
    durable_storage::{rename_noreplace, sync_directory},
    sync_git_snapshot::ValidatedGitHistory,
    sync_portable_conversations::StagedConversations,
    sync_portable_plugins::StagedPlugins,
};
use std::{
    fs::{self, DirBuilder, File},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::PathBuf,
};

mod installation;
pub use installation::{
    InstallError, InstalledWorkspace, NewWorkspaceFolder, recover_installation,
};

const STAGING: &str = ".sync-workspace-stage-v1";
const PRIVATE_STAGE: &str = "private-reconstruction";
const PENDING: &str = "pending";
const WORKSPACE: &str = "workspace";
const UNPUBLISHED_MARKER: &str = ".situate-write-sync-marker";

/// Exclusive reservation of the application's temporary reconstruction slot.
/// Dropping it removes the slot; the next reservation reaps an interrupted slot.
/// This does not reserve a user folder and cannot publish or register a workspace.
#[derive(Debug)]
pub struct WorkspaceReservation {
    path: PathBuf,
    app_data: PathBuf,
    parent: Dir,
    lock: File,
    cleanup_pending: bool,
}

/// A privately assembled workspace plus its detached recovery records. Neither the
/// workspace marker nor any plugin activation decisions have been published.
pub struct CompleteWorkspace {
    path: PathBuf,
    plugins: StagedPlugins,
    drafts: StagedDraftRecovery,
    reservation: WorkspaceReservation,
}

impl CompleteWorkspace {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn plugin_activation_evidence(&self) -> PathBuf {
        self.plugins.path().join("activation")
    }

    pub fn draft_recovery(&self) -> &StagedDraftRecovery {
        &self.drafts
    }
}

impl WorkspaceReservation {
    /// `app_data` must be a stable, application-owned directory outside live
    /// workspaces. Only the dedicated reconstruction namespace is used.
    pub fn reserve(app_data: &Path) -> io::Result<Self> {
        let app_data = app_data.canonicalize()?;
        for ancestor in app_data.ancestors() {
            for name in [MARKER, ".git", "HEAD"] {
                match ancestor.join(name).symlink_metadata() {
                    Ok(_) => return Err(invalid("Workspace staging must be outside workspaces")),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        }
        let path = app_data.join(STAGING);
        match DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => sync_directory(&open_root(&app_data)?)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let parent = open_root(&app_data)?.open_dir_nofollow(STAGING)?;
        let lock = parent.try_clone()?.into_std_file();
        require_private_directory(&lock.metadata()?)?;
        lock.try_lock().map_err(io::Error::from)?;
        mark_private(&parent)?;
        let path = path.join(PENDING);
        match path.symlink_metadata() {
            Ok(metadata) => {
                require_private_directory(&metadata)?;
                parent.remove_dir_all(PENDING)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        DirBuilder::new().mode(0o700).create(&path)?;
        let reserved = Self {
            path,
            app_data,
            parent,
            lock,
            cleanup_pending: true,
        };
        sync_directory(&reserved.parent)?;
        Ok(reserved)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// All owners must have validated records from the same authenticated revision.
    /// An error abandons the reservation without changing any registered workspace.
    pub fn assemble(
        self,
        header: StagedWorkspaceHeader,
        history: ValidatedGitHistory,
        conversations: StagedConversations,
        plugins: StagedPlugins,
        drafts: StagedDraftRecovery,
    ) -> Result<CompleteWorkspace> {
        if [
            header.path(),
            conversations.path(),
            plugins.path(),
            drafts.recovery_root(),
        ]
        .iter()
        .any(|path| path.parent() != Some(self.path()))
        {
            return Err(invalid("Workspace owner records belong to another reservation").into());
        }
        let staging = open_root(self.path())?;
        let mut builder = cap_std::fs::DirBuilder::new();
        host::private_dir_builder(&mut builder);
        staging.create_dir_with(WORKSPACE, &builder)?;
        let root = staging.open_dir_nofollow(WORKSPACE)?;
        let header_root = open_root(header.path())?;
        let expected = WorkspaceHeader::read(&header_root.open_dir_nofollow(STAGED_MARKER)?)?;
        rename_noreplace(&header_root, STAGED_MARKER, &root, UNPUBLISHED_MARKER)?;
        let marker = root.open_dir_nofollow(UNPUBLISHED_MARKER)?;
        restore_history(history, &root, &marker, UNPUBLISHED_MARKER)?;
        let conversation_root = open_root(conversations.path())?;
        install_conversations(&conversation_root, &marker)?;
        let plugin_root = open_root(plugins.path())?;
        match plugin_root.symlink_metadata("plugins") {
            Ok(metadata) if metadata.is_dir() => {
                rename_noreplace(&plugin_root, "plugins", &marker, "plugins")?;
                sync_directory(&plugin_root)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => return Err(invalid("Invalid staged plugin directory").into()),
        }
        // The content reader needs these local entries, never the received v1 drafts.
        marker.create_dir("drafts")?;
        durable_storage::sync_directory(&marker.open_dir_nofollow("drafts")?)?;
        marker
            .open_with(
                "content.lock",
                OpenOptions::new().write(true).create_new(true),
            )?
            .sync_all()?;
        if WorkspaceHeader::read(&marker)? != expected {
            return Err(invalid("Workspace header changed during assembly").into());
        }
        let path = self.path().join(WORKSPACE);
        ContentStore::open_existing_history(&path, &path.join(UNPUBLISHED_MARKER))?;
        sync_directory(&marker)?;
        sync_directory(&root)?;
        sync_directory(&staging)?;
        Ok(CompleteWorkspace {
            path,
            plugins,
            drafts,
            reservation: self,
        })
    }
}

fn install_conversations(from: &Dir, marker: &Dir) -> io::Result<()> {
    let entries = from.entries()?.collect::<io::Result<Vec<_>>>()?;
    for entry in entries {
        let name = entry.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| invalid("Invalid conversation entry"))?;
        let kind = entry.file_type()?;
        match name {
            "conversations" if kind.is_dir() => {}
            "attachments.lock" | "conversations.lock" if kind.is_file() => continue,
            name if name.starts_with("attachment-") && kind.is_file() => {}
            _ => return Err(invalid("Invalid conversation entry")),
        }
        rename_noreplace(from, name, marker, name)?;
    }
    sync_directory(from)
}

pub(crate) fn is_private_stage(path: &Path) -> bool {
    path.ancestors().any(|ancestor| {
        ancestor
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(STAGING))
            && ancestor.join(PRIVATE_STAGE).symlink_metadata().is_ok()
    })
}

fn mark_private(parent: &Dir) -> io::Result<()> {
    match parent.symlink_metadata(PRIVATE_STAGE) {
        Ok(metadata) if metadata.is_file() && metadata.len() == 0 => Ok(()),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound && parent.entries()?.next().is_none() =>
        {
            let mut options = OpenOptions::new();
            options
                .write(true)
                .create_new(true)
                .follow(FollowSymlinks::No);
            host::private_file_options(&mut options);
            parent.open_with(PRIVATE_STAGE, &options)?.sync_all()?;
            sync_directory(parent)
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Err(invalid("Unexpected reconstruction staging directory")),
    }
}

fn require_private_directory(metadata: &fs::Metadata) -> io::Result<()> {
    if metadata.is_dir()
        && metadata.mode() & 0o077 == 0
        && metadata.uid() == unsafe { libc::geteuid() }
    {
        Ok(())
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

impl Drop for WorkspaceReservation {
    fn drop(&mut self) {
        if self.cleanup_pending {
            let _ = self.parent.remove_dir_all(PENDING);
            let _ = sync_directory(&self.parent);
        }
        let _ = self.lock.unlock();
    }
}

#[cfg(test)]
mod tests;
