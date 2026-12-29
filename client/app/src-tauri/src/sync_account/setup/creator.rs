use std::{fmt, io, num::NonZeroU64, path::Path, sync::Arc};

use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest as _, Sha256};
use situate_core::{
    sync_mutation_journal::{
        MutationJournal, MutationKey, PendingMutation, ReservationJournalState,
    },
    sync_pin::{KeyRef, Pin, PinScope, PinStore},
};
use situate_sync_protocol::{
    CreatorLogPage, GenesisReceipt, GenesisRequest, GenesisSubmission, Id, LocalRecoveryRecipient,
    ReservationReceipt, ReservationRejection, ReservationResponse, Scope, SessionIdentity,
    Transition, UuidV4, VerifiedLog,
};
use uuid::{Builder, Uuid};
use zeroize::Zeroizing;

use crate::sync_account::{
    client::{RECORD_VAULT_TIMEOUT, Vault},
    records::{RecordError, Records},
    recovery::key_handoff,
    reservation::ReservationOwner,
};

#[cfg(any(target_vendor = "apple", windows))]
use crate::{
    device_secret::Store,
    sync_account::{Service, client::VAULT},
};

use super::{ConfirmedSetup, SetupDraft};

#[cfg(any(target_vendor = "apple", windows))]
const DEVICE_VAULT: Store = Store::new(
    "dev.situate.sync-creator-device.local.v1",
    "Situate synchronization device key",
);

#[derive(Clone, Copy)]
pub(crate) struct CreatorTarget {
    pub(crate) binding: Uuid,
    pub(crate) scope: Scope,
    pub(crate) device: UuidV4,
}

impl CreatorTarget {
    pub(in crate::sync_account) fn pin_scope(self) -> PinScope {
        PinScope {
            binding: self.binding,
            service: self.scope.service,
            account: Uuid::from_bytes(*self.scope.account.as_bytes()),
            copy: Uuid::from_bytes(*self.scope.copy.as_bytes()),
            device: Uuid::from_bytes(*self.device.as_bytes()),
        }
    }

    fn mutation_key(self, operation: Id) -> MutationKey {
        let scope = self.pin_scope();
        MutationKey {
            action: 0,
            operation,
            service: scope.service,
            account: scope.account,
            copy: Some(scope.copy),
            device: scope.device,
        }
    }
}

pub(crate) enum GenesisAttempt {
    Start(Arc<ConfirmedSetup>),
    /// A missing receipt leaves the original request pending.
    Lookup,
    /// Resubmit only the durable action 0 packet, without provisioning new keys.
    Retry,
}

/// The durably pinned, verified genesis before first publication.
pub(crate) struct VerifiedCreator {
    pub(crate) pin: Pin,
    pub(crate) log: VerifiedLog,
    pub(crate) signing: Ed25519KeyPair,
    pub(crate) content_key: Zeroizing<[u8; 32]>,
}

pub(crate) enum GenesisState {
    Idle,
    Pending(Id),
    Ready(Box<VerifiedCreator>),
}

#[derive(Debug)]
pub(crate) enum GenesisError {
    Unavailable,
    ScopeMismatch,
    Conflict,
    Unconfirmed,
    Rejected(ReservationRejection),
    KeyStorage,
    KeyStorageTimeout,
    Storage(io::Error),
    Transport(RecordError),
}

impl fmt::Display for GenesisError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(error) => write!(f, "creator storage: {error}"),
            Self::Transport(error) => write!(f, "creator request: {error:?}"),
            Self::Rejected(reason) => write!(f, "creator genesis rejected: {reason:?}"),
            _ => write!(f, "{self:?}"),
        }
    }
}

impl std::error::Error for GenesisError {}

impl From<io::Error> for GenesisError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<RecordError> for GenesisError {
    fn from(error: RecordError) -> Self {
        Self::Transport(error)
    }
}

impl From<situate_sync_protocol::Error> for GenesisError {
    fn from(_: situate_sync_protocol::Error) -> Self {
        Self::Unconfirmed
    }
}

#[cfg(any(target_vendor = "apple", windows))]
impl Service {
    /// Generates keys only for a reserved binding without a pending mutation or completed genesis.
    pub(crate) async fn prepare_creator_setup(
        &self,
        data: &Path,
        email: &str,
        target: CreatorTarget,
        operation: Id,
        lease: Arc<std::fs::File>,
    ) -> Result<SetupDraft, GenesisError> {
        prepare_draft(
            self.creator_records(data, email, lease)?,
            data,
            target,
            operation,
        )
        .await
    }

    fn creator_records(
        &self,
        data: &Path,
        email: &str,
        lease: Arc<std::fs::File>,
    ) -> Result<Records<'_>, GenesisError> {
        let client = self.client.as_deref().ok_or(GenesisError::Unavailable)?;
        client
            .records(data, Arc::new(VAULT), email)
            .map(|records| records.with_binding_lease(lease))
            .map_err(|_| GenesisError::Unavailable)
    }

    pub(crate) async fn creator_genesis(
        &self,
        data: &Path,
        email: &str,
        target: CreatorTarget,
        attempt: GenesisAttempt,
        lease: Arc<std::fs::File>,
    ) -> Result<GenesisState, GenesisError> {
        coordinate(
            self.creator_records(data, email, lease)?,
            data,
            target,
            attempt,
            Arc::new(DEVICE_VAULT),
            Arc::new(key_handoff::KEY_VAULT),
        )
        .await
    }
}

pub(in crate::sync_account) async fn prepare_draft(
    records: Records<'_>,
    data: &Path,
    target: CreatorTarget,
    operation: Id,
) -> Result<SetupDraft, GenesisError> {
    let records = records.select_owner(target.scope, target.device).await?;
    let path = data.to_owned();
    records
        .prepare_selected(move || {
            let journal = MutationJournal::open(&path, target.binding)?;
            let pins = PinStore::open(&path, target.pin_scope())?;
            new_draft(&journal, &pins, target, operation)
        })
        .await?
}

fn new_draft(
    journal: &MutationJournal,
    pins: &PinStore,
    target: CreatorTarget,
    operation: Id,
) -> Result<SetupDraft, GenesisError> {
    require_reservation(journal, target)?;
    if journal.creator_completion()?.is_some()
        || journal.pending()?.is_some()
        || load_pin(pins)?.is_some()
    {
        return Err(GenesisError::Conflict);
    }
    if let Some(marker) = journal.creator_provisioning()? {
        provisioning_pin(target, &marker)?;
    }
    Ok(SetupDraft::new(
        target.binding,
        target.scope,
        target.device,
        operation,
    )?)
}

struct Candidate {
    pin: Pin,
    keys: Keys,
    pending: Option<PendingMutation>,
}

pub(in crate::sync_account) async fn coordinate(
    records: Records<'_>,
    data: &Path,
    target: CreatorTarget,
    attempt: GenesisAttempt,
    device_vault: Arc<dyn Vault>,
    content_vault: Arc<dyn Vault>,
) -> Result<GenesisState, GenesisError> {
    let records = records.select_owner(target.scope, target.device).await?;
    #[cfg(sync_smoke)]
    crate::native_smoke::sync::publication_trace("sync-genesis-owner-selected");
    let lookup = matches!(attempt, GenesisAttempt::Lookup);
    let path = data.to_owned();
    let (journal, pins, prepared) = tokio::time::timeout(
        RECORD_VAULT_TIMEOUT,
        records.prepare_selected(move || {
            let journal = MutationJournal::open(&path, target.binding)?;
            let pins = PinStore::open(&path, target.pin_scope())?;
            let prepared = prepare(
                &journal,
                &pins,
                target,
                attempt,
                &*device_vault,
                &*content_vault,
            )?;
            Ok::<_, GenesisError>((journal, pins, prepared))
        }),
    )
    .await
    .map_err(|_| GenesisError::KeyStorageTimeout)???;

    let Some(Candidate { pin, keys, pending }) = prepared else {
        return Ok(GenesisState::Idle);
    };
    #[cfg(sync_smoke)]
    crate::native_smoke::sync::publication_trace("sync-genesis-keys-ready");
    if let Some(pending) = &pending {
        let operation = pending.key().operation;
        let receipt = if lookup {
            records
                .read_genesis_receipt(target.scope, operation)
                .await?
        } else {
            let submission = submission(target, pending)?;
            #[cfg(sync_smoke)]
            crate::native_smoke::sync::publication_trace("sync-genesis-submit-request");
            records.submit_genesis(submission).await?
        };
        match receipt {
            GenesisReceipt::NotRecorded => return Ok(GenesisState::Pending(operation)),
            // Keep the original intent; a rejected setup cannot replace the bound reservation.
            GenesisReceipt::Rejected(reason) => return Err(GenesisError::Rejected(reason)),
            GenesisReceipt::Committed { entry_hash } if entry_hash == pin.entry_hash => (),
            GenesisReceipt::Committed { .. } => return Err(GenesisError::Unconfirmed),
        }
    }
    let page = records.read_initial_creator_log(target.scope).await?;
    let log = verify_page(target, &pin, &keys, pending.as_ref(), &page)?;
    if let Some(pending) = pending {
        records
            .prepare_selected(move || {
                match load_pin(&pins)? {
                    None => pins.initialize_new(&pin)?,
                    Some(saved) if saved == pin => (),
                    Some(_) => return Err(GenesisError::Conflict),
                }
                journal.record_creator_completion(&pending, pin.entry_hash)?;
                Ok::<_, GenesisError>(())
            })
            .await??;
    }
    Ok(GenesisState::Ready(Box::new(VerifiedCreator {
        pin,
        log,
        signing: keys.device.signing,
        content_key: keys.content,
    })))
}

fn prepare(
    journal: &MutationJournal,
    pins: &PinStore,
    target: CreatorTarget,
    attempt: GenesisAttempt,
    device_vault: &dyn Vault,
    content_vault: &dyn Vault,
) -> Result<Option<Candidate>, GenesisError> {
    require_reservation(journal, target)?;
    let pending = journal.pending()?;
    let saved = load_pin(pins)?;
    let completion = journal.creator_completion()?;
    if let Some((key, hash)) = completion
        && (key != target.mutation_key(key.operation)
            || saved.is_none_or(|pin| pin.entry_hash != hash)
            || pending.as_ref().is_some_and(|packet| packet.key() != key))
    {
        return Err(GenesisError::Conflict);
    }
    let start = if let GenesisAttempt::Start(confirmed) = attempt {
        if pending.is_some() || saved.is_some() {
            return Err(GenesisError::Conflict);
        }
        if confirmed.binding != target.binding
            || confirmed.scope != target.scope
            || confirmed.device != target.device
        {
            return Err(GenesisError::ScopeMismatch);
        }
        let request = GenesisRequest::Submit(Box::new(confirmed.genesis_submission()?));
        let packet = PendingMutation::new(
            target.binding,
            target.mutation_key(request.operation()),
            request.encode(),
        )?;
        Some((packet, confirmed))
    } else {
        None
    };
    if let Some(marker) = journal.creator_provisioning()?
        && !start.as_ref().is_some_and(|(packet, _)| *packet == marker)
    {
        let pin = provisioning_pin(target, &marker)?;
        // A crash after arming can leave both records. Only the marker is disposable then.
        match (&pending, saved, completion) {
            (None, None, None) => remove_keys(device_vault, content_vault, &pin)?,
            (Some(packet), None, None) if *packet == marker => (),
            _ => return Err(GenesisError::Conflict),
        }
        journal.clear_creator_provisioning(&marker)?;
    }
    let (pending, confirmed) = match (start, pending, saved) {
        (Some((packet, confirmed)), _, _) => (packet, Some(confirmed)),
        (_, Some(pending), _) => (pending, None),
        (_, None, Some(pin)) => {
            let keys = load_keys(device_vault, content_vault, &pin, None)?;
            return Ok(Some(Candidate {
                pin,
                keys,
                pending: None,
            }));
        }
        (_, None, None) => return Ok(None),
    };
    let submission = submission(target, &pending)?;
    let pin = genesis_pin(target, &submission, pending.body());
    if saved.is_some_and(|saved| saved != pin) {
        return Err(GenesisError::Conflict);
    }
    if confirmed.is_some() {
        journal.record_creator_provisioning(&pending)?;
    }
    let keys = load_keys(device_vault, content_vault, &pin, confirmed.as_deref())?;
    let genesis_key = verify_local_keys(target, &pin, &keys)?;
    let log = VerifiedLog::from_genesis(
        target.scope,
        genesis_key,
        submission.entry(),
        submission.attachment().record,
    )?;
    verify_checkpoint(&pin, &keys, target, &log)?;
    if confirmed.is_some() {
        journal.prepare(&pending)?;
        journal.clear_creator_provisioning(&pending)?;
    }
    Ok(Some(Candidate {
        pin,
        keys,
        pending: Some(pending),
    }))
}

fn provisioning_pin(target: CreatorTarget, marker: &PendingMutation) -> Result<Pin, GenesisError> {
    let submission = submission(target, marker)?;
    let pin = genesis_pin(target, &submission, marker.body());
    VerifiedLog::from_genesis(
        target.scope,
        pin.genesis_key,
        submission.entry(),
        submission.attachment().record,
    )?;
    Ok(pin)
}

fn remove_keys(
    device_vault: &dyn Vault,
    content_vault: &dyn Vault,
    pin: &Pin,
) -> Result<(), GenesisError> {
    let reference = pin.key_ref.ok_or(GenesisError::KeyStorage)?;
    let name = key_handoff::address(pin, reference);
    device_vault
        .remove(&format!("signing-{name}"))
        .and_then(|()| device_vault.remove(&format!("hpke-{name}")))
        .and_then(|()| content_vault.remove(&name))
        .map_err(|_| GenesisError::KeyStorage)
}

fn load_pin(pins: &PinStore) -> io::Result<Option<Pin>> {
    match pins.load() {
        Ok(pin) => Ok(Some(pin)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn require_reservation(
    journal: &MutationJournal,
    target: CreatorTarget,
) -> Result<(), GenesisError> {
    let ReservationJournalState::Resolved { key, body } = journal.reservation_state()? else {
        return Err(GenesisError::ScopeMismatch);
    };
    let owner = ReservationOwner {
        service: target.scope.service,
        identity: SessionIdentity {
            account: target.scope.account,
            device: target.device,
        },
    };
    if key != owner.key(key.operation)
        || ReservationResponse::decode(owner.request(key.operation), &body)?
            != ReservationResponse::Receipt(ReservationReceipt::Committed {
                copy: target.scope.copy,
            })
    {
        return Err(GenesisError::ScopeMismatch);
    }
    Ok(())
}

fn submission(
    target: CreatorTarget,
    pending: &PendingMutation,
) -> Result<GenesisSubmission<'_>, GenesisError> {
    let key = pending.key();
    if key != target.mutation_key(key.operation) {
        return Err(GenesisError::Conflict);
    }
    let request = GenesisRequest::decode(pending.body())?;
    if request.scope() != target.scope
        || request.operation() != key.operation
        || request.encode() != pending.body()
    {
        return Err(GenesisError::Unconfirmed);
    }
    let GenesisRequest::Submit(submission) = request else {
        return Err(GenesisError::Unconfirmed);
    };
    if submission.entry().body().actor != target.device
        || !matches!(
            submission.entry().body().transition,
            Transition::Genesis { restart: None, .. }
        )
    {
        return Err(GenesisError::Unconfirmed);
    }
    submission.attachment().verify_ciphertext(&target.scope)?;
    Ok(*submission)
}

fn genesis_pin(target: CreatorTarget, submission: &GenesisSubmission<'_>, body: &[u8]) -> Pin {
    let Transition::Genesis { creator, .. } = submission.entry().body().transition else {
        unreachable!("checked ordinary genesis");
    };
    // The journal body recovers the same slot whether provisioning or pending.
    let digest = Sha256::new()
        .chain_update(b"situate-creator-key-reference-v1")
        .chain_update(target.binding.as_bytes())
        .chain_update(body)
        .finalize();
    let key_ref = KeyRef::new(
        Builder::from_random_bytes(digest[..16].try_into().expect("SHA-256 prefix")).into_uuid(),
    );
    let record = submission.attachment().record;
    Pin {
        scope: target.pin_scope(),
        genesis_key: creator.signing_key,
        counter: 0,
        entry_hash: submission.entry().hash(&target.scope),
        epoch: record.epoch,
        recovery_generation: record.generation,
        head_revision: None,
        key_ref,
    }
}

struct Keys {
    device: CreatorDeviceKeys,
    content: Zeroizing<[u8; 32]>,
}

pub(in crate::sync_account) struct CreatorDeviceKeys {
    pub scope: PinScope,
    pub epoch: NonZeroU64,
    pub key_ref: KeyRef,
    pub signing: Ed25519KeyPair,
    pub hpke: Zeroizing<[u8; 32]>,
}

#[cfg(any(target_vendor = "apple", windows))]
pub(in crate::sync_account) fn published_creator_pin(
    data: &Path,
    scope: PinScope,
) -> io::Result<Option<Pin>> {
    let Some(binding) = MutationJournal::creator_binding(
        data,
        scope.service,
        scope.account,
        scope.copy,
        scope.device,
    )?
    else {
        return Ok(None);
    };
    let pin = PinStore::open(data, PinScope { binding, ..scope })?.load()?;
    if pin.head_revision.is_none() || pin.key_ref.is_none() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(pin))
}

/// The verified creator pin identifies the initial device slots. A later content
/// epoch does not identify those slots. The caller must check the verified roster.
#[cfg(any(target_vendor = "apple", windows))]
pub(in crate::sync_account) fn lookup_creator_device_keys(
    pin: &Pin,
) -> Result<CreatorDeviceKeys, GenesisError> {
    if pin.epoch.get() != 1 {
        return Err(GenesisError::ScopeMismatch);
    }
    load_device_keys(&DEVICE_VAULT, pin, None)
}

fn load_device_keys(
    device_vault: &dyn Vault,
    pin: &Pin,
    confirmed: Option<&ConfirmedSetup>,
) -> Result<CreatorDeviceKeys, GenesisError> {
    let reference = pin.key_ref.ok_or(GenesisError::KeyStorage)?;
    let name = key_handoff::address(pin, reference);
    let signing = read_key(
        device_vault,
        &format!("signing-{name}"),
        confirmed.map(|value| &*value.signing_seed),
    )?;
    let hpke = read_key(
        device_vault,
        &format!("hpke-{name}"),
        confirmed.map(|value| &*value.hpke_secret),
    )?;
    let signing =
        Ed25519KeyPair::from_seed_unchecked(&*signing).map_err(|_| GenesisError::KeyStorage)?;
    if signing.public_key().as_ref() != pin.genesis_key {
        return Err(GenesisError::Unconfirmed);
    }
    Ok(CreatorDeviceKeys {
        scope: pin.scope,
        epoch: pin.epoch,
        key_ref: reference,
        signing,
        hpke,
    })
}

fn load_keys(
    device_vault: &dyn Vault,
    content_vault: &dyn Vault,
    pin: &Pin,
    confirmed: Option<&ConfirmedSetup>,
) -> Result<Keys, GenesisError> {
    let device = load_device_keys(device_vault, pin, confirmed)?;
    let name = key_handoff::address(pin, device.key_ref);
    let content = read_key(
        content_vault,
        &name,
        confirmed.map(|value| &*value.content_key),
    )?;
    Ok(Keys { device, content })
}

fn read_key(
    vault: &dyn Vault,
    slot: &str,
    expected: Option<&[u8; 32]>,
) -> Result<Zeroizing<[u8; 32]>, GenesisError> {
    let read = || {
        vault
            .read(slot)
            .map(|key| key.map(Zeroizing::new))
            .map_err(|_| GenesisError::KeyStorage)
    };
    let key = match (read()?, expected) {
        (Some(existing), _) => existing,
        (None, Some(expected)) => {
            vault
                .write(slot, expected)
                .map_err(|_| GenesisError::KeyStorage)?;
            read()?.ok_or(GenesisError::KeyStorage)?
        }
        (None, None) => return Err(GenesisError::KeyStorage),
    };
    if expected.is_some_and(|expected| &*key != expected) {
        return Err(GenesisError::KeyStorage);
    }
    Ok(key)
}

fn verify_local_keys(
    target: CreatorTarget,
    pin: &Pin,
    keys: &Keys,
) -> Result<[u8; 32], GenesisError> {
    let public: [u8; 32] = keys
        .device
        .signing
        .public_key()
        .as_ref()
        .try_into()
        .map_err(|_| GenesisError::KeyStorage)?;
    if public != pin.genesis_key
        || pin.scope != target.pin_scope()
        || keys.device.scope != pin.scope
        || keys.device.epoch != pin.epoch
    {
        return Err(GenesisError::Unconfirmed);
    }
    Ok(public)
}

fn verify_checkpoint(
    pin: &Pin,
    keys: &Keys,
    target: CreatorTarget,
    log: &VerifiedLog,
) -> Result<(), GenesisError> {
    let recipient = LocalRecoveryRecipient::from_local_keys(
        target.device,
        &keys.device.signing,
        &keys.device.hpke,
    )?;
    if *log.creator() != recipient.record()
        || log.tip() != (0, pin.entry_hash)
        || pin.counter != 0
        || pin.head_revision.is_some()
        || log.record().epoch != pin.epoch
        || log.record().generation != pin.recovery_generation
    {
        return Err(GenesisError::Unconfirmed);
    }
    Ok(())
}

fn verify_page(
    target: CreatorTarget,
    pin: &Pin,
    keys: &Keys,
    pending: Option<&PendingMutation>,
    page: &CreatorLogPage,
) -> Result<VerifiedLog, GenesisError> {
    if let Some(pending) = pending {
        let submission = submission(target, pending)?;
        if page.genesis.as_ref()
            != Some(&(submission.entry().clone(), submission.attachment().record))
        {
            return Err(GenesisError::Unconfirmed);
        }
    }
    let genesis_key = verify_local_keys(target, pin, keys)?;
    let log = page.verify_complete(target.scope, genesis_key, None)?;
    verify_checkpoint(pin, keys, target, &log)?;
    Ok(log)
}

#[cfg(test)]
mod tests;
