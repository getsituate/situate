use situate_sync_protocol::{GenesisRequest, GenesisSubmission, RestartBinding};
use uuid::Builder;

use super::*;
use crate::sync_account::restart::{PreparedRestart, RestartError, Successor};

/// These pending records describe a first head for cutover, not an ordinary
/// publication that the exchange for the successor may dispatch.
pub(in crate::sync_account) struct RestartStage {
    journal: MutationJournal,
    staged: PinScope,
    binding: uuid::Uuid,
    source: Pin,
    cutover: Id,
}

impl RestartStage {
    pub(in crate::sync_account) fn open(
        data: &Path,
        source: Pin,
        staged: PinScope,
        cutover: Id,
    ) -> Result<Self, PublicationError> {
        if source.scope.binding == staged.binding
            || source.scope.copy == staged.copy
            || cutover == [0; 32]
            || staged
                != (PinScope {
                    binding: staged.binding,
                    copy: staged.copy,
                    ..source.scope
                })
        {
            return Err(PublicationError::InvalidIntent);
        }
        let id = Sha256::new()
            .chain_update(b"situate-restart-stage-v1")
            .chain_update(source.scope.binding.as_bytes())
            .chain_update(staged.binding.as_bytes())
            .chain_update(cutover)
            .finalize();
        let binding =
            Builder::from_random_bytes(id[..16].try_into().expect("SHA-256 prefix")).into_uuid();
        Ok(Self {
            journal: MutationJournal::open(data, binding)?,
            staged,
            binding,
            source,
            cutover,
        })
    }

    pub(in crate::sync_account) fn record_genesis(
        &self,
        submission: GenesisSubmission<'_>,
    ) -> Result<(), PublicationError> {
        self.genesis_log(&submission)?;
        let key = MutationKey {
            action: 0,
            ..mutation_key(self.staged, submission.entry().body().operation)
        };
        let packet = GenesisRequest::Submit(Box::new(submission)).encode();
        let pending = PendingMutation::new(self.binding, key, packet)?;
        self.journal.record_creator_provisioning(&pending)?;
        Ok(())
    }

    pub(in crate::sync_account) fn has_capture(&self) -> Result<bool, PublicationError> {
        Ok(self.journal.pending()?.is_some())
    }

    pub(in crate::sync_account) fn genesis_packet(&self) -> Result<Vec<u8>, PublicationError> {
        let pending = self
            .journal
            .creator_provisioning()?
            .ok_or(PublicationError::NoPending)?;
        let submission = self.genesis_submission(&pending)?;
        self.genesis_log(&submission)?;
        Ok(pending.body().to_vec())
    }

    pub(in crate::sync_account) fn record_capture(
        &self,
        saved: Pin,
        operation: Id,
        prepared: PreparedRevision,
        signing: &Ed25519KeyPair,
    ) -> Result<(), PublicationError> {
        if saved.scope != self.staged {
            return Err(PublicationError::PinMismatch);
        }
        let pending = self
            .journal
            .creator_provisioning()?
            .ok_or(PublicationError::NoPending)?;
        let submission = self.genesis_submission(&pending)?;
        let predecessor = self.genesis_log(&submission)?;
        let (scope, device) = scope_for(self.staged)?;
        let (entry, prepared, _) = sign_publication(
            NewPublication {
                operation,
                predecessor,
                prepared,
                signing,
            },
            saved,
            scope,
            device,
        )?;
        let request = PublicationRequest::publish(scope, entry)?;
        let pending = PendingMutation::new(
            self.binding,
            mutation_key(self.staged, operation),
            request.encode(),
        )?;
        self.journal
            .prepare_publication(&pending, |file| write_units(file, prepared))?;
        Ok(())
    }

    pub(in crate::sync_account) fn reopen(&self) -> Result<PreparedRestart, RestartError> {
        self.load().map(|(prepared, _, _)| prepared)
    }

    pub(in crate::sync_account) async fn check_uploaded(
        &self,
        records: &Records<'_>,
    ) -> Result<(), RestartError> {
        let (_, pending, log) = self.load()?;
        let request = PublicationRequest::decode(pending.body())?;
        let Some(Transition::Publication { head, .. }) =
            request.entry().map(|entry| &entry.body().transition)
        else {
            return Err(RestartError::InvalidIntent);
        };
        for reference in unit_refs(head) {
            if records
                .inspect_staged_unit(*log.scope(), reference.id)
                .await?
                != reference
            {
                return Err(RestartError::Unconfirmed);
            }
        }
        Ok(())
    }

    pub(in crate::sync_account) async fn upload(
        &self,
        records: &Records<'_>,
        still_authorized: &impl Fn() -> bool,
    ) -> Result<PreparedRestart, RestartError> {
        let (prepared, pending, genesis) = self.load()?;
        let (scope, _) = scope_for(self.staged).map_err(invalid_intent)?;
        let request = PublicationRequest::decode(pending.body())?;
        let Some(Transition::Publication { head, .. }) =
            request.entry().map(|entry| &entry.body().transition)
        else {
            return Err(RestartError::InvalidIntent);
        };
        let mut file = self.journal.open_publication_spool(&pending)?;
        let units =
            validate_spool(&mut file, head, genesis.record().epoch).map_err(invalid_intent)?;
        if units.len() != head.payload().len() + 1 {
            return Err(RestartError::InvalidIntent);
        }
        stage_units(
            records,
            file,
            scope,
            genesis.record().epoch,
            (head, units),
            still_authorized,
            |_, _| {},
        )
        .await
        .map_err(stage_error)?;
        Ok(prepared)
    }

    fn load(&self) -> Result<(PreparedRestart, PendingMutation, VerifiedLog), RestartError> {
        let genesis = self
            .journal
            .creator_provisioning()?
            .ok_or(RestartError::NoPending)?;
        let submission = self.genesis_submission(&genesis).map_err(invalid_intent)?;
        let log = self.genesis_log(&submission).map_err(invalid_intent)?;
        let pending = self.journal.pending()?.ok_or(RestartError::NoPending)?;
        let request = PublicationRequest::decode(pending.body())?;
        let first = request.entry().ok_or(RestartError::InvalidIntent)?;
        let scope = *log.scope();
        if request.scope() != scope
            || pending.key() != mutation_key(self.staged, first.body().operation)
            || request.encode() != pending.body()
        {
            return Err(RestartError::InvalidIntent);
        }
        let restart = PreparedRestart::new(
            self.source,
            self.cutover,
            Successor {
                copy: scope.copy,
                genesis_key: log.creator().signing_key,
                genesis: submission.entry().clone(),
                descriptor: *log.record(),
                first: first.clone(),
            },
        )?;
        Ok((restart, pending, log))
    }

    fn genesis_submission<'a>(
        &self,
        pending: &'a PendingMutation,
    ) -> Result<GenesisSubmission<'a>, PublicationError> {
        let request = GenesisRequest::decode(pending.body())?;
        let GenesisRequest::Submit(ref submission) = request else {
            return Err(PublicationError::InvalidIntent);
        };
        let key = MutationKey {
            action: 0,
            ..mutation_key(self.staged, submission.entry().body().operation)
        };
        if pending.key() != key || request.encode() != pending.body() {
            return Err(PublicationError::InvalidIntent);
        }
        let GenesisRequest::Submit(submission) = request else {
            unreachable!()
        };
        Ok(*submission)
    }

    fn genesis_log(
        &self,
        submission: &GenesisSubmission<'_>,
    ) -> Result<VerifiedLog, PublicationError> {
        let (scope, actor) = scope_for(self.staged)?;
        let Transition::Genesis { creator, .. } = submission.entry().body().transition else {
            return Err(PublicationError::InvalidIntent);
        };
        if submission.scope() != scope
            || actor != creator.device
            || creator.signing_key == self.source.genesis_key
        {
            return Err(PublicationError::InvalidIntent);
        }
        submission.attachment().verify_ciphertext(&scope)?;
        let log = VerifiedLog::from_genesis(
            scope,
            creator.signing_key,
            submission.entry(),
            submission.attachment().record,
        )?;
        if log.restart()
            != Some(RestartBinding {
                old_copy: UuidV4::from_bytes(*self.source.scope.copy.as_bytes())?,
                old_tip: self.source.entry_hash,
                cutover_operation: self.cutover,
            })
        {
            return Err(PublicationError::InvalidIntent);
        }
        Ok(log)
    }
}

#[cfg(test)]
mod tests;

fn invalid_intent(_: PublicationError) -> RestartError {
    RestartError::InvalidIntent
}

fn stage_error(error: PublicationError) -> RestartError {
    match error {
        PublicationError::Storage(error) => RestartError::Storage(error),
        PublicationError::Transport(error) => RestartError::Transport(error),
        PublicationError::Protocol(error) => RestartError::Protocol(error),
        PublicationError::Unconfirmed => RestartError::Unconfirmed,
        _ => RestartError::InvalidIntent,
    }
}
