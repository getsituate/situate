use super::*;
#[cfg(any(target_vendor = "apple", windows))]
use crate::sync_account::portable::MAX_STAGED_BYTES;
use crate::sync_account::upload::WorkspaceRecords;
use situate_core::sync_git_snapshot::workspace;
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
    pub history: workspace::WorkspaceHistory,
    pub records: WorkspaceRecords,
}

#[cfg(any(target_vendor = "apple", windows))]
impl GitWorkspace {
    pub(in crate::sync_account) fn open(
        history: workspace::WorkspaceHistory,
        same_trees: Option<WorkspaceRecords>,
    ) -> Result<Self, ReconstructionError> {
        history.files().validate_checkout_paths()?;
        let records = match same_trees {
            Some(records)
                if records.conversations.digest
                    == history.chat_fingerprint(MAX_STAGED_BYTES)? =>
            {
                records
            }
            _ => WorkspaceRecords::from_git(&history)?,
        };
        Ok(Self { history, records })
    }

    pub(in crate::sync_account) fn integrated(&self, head: ExactHead) -> Integrated {
        Integrated {
            head,
            domains: fingerprint::records(&self.records, self.history.files().roots()),
        }
    }

    pub(in crate::sync_account) fn stage_conversations(
        &self,
        root: &Path,
    ) -> Result<StagedConversations, ReconstructionError> {
        use std::io::Seek;
        let mut stream = tempfile::tempfile_in(root)?;
        self.history.write_chats(&mut stream, MAX_STAGED_BYTES)?;
        stream.rewind()?;
        Ok(
            situate_core::sync_portable_conversations::reconstruct_stream(
                stream,
                root,
                MAX_STAGED_BYTES,
            )?,
        )
    }

    fn detach(
        self,
        recipient: &str,
        pin: Pin,
        head: ExactHead,
        reservation: WorkspaceReservation,
    ) -> Result<DetachedWorkspace, ReconstructionError> {
        let root = reservation.path();
        let integrated = self.integrated(head);
        let header = stage_header(&self.records.header, root, recipient)?;
        let conversations = self.stage_conversations(root)?;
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
            git: self,
            conversations,
            plugins,
            drafts,
            reservation,
            pin,
            integrated,
        })
    }
}

#[cfg(any(target_vendor = "apple", windows))]
pub(super) fn restore(
    revision: StagedRevision,
    app_data: &Path,
    recipient: &str,
) -> Result<DetachedWorkspace, ReconstructionError> {
    if revision.head.git_target() != revision.manifest.active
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
    let git = GitWorkspace::open(history, None)?;
    let head = ExactHead::new(revision.pin.epoch.get(), &revision.head);
    git.detach(recipient, revision.pin, head, reservation)
}
