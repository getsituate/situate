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
    fs::{self, File},
    os::unix::fs::MetadataExt,
    path::PathBuf,
};

mod installation;
pub use installation::{
    DownloadBinding, InstallError, InstalledAdmission, InstalledWorkspace, NewWorkspaceFolder,
    current_download, published_installation, recover_installation,
    retire_unpublished_installation,
};

const STAGING: &str = ".sync-workspace-stage-v1";
const PRIVATE_STAGE: &str = "private-reconstruction";
const WORKSPACE: &str = "workspace";
const UNPUBLISHED_MARKER: &str = ".situate-write-sync-marker";

/// Exclusive reservation of the application's temporary reconstruction slot.
/// Dropping it removes only its verified slot. Interrupted or replaced slots
/// are not reaped by another reservation.
#[derive(Debug)]
pub struct WorkspaceReservation {
    namespace: NamespaceLease,
    path: PathBuf,
    name: String,
    pending: Dir,
    workspace: Option<Dir>,
    marker: Option<Dir>,
    marker_name: &'static str,
    cleanup_pending: bool,
}

#[derive(Debug)]
struct NamespaceLease {
    app_data: PathBuf,
    app_root: Dir,
    dir: Dir,
    _lock: File,
}

impl NamespaceLease {
    fn acquire(app_data: &Path, create: bool) -> io::Result<Self> {
        Self::acquire_if_present(app_data, create)?.ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn acquire_if_present(app_data: &Path, create: bool) -> io::Result<Option<Self>> {
        let app_data = app_data.canonicalize()?;
        let app_root = installation::verified_parent(&app_data, None)?;
        if create {
            match create_private_dir(&app_root, STAGING) {
                Ok(()) => sync_directory(&app_root)?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        let dir = match app_root.open_dir_nofollow(STAGING) {
            Err(error) if !create && error.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        let lock = dir.try_clone()?.into_std_file();
        require_private_directory(&lock.metadata()?)?;
        if installation::has_acl_grant(&lock)? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        lock.try_lock().map_err(io::Error::from)?;
        let lease = Self {
            app_data,
            app_root,
            dir,
            _lock: lock,
        };
        lease.verify()?;
        mark_private(&lease.dir, create)?;
        Ok(Some(lease))
    }

    fn verify(&self) -> io::Result<()> {
        let current = installation::verified_parent(&self.app_data, None)?;
        if identity(&current)? != identity(&self.app_root)? {
            return Err(invalid("Application data directory changed"));
        }
        verify_child(&self.app_root, STAGING, &self.dir)
    }
}

fn create_private_dir(parent: &Dir, name: &str) -> io::Result<()> {
    let mut builder = cap_std::fs::DirBuilder::new();
    host::private_dir_builder(&mut builder);
    parent.create_dir_with(name, &builder)
}

fn verify_child(parent: &Dir, name: &str, expected: &Dir) -> io::Result<()> {
    if identity(&parent.open_dir_nofollow(name)?)? != identity(expected)? {
        return Err(invalid("Private reconstruction directory changed"));
    }
    Ok(())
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
    /// The application owns the namespace and must not move or replace it while
    /// any lease is held. The lock coordinates cooperating callers; it does not
    /// prevent other processes running as this user from renaming directories.
    pub fn reserve(app_data: &Path) -> io::Result<Self> {
        let namespace = NamespaceLease::acquire(app_data, true)?;
        let name = format!("pending-{}", uuid::Uuid::new_v4());
        let path = namespace.app_data.join(STAGING).join(&name);
        create_private_dir(&namespace.dir, &name)?;
        let pending = namespace.dir.open_dir_nofollow(&name)?;
        let reserved = Self {
            namespace,
            path,
            name,
            pending,
            workspace: None,
            marker: None,
            marker_name: UNPUBLISHED_MARKER,
            cleanup_pending: true,
        };
        sync_directory(&reserved.namespace.dir)?;
        Ok(reserved)
    }

    fn verify(&self) -> io::Result<()> {
        self.namespace.verify()?;
        verify_child(&self.namespace.dir, &self.name, &self.pending)?;
        if let Some(workspace) = &self.workspace {
            verify_child(&self.pending, WORKSPACE, workspace)?;
            if let Some(marker) = &self.marker {
                verify_child(workspace, self.marker_name, marker)?;
                let other = if self.marker_name == MARKER {
                    UNPUBLISHED_MARKER
                } else {
                    MARKER
                };
                installation::require_absent(workspace, other)?;
            } else {
                installation::require_absent(workspace, UNPUBLISHED_MARKER)?;
                installation::require_absent(workspace, MARKER)?;
            }
        } else {
            installation::require_absent(&self.pending, WORKSPACE)?;
        }
        Ok(())
    }

    fn child_name<'a>(&self, path: &'a Path) -> io::Result<&'a str> {
        if path.parent() != Some(self.path()) {
            return Err(invalid(
                "Workspace owner records belong to another reservation",
            ));
        }
        path.file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| invalid("Invalid workspace owner directory"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// All owners must have validated records from the same authenticated revision.
    /// An error abandons the reservation without changing any registered workspace.
    pub fn assemble(
        mut self,
        mut header: StagedWorkspaceHeader,
        history: ValidatedGitHistory,
        mut conversations: StagedConversations,
        mut plugins: StagedPlugins,
        mut drafts: StagedDraftRecovery,
    ) -> Result<CompleteWorkspace> {
        // Only the reservation may clean up its slot after taking ownership.
        if self.child_name(header.path()).is_ok() {
            header.tree.disable_cleanup(true);
        }
        if self.child_name(conversations.path()).is_ok() {
            conversations.defer_cleanup();
        }
        if self.child_name(plugins.path()).is_ok() {
            plugins.defer_cleanup();
        }
        if self.child_name(drafts.recovery_root()).is_ok() {
            drafts.defer_cleanup();
        }
        self.verify()?;
        self.child_name(drafts.recovery_root())?;
        let header_root = self
            .pending
            .open_dir_nofollow(self.child_name(header.path())?)?;
        let conversation_root = self
            .pending
            .open_dir_nofollow(self.child_name(conversations.path())?)?;
        let plugin_root = self
            .pending
            .open_dir_nofollow(self.child_name(plugins.path())?)?;
        if let Err(error) = verify_child(&header_root, STAGED_MARKER, &header.marker) {
            self.cleanup_pending = false;
            return Err(error.into());
        }
        let expected = WorkspaceHeader::read(&header.marker)?;
        create_private_dir(&self.pending, WORKSPACE)?;
        self.workspace = Some(self.pending.open_dir_nofollow(WORKSPACE)?);
        let root = self.workspace.as_ref().unwrap();
        rename_noreplace(&header_root, STAGED_MARKER, root, UNPUBLISHED_MARKER)?;
        self.marker = Some(header.marker);
        self.verify()?;
        let marker = self.marker.as_ref().unwrap();
        restore_history(history, root, marker, UNPUBLISHED_MARKER)?;
        install_conversations(&conversation_root, marker)?;
        match plugin_root.symlink_metadata("plugins") {
            Ok(metadata) if metadata.is_dir() => {
                rename_noreplace(&plugin_root, "plugins", marker, "plugins")?;
                sync_directory(&plugin_root)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => return Err(invalid("Invalid staged plugin directory").into()),
        }
        // Received drafts have no proven binding to a file in the new workspace.
        crate::plugins::import_workspace_sources(
            marker,
            &self.path().join(WORKSPACE).join(UNPUBLISHED_MARKER),
        )?;
        drafts.retain_in_workspace(marker)?;
        marker.create_dir("drafts")?;
        durable_storage::sync_directory(&marker.open_dir_nofollow("drafts")?)?;
        marker
            .open_with(
                "content.lock",
                OpenOptions::new().write(true).create_new(true),
            )?
            .sync_all()?;
        if WorkspaceHeader::read(marker)? != expected {
            return Err(invalid("Workspace header changed during assembly").into());
        }
        let path = self.path().join(WORKSPACE);
        self.verify()?;
        ContentStore::open_existing_history(&path, &path.join(UNPUBLISHED_MARKER))?;
        self.verify()?;
        header_root.remove_open_dir_all()?;
        conversation_root.remove_open_dir_all()?;
        sync_directory(marker)?;
        sync_directory(root)?;
        sync_directory(&self.pending)?;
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

fn mark_private(parent: &Dir, create: bool) -> io::Result<()> {
    match parent.symlink_metadata(PRIVATE_STAGE) {
        Ok(metadata) if metadata.is_file() && metadata.len() == 0 => Ok(()),
        Err(error)
            if create
                && error.kind() == io::ErrorKind::NotFound
                && parent.entries()?.next().is_none() =>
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
        if self.cleanup_pending && self.verify().is_ok() {
            let _ = self.pending.try_clone().and_then(Dir::remove_open_dir_all);
            let _ = sync_directory(&self.namespace.dir);
        }
    }
}

#[cfg(test)]
mod tests;
