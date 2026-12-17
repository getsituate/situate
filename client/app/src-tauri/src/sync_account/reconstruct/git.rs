use super::*;
use crate::sync_account::{
    download::{release, stage_git_packs},
    upload::WorkspaceRecords,
};
use situate_core::sync_git_snapshot::workspace::{self, WorkspaceHistory};
use situate_sync_protocol::{VerifiedLog, manifest::Manifest};

pub(in crate::sync_account) fn roots(
    manifest: &Manifest,
) -> Result<GitHistoryRoots, ReconstructionError> {
    Ok(GitHistoryRoots::from_manifest(
        manifest.active,
        manifest.retained.iter().map(|r| (r.name.clone(), r.commit)),
    )?)
}

pub(in crate::sync_account) struct GitWorkspace {
    pub history: WorkspaceHistory,
    pub records: WorkspaceRecords,
}

impl GitWorkspace {
    pub(in crate::sync_account) fn open(
        history: WorkspaceHistory,
        staging: &Path,
    ) -> Result<Self, ReconstructionError> {
        history.files().validate_checkout_paths()?;
        let (records, _) = WorkspaceRecords::from_git(&history, staging, None)?;
        Ok(Self { history, records })
    }

    pub(in crate::sync_account) fn integrated(&self, head: ExactHead) -> Integrated {
        Integrated {
            head,
            domains: fingerprint::records(&self.records, self.history.files().roots()),
        }
    }

    pub(in crate::sync_account) fn detach(
        self,
        recipient: &str,
        pin: Pin,
        head: ExactHead,
        reservation: WorkspaceReservation,
        comparison: Option<tempfile::TempDir>,
    ) -> Result<DetachedWorkspace, ReconstructionError> {
        let root = reservation.path();
        let integrated = self.integrated(head);
        let header = stage_header(&self.records.header, root, recipient)?;
        let conversations = self.records.conversations.stage(root)?;
        let plugins = sync_portable_plugins::reconstruct(&self.records.plugins, root)?;
        let drafts = stage_recovery(&self.records.file_drafts, root)?;
        Ok(DetachedWorkspace {
            #[cfg(test)]
            scope: Scope {
                service: pin.scope.service,
                account: situate_sync_protocol::UuidV4::from_bytes(*pin.scope.account.as_bytes())
                    .map_err(|_| ReconstructionError::Inventory)?,
                copy: situate_sync_protocol::UuidV4::from_bytes(*pin.scope.copy.as_bytes())
                    .map_err(|_| ReconstructionError::Inventory)?,
            },
            #[cfg(test)]
            checkpoint: LogPin {
                counter: pin.counter,
                hash: pin.entry_hash,
            },
            header,
            history: if comparison.is_some() {
                DetachedHistory::Workspace(Box::new(self))
            } else {
                DetachedHistory::Files(Box::new(self.history.into_files()))
            },
            conversations,
            plugins,
            drafts,
            reservation,
            pin,
            integrated,
            _comparison_parent: comparison,
        })
    }
}

pub(super) fn restore(
    revision: StagedRevision,
    app_data: &Path,
    recipient: &str,
    expected: Option<[Digest; 4]>,
) -> Result<(DetachedWorkspace, bool), ReconstructionError> {
    if !revision.exports.is_empty()
        || !revision.manifest.exports.is_empty()
        || revision.head.git_target() != Some(revision.manifest.active)
        || revision.git_targets.last() != Some(&revision.manifest.active)
    {
        return Err(ReconstructionError::Inventory);
    }
    let reservation = WorkspaceReservation::reserve(app_data)?;
    let history = workspace::stage(
        revision.packs,
        &roots(&revision.manifest)?,
        &revision.git_targets,
        PACK_LIMITS,
        &history_staging(app_data)?,
    )?;
    let git = GitWorkspace::open(history, reservation.path())?;
    let identical = expected.is_some_and(|digests| git.records.digests() == digests);
    let head = ExactHead::new(revision.pin.epoch.get(), &revision.head);
    Ok((
        git.detach(recipient, revision.pin, head, reservation, None)?,
        identical,
    ))
}

fn recovery_error(error: DownloadError) -> RecoveryError {
    match error {
        DownloadError::Transport(error) => RecoveryError::Transport(error),
        DownloadError::Recovery(error) => error,
        _ => RecoveryError::Unconfirmed,
    }
}

// A rename can finish before the installation cursor is saved. The old manifest
// still names that exact checkout, even after the current packs were replaced.
pub(super) async fn installed_domains(
    records: &Records<'_>,
    original: &VerifiedLog,
    current: &VerifiedLog,
    key: &[u8; 32],
    installed: &Manifest,
) -> Result<situate_core::sync_reconciliation::OwnerStates, RecoveryError> {
    if !current.git_targets().starts_with(original.git_targets()) {
        return Err(RecoveryError::PinMismatch);
    }
    let context = current.manifest_head().ok_or(RecoveryError::Unconfirmed)?;
    let bytes = read_manifest_unit(records, current)
        .await
        .map_err(recovery_error)?;
    let inventory =
        open_inventory(&context, key, &bytes, MAX_STAGED_BYTES).map_err(recovery_error)?;
    let private =
        super::super::portable::staging_dir(&std::env::temp_dir(), "situate-restore-history-")?;
    let (packs, lease) = stage_git_packs(records, private.path(), current, &inventory, 0)
        .await
        .map_err(recovery_error)?;
    let result = records
        .prepare_unlocked(|| {
            let history = workspace::stage(
                packs,
                &roots(inventory.manifest())?,
                current.git_targets(),
                PACK_LIMITS,
                private.path(),
            )?;
            let (owners, files) = WorkspaceRecords::from_git(
                &history,
                private.path(),
                Some((&roots(installed)?, original.git_targets())),
            )?;
            Ok::<_, ReconstructionError>(fingerprint::records(&owners, &files))
        })
        .await?;
    release(records, Some(lease)).await;
    result.map_err(|_| RecoveryError::Unconfirmed)
}
