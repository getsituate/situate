use std::path::Path;

use situate_core::sync_git_snapshot::{
    GitHistoryRoots, ValidatedGitHistory, extend_authenticated_history,
    stage_authenticated_history_packs,
};
use situate_sync_protocol::{
    DownloadLease, VerifiedLog, assembly::AuthenticatedInventory, manifest::Payload,
};
use tokio::sync::{Semaphore, SemaphorePermit};

use super::{ExactHead, ExchangeError, download_error};
use crate::sync_account::{
    download::{release, stage_git_packs},
    portable::{PACK_LIMITS, staging_dir},
    reconstruct::ReconstructionError,
    records::Records,
};

pub(super) static HISTORY_BASES: Semaphore = Semaphore::const_new(1);

pub(super) struct Basis {
    head: ExactHead,
    packs: Vec<Payload>,
    stage: Stage,
    _slot: SemaphorePermit<'static>,
}

pub(super) struct Stage {
    pub history: ValidatedGitHistory,
    directory: tempfile::TempDir,
}

impl Basis {
    pub(super) fn retain(head: ExactHead, packs: &[Payload], stage: Stage) -> Option<Self> {
        Some(Self {
            head,
            packs: packs.to_vec(),
            stage,
            _slot: HISTORY_BASES.try_acquire().ok()?,
        })
    }
}

pub(super) async fn stage(
    records: &Records<'_>,
    data: &Path,
    log: &VerifiedLog,
    inventory: &AuthenticatedInventory<'_>,
    predecessor: ExactHead,
    basis: Option<Basis>,
) -> Result<(Stage, DownloadLease), ExchangeError> {
    let manifest = inventory.manifest();
    let roots = GitHistoryRoots::from_manifest(
        manifest.active,
        manifest
            .retained
            .iter()
            .map(|root| (root.name.clone(), root.commit)),
    )
    .map_err(ReconstructionError::Content)
    .map_err(ExchangeError::Reconstruction)?;
    if let Some(basis) = basis.filter(|basis| {
        basis.head == predecessor
            && basis.packs.len() < manifest.packs.len()
            && manifest.packs.starts_with(&basis.packs)
    }) {
        let (packs, lease) = stage_git_packs(records, data, log, inventory, basis.packs.len())
            .await
            .map_err(download_error)?;
        let extended = records
            .prepare_selected({
                let roots = roots.clone();
                move || {
                    let Stage { history, directory } = basis.stage;
                    extend_authenticated_history(history, packs, &roots, PACK_LIMITS)
                        .map(|history| Stage { history, directory })
                }
            })
            .await?;
        if let Ok(stage) = extended {
            return Ok((stage, lease));
        }
        release(records, Some(lease)).await;
    }
    let (packs, lease) = stage_git_packs(records, data, log, inventory, 0)
        .await
        .map_err(download_error)?;
    let stage = records
        .prepare_selected(move || {
            let directory = staging_dir(&std::env::temp_dir(), "situate-sync-file-history-")
                .map_err(ReconstructionError::Storage)?;
            let history =
                stage_authenticated_history_packs(packs, &roots, PACK_LIMITS, directory.path())
                    .map_err(ReconstructionError::Content)?;
            Ok::<_, ReconstructionError>(Stage { history, directory })
        })
        .await?
        .map_err(ExchangeError::Reconstruction)?;
    Ok((stage, lease))
}
