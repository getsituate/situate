use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Seek, Write},
    num::NonZeroU64,
    path::Path,
};

use ring::signature::Ed25519KeyPair;
use sha2::{Digest, Sha256};
use situate_core::{
    sync_mutation_journal::{MutationJournal, MutationKey, PendingMutation, Resolution},
    sync_pin::{Pin, PinScope, PinStore},
};
use situate_sync_protocol::{
    EntryBody, EntryReceipt, Head, Id, ParsedUnit, PublicationRequest, ReservationRejection, Scope,
    SignedEntry, Transition, UnitPosition, UnitRef, UuidV4, VerifiedLog,
};

use super::{MAX_STAGED_BYTES, PreparedRevision};
use crate::sync_account::{
    records::{RecordError, Records},
    recovery::{PinnedMemberLog, RecoveryError, verify_publication_log},
};

#[cfg(any(target_vendor = "apple", windows))]
#[allow(
    dead_code,
    reason = "Native restart preparation owns staged first publications."
)]
pub(in crate::sync_account) mod restart;

#[derive(Debug)]
pub(crate) enum PublicationError {
    Storage(io::Error),
    Protocol(situate_sync_protocol::Error),
    Transport(RecordError),
    Pending,
    NoPending,
    InvalidIntent,
    AdmissionClosed,
    PinMismatch,
    Unconfirmed,
    Rejected(ReservationRejection),
}

impl From<io::Error> for PublicationError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<situate_sync_protocol::Error> for PublicationError {
    fn from(error: situate_sync_protocol::Error) -> Self {
        Self::Protocol(error)
    }
}

impl From<RecordError> for PublicationError {
    fn from(error: RecordError) -> Self {
        Self::Transport(error)
    }
}

pub(crate) struct NewPublication<'a> {
    pub(crate) operation: Id,
    pub(crate) predecessor: VerifiedLog,
    pub(crate) prepared: PreparedRevision,
    pub(crate) signing: &'a Ed25519KeyPair,
}

pub(crate) enum PublicationAttempt<'a> {
    Begin(Box<NewPublication<'a>>),
    Lookup,
    Retry,
}

#[cfg(test)]
pub(crate) async fn coordinate(
    records: Records<'_>,
    data: &Path,
    target: PinScope,
    attempt: PublicationAttempt<'_>,
) -> Result<SignedEntry, PublicationError> {
    coordinate_with_progress(records, data, target, attempt, || true, |_, _| {}).await
}

/// The caller supplies an independently trusted, already durable pin for this binding,
/// including at genesis for first publication. Begin requires an unused operation ID
/// and prior authorization to publish. Lookup and Retry never sign or replace an intent.
#[cfg(test)]
pub(crate) async fn coordinate_with_progress(
    records: Records<'_>,
    data: &Path,
    target: PinScope,
    attempt: PublicationAttempt<'_>,
    still_authorized: impl Fn() -> bool,
    progress: impl Fn(u64, u64),
) -> Result<SignedEntry, PublicationError> {
    let (scope, device) = scope_for(target)?;
    let records = records.select_owner(scope, device).await?;
    coordinate_selected(
        &records,
        data,
        target,
        attempt,
        still_authorized,
        progress,
        |_, _| Ok(()),
    )
    .await
    .map(|(entry, _)| entry)
}

pub(in crate::sync_account) async fn coordinate_selected(
    records: &Records<'_>,
    data: &Path,
    target: PinScope,
    attempt: PublicationAttempt<'_>,
    still_authorized: impl Fn() -> bool,
    progress: impl Fn(u64, u64),
    before_resolution: impl FnOnce(NonZeroU64, &SignedEntry) -> io::Result<()> + Send + 'static,
) -> Result<(SignedEntry, PinnedMemberLog), PublicationError> {
    let (scope, device) = scope_for(target)?;
    let data = data.to_owned();
    let (journal, pins, saved, pending) = records
        .prepare_selected(move || {
            let journal = MutationJournal::open(&data, target.binding)?;
            let pending = journal.pending()?;
            let pins = PinStore::open(&data, target)?;
            let saved = pins.load()?;
            Ok::<_, io::Error>((journal, pins, saved, pending))
        })
        .await??;
    let beginning = matches!(attempt, PublicationAttempt::Begin(_));
    let retry = matches!(attempt, PublicationAttempt::Retry);
    let (journal, pending, prefix) = match attempt {
        PublicationAttempt::Begin(proposal) => {
            if pending.is_some() {
                return Err(PublicationError::Pending);
            }
            if !still_authorized() {
                return Err(PublicationError::AdmissionClosed);
            }
            let (pending, prepared, prefix) = build_intent(*proposal, saved, scope, device)?;
            records
                .prepare_selected(move || {
                    journal.prepare_publication(&pending, |file| write_units(file, prepared))?;
                    Ok::<_, io::Error>((journal, pending, Some(prefix)))
                })
                .await??
        }
        _ => (journal, pending.ok_or(PublicationError::NoPending)?, None),
    };
    let request = PublicationRequest::decode(pending.body())?;
    let entry = request.entry().ok_or(PublicationError::InvalidIntent)?;
    let Transition::Publication {
        counter,
        previous,
        head,
    } = &entry.body().transition
    else {
        return Err(PublicationError::InvalidIntent);
    };
    if request.scope() != scope
        || pending.key() != mutation_key(target, request.operation())
        || entry.body().actor != device
        || request.encode() != pending.body()
    {
        return Err(PublicationError::InvalidIntent);
    }
    let predecessor = counter.get() - 1;
    if saved.counter < predecessor
        || (saved.counter == predecessor && saved.entry_hash != *previous)
    {
        return Err(PublicationError::PinMismatch);
    }
    let looked_up = if beginning {
        EntryReceipt::NotRecorded
    } else {
        records
            .read_publication_receipt(scope, request.operation())
            .await?
    };
    // A lookup rejection has no request digest. Confirm it with exact submit;
    // if the local pin already advanced, do not upload against its old tip.
    let submit = beginning || (retry && !matches!(looked_up, EntryReceipt::Committed { .. }));
    if submit && !still_authorized() {
        return Err(PublicationError::AdmissionClosed);
    }
    let (journal, pending) =
        if submit && looked_up == EntryReceipt::NotRecorded && saved.counter == predecessor {
            let (journal, pending, file, units) = records
                .prepare_selected({
                    let head = head.clone();
                    move || {
                        let mut file = journal.open_publication_spool(&pending)?;
                        let units = validate_spool(&mut file, &head, saved.epoch)?;
                        Ok::<_, PublicationError>((journal, pending, file, units))
                    }
                })
                .await??;
            stage_units(
                records,
                file,
                scope,
                saved.epoch,
                (head, units),
                &still_authorized,
                progress,
            )
            .await?;
            (journal, pending)
        } else {
            (journal, pending)
        };
    let receipt = if submit {
        if !still_authorized() {
            return Err(PublicationError::AdmissionClosed);
        }
        records
            .post_publication_packet(&request, pending.body())
            .await?
    } else {
        looked_up
    };
    match receipt {
        EntryReceipt::Committed { entry_hash } if entry_hash == entry.hash(&scope) => {
            let member = verify_commit(records, scope, saved, prefix, entry).await?;
            let next = member.pin;
            let confirmed = entry.clone();
            records
                .prepare_selected(move || {
                    pins.compare_and_replace(&saved, &next)?;
                    before_resolution(saved.epoch, &confirmed)?;
                    journal.resolve_publication(&pending, Resolution::VerifiedAndPinnedCommit)
                })
                .await??;
            Ok((entry.clone(), member))
        }
        EntryReceipt::Rejected(
            reason @ (ReservationRejection::StaleState
            | ReservationRejection::MissingMaterial
            | ReservationRejection::Capacity
            | ReservationRejection::InvalidTransition),
        ) if submit => {
            records
                .prepare_selected(move || {
                    journal.resolve_publication(&pending, Resolution::AuthorizedTerminalRejection)
                })
                .await??;
            Err(PublicationError::Rejected(reason))
        }
        _ => Err(PublicationError::Unconfirmed),
    }
}

fn build_intent(
    proposal: NewPublication<'_>,
    saved: Pin,
    scope: Scope,
    device: UuidV4,
) -> Result<(PendingMutation, PreparedRevision, VerifiedLog), PublicationError> {
    if proposal.predecessor.head().is_none() && proposal.predecessor.restart().is_some() {
        return Err(PublicationError::InvalidIntent);
    }
    let (entry, prepared, prefix) = sign_publication(proposal, saved, scope, device)?;
    let operation = entry.body().operation;
    let packet = PublicationRequest::publish(scope, entry)?.encode();
    let pending = PendingMutation::new(
        saved.scope.binding,
        mutation_key(saved.scope, operation),
        packet,
    )?;
    Ok((pending, prepared, prefix))
}

fn sign_publication(
    proposal: NewPublication<'_>,
    saved: Pin,
    scope: Scope,
    device: UuidV4,
) -> Result<(SignedEntry, PreparedRevision, VerifiedLog), PublicationError> {
    let NewPublication {
        operation,
        predecessor,
        prepared,
        signing,
    } = proposal;
    if *predecessor.scope() != scope {
        return Err(PublicationError::InvalidIntent);
    }
    if saved != checkpoint(saved, &predecessor)
        || saved.genesis_key != predecessor.creator().signing_key
    {
        return Err(PublicationError::PinMismatch);
    }
    if prepared.scope != scope
        || prepared.epoch != saved.epoch
        || prepared.parent != saved.head_revision
    {
        return Err(PublicationError::InvalidIntent);
    }
    let new_units: BTreeMap<_, _> = prepared
        .units
        .iter()
        .map(|unit| (unit.reference.id, unit.reference))
        .collect();
    let expected_units: BTreeMap<_, _> = unit_refs(&prepared.head)
        .filter(|reference| predecessor.payload_origin(reference).is_none())
        .map(|reference| (reference.id, reference))
        .collect();
    if new_units.len() != prepared.units.len() || new_units != expected_units {
        return Err(PublicationError::InvalidIntent);
    }
    let counter = saved
        .counter
        .checked_add(1)
        .and_then(NonZeroU64::new)
        .ok_or(PublicationError::InvalidIntent)?;
    let entry = EntryBody {
        actor: device,
        operation,
        transition: Transition::Publication {
            counter,
            previous: saved.entry_hash,
            head: prepared.head.clone(),
        },
    }
    .sign(&scope, signing)?;
    predecessor.check_publication_entry(&entry)?;
    Ok((entry, prepared, predecessor))
}

fn scope_for(target: PinScope) -> Result<(Scope, UuidV4), PublicationError> {
    Ok((
        Scope {
            service: target.service,
            account: UuidV4::from_bytes(*target.account.as_bytes())?,
            copy: UuidV4::from_bytes(*target.copy.as_bytes())?,
        },
        UuidV4::from_bytes(*target.device.as_bytes())?,
    ))
}

fn mutation_key(target: PinScope, operation: Id) -> MutationKey {
    MutationKey {
        action: 4,
        operation,
        service: target.service,
        account: target.account,
        copy: Some(target.copy),
        device: target.device,
    }
}

fn unit_refs(head: &Head) -> impl Iterator<Item = UnitRef> + '_ {
    std::iter::once(*head.manifest()).chain(head.payload().iter().copied())
}

fn write_units(file: &mut File, prepared: PreparedRevision) -> io::Result<()> {
    let num_units = prepared.units.len();
    let mut units: BTreeMap<_, _> = prepared
        .units
        .into_iter()
        .map(|unit| (unit.reference.id, unit))
        .collect();
    let head = &prepared.head;
    if units.len() != num_units || !units.contains_key(&head.manifest().id) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let flags: Vec<u8> = unit_refs(head)
        .map(|reference| u8::from(units.contains_key(&reference.id)))
        .collect();
    file.write_all(&spool_checksum(head, &flags))?;
    file.write_all(&flags)?;
    for reference in unit_refs(head) {
        let Some(mut unit) = units.remove(&reference.id) else {
            continue;
        };
        if unit.reference != reference {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let bytes = unit.read().map_err(|error| match error {
            super::PrepareError::Storage(error) => error,
            _ => io::ErrorKind::InvalidData.into(),
        })?;
        file.write_all(&bytes)?;
    }
    if !units.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn spool_checksum(head: &Head, flags: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new()
        .chain_update(b"situate-publication-spool-v2")
        .chain_update(head.revision());
    for (reference, flag) in unit_refs(head).zip(flags) {
        hash.update(reference.encode());
        hash.update([*flag]);
    }
    hash.finalize().into()
}

fn read_unit(
    file: &mut File,
    head: &Head,
    epoch: NonZeroU64,
    reference: UnitRef,
) -> Result<Vec<u8>, PublicationError> {
    let mut bytes = vec![0; reference.byte_length()];
    file.read_exact(&mut bytes)?;
    let parsed = ParsedUnit::parse(&bytes, epoch, reference.id)?;
    parsed.verify_reference(&reference)?;
    let header = parsed.header();
    if header.origin != head.revision()
        || (header.position == UnitPosition::Manifest) != (reference == *head.manifest())
    {
        return Err(PublicationError::InvalidIntent);
    }
    Ok(bytes)
}

pub(in crate::sync_account) fn validate_spool(
    file: &mut File,
    head: &Head,
    epoch: NonZeroU64,
) -> Result<Vec<UnitRef>, PublicationError> {
    let mut checksum = [0; 32];
    let mut flags = vec![0; head.payload().len() + 1];
    file.read_exact(&mut checksum)?;
    file.read_exact(&mut flags)?;
    if flags[0] != 1
        || flags.iter().any(|&value| value > 1)
        || checksum != spool_checksum(head, &flags)
    {
        return Err(PublicationError::InvalidIntent);
    }
    let start = file.stream_position()?;
    let units: Vec<_> = unit_refs(head)
        .zip(flags)
        .filter_map(|(reference, value)| (value == 1).then_some(reference))
        .collect();
    let length = units
        .iter()
        .map(|reference| reference.byte_length() as u64)
        .sum::<u64>();
    if length > MAX_STAGED_BYTES || file.metadata()?.len() != start + length {
        return Err(PublicationError::InvalidIntent);
    }
    for &reference in &units {
        read_unit(file, head, epoch, reference)?;
    }
    file.seek(std::io::SeekFrom::Start(start))?;
    Ok(units)
}

async fn stage_units(
    records: &Records<'_>,
    mut file: File,
    scope: Scope,
    epoch: NonZeroU64,
    (head, units): (&Head, Vec<UnitRef>),
    still_authorized: &impl Fn() -> bool,
    progress: impl Fn(u64, u64),
) -> Result<(), PublicationError> {
    let total = units
        .iter()
        .map(|reference| reference.byte_length() as u64)
        .sum();
    let mut uploaded = 0;
    progress(uploaded, total);
    for reference in units {
        if !still_authorized() {
            return Err(PublicationError::AdmissionClosed);
        }
        let (next, bytes) = records
            .prepare_selected({
                let head = head.clone();
                move || {
                    let bytes = read_unit(&mut file, &head, epoch, reference)?;
                    Ok::<_, PublicationError>((file, bytes))
                }
            })
            .await??;
        file = next;
        if !still_authorized() {
            return Err(PublicationError::AdmissionClosed);
        }
        // PUT is idempotent for these bytes and can refill expired staging.
        if records.put_staged_unit(scope, reference.id, &bytes).await? != reference {
            return Err(PublicationError::Unconfirmed);
        }
        uploaded += reference.byte_length() as u64;
        progress(uploaded, total);
    }
    Ok(())
}

fn checkpoint(saved: Pin, log: &VerifiedLog) -> Pin {
    let (counter, entry_hash) = log.tip();
    Pin {
        counter,
        entry_hash,
        epoch: log.record().epoch,
        recovery_generation: log.record().generation,
        head_revision: log.head().map(Head::revision),
        ..saved
    }
}

async fn verify_commit(
    records: &Records<'_>,
    scope: Scope,
    saved: Pin,
    prefix: Option<VerifiedLog>,
    exact: &SignedEntry,
) -> Result<PinnedMemberLog, PublicationError> {
    let log = verify_publication_log(records, scope, &saved, prefix, exact)
        .await
        .map_err(|error| match error {
            RecoveryError::Protocol(error) => PublicationError::Protocol(error),
            RecoveryError::Transport(error) => PublicationError::Transport(error),
            RecoveryError::PinMismatch => PublicationError::PinMismatch,
            _ => PublicationError::Unconfirmed,
        })?;
    let next = checkpoint(saved, &log);
    if next.epoch != saved.epoch {
        return Err(PublicationError::PinMismatch);
    }
    Ok(PinnedMemberLog { log, pin: next })
}
