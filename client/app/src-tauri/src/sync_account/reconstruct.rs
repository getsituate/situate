use std::io;

use situate_core::{content::ContentError, sync_git_snapshot::GitHistoryRoots};
#[cfg(any(target_vendor = "apple", windows))]
use situate_core::{
    content::portable_drafts::{StagedDraftRecovery, stage_recovery},
    sync_pin::Pin,
    sync_portable_conversations::StagedConversations,
    sync_portable_inventory::{
        CompleteWorkspace, InstallError, InstalledWorkspace, NewWorkspaceFolder,
        StagedWorkspaceHeader, WorkspaceReservation, stage_header,
    },
    sync_portable_plugins::{self, StagedPlugins},
};
#[cfg(all(test, any(target_os = "macos", windows)))]
use situate_sync_protocol::{LogPin, Scope};
#[cfg(any(target_vendor = "apple", windows))]
use std::path::{Path, PathBuf};

#[cfg(any(target_vendor = "apple", windows))]
use super::{
    client::Vault,
    download::StagedRevision,
    portable::{PACK_LIMITS, fits_pack_limits},
    recovery::{RecoveryTarget, key_handoff},
    setup::exchange::{ExactHead, Integrated, fingerprint},
};

pub(super) mod git;

#[derive(Debug)]
pub(crate) enum ReconstructionError {
    Inventory,
    Storage(io::Error),
    Content(ContentError),
}

pub(super) fn required_update(error: &io::Error) -> Option<&situate_migrations::MigrationError> {
    use situate_migrations::{MigrationError, MigrationErrorKind};

    error
        .get_ref()?
        .downcast_ref::<MigrationError>()
        .filter(|migration| {
            matches!(
                migration.kind(),
                MigrationErrorKind::UpdateRequired | MigrationErrorKind::ReaderUpdateRequired
            )
        })
}

pub(super) fn invalid_plugin_manifest(error: &io::Error) -> bool {
    use situate_core::plugins::PluginError;

    error
        .get_ref()
        .and_then(|cause| cause.downcast_ref::<PluginError>())
        == Some(&PluginError::InvalidManifest)
}

impl From<io::Error> for ReconstructionError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<ContentError> for ReconstructionError {
    fn from(error: ContentError) -> Self {
        Self::Content(error)
    }
}

/// Validated, detached domains for one signed revision. No `.situate` workspace
/// marker is published in the destination and no retrieved plugin can execute.
#[cfg(any(target_vendor = "apple", windows))]
pub(crate) struct DetachedWorkspace {
    #[cfg(test)]
    pub(crate) scope: Scope,
    #[cfg(test)]
    pub(crate) checkpoint: LogPin,
    pub(crate) header: StagedWorkspaceHeader,
    pub(super) git: git::GitWorkspace,
    pub(crate) conversations: StagedConversations,
    pub(crate) plugins: StagedPlugins,
    pub(crate) drafts: StagedDraftRecovery,
    reservation: WorkspaceReservation,
    pin: Pin,
    integrated: Integrated,
    comparison_parent: Option<tempfile::TempDir>,
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) struct AssembledRevision {
    pin: Pin,
    integrated: Integrated,
    pub(super) workspace: CompleteWorkspace,
}

#[cfg(any(target_vendor = "apple", windows))]
impl AssembledRevision {
    // The device grant authenticates the download. Each installed folder gets
    // its own pin, key reference, journal and integration cursor.
    pub(super) fn install_copy(
        mut self,
        data: &Path,
        grant: RecoveryTarget,
        key: &[u8; 32],
        vault: &dyn Vault,
        destination: &NewWorkspaceFolder,
    ) -> Result<(RecoveryTarget, InstalledWorkspace, Integrated), InstallError> {
        use situate_core::sync_pin::PinStore;
        if self.pin.scope != grant.pin_scope() {
            return Err(InstallError::PinChanged);
        }
        let copy = RecoveryTarget {
            binding: uuid::Uuid::new_v4(),
            ..grant
        };
        PinStore::open(data, grant.pin_scope())?.with_stable_pin(|current| {
            if current != self.pin {
                return Err(InstallError::PinChanged);
            }
            let checkpoint = Pin {
                scope: copy.pin_scope(),
                key_ref: None,
                ..current
            };
            let pins = PinStore::open(data, checkpoint.scope)?;
            self.pin = key_handoff::secure(vault, current.entry_hash, checkpoint, key)?
                .initialize(&pins)?;
            let (installed, baseline) = self.install_new_folder(copy, destination)?;
            Ok((copy, installed, baseline))
        })
    }

    pub(crate) fn install_new_folder(
        self,
        binding: RecoveryTarget,
        destination: &NewWorkspaceFolder,
    ) -> Result<(InstalledWorkspace, Integrated), InstallError> {
        if self.pin.scope != binding.pin_scope() {
            return Err(InstallError::PinChanged);
        }
        let installed = self.workspace.install(destination, &self.pin)?;
        Ok((installed, self.integrated))
    }
}

#[cfg(any(target_vendor = "apple", windows))]
impl DetachedWorkspace {
    pub(super) fn into_comparison(self) -> Option<(git::GitWorkspace, tempfile::TempDir)> {
        Some((self.git, self.comparison_parent?))
    }

    pub(crate) fn assemble(self) -> Result<AssembledRevision, ReconstructionError> {
        let workspace = self.reservation.assemble(
            self.header,
            self.git.history.into_files(),
            self.conversations,
            self.plugins,
            self.drafts,
        )?;
        Ok(AssembledRevision {
            pin: self.pin,
            integrated: self.integrated,
            workspace,
        })
    }
}

#[cfg(any(target_vendor = "apple", windows))]
impl StagedRevision {
    /// Call on the reconstruction worker. Validation does not admit a workspace,
    /// link it to a local folder, resume actions or reattach detached drafts.
    pub(crate) fn reconstruct(
        self,
        app_data: &Path,
        recipient_app: &str,
    ) -> Result<DetachedWorkspace, ReconstructionError> {
        if !fits_pack_limits(&self.manifest) || self.packs.len() != self.manifest.packs.len() {
            return Err(ReconstructionError::Inventory);
        }
        if self.pin.head_revision != Some(self.manifest.revision)
            || self.head.revision() != self.manifest.revision
            || self.pin.counter != self.checkpoint.counter
            || self.pin.entry_hash != self.checkpoint.hash
            || self.pin.scope.service != self.scope.service
            || self.pin.scope.account.as_bytes() != self.scope.account.as_bytes()
            || self.pin.scope.copy.as_bytes() != self.scope.copy.as_bytes()
        {
            return Err(ReconstructionError::Inventory);
        }
        git::restore(self, app_data, recipient_app)
    }
}

#[cfg(any(target_vendor = "apple", windows))]
fn history_staging(app_data: &Path) -> io::Result<PathBuf> {
    use situate_host::{SyncStorage, SyncStorageHost};

    let parent = super::portable::private_data_root(app_data)?;
    // The materializer owns the recovery lock and reaps interrupted repository
    // output under this stable directory before reusing its reserved path.
    let path = parent.join(".sync-history-stage-v1");
    match SyncStorage::create_directory(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    SyncStorage::open_directory(&path)?;
    Ok(path)
}
