use std::path::Path;

use situate_core::{
    sync_git_snapshot::workspace, sync_pin::Pin, sync_portable_inventory::WorkspaceReservation,
};
use situate_sync_protocol::{VerifiedLog, assembly::AuthenticatedInventory, manifest::Payload};
use tokio::sync::SemaphorePermit;

use super::{ExactHead, ExchangeError, download_error, file_history::HISTORY_BASES};
use crate::sync_account::{
    download::{release, stage_git_packs},
    portable::{PACK_LIMITS, staging_dir},
    reconstruct::{
        DetachedWorkspace, ReconstructionError,
        git::{GitWorkspace, roots},
    },
    records::Records,
};

pub(super) struct Stage {
    pub git: GitWorkspace,
    private: tempfile::TempDir,
    pin: Pin,
    head: ExactHead,
    packs: Vec<Payload>,
}

pub(super) struct Basis {
    stage: Stage,
    _slot: SemaphorePermit<'static>,
}

impl Stage {
    pub(super) fn retain_comparison(
        workspace: DetachedWorkspace,
        pin: Pin,
        head: ExactHead,
        packs: &[Payload],
    ) -> Option<Basis> {
        let (git, private) = workspace.into_comparison()?;
        Self {
            git,
            private,
            pin,
            head,
            packs: packs.to_vec(),
        }
        .retain()
    }

    pub(super) fn retain(self) -> Option<Basis> {
        Some(Basis {
            stage: self,
            _slot: HISTORY_BASES.try_acquire().ok()?,
        })
    }

    pub(super) fn detach(self, recipient: &str) -> Result<DetachedWorkspace, ReconstructionError> {
        let reservation = WorkspaceReservation::reserve(self.private.path())?;
        self.git.detach(
            recipient,
            self.pin,
            self.head,
            reservation,
            Some(self.private),
        )
    }
}

pub(super) async fn stage(
    records: &Records<'_>,
    data: &Path,
    log: &VerifiedLog,
    pin: Pin,
    inventory: &AuthenticatedInventory<'_>,
    cached: Option<Basis>,
    conversations: &crate::sync_account::upload::ConversationExport,
) -> Result<Stage, ExchangeError> {
    let git_chats = conversations.file.is_none();
    let local = conversations.snapshot();
    let manifest = inventory.manifest();
    let head = ExactHead::new(
        pin.epoch.get(),
        log.head().ok_or(ExchangeError::RemoteHeadMissing)?,
    );
    let roots = roots(manifest).map_err(ExchangeError::Reconstruction)?;
    let mut previous = cached.map(|b| b.stage).filter(|b| {
        b.pin.scope == pin.scope
            && b.pin.genesis_key == pin.genesis_key
            && b.pin.key_ref == pin.key_ref
            && manifest.packs.starts_with(&b.packs)
            && ((b.head == head && b.packs.len() == manifest.packs.len())
                || (b.head.precedes(head, log) && b.packs.len() < manifest.packs.len()))
    });
    if previous.as_ref().is_some_and(|b| b.head == head) {
        let cached = previous.take().expect("same authenticated publication");
        return records
            .prepare_unlocked(|| {
                cached.git.history.recheck(&roots, log.git_targets())?;
                let git = GitWorkspace::open_or_reuse(
                    cached.git.history,
                    cached.private.path(),
                    Some(cached.git.records),
                    git_chats,
                )?;
                Ok::<_, ReconstructionError>(Stage { git, pin, ..cached })
            })
            .await?
            .map_err(ExchangeError::Reconstruction);
    }
    loop {
        let start = previous.as_ref().map_or(0, |b| b.packs.len());
        let (packs, lease) = stage_git_packs(records, data, log, inventory, start)
            .await
            .map_err(download_error)?;
        // All ciphertext is now authenticated and local; no more reads need this lease.
        release(records, Some(lease)).await;
        let result = records
            .prepare_unlocked(|| {
                let (history, private, reusable) = match previous.take() {
                    Some(b) => {
                        let trees = b.git.history.owner_trees();
                        let Ok(history) = workspace::extend(
                            b.git.history,
                            packs,
                            &roots,
                            log.git_targets(),
                            PACK_LIMITS,
                        ) else {
                            return Ok(None);
                        };
                        let records = (history.owner_trees() == trees).then_some(b.git.records);
                        (history, b.private, records)
                    }
                    None => {
                        let private =
                            staging_dir(&std::env::temp_dir(), "situate-workspace-range-")?;
                        let history = workspace::stage_with_chats(
                            packs,
                            &roots,
                            log.git_targets(),
                            PACK_LIMITS,
                            private.path(),
                            local,
                        )?;
                        (history, private, None)
                    }
                };
                let git =
                    GitWorkspace::open_or_reuse(history, private.path(), reusable, git_chats)?;
                Ok::<_, ReconstructionError>(Some(Stage {
                    git,
                    private,
                    pin,
                    head,
                    packs: manifest.packs.clone(),
                }))
            })
            .await?
            .map_err(ExchangeError::Reconstruction)?;
        if let Some(stage) = result {
            return Ok(stage);
        }
    }
}
