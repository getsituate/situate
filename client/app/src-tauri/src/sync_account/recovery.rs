use std::{
    io,
    num::NonZeroU64,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use ring::signature::Ed25519KeyPair;
use situate_core::{
    sync_mutation_journal::{MutationJournal, MutationKey, PendingMutation, Resolution},
    sync_pin::{KeyRef, Pin, PinScope, PinStore},
};
use situate_sync_protocol::{
    Digest, EntryBody, EntryReceipt, GenesisAttachment, Id, LocalRecoveryRecipient, OpenedRecovery,
    ReceivedRecoveryChallenge, RecoveryAdmissionRequest, RecoveryKey, RecoveryLogRequest,
    RecoveryProofError, ReservationRejection, Scope, SignedEntry, Transition, UnitHeader,
    UnitPosition, UuidV4, VerifiedLog, open, open_recovery,
};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    Service,
    client::{RECORD_VAULT_TIMEOUT, VAULT, Vault},
    records::{RecordError, Records},
};

pub(super) mod key_handoff;

#[derive(Clone, Copy)]
pub(crate) struct RecoveryTarget {
    pub binding: Uuid,
    pub scope: Scope,
    pub device: UuidV4,
    /// False only for a binding independently known to be new.
    pub returning: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum RecoveryAttempt {
    /// A new operation uses a fresh ID, never the ID of an earlier attempt.
    Begin(Id),
    Lookup,
    Retry,
}

#[derive(Debug)]
pub(crate) enum RecoveryError {
    Unavailable,
    Pending,
    NoPending,
    InvalidPacket,
    Unconfirmed,
    AttemptClosed,
    PinMismatch,
    KeyStorageTimeout,
    Storage(io::Error),
    Transport(RecordError),
    Protocol(situate_sync_protocol::Error),
    Proof(RecoveryProofError),
}

impl From<io::Error> for RecoveryError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<RecordError> for RecoveryError {
    fn from(error: RecordError) -> Self {
        Self::Transport(error)
    }
}

impl From<situate_sync_protocol::Error> for RecoveryError {
    fn from(error: situate_sync_protocol::Error) -> Self {
        Self::Protocol(error)
    }
}

pub(crate) struct RecoveryKeys<'a> {
    pub scope: PinScope,
    pub recovery: &'a RecoveryKey,
    pub signing: &'a Ed25519KeyPair,
    pub hpke: &'a [u8; 32],
}

pub(crate) struct ConfirmedRecovery {
    pub log: VerifiedLog,
    opened: OpenedRecovery,
}

impl ConfirmedRecovery {
    pub(crate) fn content_key(&self) -> &[u8; 32] {
        &self.opened.content_key
    }
}

impl Service {
    /// The caller selects the local binding and supplies its scoped device keys.
    /// Resume uses the sealed opening already on disk rather than another server opening.
    /// This stores the verified content key and checkpoint, but does not activate the workspace.
    pub(crate) async fn recover_copy(
        &self,
        data: &Path,
        email: &str,
        target: RecoveryTarget,
        attempt: RecoveryAttempt,
        keys: RecoveryKeys<'_>,
    ) -> Result<ConfirmedRecovery, RecoveryError> {
        coordinate(
            self.recovery_records(data, email)?,
            Arc::new(key_handoff::KEY_VAULT),
            data,
            target,
            attempt,
            keys,
        )
        .await
    }

    fn recovery_records(&self, data: &Path, email: &str) -> Result<Records<'_>, RecoveryError> {
        self.client
            .as_deref()
            .ok_or(RecoveryError::Unavailable)?
            .records(data, Arc::new(VAULT), email)
            .map_err(|_| RecoveryError::Unavailable)
    }
}

impl RecoveryTarget {
    pub(super) fn pin_scope(self) -> PinScope {
        PinScope {
            binding: self.binding,
            service: self.scope.service,
            account: Uuid::from_bytes(*self.scope.account.as_bytes()),
            copy: Uuid::from_bytes(*self.scope.copy.as_bytes()),
            device: Uuid::from_bytes(*self.device.as_bytes()),
        }
    }

    pub(super) fn mutation_key(self, operation: Id) -> MutationKey {
        let scope = self.pin_scope();
        MutationKey {
            action: 2,
            operation,
            service: scope.service,
            account: scope.account,
            copy: Some(scope.copy),
            device: scope.device,
        }
    }
}

pub(super) async fn coordinate(
    records: Records<'_>,
    key_vault: Arc<dyn Vault>,
    data: &Path,
    target: RecoveryTarget,
    attempt: RecoveryAttempt,
    keys: RecoveryKeys<'_>,
) -> Result<ConfirmedRecovery, RecoveryError> {
    if keys.scope != target.pin_scope() {
        return Err(RecoveryError::InvalidPacket);
    }
    let records = records.select_owner(target.scope, target.device).await?;
    let storage_path = data.to_owned();
    let (journal, pins, pending, saved) = records
        .prepare_selected(move || {
            let journal = MutationJournal::open(&storage_path, target.binding)?;
            let pending = journal.pending()?;
            match (attempt, pending.is_some()) {
                (RecoveryAttempt::Begin(_), true) => return Err(RecoveryError::Pending),
                (RecoveryAttempt::Lookup | RecoveryAttempt::Retry, false) => {
                    return Err(RecoveryError::NoPending);
                }
                _ => (),
            }
            let pins = PinStore::open(&storage_path, target.pin_scope())?;
            let saved = match pins.load() {
                Ok(pin) if target.returning || pending.is_some() => Some(pin),
                Ok(_) => return Err(RecoveryError::PinMismatch),
                Err(error) if !target.returning && error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            };
            Ok((journal, pins, pending, saved))
        })
        .await??;
    let recipient =
        LocalRecoveryRecipient::from_local_keys(target.device, keys.signing, keys.hpke)?;
    let scope = target.scope;
    let (pending, opened) = match attempt {
        RecoveryAttempt::Begin(operation) => {
            let opening = records.open_recovery(scope, recipient.record()).await?;
            let attachment = GenesisAttachment {
                record: opening.record,
                ciphertext: &opening.ciphertext,
            };
            let opened = open_recovery(&scope, keys.recovery, attachment)?;
            let genesis = opened.genesis_signing_key;
            let mut log = verify_log(
                &records,
                scope,
                genesis,
                saved.as_ref(),
                Some((opening.challenge.id, opening.challenge.pin)),
                None,
            )
            .await?;
            let proof =
                ReceivedRecoveryChallenge::new(scope, opening.challenge, opening.received_at)
                    .sign_proof(
                        &log,
                        &recipient,
                        keys.recovery,
                        attachment,
                        &operation,
                        Instant::now(),
                    )
                    .map_err(RecoveryError::Proof)?;
            let (counter, previous) = log.tip();
            let entry = EntryBody {
                actor: target.device,
                operation,
                transition: Transition::RecoveryAdmission {
                    counter: counter
                        .checked_add(1)
                        .and_then(NonZeroU64::new)
                        .ok_or(RecoveryError::InvalidPacket)?,
                    previous,
                    challenge: opening.challenge,
                    proof,
                    recipient: recipient.record(),
                },
            }
            .sign(&scope, keys.signing)?;
            log.replay_recovery_admission(&entry)?;
            let packet = RecoveryAdmissionRequest::admit(scope, entry)?.encode();
            let pending =
                PendingMutation::new(target.binding, target.mutation_key(operation), packet)?
                    .with_sealed_recovery(attachment.encode())?;
            let pending = records
                .prepare_selected(move || {
                    journal.prepare(&pending)?;
                    Ok::<_, io::Error>(pending)
                })
                .await??;
            // A disk barrier can outlast the remaining local signing window. Only exact
            // receipt lookup or replay can proceed once the packet has been journaled.
            if !Instant::now()
                .checked_duration_since(opening.received_at)
                .is_some_and(|age| age < Duration::from_secs(300))
            {
                return Err(RecoveryError::Proof(RecoveryProofError::Expired));
            }
            (pending, Some(opened))
        }
        _ => (pending.ok_or(RecoveryError::NoPending)?, None),
    };

    let request = RecoveryAdmissionRequest::decode(pending.body())?;
    let entry = request.entry().ok_or(RecoveryError::InvalidPacket)?;
    let Transition::RecoveryAdmission {
        recipient: original_recipient,
        challenge,
        ..
    } = &entry.body().transition
    else {
        return Err(RecoveryError::InvalidPacket);
    };
    if request.scope() != scope
        || pending.key() != target.mutation_key(request.operation())
        || entry.body().actor != target.device
        || *original_recipient != recipient.record()
    {
        return Err(RecoveryError::InvalidPacket);
    }
    let attachment = GenesisAttachment::decode(
        pending
            .sealed_recovery()
            .ok_or(RecoveryError::InvalidPacket)?,
    )?;
    if attachment.record.hash(&scope) != challenge.record_hash {
        return Err(RecoveryError::InvalidPacket);
    }
    let opened = match opened {
        Some(opened) => opened,
        None => open_recovery(&scope, keys.recovery, attachment)?,
    };
    check_genesis(saved.as_ref(), opened.genesis_signing_key)?;
    let receipt = match attempt {
        RecoveryAttempt::Begin(_) => {
            records
                .post_recovery_packet(&request, pending.body())
                .await?
        }
        RecoveryAttempt::Lookup | RecoveryAttempt::Retry => {
            let receipt = records
                .read_recovery_receipt(scope, request.operation())
                .await?;
            if matches!(attempt, RecoveryAttempt::Retry) && receipt == EntryReceipt::NotRecorded {
                records
                    .post_recovery_packet(&request, pending.body())
                    .await?
            } else {
                receipt
            }
        }
    };
    match receipt {
        EntryReceipt::Committed { entry_hash } if entry_hash == entry.hash(&scope) => {}
        EntryReceipt::Rejected(ReservationRejection::UnusableProof) => {
            let storage_path = data.to_owned();
            records
                .prepare_selected(move || {
                    MutationJournal::open(&storage_path, target.binding)?
                        .resolve(&pending, Resolution::AuthorizedTerminalRejection)
                })
                .await??;
            return Err(RecoveryError::AttemptClosed);
        }
        _ => return Err(RecoveryError::Unconfirmed),
    }
    let log = verify_log(
        &records,
        scope,
        opened.genesis_signing_key,
        saved.as_ref(),
        None,
        Some(entry),
    )
    .await?;
    if log.record().epoch != challenge.epoch
        || log.device(target.device) != Some(&recipient.record())
    {
        return Err(RecoveryError::Unconfirmed);
    }
    let key_ref = saved
        .filter(|pin| pin.epoch == log.record().epoch)
        .and_then(|pin| pin.key_ref);
    let checkpoint = pin_for_log(
        target.pin_scope(),
        opened.genesis_signing_key,
        &log,
        key_ref,
    );
    let pins = records
        .prepare_selected(move || {
            match saved {
                Some(saved) => pins.compare_and_replace(&saved, &checkpoint)?,
                None => pins.initialize_new(&checkpoint)?,
            }
            Ok::<_, io::Error>(pins)
        })
        .await??;
    // The verified tip remains pinned even if its manifest cannot be opened.
    // Do not attach an unverified key reference that cannot be replaced in this epoch.
    confirm_content_key(&records, &log, &opened.content_key).await?;
    let operation = pending.key().operation;
    let (secured, opened) = tokio::time::timeout(
        RECORD_VAULT_TIMEOUT,
        records.prepare_selected(move || {
            let secured =
                key_handoff::secure(&*key_vault, operation, checkpoint, &opened.content_key)?;
            Ok::<_, io::Error>((secured, opened))
        }),
    )
    .await
    .map_err(|_| RecoveryError::KeyStorageTimeout)???;
    let storage_path = data.to_owned();
    records
        .prepare_selected(move || {
            let journal = MutationJournal::open(&storage_path, target.binding)?;
            secured.commit(&journal, &pending, &pins)
        })
        .await??;
    Ok(ConfirmedRecovery { log, opened })
}

#[cfg(test)]
pub(super) async fn reopen_member(
    records: Records<'_>,
    key_vault: Arc<dyn Vault>,
    data: &Path,
    target: RecoveryTarget,
) -> Result<ConfirmedRecovery, RecoveryError> {
    let records = records.select_owner(target.scope, target.device).await?;
    let (log, opened, _) = load_verified_member(&records, key_vault, data, target).await?;
    confirm_content_key(&records, &log, &opened.content_key).await?;
    Ok(ConfirmedRecovery { log, opened })
}

/// The selected session must belong to `target`. This only verifies the log;
/// callers must authenticate the manifest with the returned key before using it.
pub(super) async fn load_verified_member(
    records: &Records<'_>,
    key_vault: Arc<dyn Vault>,
    data: &Path,
    target: RecoveryTarget,
) -> Result<(VerifiedLog, OpenedRecovery, Pin), RecoveryError> {
    let (member, opened) = load_member(records, key_vault, data, target, None, false).await?;
    Ok((member.log, opened, member.pin))
}

pub(super) struct PinnedMemberLog {
    pub log: VerifiedLog,
    pub pin: Pin,
    measured_bytes: Option<usize>,
}

#[cfg(target_os = "macos")]
impl PinnedMemberLog {
    pub(super) fn cacheable(&self) -> bool {
        self.measured_bytes.is_some()
    }
}

/// The selected owner and pending-journal checks are still required on cache hits.
#[cfg(target_os = "macos")]
pub(super) async fn load_exchange_member(
    records: &Records<'_>,
    key_vault: Arc<dyn Vault>,
    data: &Path,
    target: RecoveryTarget,
    seed: Option<PinnedMemberLog>,
) -> Result<(PinnedMemberLog, OpenedRecovery), RecoveryError> {
    load_member(records, key_vault, data, target, seed, true).await
}

async fn load_member(
    records: &Records<'_>,
    key_vault: Arc<dyn Vault>,
    data: &Path,
    target: RecoveryTarget,
    seed: Option<PinnedMemberLog>,
    measure: bool,
) -> Result<(PinnedMemberLog, OpenedRecovery), RecoveryError> {
    let storage_path = data.to_owned();
    let (pins, saved) = records
        .prepare_selected(move || {
            if MutationJournal::open(&storage_path, target.binding)?
                .pending()?
                .is_some()
            {
                return Err(RecoveryError::Pending);
            }
            let pins = PinStore::open(&storage_path, target.pin_scope())?;
            let saved = pins.load()?;
            Ok::<_, RecoveryError>((pins, saved))
        })
        .await??;
    let start = seed
        .filter(|seed| seed.matches(target.scope, saved))
        .map_or(ReplayStart::genesis(None, measure), |seed| ReplayStart {
            log: Some(seed.log),
            measured_bytes: seed.measured_bytes,
            ..ReplayStart::genesis(None, measure)
        });
    let (log, measured_bytes) = replay_log(
        records,
        target.scope,
        saved.genesis_key,
        Some(&saved),
        None,
        start,
    )
    .await?;
    require_pinned_member(&log, target, &saved)?;
    let next = pin_for_log(saved.scope, saved.genesis_key, &log, saved.key_ref);
    records
        .prepare_selected(move || pins.compare_and_replace(&saved, &next))
        .await??;
    let content_key = load_member_key(records, key_vault, next).await?;
    Ok((
        PinnedMemberLog {
            log,
            pin: next,
            measured_bytes,
        },
        OpenedRecovery {
            content_key,
            genesis_signing_key: saved.genesis_key,
        },
    ))
}

impl PinnedMemberLog {
    fn matches(&self, scope: Scope, saved: Pin) -> bool {
        self.pin == saved
            && self.measured_bytes.is_some()
            && self.log.scope() == &scope
            && self.log.creator().signing_key == saved.genesis_key
            && pin_for_log(saved.scope, saved.genesis_key, &self.log, saved.key_ref) == saved
    }
}

#[cfg(target_os = "macos")]
async fn verify_pinned_member_log(
    records: &Records<'_>,
    target: RecoveryTarget,
    saved: &Pin,
) -> Result<VerifiedLog, RecoveryError> {
    let log = verify_log(
        records,
        target.scope,
        saved.genesis_key,
        Some(saved),
        None,
        None,
    )
    .await?;
    require_pinned_member(&log, target, saved)?;
    Ok(log)
}

fn require_pinned_member(
    log: &VerifiedLog,
    target: RecoveryTarget,
    saved: &Pin,
) -> Result<(), RecoveryError> {
    if log.device(target.device).is_none() || log.record().epoch != saved.epoch {
        return Err(RecoveryError::Unconfirmed);
    }
    Ok(())
}

async fn load_member_key(
    records: &Records<'_>,
    vault: Arc<dyn Vault>,
    pin: Pin,
) -> Result<Zeroizing<[u8; 32]>, RecoveryError> {
    Ok(tokio::time::timeout(
        RECORD_VAULT_TIMEOUT,
        records.prepare_selected(move || key_handoff::load_pinned(&*vault, &pin)),
    )
    .await
    .map_err(|_| RecoveryError::KeyStorageTimeout)???)
}

/// Verify continuity without advancing the checkpoint or replaying a mutation.
#[cfg(target_os = "macos")]
pub(super) async fn verify_returning_member(
    records: Records<'_>,
    vault: Arc<dyn Vault>,
    data: &Path,
    target: RecoveryTarget,
) -> Result<Pin, RecoveryError> {
    if !target.returning {
        return Err(RecoveryError::Unconfirmed);
    }
    let records = records.select_owner(target.scope, target.device).await?;
    let storage = data.to_owned();
    let pins = records
        .prepare_selected(move || PinStore::open(&storage, target.pin_scope()))
        .await??;
    let saved = records.prepare_selected(move || pins.load()).await??;
    if saved.counter == 0 || saved.head_revision.is_none() || saved.key_ref.is_none() {
        return Err(RecoveryError::Unconfirmed);
    }
    let log = verify_pinned_member_log(&records, target, &saved).await?;
    let key = load_member_key(&records, vault, saved).await?;
    confirm_content_key(&records, &log, &key).await?;
    Ok(saved)
}

pub(super) fn pin_for_log(
    scope: PinScope,
    genesis_key: [u8; 32],
    log: &VerifiedLog,
    key_ref: Option<KeyRef>,
) -> Pin {
    Pin {
        scope,
        genesis_key,
        counter: log.tip().0,
        entry_hash: log.tip().1,
        epoch: log.record().epoch,
        recovery_generation: log.record().generation,
        head_revision: log.head().map(|head| head.revision()),
        key_ref,
    }
}

pub(super) async fn confirm_content_key(
    records: &Records<'_>,
    log: &VerifiedLog,
    key: &[u8; 32],
) -> Result<(), RecoveryError> {
    let head = log.head().ok_or(RecoveryError::Unconfirmed)?;
    let epoch = log.record().epoch;
    let reference = *head.manifest();
    let header = UnitHeader {
        epoch,
        origin: head.revision(),
        id: reference.id,
        position: UnitPosition::Manifest,
    };
    let manifest = records
        .read_retained_unit(*log.scope(), epoch, &reference)
        .await?;
    drop(Zeroizing::new(open(
        log.scope(),
        key,
        &header,
        &reference,
        &manifest,
    )?));
    Ok(())
}

fn check_genesis(saved: Option<&Pin>, genesis: [u8; 32]) -> Result<(), RecoveryError> {
    if saved.is_some_and(|pin| pin.genesis_key != genesis) {
        return Err(RecoveryError::PinMismatch);
    }
    Ok(())
}

pub(super) async fn verify_log(
    records: &Records<'_>,
    scope: Scope,
    genesis: [u8; 32],
    saved: Option<&Pin>,
    challenge: Option<(Id, Digest)>,
    exact_entry: Option<&SignedEntry>,
) -> Result<VerifiedLog, RecoveryError> {
    replay_log(
        records,
        scope,
        genesis,
        saved,
        challenge,
        ReplayStart::genesis(exact_entry, false),
    )
    .await
    .map(|(log, _)| log)
}

#[cfg(target_os = "macos")]
pub(super) async fn verify_installed_baseline(
    records: &Records<'_>,
    original: Pin,
    current: Pin,
    log: &VerifiedLog,
    key: &[u8; 32],
) -> Result<super::setup::exchange::Integrated, RecoveryError> {
    if pin_for_log(
        current.scope,
        log.creator().signing_key,
        log,
        current.key_ref,
    ) != current
    {
        return Err(RecoveryError::PinMismatch);
    }
    if original == current {
        return super::reconstruct::read_installed_baseline(records, log, key).await;
    }
    if original.scope != current.scope
        || original.genesis_key != current.genesis_key
        || original.epoch != current.epoch
        || original.key_ref != current.key_ref
        || original.counter >= current.counter
    {
        return Err(RecoveryError::PinMismatch);
    }
    let mut baseline = None;
    let (verified, _) = replay_log(
        records,
        *log.scope(),
        current.genesis_key,
        Some(&original),
        None,
        ReplayStart {
            installed: Some(InstalledReplay {
                current,
                key,
                baseline: &mut baseline,
            }),
            ..ReplayStart::genesis(None, false)
        },
    )
    .await?;
    if pin_for_log(
        current.scope,
        current.genesis_key,
        &verified,
        current.key_ref,
    ) != current
    {
        return Err(RecoveryError::PinMismatch);
    }
    baseline.ok_or(RecoveryError::Unconfirmed)
}

#[cfg(target_os = "macos")]
struct InstalledReplay<'a> {
    current: Pin,
    key: &'a [u8; 32],
    baseline: &'a mut Option<super::setup::exchange::Integrated>,
}

const MAX_CACHED_FOLLOWING_BYTES: usize = 16 * 1024 * 1024;

struct ReplayStart<'a> {
    log: Option<VerifiedLog>,
    measured_bytes: Option<usize>,
    exact_entry: Option<&'a SignedEntry>,
    #[cfg(target_os = "macos")]
    installed: Option<InstalledReplay<'a>>,
}

impl<'a> ReplayStart<'a> {
    fn genesis(exact_entry: Option<&'a SignedEntry>, measure: bool) -> Self {
        Self {
            log: None,
            measured_bytes: measure.then_some(0),
            exact_entry,
            #[cfg(target_os = "macos")]
            installed: None,
        }
    }
}

async fn replay_log(
    records: &Records<'_>,
    scope: Scope,
    genesis: [u8; 32],
    saved: Option<&Pin>,
    challenge: Option<(Id, Digest)>,
    start: ReplayStart<'_>,
) -> Result<(VerifiedLog, Option<usize>), RecoveryError> {
    check_genesis(saved, genesis)?;
    let ReplayStart {
        mut log,
        mut measured_bytes,
        exact_entry,
        #[cfg(target_os = "macos")]
        mut installed,
    } = start;
    let mut anchor = log.as_ref().map(|base| base.tip().1);
    let seeded = anchor.is_some();
    if seeded && (saved.is_none() || challenge.is_some() || exact_entry.is_some()) {
        return Err(RecoveryError::InvalidPacket);
    }
    let mut tip = challenge.map(|(_, tip)| tip);
    #[cfg(target_os = "macos")]
    if let Some(install) = &installed {
        tip = Some(install.current.entry_hash);
    }
    let mut pin_matched = saved.is_none() || seeded;
    let mut entry_matched = exact_entry.is_none();
    loop {
        let request = RecoveryLogRequest::new(scope, anchor, 128, challenge.map(|(id, _)| id))?;
        let page = records
            .read_recovery_log(request, challenge.map(|(_, tip)| tip))
            .await?;
        // Member pages can advance while we read. Verify through the first
        // advertised tip, not a moving target. Candidate pages are challenge-bound.
        let first = tip.is_none();
        let target = *tip.get_or_insert(page.tip);
        if page.entries.is_empty() {
            return if seeded && first && anchor == Some(target) {
                Ok((log.ok_or(RecoveryError::InvalidPacket)?, measured_bytes))
            } else {
                Err(RecoveryError::Unconfirmed)
            };
        }
        for (entry, descriptor) in page.entries {
            match &mut log {
                Some(log) => log.replay_item(&entry, descriptor)?,
                None => {
                    log = Some(VerifiedLog::from_genesis(
                        scope,
                        genesis,
                        &entry,
                        descriptor.ok_or(RecoveryError::InvalidPacket)?,
                    )?)
                }
            }
            // Genesis, the first publication and the bounded roster have separate limits.
            if entry.body().counter() > 1
                && matches!(
                    entry.body().transition,
                    Transition::Publication { .. } | Transition::RecoveryReplacement { .. }
                )
            {
                measured_bytes = measured_bytes
                    .map(|bytes| {
                        bytes
                            + entry.encode().len()
                            + descriptor.map_or(0, |record| record.encode().len())
                    })
                    .filter(|&bytes| bytes <= MAX_CACHED_FOLLOWING_BYTES);
            }
            let projection = log.as_ref().ok_or(RecoveryError::InvalidPacket)?;
            let (counter, hash) = projection.tip();
            if let Some(pin) = saved.filter(|pin| pin.counter == counter) {
                if hash != pin.entry_hash
                    || projection.record().epoch != pin.epoch
                    || projection.record().generation != pin.recovery_generation
                    || projection.head().map(|head| head.revision()) != pin.head_revision
                {
                    return Err(RecoveryError::PinMismatch);
                }
                pin_matched = true;
                #[cfg(target_os = "macos")]
                if let Some(install) = &mut installed {
                    *install.baseline = Some(
                        super::reconstruct::read_installed_baseline(
                            records,
                            projection,
                            install.key,
                        )
                        .await?,
                    );
                }
            }
            entry_matched |= exact_entry == Some(&entry);
            if hash == target {
                if !pin_matched {
                    return Err(RecoveryError::PinMismatch);
                }
                if !entry_matched {
                    return Err(RecoveryError::Unconfirmed);
                }
                return Ok((log.ok_or(RecoveryError::InvalidPacket)?, measured_bytes));
            }
        }
        let current = log.as_ref().ok_or(RecoveryError::InvalidPacket)?.tip().1;
        if current == page.tip {
            return Err(RecoveryError::Unconfirmed);
        }
        anchor = Some(current);
    }
}
