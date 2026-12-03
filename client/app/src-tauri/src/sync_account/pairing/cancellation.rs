use std::{io, path::Path};

use sha2::{Digest, Sha256};
use situate_core::sync_mutation_journal::{
    MutationJournal, MutationKey, PendingMutation, Resolution,
};
use situate_sync_protocol::{
    Id, PairingAction, PairingCancellationReceipt, PairingRequest, PairingResponse,
    ReservationRejection,
};
use uuid::Builder;

use super::{Claim, PairingError, PairingTarget, Selection, exchange};
use crate::sync_account::records::Records;

const CANCEL: u8 = 34;

// Cancellation must remain recoverable even while the admission journal is occupied.
fn binding(target: PairingTarget) -> uuid::Uuid {
    let hash = Sha256::new()
        .chain_update(b"situate-pairing-cancellation-journal-v1")
        .chain_update(target.binding.as_bytes())
        .finalize();
    Builder::from_random_bytes(hash[..16].try_into().expect("SHA-256 prefix")).into_uuid()
}

fn journal(data: &Path, target: PairingTarget) -> io::Result<MutationJournal> {
    MutationJournal::open(data, binding(target))
}

fn request(target: PairingTarget, attempt: Id) -> PairingRequest {
    let operation = Sha256::new()
        .chain_update(b"situate-pairing-cancellation-v1")
        .chain_update(target.scope.service)
        .chain_update(target.scope.account.as_bytes())
        .chain_update(target.scope.copy.as_bytes())
        .chain_update(target.device.as_bytes())
        .chain_update(attempt)
        .finalize()
        .into();
    PairingRequest {
        scope: target.scope,
        action: PairingAction::Cancel { operation, attempt },
    }
}

fn cancellation_record(
    target: PairingTarget,
    attempt: Id,
) -> Result<PendingMutation, PairingError> {
    let request = request(target, attempt);
    let PairingAction::Cancel { operation, .. } = request.action else {
        unreachable!()
    };
    let scope = target.pin_scope();
    let key = MutationKey {
        action: CANCEL,
        operation,
        service: scope.service,
        account: scope.account,
        copy: Some(scope.copy),
        device: scope.device,
    };
    Ok(PendingMutation::new(
        binding(target),
        key,
        request.encode()?,
    )?)
}

pub(super) fn has_pending(data: &Path, target: PairingTarget) -> io::Result<bool> {
    Ok(journal(data, target)?.pending()?.is_some())
}

pub(super) async fn confirm(
    selection: &Selection,
    records: &Records<'_>,
    attempt: Option<Id>,
) -> Result<PendingMutation, PairingError> {
    let data = selection.data.clone();
    let target = selection.target;
    let record = records
        .prepare_selected(move || match attempt {
            Some(attempt) => {
                let record = cancellation_record(target, attempt)?;
                journal(&data, target)?.prepare(&record)?;
                Ok(record)
            }
            None => journal(&data, target)?
                .pending()?
                .ok_or(PairingError::NoPending),
        })
        .await??;
    let original = PairingRequest::decode(record.body())?;
    let PairingAction::Cancel { operation, attempt } = original.action else {
        return Err(PairingError::InvalidReply);
    };
    if record != cancellation_record(target, attempt)? {
        return Err(PairingError::ScopeMismatch);
    }
    let lookup = PairingAction::CancellationReceipt { operation };
    let PairingResponse::Cancellation(mut receipt) =
        exchange(records, target.scope, lookup).await?
    else {
        return Err(PairingError::InvalidReply);
    };
    if receipt == PairingCancellationReceipt::NotRecorded {
        let PairingResponse::Cancellation(replied) = records.pairing(&original).await? else {
            return Err(PairingError::Unconfirmed);
        };
        receipt = replied;
    }
    match receipt {
        PairingCancellationReceipt::Committed
        | PairingCancellationReceipt::Rejected(
            ReservationRejection::UnusableProof | ReservationRejection::StaleState,
        ) => Ok(record),
        _ => Err(PairingError::Unconfirmed),
    }
}

pub(super) async fn resume(selection: Selection) -> Result<(), PairingError> {
    let target = selection.target;
    let _claim = Claim::take(target)?;
    let records = selection.records().await?;
    let data = selection.data.clone();
    if records
        .prepare_selected(move || MutationJournal::open(&data, target.binding)?.pending())
        .await??
        .is_some()
    {
        return Err(PairingError::Pending);
    }
    let record = confirm(&selection, &records, None).await?;
    let data = selection.data.clone();
    records
        .prepare_selected(move || resolve(&data, target, &record))
        .await??;
    Ok(())
}

pub(super) fn resolve(
    data: &Path,
    target: PairingTarget,
    record: &PendingMutation,
) -> io::Result<()> {
    journal(data, target)?.resolve(record, Resolution::ClosedPairingAttempt)
}

pub(super) fn resolve_committed_admission(
    data: &Path,
    target: PairingTarget,
    attempt: Id,
) -> Result<(), PairingError> {
    let journal = journal(data, target)?;
    let expected = cancellation_record(target, attempt)?;
    if journal.pending()?.as_ref() == Some(&expected) {
        journal.resolve(&expected, Resolution::ClosedPairingAttempt)?;
    }
    Ok(())
}
