use std::path::{Path, PathBuf};
use std::sync::Arc;

use ring::signature::{Ed25519KeyPair, KeyPair as _};
use situate_core::{
    sync_mutation_journal::{MutationJournal, MutationKey, PendingMutation, Resolution},
    sync_pin::{Pin, PinStore},
};
use situate_sync_protocol::{
    EntryReceipt, Id, PendingRecoveryReplacement, RecoveryReplacementRequest, ReservationRejection,
};

use super::{
    client::Vault,
    records::Records,
    recovery::{RecoveryError, RecoveryTarget, load_verified_member, pin_for_log, verify_log},
};

const ACTION: u8 = 3;

#[must_use]
pub(super) struct ReplacementConsent {
    data: PathBuf,
    target: RecoveryTarget,
    pin: Pin,
    preview: PendingRecoveryReplacement,
}

#[derive(Clone, Copy)]
pub(super) enum Resume {
    Lookup,
    Retry,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Outcome {
    Committed,
    RejectedStale,
    Unconfirmed,
}

/// The caller supplies the signing identity of the selected local binding.
pub(super) async fn prepare(
    records: Records<'_>,
    key_vault: Arc<dyn Vault>,
    data: &Path,
    target: RecoveryTarget,
    signing: &Ed25519KeyPair,
) -> Result<ReplacementConsent, RecoveryError> {
    let records = select_returning(records, target).await?;
    let (log, opened, pin) = load_verified_member(&records, key_vault, data, target).await?;
    if !log
        .device(target.device)
        .is_some_and(|device| device.signing_key == signing.public_key().as_ref())
    {
        return Err(RecoveryError::InvalidPacket);
    }
    let manifest = log.head().ok_or(RecoveryError::Unconfirmed)?.manifest();
    let ciphertext = records
        .read_retained_unit(target.scope, pin.epoch, manifest)
        .await?;
    let (current, pending) = Journal::load(&records, data, target).await?;
    if pending.is_some() {
        return Err(RecoveryError::Pending);
    }
    if current.saved != pin {
        return Err(RecoveryError::PinMismatch);
    }
    let preview =
        PendingRecoveryReplacement::prepare(&log, target.device, &opened.content_key, &ciphertext)?;
    Ok(ReplacementConsent {
        data: data.to_owned(),
        target,
        pin,
        preview,
    })
}

impl ReplacementConsent {
    pub(super) fn with_key_for_display(&self, show: impl FnOnce(&str)) {
        self.preview.with_key_for_display(show);
    }

    /// Consume the preview only after the user confirms the new key was saved.
    /// Cancellation before confirmation leaves no request on disk.
    pub(super) async fn confirm_saved(
        self,
        records: Records<'_>,
        signing: &Ed25519KeyPair,
    ) -> Result<Outcome, RecoveryError> {
        let Self {
            data,
            target,
            pin,
            preview,
        } = self;
        let records = select_returning(records, target).await?;
        let (state, pending) = Journal::load(&records, &data, target).await?;
        if pending.is_some() {
            return Err(RecoveryError::Pending);
        }
        if state.saved != pin {
            return Err(RecoveryError::PinMismatch);
        }
        let log = verify_log(
            &records,
            target.scope,
            pin.genesis_key,
            Some(&pin),
            None,
            None,
        )
        .await?;
        let request = preview.confirm_saved(&log, signing)?;
        let pending = PendingMutation::new(
            target.binding,
            mutation_key(target, request.operation()),
            request.encode(),
        )?;
        let (state, pending) = records
            .prepare_selected(move || {
                state.journal.prepare(&pending)?;
                Ok::<_, RecoveryError>((state, pending))
            })
            .await??;
        resolve(&records, state, pending, target, None).await
    }
}

/// Reads only the intent for this already-authorized local binding.
pub(super) fn pending_operation(
    data: &Path,
    target: RecoveryTarget,
) -> Result<Option<Id>, RecoveryError> {
    if !target.returning {
        return Err(RecoveryError::PinMismatch);
    }
    let saved = PinStore::open(data, target.pin_scope())?.load()?;
    if saved.key_ref.is_none() {
        return Err(RecoveryError::PinMismatch);
    }
    let journal = MutationJournal::open(data, target.binding)?;
    journal
        .pending()?
        .filter(|pending| pending.key().action == ACTION)
        .map(|pending| checked_request(&pending, target, &saved).map(|request| request.operation()))
        .transpose()
}

pub(super) async fn resume(
    records: Records<'_>,
    data: &Path,
    target: RecoveryTarget,
    operation: Id,
    attempt: Resume,
) -> Result<Outcome, RecoveryError> {
    let records = select_returning(records, target).await?;
    let (state, pending) = Journal::load(&records, data, target).await?;
    let pending = pending.ok_or(RecoveryError::NoPending)?;
    if pending.key() != mutation_key(target, operation) {
        return Err(RecoveryError::InvalidPacket);
    }
    resolve(&records, state, pending, target, Some(attempt)).await
}

struct Journal {
    journal: MutationJournal,
    pins: PinStore,
    saved: Pin,
}

impl Journal {
    async fn load(
        records: &Records<'_>,
        data: &Path,
        target: RecoveryTarget,
    ) -> Result<(Self, Option<PendingMutation>), RecoveryError> {
        let data = data.to_owned();
        records
            .prepare_selected(move || {
                let journal = MutationJournal::open(&data, target.binding)?;
                let pending = journal.pending()?;
                let pins = PinStore::open(&data, target.pin_scope())?;
                let saved = pins.load()?;
                if saved.key_ref.is_none() {
                    return Err(RecoveryError::PinMismatch);
                }
                Ok((
                    Self {
                        journal,
                        pins,
                        saved,
                    },
                    pending,
                ))
            })
            .await?
    }
}

async fn select_returning(
    records: Records<'_>,
    target: RecoveryTarget,
) -> Result<Records<'_>, RecoveryError> {
    if !target.returning {
        return Err(RecoveryError::PinMismatch);
    }
    Ok(records.select_owner(target.scope, target.device).await?)
}

async fn resolve(
    records: &Records<'_>,
    state: Journal,
    pending: PendingMutation,
    target: RecoveryTarget,
    resume: Option<Resume>,
) -> Result<Outcome, RecoveryError> {
    let request = checked_request(&pending, target, &state.saved)?;
    let (entry, _) = request.submission().ok_or(RecoveryError::InvalidPacket)?;
    let looked_up = if resume.is_some() {
        records
            .read_replacement_receipt(target.scope, request.operation())
            .await?
    } else {
        EntryReceipt::NotRecorded
    };
    // A rejection lookup is scoped to the operation, not the exact packet.
    let submit = resume.is_none()
        || (matches!(resume, Some(Resume::Retry))
            && !matches!(looked_up, EntryReceipt::Committed { .. }));
    let receipt = if submit {
        records
            .post_replacement_packet(&request, pending.body())
            .await?
    } else {
        looked_up
    };
    match receipt {
        EntryReceipt::Committed { entry_hash } if entry_hash == entry.hash(&target.scope) => {
            let saved = state.saved;
            let log = verify_log(
                records,
                target.scope,
                saved.genesis_key,
                Some(&saved),
                None,
                Some(entry),
            )
            .await?;
            if log.record().epoch != saved.epoch || log.device(target.device).is_none() {
                return Err(RecoveryError::PinMismatch);
            }
            let next = pin_for_log(saved.scope, saved.genesis_key, &log, saved.key_ref);
            records
                .prepare_selected(move || {
                    state.pins.compare_and_replace(&saved, &next)?;
                    state
                        .journal
                        .resolve(&pending, Resolution::VerifiedAndPinnedCommit)
                })
                .await??;
            Ok(Outcome::Committed)
        }
        EntryReceipt::Rejected(ReservationRejection::StaleState) if submit => {
            records
                .prepare_selected(move || {
                    state
                        .journal
                        .resolve(&pending, Resolution::AuthorizedTerminalRejection)
                })
                .await??;
            Ok(Outcome::RejectedStale)
        }
        _ => Ok(Outcome::Unconfirmed),
    }
}

fn checked_request(
    pending: &PendingMutation,
    target: RecoveryTarget,
    saved: &Pin,
) -> Result<RecoveryReplacementRequest, RecoveryError> {
    let request = RecoveryReplacementRequest::decode(pending.body())?;
    let (entry, attachment) = request.submission().ok_or(RecoveryError::InvalidPacket)?;
    if request.scope() != target.scope
        || pending.key() != mutation_key(target, request.operation())
        || entry.body().actor != target.device
        || request.encode() != pending.body()
    {
        return Err(RecoveryError::InvalidPacket);
    }
    let predecessor = entry.body().counter() - 1;
    if saved.counter < predecessor
        || (saved.counter == predecessor
            && (Some(saved.entry_hash) != entry.body().previous()
                || saved.recovery_generation.get().checked_add(1)
                    != Some(attachment.record.generation.get())))
        || saved.epoch != attachment.record.epoch
    {
        return Err(RecoveryError::PinMismatch);
    }
    Ok(request)
}

fn mutation_key(target: RecoveryTarget, operation: Id) -> MutationKey {
    let scope = target.pin_scope();
    MutationKey {
        action: ACTION,
        operation,
        service: scope.service,
        account: scope.account,
        copy: Some(scope.copy),
        device: scope.device,
    }
}
