use super::*;
use crate::sync_account::portable::MAX_STAGED_BYTES;
use crate::sync_account::upload::WorkspaceRecords;
use situate_core::sync_git_snapshot::workspace::{self, WorkspaceHistory};
use situate_sync_protocol::manifest::Manifest;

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
        Self::open_or_reuse(history, staging, None, false)
    }

    pub(in crate::sync_account) fn open_or_reuse(
        history: WorkspaceHistory,
        staging: &Path,
        same_trees: Option<WorkspaceRecords>,
        git_chats: bool,
    ) -> Result<Self, ReconstructionError> {
        history.files().validate_checkout_paths()?;
        let records = match same_trees {
            Some(records)
                if git_chats
                    && records.conversations.file.is_none()
                    && records.conversations.digest
                        == history.chat_fingerprint(MAX_STAGED_BYTES)? =>
            {
                records
            }
            Some(records)
                if !git_chats
                    && records
                        .conversations
                        .verify_into(std::io::sink())
                        .unwrap_or(false) =>
            {
                records
            }
            _ => WorkspaceRecords::from_git(&history, staging, git_chats)?,
        };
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
        let conversations = if self.records.conversations.file.is_none() {
            let full = WorkspaceRecords::from_git(&self.history, root, false)?;
            full.conversations.stage(root)?
        } else {
            self.records.conversations.stage(root)?
        };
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
