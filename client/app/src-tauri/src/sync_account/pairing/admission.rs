use std::{io, path::Path, sync::Arc};

use situate_core::{
    sync_mutation_journal::{MutationJournal, MutationKey, PendingMutation, Resolution},
    sync_pin::{Pin, PinStore},
};
use situate_sync_protocol::{
    EntryReceipt, Id, PairingAction, PairingLogRequest, PairingRequest, PairingResponse,
    PairingView, ReservationRejection, SignedEntry, Transition, VerifiedLog,
    pairing_envelope::{OpenedPairingCandidate, PairingEnvelope, reopen_pairing_grant},
};

use super::{PairingError, PairingKeys, PairingTarget, Selection, cancellation, exchange, random};
use crate::sync_account::{
    client::{RECORD_VAULT_TIMEOUT, Vault},
    records::Records,
    recovery::{confirm_content_key, key_handoff, pin_for_log, verify_log},
};

#[derive(Clone, Copy)]
pub(crate) enum PairingResume {
    Lookup,
    CancelUnconfirmed,
}

/// The exact admission and its key have been verified and pinned. No workspace
/// has been registered, installed or activated.
pub(crate) struct PairingAdmission;

pub(super) struct Prepared {
    pending: PendingMutation,
    request: PairingRequest,
    candidate: OpenedPairingCandidate,
    saved: Pin,
}

impl PairingTarget {
    pub(in crate::sync_account) fn mutation_key(self, operation: Id) -> MutationKey {
        let scope = self.pin_scope();
        MutationKey {
            action: 1,
            operation,
            service: scope.service,
            account: scope.account,
            copy: Some(scope.copy),
            device: scope.device,
        }
    }
}

pub(super) async fn check_new(
    records: &Records<'_>,
    selection: &Selection,
) -> Result<(), PairingError> {
    let data = selection.data.clone();
    let target = selection.target;
    records
        .prepare_selected(move || {
            let journal = MutationJournal::open(&data, target.binding)?;
            if journal.pending()?.is_some() || cancellation::has_pending(&data, target)? {
                return Err(PairingError::Pending);
            }
            let pins = PinStore::open(&data, target.pin_scope())?;
            load_saved(&pins, target)?;
            Ok(())
        })
        .await?
}

fn load_saved(pins: &PinStore, target: PairingTarget) -> Result<Option<Pin>, PairingError> {
    match pins.load() {
        Ok(pin) => Ok(Some(pin)),
        Err(error) if !target.returning && error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) async fn prepare(
    selection: &Selection,
    records: &Records<'_>,
    keys: &PairingKeys<'_>,
    candidate: OpenedPairingCandidate,
    envelope: &PairingEnvelope,
) -> Result<Prepared, PairingError> {
    let target = selection.target;
    let view = candidate.view;
    if view.scope != target.scope || view.context.recipient != target.local_device(keys)? {
        return Err(PairingError::ScopeMismatch);
    }
    let data = selection.data.clone();
    let (journal, pins, saved) = records
        .prepare_selected(move || {
            let journal = MutationJournal::open(&data, target.binding)?;
            if journal.pending()?.is_some() {
                return Err(PairingError::Pending);
            }
            let pins = PinStore::open(&data, target.pin_scope())?;
            let saved = load_saved(&pins, target)?;
            if saved.is_some_and(|pin| pin.key_ref.is_some()) {
                return Err(PairingError::ScopeMismatch);
            }
            Ok::<_, PairingError>((journal, pins, saved))
        })
        .await??;
    let mut log = attempt_log(records, view, candidate.genesis_signing_key, saved.as_ref()).await?;
    let operation = random()?;
    let entry = candidate.sign_admission(&log, operation, keys.signing)?;
    let checkpoint = pin_for_log(
        target.pin_scope(),
        candidate.genesis_signing_key,
        &log,
        None,
    );
    log.replay_pairing_admission(&entry)?;
    let request = PairingRequest {
        scope: target.scope,
        action: PairingAction::Admit(Box::new(entry)),
    };
    let pending = PendingMutation::new(
        target.binding,
        target.mutation_key(operation),
        request.encode()?,
    )?
    .with_sealed_pairing_grant(envelope.encode())?;
    let pending = records
        .prepare_selected(move || {
            // Retry can prove that the original predecessor was verified even if
            // the service no longer makes the fixed mailbox log available.
            match saved {
                Some(saved) => pins.compare_and_replace(&saved, &checkpoint)?,
                None => pins.initialize_new(&checkpoint)?,
            }
            journal.prepare(&pending)?;
            Ok::<_, io::Error>(pending)
        })
        .await??;
    Ok(Prepared {
        pending,
        request,
        candidate,
        saved: checkpoint,
    })
}

pub(super) async fn submit(
    records: &Records<'_>,
    prepared: &Prepared,
) -> Result<EntryReceipt, PairingError> {
    Ok(records
        .post_pairing_admission(&prepared.request, prepared.pending.body())
        .await?)
}

pub(super) async fn resume(
    selection: Selection,
    resume: PairingResume,
    keys: &PairingKeys<'_>,
) -> Result<PairingAdmission, PairingError> {
    let target = selection.target;
    let _claim = super::Claim::take(target)?;
    let records = selection.records().await?;
    let (prepared, attempt, predecessor) = reopen(&records, &selection.data, target, keys).await?;
    let operation = prepared.pending.key().operation;
    let receipt = read_receipt(&records, target, operation).await?;
    if !matches!(resume, PairingResume::CancelUnconfirmed)
        || receipt != EntryReceipt::NotRecorded
        || !predecessor
    {
        return finish(&selection, &records, prepared, receipt).await;
    }

    match cancellation::confirm(&selection, &records, Some(attempt)).await {
        Ok(cancelled) => {
            let data = selection.data.clone();
            records
                .prepare_selected(move || {
                    MutationJournal::open(&data, target.binding)?
                        .resolve(&prepared.pending, Resolution::AuthorizedTerminalRejection)?;
                    cancellation::resolve(&data, target, &cancelled)
                })
                .await??;
            Err(PairingError::Rejected)
        }
        Err(cancel_error) => {
            // A concurrent admission may have ended the mailbox before the cancellation.
            // The original admission is never resent outside the live comparison.
            drop(records);
            let records = selection.records().await?;
            let receipt = read_receipt(&records, target, operation).await?;
            if receipt == EntryReceipt::NotRecorded {
                return Err(cancel_error);
            }
            finish(&selection, &records, prepared, receipt).await
        }
    }
}

impl PairingTarget {
    #[cfg(any(target_vendor = "apple", windows))]
    pub(in crate::sync_account) async fn lookup_admission(
        self,
        records: &Records<'_>,
        data: &Path,
        keys: &PairingKeys<'_>,
        vault: Arc<dyn Vault>,
    ) -> Result<PairingAdmission, PairingError> {
        let _claim = super::Claim::take(self)?;
        let (prepared, _, _) = reopen(records, data, self, keys).await?;
        let receipt = read_receipt(records, self, prepared.pending.key().operation).await?;
        finish_selected(records, data, self, vault, prepared, receipt).await
    }
}

async fn reopen(
    records: &Records<'_>,
    data: &Path,
    target: PairingTarget,
    keys: &PairingKeys<'_>,
) -> Result<(Prepared, Id, bool), PairingError> {
    let recipient = target.local_device(keys)?;
    let data = data.to_owned();
    let (pending, saved) = records
        .prepare_selected(move || {
            let journal = MutationJournal::open(&data, target.binding)?;
            let pending = journal.pending()?.ok_or(PairingError::NoPending)?;
            let pin = PinStore::open(&data, target.pin_scope())?.load()?;
            Ok::<_, PairingError>((pending, pin))
        })
        .await??;
    let request = PairingRequest::decode(pending.body())?;
    let entry = admission_entry(&request)?;
    let context = match &entry.body().transition {
        Transition::PairingAdmission { approval, .. } => approval.context(),
        _ => return Err(PairingError::InvalidReply),
    };
    if request.scope != target.scope
        || pending.key() != target.mutation_key(entry.body().operation)
        || entry.body().actor != target.device
        || context.recipient != recipient
    {
        return Err(PairingError::ScopeMismatch);
    }
    let envelope = PairingEnvelope::decode(
        pending
            .sealed_pairing_grant()
            .ok_or(PairingError::InvalidReply)?,
    )?;
    let candidate = reopen_pairing_grant(target.scope, entry, keys.signing, keys.hpke, &envelope)?;
    let predecessor = saved.counter.checked_add(1) == Some(entry.body().counter())
        && saved.entry_hash == context.pin
        && saved.epoch == context.epoch
        && saved.recovery_generation == context.recovery_generation
        && saved.head_revision.is_some();
    if saved.genesis_key != candidate.genesis_signing_key
        || (!predecessor && saved.counter < entry.body().counter())
    {
        return Err(PairingError::ScopeMismatch);
    }
    let attempt = context.attempt;
    Ok((
        Prepared {
            pending,
            request,
            candidate,
            saved,
        },
        attempt,
        predecessor,
    ))
}

async fn read_receipt(
    records: &Records<'_>,
    target: PairingTarget,
    operation: Id,
) -> Result<EntryReceipt, PairingError> {
    let PairingResponse::Admission(receipt) = exchange(
        records,
        target.scope,
        PairingAction::AdmissionReceipt { operation },
    )
    .await?
    else {
        return Err(PairingError::InvalidReply);
    };
    Ok(receipt)
}

pub(super) async fn finish(
    selection: &Selection,
    records: &Records<'_>,
    prepared: Prepared,
    receipt: EntryReceipt,
) -> Result<PairingAdmission, PairingError> {
    finish_selected(
        records,
        &selection.data,
        selection.target,
        selection.key_vault.clone(),
        prepared,
        receipt,
    )
    .await
}

async fn finish_selected(
    records: &Records<'_>,
    data: &Path,
    target: PairingTarget,
    vault: Arc<dyn Vault>,
    prepared: Prepared,
    receipt: EntryReceipt,
) -> Result<PairingAdmission, PairingError> {
    let Prepared {
        pending,
        request,
        candidate,
        saved,
    } = prepared;
    let entry = admission_entry(&request)?;
    let storage = data.to_owned();
    match receipt {
        EntryReceipt::Committed { entry_hash } if entry_hash == entry.hash(&target.scope) => (),
        EntryReceipt::Rejected(
            ReservationRejection::StaleState | ReservationRejection::UnusableProof,
        ) if saved.counter.checked_add(1) == Some(entry.body().counter()) => {
            records
                .prepare_selected(move || {
                    MutationJournal::open(&storage, target.binding)?
                        .resolve(&pending, Resolution::AuthorizedTerminalRejection)
                })
                .await??;
            return Err(PairingError::Rejected);
        }
        _ => return Err(PairingError::Unconfirmed),
    }
    let log = verify_log(
        records,
        target.scope,
        candidate.genesis_signing_key,
        Some(&saved),
        None,
        Some(entry),
    )
    .await?;
    if log.device(target.device) != Some(&candidate.view.context.recipient)
        || log.record().epoch != candidate.view.context.epoch
    {
        return Err(PairingError::Unconfirmed);
    }
    let checkpoint = pin_for_log(
        target.pin_scope(),
        candidate.genesis_signing_key,
        &log,
        saved.key_ref,
    );
    let pins = records
        .prepare_selected(move || {
            let pins = PinStore::open(&storage, target.pin_scope())?;
            pins.compare_and_replace(&saved, &checkpoint)?;
            Ok::<_, io::Error>(pins)
        })
        .await??;
    confirm_content_key(records, &log, &candidate.content_key).await?;
    let operation = pending.key().operation;
    let attempt = candidate.view.context.attempt;
    let secured = tokio::time::timeout(
        RECORD_VAULT_TIMEOUT,
        records.prepare_selected(move || {
            key_handoff::secure(&*vault, operation, checkpoint, &candidate.content_key)
        }),
    )
    .await
    .map_err(|_| PairingError::Storage(io::Error::from(io::ErrorKind::TimedOut)))???;
    let storage = data.to_owned();
    records
        .prepare_selected(move || {
            let journal = MutationJournal::open(&storage, target.binding)?;
            // Keep the admission receipt recoverable if cancellation cleanup fails.
            cancellation::resolve_committed_admission(&storage, target, attempt)?;
            secured.commit(&journal, &pending, &pins)?;
            Ok::<_, PairingError>(())
        })
        .await??;
    Ok(PairingAdmission)
}

fn admission_entry(request: &PairingRequest) -> Result<&SignedEntry, PairingError> {
    let PairingAction::Admit(entry) = &request.action else {
        return Err(PairingError::InvalidReply);
    };
    Ok(entry)
}

async fn attempt_log(
    records: &Records<'_>,
    view: PairingView,
    genesis: [u8; 32],
    saved: Option<&Pin>,
) -> Result<VerifiedLog, PairingError> {
    if saved.is_some_and(|pin| pin.genesis_key != genesis) {
        return Err(PairingError::ScopeMismatch);
    }
    let mut log: Option<VerifiedLog> = None;
    let mut anchor = None;
    let mut pin_matched = saved.is_none();
    loop {
        let request = PairingLogRequest::new(view.scope, anchor, 128, view.context.attempt)?;
        let page = records.read_pairing_log(request, &view).await?;
        if page.entries.is_empty() {
            return Err(PairingError::Unconfirmed);
        }
        for (entry, descriptor) in page.entries {
            match &mut log {
                Some(log) => log.replay(&entry)?,
                slot => {
                    *slot = Some(VerifiedLog::from_genesis(
                        view.scope,
                        genesis,
                        &entry,
                        descriptor.ok_or(PairingError::InvalidReply)?,
                    )?)
                }
            }
            let projection = log.as_ref().ok_or(PairingError::InvalidReply)?;
            let (counter, hash) = projection.tip();
            if let Some(pin) = saved.filter(|pin| pin.counter == counter) {
                if *pin != pin_for_log(pin.scope, genesis, projection, pin.key_ref) {
                    return Err(PairingError::ScopeMismatch);
                }
                pin_matched = true;
            }
            anchor = Some(hash);
            if hash == view.context.pin {
                if !pin_matched {
                    return Err(PairingError::ScopeMismatch);
                }
                projection.check_pairing_view(&view)?;
                return log.ok_or(PairingError::InvalidReply);
            }
        }
    }
}
