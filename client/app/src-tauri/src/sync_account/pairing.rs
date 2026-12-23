use std::{
    future::Future,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::Ed25519KeyPair,
};
use situate_core::sync_pin::PinScope;
use situate_sync_protocol::{
    DeviceRecord, Id, LocalRecoveryRecipient, PAIRING_LIFETIME_SECONDS, PairingAction,
    PairingContext, PairingPhase, PairingRequest, PairingResponse, PairingRole, PairingTranscript,
    PairingValue, PairingView, Scope, UuidV4,
    pairing_envelope::{
        LocalPairingConfirmation, PairingEpochKey, open_pairing_candidate, seal_pairing_envelope,
        sign_pairing_confirmation,
    },
};
use zeroize::Zeroizing;

use super::{
    Service,
    client::{Client, VAULT, Vault},
    records::{RecordError, Records},
    recovery::{
        RecoveryError, RecoveryTarget, confirm_content_key, key_handoff, load_verified_member,
    },
};

#[cfg(any(target_vendor = "apple", windows, test))]
pub(crate) mod actor;
mod admission;
mod cancellation;
#[cfg(test)]
pub(super) mod tests;

pub(crate) use admission::{PairingAdmission, PairingResume};

/// The selected local binding, never inferred from an inbox or grant.
#[derive(Clone, Copy)]
pub(crate) struct PairingTarget {
    pub binding: uuid::Uuid,
    pub scope: Scope,
    pub device: UuidV4,
    pub returning: bool,
}

/// Borrow the already persisted keys for this local binding and device.
pub(crate) struct PairingKeys<'a> {
    pub scope: PinScope,
    pub signing: &'a Ed25519KeyPair,
    pub hpke: &'a [u8; 32],
}

#[derive(Debug)]
pub(crate) enum PairingError {
    Unavailable,
    Busy,
    AccountBusy,
    Closed,
    Expired,
    ScopeMismatch,
    InvalidReply,
    NotCompared,
    Pending,
    NoPending,
    Unconfirmed,
    Rejected,
    Storage(io::Error),
    Transport(RecordError),
    Protocol(situate_sync_protocol::Error),
    Checkpoint(Box<RecoveryError>),
}

impl From<io::Error> for PairingError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<RecordError> for PairingError {
    fn from(error: RecordError) -> Self {
        Self::Transport(error)
    }
}
impl From<situate_sync_protocol::Error> for PairingError {
    fn from(error: situate_sync_protocol::Error) -> Self {
        Self::Protocol(error)
    }
}
impl From<RecoveryError> for PairingError {
    fn from(error: RecoveryError) -> Self {
        Self::Checkpoint(Box::new(error))
    }
}

/// A mailbox row is a selection hint, not a local workspace or authorization.
pub(crate) struct PairingOffer(PairingView);

impl PairingOffer {
    pub(crate) fn attempt(&self) -> Id {
        self.0.context.attempt
    }
    pub(crate) fn requester(&self) -> UuidV4 {
        self.0.context.recipient.device
    }
}

/// Display this code on the local device; no API accepts a code from the relay.
pub(crate) struct ComparisonCode(Zeroizing<String>);

impl ComparisonCode {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ComparisonDecision {
    Matches,
    DoesNotMatch,
}

#[derive(Clone)]
struct Selection {
    client: Arc<Client>,
    account_vault: Arc<dyn Vault>,
    data: PathBuf,
    email: String,
    target: PairingTarget,
    key_vault: Arc<dyn Vault>,
    #[cfg(any(target_vendor = "apple", windows))]
    dispatch: Option<WorkspaceDispatch>,
}

#[cfg(any(target_vendor = "apple", windows))]
#[derive(Clone)]
struct WorkspaceDispatch {
    allowed: Arc<dyn Fn() -> bool + Send + Sync>,
    lease: Arc<std::fs::File>,
}

impl Selection {
    async fn records(&self) -> Result<Records<'_>, PairingError> {
        let records = self
            .client
            .records(&self.data, self.account_vault.clone(), &self.email)
            .map_err(|_| PairingError::Unavailable)?;
        #[cfg(any(target_vendor = "apple", windows))]
        let records = match &self.dispatch {
            Some(dispatch) => records
                .with_binding_lease(dispatch.lease.clone())
                .with_dispatch_check(dispatch.allowed.as_ref())?,
            None => records,
        };
        Ok(records
            .select_owner(self.target.scope, self.target.device)
            .await?)
    }
}

impl PairingTarget {
    fn as_member(self) -> RecoveryTarget {
        RecoveryTarget {
            binding: self.binding,
            scope: self.scope,
            device: self.device,
            returning: true,
        }
    }

    pub(crate) fn pin_scope(self) -> PinScope {
        self.as_member().pin_scope()
    }

    fn local_device(self, keys: &PairingKeys<'_>) -> Result<DeviceRecord, PairingError> {
        if self.pin_scope() != keys.scope {
            return Err(PairingError::ScopeMismatch);
        }
        Ok(LocalRecoveryRecipient::from_local_keys(self.device, keys.signing, keys.hpke)?.record())
    }
}

impl Service {
    fn pairing_selection(
        &self,
        data: &Path,
        email: &str,
        target: PairingTarget,
    ) -> Result<Selection, PairingError> {
        Ok(Selection {
            client: self.client.clone().ok_or(PairingError::Unavailable)?,
            account_vault: Arc::new(VAULT),
            data: data.to_owned(),
            email: email.to_owned(),
            target,
            key_vault: Arc::new(key_handoff::KEY_VAULT),
            #[cfg(any(target_vendor = "apple", windows))]
            dispatch: None,
        })
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) fn workspace_pairing(
        &self,
        data: &Path,
        email: &str,
        target: PairingTarget,
        allowed: Arc<dyn Fn() -> bool + Send + Sync>,
        lease: Arc<std::fs::File>,
    ) -> Result<WorkspacePairing, PairingError> {
        let mut selection = self.pairing_selection(data, email, target)?;
        selection.dispatch = Some(WorkspaceDispatch { allowed, lease });
        Ok(WorkspacePairing(selection))
    }

    pub(crate) async fn request_pairing(
        &self,
        data: &Path,
        email: &str,
        target: PairingTarget,
        approver: UuidV4,
        keys: &PairingKeys<'_>,
    ) -> Result<PairingAttempt, PairingError> {
        request(self.pairing_selection(data, email, target)?, approver, keys).await
    }

    pub(crate) async fn resume_pairing(
        &self,
        data: &Path,
        email: &str,
        target: PairingTarget,
        resume: PairingResume,
        keys: &PairingKeys<'_>,
    ) -> Result<PairingAdmission, PairingError> {
        admission::resume(self.pairing_selection(data, email, target)?, resume, keys).await
    }

    pub(crate) async fn resume_pairing_cancellation(
        &self,
        data: &Path,
        email: &str,
        target: PairingTarget,
    ) -> Result<(), PairingError> {
        cancellation::resume(self.pairing_selection(data, email, target)?).await
    }
}

#[cfg(any(target_vendor = "apple", windows))]
pub(super) struct WorkspacePairing(Selection);

#[cfg(any(target_vendor = "apple", windows))]
impl WorkspacePairing {
    pub(super) async fn records(&self) -> Result<Records<'_>, PairingError> {
        self.0.records().await
    }

    pub(super) async fn inbox(
        &self,
        after: Option<Id>,
        limit: u8,
    ) -> Result<Vec<PairingOffer>, PairingError> {
        let target = self.0.target;
        let records = self.records().await?;
        let PairingResponse::Inbox(contexts) = exchange(
            &records,
            target.scope,
            PairingAction::Inbox { after, limit },
        )
        .await?
        else {
            return Err(PairingError::InvalidReply);
        };
        contexts
            .into_iter()
            .map(|context| {
                if context.approver.device != target.device {
                    return Err(PairingError::ScopeMismatch);
                }
                Ok(PairingOffer(PairingView {
                    scope: target.scope,
                    context,
                }))
            })
            .collect()
    }

    pub(super) async fn select_offer(
        &self,
        after: Option<Id>,
        limit: u8,
        selected: Id,
    ) -> Result<PairingOffer, PairingError> {
        self.inbox(after, limit)
            .await?
            .into_iter()
            .find(|offer| offer.attempt() == selected)
            .ok_or(PairingError::Closed)
    }

    pub(super) async fn join(
        &self,
        offer: PairingOffer,
        keys: &PairingKeys<'_>,
    ) -> Result<PairingAttempt, PairingError> {
        join(self.0.clone(), offer, keys).await
    }
}

async fn request(
    selection: Selection,
    approver: UuidV4,
    keys: &PairingKeys<'_>,
) -> Result<PairingAttempt, PairingError> {
    let target = selection.target;
    let recipient = target.local_device(keys)?;
    let claim = Claim::take(target)?;
    let joined = Instant::now();
    let records = selection.records().await?;
    admission::check_new(&records, &selection).await?;
    let PairingResponse::Opened(context) = exchange(
        &records,
        target.scope,
        PairingAction::Open {
            approver,
            recipient,
        },
    )
    .await?
    else {
        return Err(PairingError::InvalidReply);
    };
    if context.approver.device != approver || context.recipient != recipient {
        return Err(PairingError::ScopeMismatch);
    }
    let view = PairingView {
        scope: target.scope,
        context,
    };
    let live = Live::begin(&records, view, PairingRole::Recipient, joined, claim).await?;
    drop(records);
    Ok(PairingAttempt {
        selection,
        view,
        live: Some(live),
    })
}

async fn join(
    selection: Selection,
    offer: PairingOffer,
    keys: &PairingKeys<'_>,
) -> Result<PairingAttempt, PairingError> {
    let target = selection.target;
    let view = offer.0;
    let local = target.local_device(keys)?;
    if view.scope != target.scope || view.context.approver != local {
        return Err(PairingError::ScopeMismatch);
    }
    let claim = Claim::take(target)?;
    let joined = Instant::now();
    let records = selection.records().await?;
    let data = selection.data.clone();
    if records
        .prepare_selected(move || cancellation::has_pending(&data, target))
        .await??
    {
        return Err(PairingError::Pending);
    }
    let (log, key, _) = load_verified_member(
        &records,
        selection.key_vault.clone(),
        &selection.data,
        target.as_member(),
    )
    .await?;
    log.check_pairing_view(&view)?;
    confirm_content_key(&records, &log, &key.content_key).await?;
    let live = Live::begin(&records, view, PairingRole::Approver, joined, claim).await?;
    drop(records);
    Ok(PairingAttempt {
        selection,
        view,
        live: Some(live),
    })
}

pub(crate) struct PairingAttempt {
    selection: Selection,
    view: PairingView,
    live: Option<Live>,
}

impl PairingAttempt {
    /// A pending phase is polled only when asked. A failed mailbox exchange
    /// terminates the local interaction; it never starts a fresh comparison.
    pub(crate) async fn poll_comparison(&mut self) -> Result<Option<ComparisonCode>, PairingError> {
        let live = self.live.take().ok_or(PairingError::Closed)?;
        let (mut live, records) = admit_action(live, &mut self.live, &self.selection).await?;
        let view = self.view;
        let result = live.deadline.run(live.poll(&records, &view)).await?;
        self.live = Some(live);
        Ok(result)
    }

    pub(crate) async fn confirm_comparison(
        &mut self,
        decision: ComparisonDecision,
        keys: &PairingKeys<'_>,
    ) -> Result<(), PairingError> {
        if matches!(decision, ComparisonDecision::DoesNotMatch) {
            return self.cancel().await;
        }
        let live = self.live.take().ok_or(PairingError::Closed)?;
        let view = self.view;
        live.deadline.check()?;
        let expected = match live.role {
            PairingRole::Approver => view.context.approver,
            PairingRole::Recipient => view.context.recipient,
        };
        if self.selection.target.local_device(keys)? != expected {
            return Err(PairingError::ScopeMismatch);
        }
        if !matches!(live.confirmed, Confirmation::None) {
            return Err(PairingError::Closed);
        }
        if live.transcript.comparison().is_none() {
            return Err(PairingError::NotCompared);
        }
        let (mut live, records) = admit_action(live, &mut self.live, &self.selection).await?;
        live.deadline
            .run(async {
                let comparison = live
                    .transcript
                    .comparison()
                    .ok_or(PairingError::NotCompared)?;
                live.deadline.check()?;
                live.confirmed = match live.role {
                    PairingRole::Approver => {
                        let local = LocalPairingConfirmation::record_after_user_comparison(
                            &comparison,
                            live.deadline.joined,
                        )?;
                        live.check_authorized(&records, view).await?;
                        Confirmation::Approver(Box::new(local))
                    }
                    PairingRole::Recipient => {
                        let signature = sign_pairing_confirmation(&comparison, keys.signing)?;
                        write(
                            &records,
                            &view,
                            PairingPhase::Confirmation,
                            PairingValue::Confirmation(signature),
                        )
                        .await?;
                        Confirmation::Recipient(signature)
                    }
                };
                Ok(())
            })
            .await?;
        self.live = Some(live);
        Ok(())
    }

    /// Send only after both confirmations and after rereading the exact current
    /// signed state and authenticating the approver's existing manifest key.
    pub(crate) async fn poll_approve(
        &mut self,
        keys: &PairingKeys<'_>,
    ) -> Result<bool, PairingError> {
        let live = self.live.take().ok_or(PairingError::Closed)?;
        let view = self.view;
        live.deadline.check()?;
        if self.selection.target.local_device(keys)? != view.context.approver {
            return Err(PairingError::ScopeMismatch);
        }
        if !matches!(live.confirmed, Confirmation::Approver(_)) {
            return Err(PairingError::NotCompared);
        }
        let (mut live, records) = admit_action(live, &mut self.live, &self.selection).await?;
        let sent = live
            .deadline
            .run(async {
                let Some(PairingValue::Confirmation(signature)) =
                    read(&records, &view, PairingPhase::Confirmation).await?
                else {
                    return Ok(false);
                };
                let (log, key, _) = load_verified_member(
                    &records,
                    self.selection.key_vault.clone(),
                    &self.selection.data,
                    self.selection.target.as_member(),
                )
                .await?;
                log.check_pairing_view(&view)?;
                confirm_content_key(&records, &log, &key.content_key).await?;
                let Confirmation::Approver(local) =
                    std::mem::replace(&mut live.confirmed, Confirmation::None)
                else {
                    return Err(PairingError::NotCompared);
                };
                let comparison = live
                    .transcript
                    .comparison()
                    .ok_or(PairingError::NotCompared)?;
                live.deadline.check()?;
                let grant = seal_pairing_envelope(
                    &comparison,
                    *local,
                    signature,
                    &log,
                    keys.signing,
                    keys.hpke,
                    PairingEpochKey {
                        scope: &view.scope,
                        epoch: view.context.epoch,
                        content_key: &key.content_key,
                    },
                )?;
                live.deadline.check()?;
                write(
                    &records,
                    &view,
                    PairingPhase::Grant,
                    PairingValue::Grant(Box::new(grant)),
                )
                .await?;
                Ok(true)
            })
            .await?;
        if !sent {
            self.live = Some(live)
        }
        Ok(sent)
    }

    pub(crate) async fn poll_admit(
        &mut self,
        keys: &PairingKeys<'_>,
    ) -> Result<Option<PairingAdmission>, PairingError> {
        let live = self.live.take().ok_or(PairingError::Closed)?;
        let view = self.view;
        let target = self.selection.target;
        if target.local_device(keys)? != view.context.recipient {
            return Err(PairingError::ScopeMismatch);
        }
        let Confirmation::Recipient(sent) = live.confirmed else {
            return Err(PairingError::NotCompared);
        };
        let (live, records) = admit_action(live, &mut self.live, &self.selection).await?;
        let prepared = live
            .deadline
            .run(async {
                let Some(PairingValue::Grant(grant)) =
                    read(&records, &view, PairingPhase::Grant).await?
                else {
                    return Ok(None);
                };
                let comparison = live
                    .transcript
                    .comparison()
                    .ok_or(PairingError::NotCompared)?;
                let candidate = open_pairing_candidate(&comparison, &sent, keys.hpke, &grant)?;
                Ok(Some(
                    admission::prepare(&self.selection, &records, keys, candidate, &grant).await?,
                ))
            })
            .await?;
        let Some(prepared) = prepared else {
            self.live = Some(live);
            return Ok(None);
        };
        // Bound first dispatch by the interaction deadline. Once a packet has
        // been sent, a lost reply must be resolved from its immutable journal.
        let receipt = live
            .deadline
            .run(admission::submit(&records, &prepared))
            .await?;
        Ok(Some(
            admission::finish(&self.selection, &records, prepared, receipt).await?,
        ))
    }

    /// Stops locally before sending cancellation. Never cancels an already
    /// journaled admission; its outcome needs exact receipt resolution.
    pub(crate) async fn cancel(&mut self) -> Result<(), PairingError> {
        let live = self.live.take().ok_or(PairingError::Closed)?;
        let (Live { _claim, .. }, records) =
            admit_action(live, &mut self.live, &self.selection).await?;
        let record =
            cancellation::confirm(&self.selection, &records, Some(self.view.context.attempt))
                .await?;
        let target = self.selection.target;
        let data = self.selection.data.clone();
        records
            .prepare_selected(move || cancellation::resolve(&data, target, &record))
            .await??;
        Ok(())
    }
}

async fn admit_action<'a>(
    state: Live,
    live: &mut Option<Live>,
    selection: &'a Selection,
) -> Result<(Live, Records<'a>), PairingError> {
    match state.deadline.run(selection.records()).await {
        Ok(records) => Ok((state, records)),
        Err(PairingError::Transport(RecordError::Busy)) => {
            // No mailbox packet was dispatched, so the exact comparison can continue.
            *live = Some(state);
            Err(PairingError::AccountBusy)
        }
        Err(error) => Err(error),
    }
}

struct Live {
    role: PairingRole,
    deadline: Deadline,
    transcript: PairingTranscript,
    salt: Option<Zeroizing<[u8; 32]>>,
    confirmed: Confirmation,
    _claim: Claim,
}

enum Confirmation {
    None,
    Approver(Box<LocalPairingConfirmation>),
    Recipient([u8; 64]),
}

impl Live {
    async fn begin(
        records: &Records<'_>,
        view: PairingView,
        role: PairingRole,
        joined: Instant,
        claim: Claim,
    ) -> Result<Self, PairingError> {
        let deadline = Deadline {
            joined,
            expires: view.context.expires,
        };
        deadline
            .run(async {
                let phase = commitment_phase(role);
                if read(records, &view, phase).await?.is_some() {
                    return Err(PairingError::Closed);
                }
                let mut transcript = PairingTranscript::new(view)?;
                let salt = Zeroizing::new(random()?);
                let commitment = view.salt_commitment(role, &salt);
                transcript.record_commitment(
                    &view,
                    role,
                    device(view.context, role),
                    commitment,
                )?;
                deadline.check()?;
                write(records, &view, phase, PairingValue::Commitment(commitment)).await?;
                Ok(Self {
                    role,
                    deadline,
                    transcript,
                    salt: Some(salt),
                    confirmed: Confirmation::None,
                    _claim: claim,
                })
            })
            .await
    }

    async fn poll(
        &mut self,
        records: &Records<'_>,
        view: &PairingView,
    ) -> Result<Option<ComparisonCode>, PairingError> {
        if !matches!(self.confirmed, Confirmation::None) {
            return Err(PairingError::Closed);
        }
        let peer = match self.role {
            PairingRole::Approver => PairingRole::Recipient,
            PairingRole::Recipient => PairingRole::Approver,
        };
        let peer_device = device(view.context, peer);
        let Some(PairingValue::Commitment(commitment)) =
            read(records, view, commitment_phase(peer)).await?
        else {
            return Ok(None);
        };
        self.transcript
            .record_commitment(view, peer, peer_device, commitment)?;
        if let Some(salt) = self.salt.take() {
            self.transcript.record_opening(
                view,
                self.role,
                device(view.context, self.role),
                *salt,
            )?;
            self.deadline.check()?;
            write(
                records,
                view,
                salt_phase(self.role),
                PairingValue::Salt(*salt),
            )
            .await?;
        }
        let Some(PairingValue::Salt(salt)) = read(records, view, salt_phase(peer)).await? else {
            return Ok(None);
        };
        self.transcript
            .record_opening(view, peer, peer_device, salt)?;
        self.deadline.check()?;
        Ok(self
            .transcript
            .comparison()
            .map(|value| ComparisonCode(Zeroizing::new(value.code()))))
    }

    async fn check_authorized(
        &mut self,
        records: &Records<'_>,
        view: PairingView,
    ) -> Result<(), PairingError> {
        let Some(PairingValue::Commitment(commitment)) =
            read(records, &view, commitment_phase(self.role)).await?
        else {
            return Err(PairingError::Closed);
        };
        self.transcript.record_commitment(
            &view,
            self.role,
            device(view.context, self.role),
            commitment,
        )?;
        self.deadline.check().map(drop)
    }
}

#[derive(Clone, Copy)]
struct Deadline {
    joined: Instant,
    expires: u64,
}

impl Deadline {
    fn remaining(self, now: Instant, wall: Duration) -> Result<Duration, PairingError> {
        let age = now
            .checked_duration_since(self.joined)
            .ok_or(PairingError::Expired)?;
        let local = Duration::from_secs(PAIRING_LIFETIME_SECONDS)
            .checked_sub(age)
            .ok_or(PairingError::Expired)?;
        let service = Duration::from_secs(self.expires)
            .checked_sub(wall)
            .ok_or(PairingError::Expired)?;
        let remaining = local.min(service);
        if remaining.is_zero() {
            return Err(PairingError::Expired);
        }
        Ok(remaining)
    }

    fn check(self) -> Result<Duration, PairingError> {
        self.remaining(
            Instant::now(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| PairingError::Expired)?,
        )
    }

    async fn run<T>(
        self,
        future: impl Future<Output = Result<T, PairingError>>,
    ) -> Result<T, PairingError> {
        tokio::time::timeout(self.check()?, future)
            .await
            .map_err(|_| PairingError::Expired)?
    }
}

static COMPARISONS: OnceLock<Mutex<Vec<(Scope, UuidV4)>>> = OnceLock::new();

struct Claim(Scope, UuidV4);

impl Claim {
    fn take(target: PairingTarget) -> Result<Self, PairingError> {
        let key = (target.scope, target.device);
        let mut claims = COMPARISONS
            .get_or_init(Default::default)
            .lock()
            .map_err(|_| PairingError::Busy)?;
        if claims.contains(&key) {
            return Err(PairingError::Busy);
        }
        claims.push(key);
        Ok(Self(key.0, key.1))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(claims) = COMPARISONS.get()
            && let Ok(mut claims) = claims.lock()
        {
            claims.retain(|key| *key != (self.0, self.1));
        }
    }
}

fn device(context: PairingContext, role: PairingRole) -> UuidV4 {
    match role {
        PairingRole::Approver => context.approver.device,
        PairingRole::Recipient => context.recipient.device,
    }
}

fn commitment_phase(role: PairingRole) -> PairingPhase {
    match role {
        PairingRole::Approver => PairingPhase::ApproverCommitment,
        PairingRole::Recipient => PairingPhase::RecipientCommitment,
    }
}

fn salt_phase(role: PairingRole) -> PairingPhase {
    match role {
        PairingRole::Approver => PairingPhase::ApproverSalt,
        PairingRole::Recipient => PairingPhase::RecipientSalt,
    }
}

fn random() -> Result<Id, PairingError> {
    let mut value = [0; 32];
    SystemRandom::new()
        .fill(&mut value)
        .map_err(|_| situate_sync_protocol::Error::Randomness)?;
    Ok(value)
}

async fn exchange(
    records: &Records<'_>,
    scope: Scope,
    action: PairingAction,
) -> Result<PairingResponse, PairingError> {
    Ok(records.pairing(&PairingRequest { scope, action }).await?)
}

async fn read(
    records: &Records<'_>,
    view: &PairingView,
    phase: PairingPhase,
) -> Result<Option<PairingValue>, PairingError> {
    let PairingResponse::Phase(value) = exchange(
        records,
        view.scope,
        PairingAction::Read {
            attempt: view.context.attempt,
            phase,
        },
    )
    .await?
    else {
        return Err(PairingError::InvalidReply);
    };
    Ok(value)
}

async fn write(
    records: &Records<'_>,
    view: &PairingView,
    phase: PairingPhase,
    value: PairingValue,
) -> Result<(), PairingError> {
    let PairingResponse::Written = exchange(
        records,
        view.scope,
        PairingAction::Write {
            attempt: view.context.attempt,
            phase,
            value,
        },
    )
    .await?
    else {
        return Err(PairingError::InvalidReply);
    };
    Ok(())
}
