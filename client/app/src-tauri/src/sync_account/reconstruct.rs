use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

use situate_core::{
    content::{
        ContentError,
        portable_drafts::{StagedDraftRecovery, stage_recovery},
    },
    sync_git_snapshot::{GitHistoryRoots, ValidatedGitHistory, stage_authenticated_history_packs},
    sync_portable_conversations::{self, StagedConversations},
    sync_portable_inventory::{StagedWorkspaceHeader, stage_header},
    sync_portable_plugins::{self, StagedPlugins},
};
#[cfg(target_os = "macos")]
use situate_core::{
    sync_pin::Pin,
    sync_portable_inventory::{
        CompleteWorkspace, InstallError, InstalledWorkspace, NewWorkspaceFolder,
        WorkspaceReservation,
    },
};
use situate_sync_protocol::{Digest, assembly::PayloadReader};
#[cfg(test)]
use situate_sync_protocol::{LogPin, Scope};
use zeroize::Zeroizing;

#[cfg(not(target_os = "macos"))]
use super::portable::staging_dir;
#[cfg(target_os = "macos")]
use super::{
    client::Vault,
    recovery::{RecoveryTarget, key_handoff},
    setup::exchange::{ExactHead, Integrated, fingerprint},
};
use super::{
    download::StagedRevision,
    portable::{PACK_LIMITS, fits_domain_limits, lists_every_domain},
};

#[cfg(target_os = "macos")]
pub(super) mod git;

#[derive(Debug)]
pub(crate) enum ReconstructionError {
    Inventory,
    Storage(io::Error),
    Content(ContentError),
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
pub(crate) struct DetachedWorkspace {
    #[cfg(test)]
    pub(crate) scope: Scope,
    #[cfg(test)]
    pub(crate) checkpoint: LogPin,
    pub(crate) header: StagedWorkspaceHeader,
    pub(super) history: DetachedHistory,
    pub(crate) conversations: StagedConversations,
    pub(crate) plugins: StagedPlugins,
    pub(crate) drafts: StagedDraftRecovery,
    #[cfg(target_os = "macos")]
    reservation: WorkspaceReservation,
    #[cfg(target_os = "macos")]
    pin: Pin,
    #[cfg(target_os = "macos")]
    integrated: super::setup::exchange::Integrated,
    #[cfg(not(target_os = "macos"))]
    _stage: tempfile::TempDir,
    #[cfg(target_os = "macos")]
    _comparison_parent: Option<tempfile::TempDir>,
}

pub(super) enum DetachedHistory {
    Files(Box<ValidatedGitHistory>),
    #[cfg(target_os = "macos")]
    Workspace(Box<git::GitWorkspace>),
}

#[cfg(target_os = "macos")]
impl DetachedHistory {
    pub(super) fn workspace(
        &self,
    ) -> Option<&situate_core::sync_git_snapshot::workspace::WorkspaceHistory> {
        match self {
            Self::Files(_) => None,
            Self::Workspace(git) => Some(&git.history),
        }
    }
}

impl std::ops::Deref for DetachedHistory {
    type Target = ValidatedGitHistory;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Files(history) => history,
            #[cfg(target_os = "macos")]
            Self::Workspace(git) => git.history.files(),
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) struct AssembledRevision {
    pin: Pin,
    integrated: Integrated,
    pub(super) workspace: CompleteWorkspace,
}

#[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
impl DetachedWorkspace {
    pub(super) fn into_comparison(self) -> Option<(git::GitWorkspace, tempfile::TempDir)> {
        let DetachedHistory::Workspace(git) = self.history else {
            return None;
        };
        Some((*git, self._comparison_parent?))
    }

    pub(crate) fn assemble(self) -> Result<AssembledRevision, ReconstructionError> {
        let history = match self.history {
            DetachedHistory::Files(files) => *files,
            DetachedHistory::Workspace(git) => git.history.into_files(),
        };
        let workspace = self.reservation.assemble(
            self.header,
            history,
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

impl StagedRevision {
    /// Call on the reconstruction worker. Validation does not admit a workspace,
    /// link it to a local folder, resume actions or reattach detached drafts.
    pub(crate) fn reconstruct(
        self,
        app_data: &Path,
        recipient_app: &str,
    ) -> Result<DetachedWorkspace, ReconstructionError> {
        self.reconstruct_against(app_data, recipient_app, None)
            .map(|(detached, _)| detached)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn reconstruct_for_comparison(
        self,
        recipient_app: &str,
        expected: [Digest; 4],
    ) -> Result<(DetachedWorkspace, bool), ReconstructionError> {
        // A comparison does not install a workspace or need a restartable reservation.
        let scratch = tempfile::Builder::new()
            .prefix("situate-sync-compare-")
            .tempdir()?;
        let (mut detached, identical) =
            self.reconstruct_against(scratch.path(), recipient_app, Some(expected))?;
        detached._comparison_parent = Some(scratch);
        Ok((detached, identical))
    }

    pub(super) fn reconstruct_against(
        mut self,
        app_data: &Path,
        recipient_app: &str,
        expected: Option<[Digest; 4]>,
    ) -> Result<(DetachedWorkspace, bool), ReconstructionError> {
        if !fits_domain_limits(&self.manifest) || self.packs.len() != self.manifest.packs.len() {
            return Err(ReconstructionError::Inventory);
        }
        #[cfg(target_os = "macos")]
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
        #[cfg(target_os = "macos")]
        if self.head.git_target().is_some() {
            return git::restore(self, app_data, recipient_app, expected);
        }
        if !lists_every_domain(&self.manifest) || self.exports.len() != 4 {
            return Err(ReconstructionError::Inventory);
        }
        #[cfg(target_os = "macos")]
        let owner_stage = WorkspaceReservation::reserve(app_data)?;
        #[cfg(not(target_os = "macos"))]
        let owner_stage = staging_dir(app_data, ".sync-reconstruction-")?;
        let root = owner_stage.path();
        let [header, conversations, plugins, drafts] =
            <[PayloadReader; 4]>::try_from(std::mem::take(&mut self.exports))
                .map_err(|_| ReconstructionError::Inventory)?;
        let exports = &self.manifest.exports;
        let identical = expected.is_some_and(|expected| {
            exports
                .iter()
                .map(|export| export.payload.digest)
                .eq(expected)
        });
        let read_export =
            |reader, index: usize| read_owner(reader, exports[index].payload.byte_length);
        let header = stage_header(&read_export(header, 0)?, root, recipient_app)?;
        let conversations = sync_portable_conversations::reconstruct_stream(
            conversations,
            root,
            exports[1].payload.byte_length,
        )?;
        let plugins = sync_portable_plugins::reconstruct(&read_export(plugins, 2)?, root)?;
        let drafts = stage_recovery(&read_export(drafts, 3)?, root)?;
        let roots = GitHistoryRoots::from_manifest(
            self.manifest.active,
            self.manifest
                .retained
                .iter()
                .map(|root| (root.name.clone(), root.commit)),
        )?;
        let history = stage_authenticated_history_packs(
            self.packs,
            &roots,
            PACK_LIMITS,
            &history_staging(app_data)?,
        )?;
        history.validate_checkout_paths()?;
        Ok((
            DetachedWorkspace {
                #[cfg(test)]
                scope: self.scope,
                #[cfg(test)]
                checkpoint: self.checkpoint,
                header,
                history: DetachedHistory::Files(Box::new(history)),
                conversations,
                plugins,
                drafts,
                #[cfg(target_os = "macos")]
                reservation: owner_stage,
                #[cfg(target_os = "macos")]
                pin: self.pin,
                #[cfg(target_os = "macos")]
                integrated: super::setup::exchange::Integrated {
                    head: super::setup::exchange::ExactHead::new(self.pin.epoch.get(), &self.head),
                    domains: super::setup::exchange::fingerprint::manifest(&self.manifest)?,
                },
                #[cfg(not(target_os = "macos"))]
                _stage: owner_stage,
                #[cfg(target_os = "macos")]
                _comparison_parent: None,
            },
            identical,
        ))
    }
}

fn read_owner(
    mut reader: impl Read,
    length: u64,
) -> Result<Zeroizing<Vec<u8>>, ReconstructionError> {
    let mut bytes = Zeroizing::new(Vec::new());
    reader.by_ref().take(length + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != length {
        return Err(ReconstructionError::Inventory);
    }
    Ok(bytes)
}

#[cfg(unix)]
fn history_staging(app_data: &Path) -> io::Result<PathBuf> {
    use std::{fs, os::unix::fs::DirBuilderExt};

    let parent = app_data.canonicalize()?;
    // The materializer owns the recovery lock and reaps interrupted repository
    // output under this stable directory before reusing its reserved path.
    let path = parent.join(".sync-history-stage-v1");
    match fs::DirBuilder::new().mode(0o700).create(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if !path.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(path)
}

#[cfg(not(unix))]
fn history_staging(_app_data: &Path) -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}
