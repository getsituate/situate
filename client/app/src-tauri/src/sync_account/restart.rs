use std::{io, path::Path};

use situate_core::{
    sync_mutation_journal::{MutationJournal, MutationKey, PendingMutation},
    sync_pin::{Pin, PinStore},
};
use situate_sync_protocol::{
    Id, LogPin, MAX_PUBLICATION_REQUEST_BYTES, ManagementCode, RecoveryLogPage, RecoveryLogRequest,
    RecoveryRecord, ReservationRejection, RestartAction, RestartBinding, RestartReceipt,
    RestartRequest, RestartTarget, RestartVerificationReply, RestartVerificationRequest, Scope,
    SignedEntry, UuidV4, VerificationDeadline, VerificationState, VerifiedLog,
};
use uuid::Uuid;

use super::records::{RecordError, Records};

#[derive(Debug)]
pub(crate) enum RestartError {
    InvalidIntent,
    PinChanged,
    Pending,
    NoPending,
    VerificationUnavailable,
    Unconfirmed,
    Rejected(ReservationRejection),
    Storage(io::Error),
    Transport(RecordError),
    Protocol(situate_sync_protocol::Error),
}

impl From<io::Error> for RestartError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<RecordError> for RestartError {
    fn from(error: RecordError) -> Self {
        Self::Transport(error)
    }
}

impl From<situate_sync_protocol::Error> for RestartError {
    fn from(error: situate_sync_protocol::Error) -> Self {
        Self::Protocol(error)
    }
}

pub(crate) struct Successor {
    pub(crate) copy: UuidV4,
    pub(crate) genesis_key: [u8; 32],
    pub(crate) genesis: SignedEntry,
    pub(crate) descriptor: RecoveryRecord,
    pub(crate) first: SignedEntry,
}

/// The supplied pin must come from the explicitly selected existing workspace's
/// durable local binding. The setup owner must reopen the originally staged
/// successor with its original keys; this coordinator cannot provision either.
pub(crate) struct PreparedRestart {
    source: Pin,
    actor: UuidV4,
    target: RestartTarget,
    successor: Successor,
}

impl PreparedRestart {
    pub(crate) fn new(
        source: Pin,
        cutover: Id,
        successor: Successor,
    ) -> Result<Self, RestartError> {
        let old_scope = Scope {
            service: source.scope.service,
            account: UuidV4::from_bytes(*source.scope.account.as_bytes())?,
            copy: UuidV4::from_bytes(*source.scope.copy.as_bytes())?,
        };
        let actor = UuidV4::from_bytes(*source.scope.device.as_bytes())?;
        let scope = Scope {
            copy: successor.copy,
            ..old_scope
        };
        let mut log = VerifiedLog::from_genesis(
            scope,
            successor.genesis_key,
            &successor.genesis,
            successor.descriptor,
        )?;
        if source.counter == 0
            || source.head_revision.is_none()
            || scope.copy == old_scope.copy
            || successor.genesis_key == source.genesis_key
            || log.creator().device != actor
            || log.restart()
                != Some(RestartBinding {
                    old_copy: old_scope.copy,
                    old_tip: source.entry_hash,
                    cutover_operation: cutover,
                })
        {
            return Err(RestartError::InvalidIntent);
        }
        log.replay_publication(&successor.first)?;
        let (1, first_entry_hash) = log.tip() else {
            return Err(RestartError::InvalidIntent);
        };
        Ok(Self {
            source,
            actor,
            target: RestartTarget {
                old_scope,
                cutover,
                successor: scope.copy,
                first_entry_hash,
            },
            successor,
        })
    }

    pub(crate) fn target(&self) -> RestartTarget {
        self.target
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn rebind_preview(&self) -> (Pin, &Successor) {
        (self.source, &self.successor)
    }

    fn scope(&self) -> Scope {
        Scope {
            copy: self.target.successor,
            ..self.target.old_scope
        }
    }

    fn cutover(&self, verification: Id) -> RestartRequest {
        RestartRequest::Cutover {
            scope: self.target.old_scope,
            operation: self.target.cutover,
            old_tip: self.source.entry_hash,
            successor: self.target.successor,
            verification,
            entry: Box::new(self.successor.first.clone()),
        }
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn matches_cutover(&self, pending: &PendingMutation) -> bool {
        self.journaled_cutover(pending).is_ok()
    }

    fn journaled_cutover(
        &self,
        pending: &PendingMutation,
    ) -> Result<(RestartRequest, Id), RestartError> {
        let request = RestartRequest::decode(pending.body())?;
        let RestartRequest::Cutover { verification, .. } = request else {
            return Err(RestartError::InvalidIntent);
        };
        if pending.key() != self.mutation_key()
            || pending.body() != self.cutover(verification).encode()
        {
            return Err(RestartError::InvalidIntent);
        }
        Ok((request, verification))
    }

    fn mutation_key(&self) -> MutationKey {
        let scope = self.source.scope;
        MutationKey {
            action: RestartAction::Cutover as u8,
            operation: self.target.cutover,
            service: scope.service,
            account: scope.account,
            copy: Some(scope.copy),
            device: scope.device,
        }
    }
}

pub(crate) struct VerifiedEmail {
    binding: Uuid,
    actor: UuidV4,
    target: RestartTarget,
    deadline: VerificationDeadline,
}

pub(crate) enum CutoverAttempt {
    ConfirmReplacement(Box<VerifiedEmail>),
    Lookup,
    RetryOriginal,
}

pub(crate) struct VerifiedRebind {
    source: Pin,
    cutover: Id,
    successor: VerifiedLog,
    checkpoint: LogPin,
}

impl VerifiedRebind {
    pub(crate) fn into_parts(self) -> (Pin, Id, VerifiedLog, LogPin) {
        (self.source, self.cutover, self.successor, self.checkpoint)
    }
}

/// Check the code for the exact issued transaction without consuming it.
/// The code lives only in this exchange, never in the journal or proof.
pub(crate) async fn verify_email(
    records: Records<'_>,
    data: &Path,
    prepared: &PreparedRestart,
    expected: Option<VerificationDeadline>,
    code: ManagementCode,
) -> Result<VerifiedEmail, RestartError> {
    let records = records
        .select_owner(prepared.target.old_scope, prepared.actor)
        .await?;
    if load_pending(&records, data, prepared.source)
        .await?
        .1
        .is_some()
    {
        return Err(RestartError::Pending);
    }
    let status = verification_status(&records, prepared).await?;
    let deadline = usable_deadline(status)
        .filter(|actual| expected.is_none_or(|expected| expected == *actual))
        .ok_or(RestartError::VerificationUnavailable)?;
    let request = RestartVerificationRequest::Verify {
        scope: prepared.target.old_scope,
        transaction: deadline.transaction,
        code,
    };
    if records.restart_verification(&request).await? != RestartVerificationReply::Checked {
        return Err(RestartError::Unconfirmed);
    }
    Ok(VerifiedEmail {
        binding: prepared.source.scope.binding,
        actor: prepared.actor,
        target: prepared.target,
        deadline,
    })
}

pub(crate) async fn cutover(
    records: Records<'_>,
    data: &Path,
    prepared: &PreparedRestart,
    attempt: CutoverAttempt,
) -> Result<VerifiedRebind, RestartError> {
    let target = prepared.target;
    let records = records
        .select_owner(target.old_scope, prepared.actor)
        .await?;
    let (journal, pending) = load_pending(&records, data, prepared.source).await?;
    let receipt = match attempt {
        CutoverAttempt::ConfirmReplacement(approval) => {
            if pending.is_some() {
                return Err(RestartError::Pending);
            }
            if approval.binding != prepared.source.scope.binding
                || approval.actor != prepared.actor
                || approval.target != target
            {
                return Err(RestartError::InvalidIntent);
            }
            require_verified(
                &records,
                prepared,
                approval.deadline.transaction,
                Some(approval.deadline),
            )
            .await?;
            let request = prepared.cutover(approval.deadline.transaction);
            let packet = request.encode();
            if packet.len() > MAX_PUBLICATION_REQUEST_BYTES {
                return Err(RestartError::InvalidIntent);
            }
            let pending = PendingMutation::new(
                prepared.source.scope.binding,
                prepared.mutation_key(),
                packet,
            )?;
            let pending = records
                .prepare_selected(move || {
                    journal.prepare(&pending)?;
                    Ok::<_, io::Error>(pending)
                })
                .await??;
            submit(&records, &request, pending).await?
        }
        CutoverAttempt::Lookup | CutoverAttempt::RetryOriginal => {
            let pending = pending.ok_or(RestartError::NoPending)?;
            let (request, verification) = prepared.journaled_cutover(&pending)?;
            let receipt = records
                .restart(&RestartRequest::ReadReceipt {
                    scope: target.old_scope,
                    action: RestartAction::Cutover,
                    operation: target.cutover,
                })
                .await?;
            match (attempt, receipt) {
                (CutoverAttempt::RetryOriginal, RestartReceipt::NotRecorded) => {
                    require_verified(&records, prepared, verification, None).await?;
                    submit(&records, &request, pending).await?
                }
                (CutoverAttempt::RetryOriginal, RestartReceipt::Rejected(_)) => {
                    // A lookup rejection does not establish a match to the original input.
                    submit(&records, &request, pending).await?
                }
                _ => receipt,
            }
        }
    };
    if receipt
        != (RestartReceipt::Committed {
            successor: target.successor,
            entry_hash: target.first_entry_hash,
        })
    {
        return Err(RestartError::Unconfirmed);
    }
    let page = records
        .read_recovery_log(
            RecoveryLogRequest::new(prepared.scope(), None, 2, None)?,
            None,
        )
        .await?;
    let successor = verify_successor(prepared, page)?;
    let source = prepared.source;
    let data = data.to_owned();
    records
        .prepare_selected(move || require_pin(&data, source))
        .await??;
    // Leave the original intent until the binding owner can commit a local handoff.
    Ok(VerifiedRebind {
        source,
        cutover: target.cutover,
        successor,
        checkpoint: LogPin {
            counter: 1,
            hash: target.first_entry_hash,
        },
    })
}

async fn submit(
    records: &Records<'_>,
    request: &RestartRequest,
    pending: PendingMutation,
) -> Result<RestartReceipt, RestartError> {
    match records
        .post_restart_packet(request, pending.body().to_vec())
        .await?
    {
        RestartReceipt::Rejected(reason) => Err(RestartError::Rejected(reason)),
        receipt => Ok(receipt),
    }
}

fn verify_successor(
    prepared: &PreparedRestart,
    page: RecoveryLogPage,
) -> Result<VerifiedLog, RestartError> {
    let [(genesis, Some(descriptor)), (first, None)] = page.entries.as_slice() else {
        return Err(RestartError::Unconfirmed);
    };
    if genesis != &prepared.successor.genesis
        || descriptor != &prepared.successor.descriptor
        || first != &prepared.successor.first
    {
        return Err(RestartError::Unconfirmed);
    }
    let mut verified = VerifiedLog::from_genesis(
        prepared.scope(),
        prepared.successor.genesis_key,
        genesis,
        *descriptor,
    )?;
    verified.replay_publication(first)?;
    // This proves the original first checkpoint, not the advertised latest tip.
    if verified.tip() != (1, prepared.target.first_entry_hash) {
        return Err(RestartError::Unconfirmed);
    }
    Ok(verified)
}

pub(crate) fn usable_deadline(status: RestartVerificationReply) -> Option<VerificationDeadline> {
    match status {
        RestartVerificationReply::Recorded {
            deadline,
            state: VerificationState::Pending | VerificationState::Verified,
        } => Some(deadline),
        _ => None,
    }
}

pub(crate) async fn verification_status(
    records: &Records<'_>,
    prepared: &PreparedRestart,
) -> Result<RestartVerificationReply, RestartError> {
    Ok(records
        .restart_verification(&RestartVerificationRequest::Status(prepared.target))
        .await?)
}

async fn require_verified(
    records: &Records<'_>,
    prepared: &PreparedRestart,
    transaction: Id,
    original: Option<VerificationDeadline>,
) -> Result<(), RestartError> {
    match verification_status(records, prepared).await? {
        RestartVerificationReply::Recorded {
            deadline,
            state: VerificationState::Verified,
        } if deadline.transaction == transaction
            && original.is_none_or(|value| value == deadline) =>
        {
            Ok(())
        }
        _ => Err(RestartError::VerificationUnavailable),
    }
}

async fn load_pending(
    records: &Records<'_>,
    data: &Path,
    source: Pin,
) -> Result<(MutationJournal, Option<PendingMutation>), RestartError> {
    let data = data.to_owned();
    records
        .prepare_selected(move || {
            require_pin(&data, source)?;
            let journal = MutationJournal::open(&data, source.scope.binding)?;
            let pending = journal.pending()?;
            Ok((journal, pending))
        })
        .await?
}

fn require_pin(data: &Path, source: Pin) -> Result<(), RestartError> {
    if PinStore::open(data, source.scope)?.load()? != source {
        return Err(RestartError::PinChanged);
    }
    Ok(())
}
