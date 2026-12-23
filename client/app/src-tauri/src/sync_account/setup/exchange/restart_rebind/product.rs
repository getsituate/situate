use ring::rand::SystemRandom;
use situate_core::sync_mutation_journal::{
    MutationJournal, MutationKey, PendingMutation, Resolution,
};
use situate_sync_protocol::{
    GenesisAttachment, GenesisReceipt, GenesisRequest, GenesisSubmission, ManagementCode,
    RestartAction, RestartBinding, RestartReceipt, RestartRequest, RestartVerificationReply,
    RestartVerificationRequest,
};

use super::*;
use crate::sync_account::{
    records::RecordError,
    restart::VerifiedEmail,
    restart_ipc::{Reply, Request},
    setup::{GenesisMaterial, create_genesis, random_key},
    upload::publication::restart::RestartStage,
};

#[derive(Default)]
pub(crate) struct Session {
    preview: Option<Preview>,
    draft: Option<Draft>,
    approval: Option<(Uuid, VerifiedEmail)>,
}

struct Preview {
    id: Uuid,
    source: Pin,
    session_identity: usize,
}

struct Draft {
    source: Pin,
    cutover: Id,
    successor: UuidV4,
    confirmation: Uuid,
    material: GenesisMaterial,
}

struct Selected {
    cutover: Id,
    successor: UuidV4,
    scope: Scope,
    pin_scope: PinScope,
    stage: RestartStage,
}

impl RestartSource<'_> {
    pub(crate) fn data(&self) -> &Path {
        self.binding.data()
    }

    pub(crate) async fn drive<'a>(
        &self,
        records: impl Fn() -> Result<Records<'a>, String>,
        session: &mut Session,
        request: Request,
    ) -> Result<Reply, RebindError> {
        let lease = std::sync::Arc::new(self.binding.dispatch_lease()?);
        if matches!(request, Request::Preview) {
            self.with_live(|| Ok(()))?;
            let id = Uuid::new_v4();
            session.preview = Some(Preview {
                id,
                source: self.source,
                session_identity: self.session.authorization.identity(),
            });
            return Ok(Reply::Preview {
                #[cfg(target_os = "ios")]
                folder: self.session.authorization.file_context().0.display,
                #[cfg(not(target_os = "ios"))]
                folder: self.binding.workspace_path().to_string_lossy().into_owned(),
                copy: self.source.scope.copy,
                preview: id,
            });
        }
        if matches!(request, Request::CancelPreview) {
            *session = Session::default();
            let pending =
                MutationJournal::open(self.data(), self.source.scope.binding)?.pending()?;
            return Ok(
                if pending.is_some_and(|packet| packet.key().action == RestartAction::Cutover as u8)
                {
                    Reply::CutoverUnconfirmed
                } else {
                    Reply::Cancelled
                },
            );
        }
        if let Request::Prepare { preview, .. } = &request
            && !session.preview.as_ref().is_some_and(|shown| {
                shown.id == *preview
                    && shown.source == self.source
                    && shown.session_identity == self.session.authorization.identity()
            })
        {
            return Err(RestartError::InvalidIntent.into());
        }
        let check = || self.current();
        let owner = || {
            records()
                .map(|records| records.with_binding_lease(lease.clone()))
                .map_err(|_| RestartError::VerificationUnavailable)
        };
        let old_scope = self.binding.scope();
        let actor = self.binding.actor();
        let data = self.data();
        let open = || MutationJournal::open(data, self.source.scope.binding);
        let reserve = self.reserve_journal()?;
        let pending = open()?.pending()?;
        let (selected, saved_reserve) = if let Some(pending) = pending.as_ref() {
            let RestartRequest::Cutover {
                scope,
                operation,
                old_tip,
                successor,
                ..
            } = RestartRequest::decode(pending.body()).map_err(RestartError::from)?
            else {
                return Err(RestartError::Pending.into());
            };
            if scope != old_scope
                || old_tip != self.source.entry_hash
                || pending.key() != self.mutation(RestartAction::Cutover, operation)
            {
                return Err(RestartError::InvalidIntent.into());
            }
            let saved = reserve.pending()?;
            if let Some(saved) = &saved
                && !matches!(self.reservation_request(saved)?, RestartRequest::Reserve { cutover, .. } if cutover == operation)
            {
                return Err(RestartError::InvalidIntent.into());
            }
            (self.selected(operation, successor)?, saved)
        } else {
            let admitted = owner()?
                .with_dispatch_check(&check)?
                .select_owner(old_scope, actor)
                .await?;
            let (cutover, successor, saved) = self
                .reserve(
                    &admitted,
                    &reserve,
                    matches!(request, Request::Prepare { .. }),
                )
                .await?;
            (self.selected(cutover, successor)?, Some(saved))
        };
        let selected_scope = selected.scope;
        let pins = PinStore::open(data, selected.pin_scope)?;
        let chosen = Uuid::from_bytes(*selected.successor.as_bytes());
        let reply = match request {
            Request::Prepare { .. } if pending.is_some() => Reply::CutoverUnconfirmed,
            Request::Prepare { .. } => {
                match selected.stage.genesis_packet() {
                    Ok(_) => return Ok(Reply::ResumeUpload { successor: chosen }),
                    Err(crate::sync_account::upload::publication::PublicationError::NoPending) => {}
                    Err(_) => return Err(RestartError::InvalidIntent.into()),
                }
                if session.draft.is_some() {
                    return Err(RestartError::Pending.into());
                }
                let _admitted = owner()?
                    .with_dispatch_check(&check)?
                    .select_owner(old_scope, actor)
                    .await?;
                let keys =
                    RecipientKeys::load(&recipient_keys::VAULT, selected_scope, actor, true)?;
                let operation = new_id()?;
                let (recovery, material) = create_genesis(
                    selected_scope,
                    actor,
                    operation,
                    &keys.signing,
                    &keys.hpke,
                    Some(RestartBinding {
                        old_copy: old_scope.copy,
                        old_tip: self.source.entry_hash,
                        cutover_operation: selected.cutover,
                    }),
                )
                .map_err(RestartError::from)?;
                let confirmation = Uuid::new_v4();
                session.draft = Some(Draft {
                    source: self.source,
                    cutover: selected.cutover,
                    successor: selected.successor,
                    confirmation,
                    material,
                });
                Reply::RecoveryKey {
                    successor: chosen,
                    confirmation,
                    key: recovery.for_export(),
                }
            }
            Request::ConfirmSaved { confirmation, .. } if pending.is_none() => {
                let draft = session
                    .draft
                    .as_ref()
                    .filter(|draft| {
                        draft.confirmation == confirmation
                            && draft.source == self.source
                            && draft.cutover == selected.cutover
                            && draft.successor == selected.successor
                    })
                    .ok_or(RestartError::InvalidIntent)?;
                let admitted = owner()?
                    .with_dispatch_check(&check)?
                    .select_owner(old_scope, actor)
                    .await?;
                let submission = GenesisSubmission::new(
                    selected_scope,
                    draft.material.genesis.clone(),
                    GenesisAttachment {
                        record: draft.material.envelope.record,
                        ciphertext: &draft.material.envelope.ciphertext,
                    },
                )
                .map_err(RestartError::from)?;
                if !check() {
                    return Err(RebindError::Closed);
                }
                let saved =
                    persist_confirmed(&selected, &pins, &submission, &draft.material.content_key)?;
                session.draft = None;
                self.prepare_upload(&admitted, &selected, saved, &check)
                    .await?;
                Reply::ReadyForCode { successor: chosen }
            }
            Request::Resume { .. } if pending.is_none() => {
                let admitted = owner()?
                    .with_dispatch_check(&check)?
                    .select_owner(old_scope, actor)
                    .await?;
                self.prepare_upload(&admitted, &selected, pins.load()?, &check)
                    .await?;
                Reply::ReadyForCode { successor: chosen }
            }
            Request::SendCode { .. } if pending.is_none() => {
                let admitted = owner()?
                    .with_dispatch_check(&check)?
                    .select_owner(old_scope, actor)
                    .await?;
                let prepared = selected.stage.reopen()?;
                let _install = self.check_handoff(&prepared)?;
                let target = prepared.target();
                let pending_cutover = open()?.pending()?;
                if pending_cutover.is_some() {
                    return Ok(Reply::CutoverUnconfirmed);
                }
                let mut status = restart::verification_status(&admitted, &prepared).await?;
                if matches!(status, RestartVerificationReply::NotRecorded) {
                    selected.stage.check_uploaded(&admitted).await?;
                    admitted
                        .restart_verification(&RestartVerificationRequest::Start(target))
                        .await?;
                    status = restart::verification_status(&admitted, &prepared).await?;
                }
                if restart::usable_deadline(status).is_none() {
                    return Ok(Reply::CutoverUnconfirmed);
                }
                Reply::CodeRequested { successor: chosen }
            }
            Request::VerifyCode { code, .. } if pending.is_none() => {
                let prepared = selected.stage.reopen()?;
                let _install = self.check_handoff(&prepared)?;
                session.approval = None;
                let code = zeroize::Zeroizing::new(code);
                let code = ManagementCode::from_bytes(
                    code.as_bytes()
                        .try_into()
                        .map_err(|_| RestartError::InvalidIntent)?,
                )
                .map_err(RestartError::from)?;
                let approval = restart::verify_email(
                    owner()?.with_dispatch_check(&check)?,
                    data,
                    &prepared,
                    None,
                    code,
                )
                .await?;
                let confirmation = Uuid::new_v4();
                session.approval = Some((confirmation, approval));
                Reply::ReadyToReplace {
                    successor: chosen,
                    confirmation,
                }
            }
            Request::ConfirmReplacement { confirmation, .. } if pending.is_none() => {
                if !session
                    .approval
                    .as_ref()
                    .is_some_and(|(id, _)| *id == confirmation)
                {
                    return Err(RestartError::InvalidIntent.into());
                }
                let (_, approval) = session.approval.take().ok_or(RestartError::InvalidIntent)?;
                let prepared = selected.stage.reopen()?;
                self.finish(
                    owner()?,
                    &prepared,
                    CutoverAttempt::ConfirmReplacement(Box::new(approval)),
                    reserve,
                    saved_reserve,
                )
                .await?
            }
            Request::Resume { .. } | Request::RetryOriginal { .. } if pending.is_some() => {
                let prepared = selected.stage.reopen()?;
                let attempt = if matches!(request, Request::RetryOriginal { .. }) {
                    CutoverAttempt::RetryOriginal
                } else {
                    CutoverAttempt::Lookup
                };
                self.finish(owner()?, &prepared, attempt, reserve, saved_reserve)
                    .await?
            }
            _ => return Err(RestartError::InvalidIntent.into()),
        };
        Ok(reply)
    }

    async fn finish(
        &self,
        records: Records<'_>,
        prepared: &PreparedRestart,
        attempt: CutoverAttempt,
        reserve: MutationJournal,
        saved_reserve: Option<PendingMutation>,
    ) -> Result<Reply, RebindError> {
        match self.cutover(records, prepared, attempt).await {
            Ok(()) => Ok(Reply::Rebound {
                successor: Uuid::from_bytes(*prepared.target().successor.as_bytes()),
            }),
            Err(RebindError::Cutover(RestartError::Rejected(_))) => {
                // Only an authenticated response to the exact submitted body is terminal.
                let _lease = Store::acquire(self.data(), self.source.scope)?;
                self.with_live(|| {
                    let journal = MutationJournal::open(self.data(), self.source.scope.binding)?;
                    resolve_rejection(prepared, &journal, &reserve, saved_reserve.as_ref())
                })?;
                Ok(Reply::OriginalRetained)
            }
            Err(_) => Ok(Reply::CutoverUnconfirmed),
        }
    }

    async fn prepare_upload(
        &self,
        records: &Records<'_>,
        selected: &Selected,
        saved: Pin,
        check: &impl Fn() -> bool,
    ) -> Result<(), RebindError> {
        let packet = selected
            .stage
            .genesis_packet()
            .map_err(|_| RestartError::InvalidIntent)?;
        let GenesisRequest::Submit(submission) =
            GenesisRequest::decode(&packet).map_err(RestartError::from)?
        else {
            return Err(RestartError::InvalidIntent.into());
        };
        let scope = selected.scope;
        let operation = submission.entry().body().operation;
        let expected = submission.entry().hash(&scope);
        if saved.scope != selected.pin_scope || saved.counter != 0 || saved.entry_hash != expected {
            return Err(RestartError::InvalidIntent.into());
        }
        let receipt = records.read_genesis_receipt(scope, operation).await?;
        let receipt = if matches!(receipt, GenesisReceipt::NotRecorded) {
            records.submit_restart_genesis(*submission).await?
        } else {
            receipt
        };
        if receipt
            != (GenesisReceipt::Committed {
                entry_hash: expected,
            })
        {
            return Err(RestartError::Unconfirmed.into());
        }
        if !selected
            .stage
            .has_capture()
            .map_err(|_| RestartError::InvalidIntent)?
        {
            let keys =
                RecipientKeys::load(&recipient_keys::VAULT, scope, self.binding.actor(), false)?;
            self.capture_into(
                selected.cutover,
                selected.successor,
                new_id()?,
                || {
                    selected
                        .stage
                        .has_capture()
                        .map(|has| !has)
                        .map_err(|_| invalid())
                },
                |prepared| {
                    selected
                        .stage
                        .record_capture(saved, new_id()?, prepared, &keys.signing)
                        .map_err(|_| invalid())
                },
            )?;
        }
        let prepared = selected.stage.reopen()?;
        let _install = self.check_handoff(&prepared)?;
        selected.stage.upload(records, check).await?;
        Ok(())
    }

    fn check_handoff(&self, prepared: &PreparedRestart) -> io::Result<Install<'_>> {
        Install::prepare(
            &self.binding,
            self.source,
            prepared,
            &KEY_VAULT,
            &recipient_keys::VAULT,
        )
    }

    fn current(&self) -> bool {
        self.with_live(|| {
            if PinStore::open(self.data(), self.source.scope)?.load()? != self.source {
                return Err(invalid());
            }
            Ok(())
        })
        .is_ok()
    }

    fn selected(&self, cutover: Id, successor: UuidV4) -> Result<Selected, RebindError> {
        let pin_scope = self.successor_pin_scope(cutover, successor)?;
        let scope = Scope {
            copy: successor,
            ..self.binding.scope()
        };
        let stage = RestartStage::open(self.data(), self.source, pin_scope, cutover)
            .map_err(|_| RestartError::InvalidIntent)?;
        Ok(Selected {
            cutover,
            successor,
            scope,
            pin_scope,
            stage,
        })
    }

    fn reserve_journal(&self) -> io::Result<MutationJournal> {
        MutationJournal::open(self.data(), reservation_binding(self.source.scope.binding))
    }

    fn mutation(&self, action: RestartAction, operation: Id) -> MutationKey {
        let source = self.source.scope;
        MutationKey {
            action: action as u8,
            operation,
            service: source.service,
            account: source.account,
            copy: Some(source.copy),
            device: source.device,
        }
    }

    async fn reserve(
        &self,
        records: &Records<'_>,
        journal: &MutationJournal,
        begin: bool,
    ) -> Result<(Id, UuidV4, PendingMutation), RebindError> {
        let scope = self.binding.scope();
        let (pending, first) = match journal.pending()? {
            Some(pending) => (pending, false),
            None if begin => {
                let operation = new_id()?;
                let request = RestartRequest::Reserve {
                    scope,
                    operation,
                    old_tip: self.source.entry_hash,
                    cutover: new_id()?,
                };
                let binding = reservation_binding(self.source.scope.binding);
                let pending = PendingMutation::new(
                    binding,
                    self.mutation(RestartAction::Reserve, operation),
                    request.encode(),
                )?;
                self.with_live(|| journal.prepare(&pending))?;
                (pending, true)
            }
            None => return Err(RestartError::NoPending.into()),
        };
        let request = self.reservation_request(&pending)?;
        let RestartRequest::Reserve {
            operation, cutover, ..
        } = request
        else {
            return Err(RestartError::InvalidIntent.into());
        };
        let receipt = if first {
            RestartReceipt::NotRecorded
        } else {
            records
                .restart(&RestartRequest::ReadReceipt {
                    scope,
                    action: RestartAction::Reserve,
                    operation,
                })
                .await?
        };
        let receipt = match receipt {
            RestartReceipt::NotRecorded | RestartReceipt::Rejected(_) if begin => {
                let exact = records
                    .post_restart_packet(&request, pending.body().to_vec())
                    .await?;
                if matches!(exact, RestartReceipt::Rejected(_)) {
                    self.with_live(|| {
                        journal.resolve(&pending, Resolution::AuthorizedTerminalRejection)
                    })?;
                }
                exact
            }
            other => other,
        };
        let RestartReceipt::Reserved { successor, .. } = receipt else {
            return Err(RestartError::Unconfirmed.into());
        };
        Ok((cutover, successor, pending))
    }

    fn reservation_request(
        &self,
        pending: &PendingMutation,
    ) -> Result<RestartRequest, RestartError> {
        let request = RestartRequest::decode(pending.body())?;
        if !matches!(request, RestartRequest::Reserve { scope, old_tip, operation, .. }
            if scope == self.binding.scope() && old_tip == self.source.entry_hash
                && pending.key() == self.mutation(RestartAction::Reserve, operation))
            || request.encode() != pending.body()
        {
            return Err(RestartError::InvalidIntent);
        }
        Ok(request)
    }
}

pub(super) fn resolve_rejection(
    prepared: &PreparedRestart,
    journal: &MutationJournal,
    reserve: &MutationJournal,
    saved_reserve: Option<&PendingMutation>,
) -> io::Result<()> {
    let pending = journal.pending()?.ok_or_else(invalid)?;
    if !prepared.matches_cutover(&pending) {
        return Err(invalid());
    }
    // Keep the cutover request available to resume if the reservation clear is interrupted.
    if let Some(saved) = saved_reserve {
        reserve.resolve(saved, Resolution::AuthorizedTerminalRejection)?;
    }
    journal.resolve(&pending, Resolution::AuthorizedTerminalRejection)
}

fn reservation_binding(binding: Uuid) -> Uuid {
    let digest = Sha256::new()
        .chain_update(b"situate-restart-reservation-v1")
        .chain_update(binding.as_bytes())
        .finalize();
    Builder::from_random_bytes(digest[..16].try_into().expect("SHA-256 prefix")).into_uuid()
}

fn persist_confirmed(
    selected: &Selected,
    pins: &PinStore,
    submission: &GenesisSubmission<'_>,
    content_key: &[u8; 32],
) -> Result<Pin, RebindError> {
    let Transition::Genesis { creator, .. } = submission.entry().body().transition else {
        return Err(RestartError::InvalidIntent.into());
    };
    selected
        .stage
        .record_genesis(submission.clone())
        .map_err(|_| RestartError::InvalidIntent)?;
    let checkpoint = Pin {
        scope: selected.pin_scope,
        genesis_key: creator.signing_key,
        counter: 0,
        entry_hash: submission.entry().hash(&selected.scope),
        epoch: submission.attachment().record.epoch,
        recovery_generation: submission.attachment().record.generation,
        head_revision: None,
        key_ref: None,
    };
    let pinned = match pins.load() {
        Ok(saved)
            if (Pin {
                key_ref: None,
                ..saved
            }) == checkpoint =>
        {
            saved
        }
        Ok(_) => return Err(RestartError::InvalidIntent.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            crate::sync_account::recovery::key_handoff::secure(
                &KEY_VAULT,
                selected.cutover,
                checkpoint,
                content_key,
            )?
            .initialize(pins)?;
            pins.load()?
        }
        Err(error) => return Err(error.into()),
    };
    Ok(pinned)
}

fn new_id() -> io::Result<Id> {
    random_key(&SystemRandom::new())
        .map(|value| *value)
        .map_err(io::Error::other)
}

impl From<RestartError> for RebindError {
    fn from(error: RestartError) -> Self {
        Self::Cutover(error)
    }
}

impl From<RecordError> for RebindError {
    fn from(error: RecordError) -> Self {
        RestartError::from(error).into()
    }
}
