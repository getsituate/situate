use std::{
    fs::File,
    num::NonZeroU64,
    ops::ControlFlow,
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use tokio::{sync::OwnedSemaphorePermit, task::JoinSet};

use reqwest::{Method, StatusCode, header};
use situate_sync_protocol::{
    AccountScope, CreatorLogPage, DeviceRecord, Digest, DownloadLeaseRequest, EntryReceipt,
    GenesisReceipt, GenesisRequest, GenesisSubmission, Id, MAX_CREATOR_LOG_PAGE_BYTES,
    MAX_RECOVERY_LOG_BYTES, MAX_RECOVERY_OPENING_BYTES, MAX_RETAINED_UNIT_RESPONSE_BYTES,
    OpenRecoveryRequest, ProvisionalLogRequest, PublicationRequest, RECOVERY_CIPHERTEXT_BYTES,
    RecoveryAdmissionRequest, RecoveryChallenge, RecoveryLogPage, RecoveryLogRequest,
    RecoveryOpening, RecoveryRecord, RecoveryReplacementRequest, ReservationReceipt,
    ReservationRequest, ReservationResponse, RetainedUnitRequest, Scope, SessionIdentity,
    SignedEntry, StagedUnitRequest, Transition, UnitRef, UuidV4,
};

use super::{client::RecordSession, local_http::LocalHttp};

#[cfg(any(target_vendor = "apple", windows))]
pub(super) mod account_deletion;
mod catalog;
#[cfg(any(target_vendor = "apple", windows))]
pub(in crate::sync_account) mod events;
#[cfg(any(target_vendor = "apple", windows))]
pub(crate) mod labels;
#[allow(dead_code, reason = "Copy management has no app interface caller yet.")]
mod management;
mod pairing;
mod restart;

const PATH: &str = "/v1/sync/records";
const MEDIA_TYPE: &str = "application/vnd.situate.sync+cbor";
const MAX_RECEIPT_BYTES: usize = 128;
const MAX_REFERENCE_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RecordError {
    InvalidInput,
    Busy,
    #[cfg(any(target_vendor = "apple", windows))]
    AdmissionClosed,
    SessionExpired,
    /// The server refused the session, but local retirement was not confirmed.
    SessionRetirementFailed,
    LocalStorage,
    SessionReadTimeout,
    /// This HTTP request was refused; the status is not a durable operation receipt.
    Rejected(StatusCode),
    ReadFailed,
    ReadTimeout,
    ReadConnectionFailed,
    /// No confirmed outcome. Resolve the original journaled operation before replacing it.
    Indeterminate,
}

#[cfg(any(target_vendor = "apple", windows))]
impl RecordError {
    pub(super) fn diagnostic(self) -> (&'static str, Option<u16>) {
        let code = match self {
            Self::InvalidInput => "invalid_input",
            Self::Busy => "busy",
            Self::AdmissionClosed => "cancelled",
            Self::SessionExpired => "session_expired",
            Self::SessionRetirementFailed => "session_retirement_failed",
            Self::LocalStorage => "io",
            Self::SessionReadTimeout => "key_storage_timeout",
            Self::Rejected(status) => return ("http_status", Some(status.as_u16())),
            Self::ReadFailed => "read_failed",
            Self::ReadTimeout => "timeout",
            Self::ReadConnectionFailed => "connect",
            Self::Indeterminate => "outcome_unknown",
        };
        (code, None)
    }
}

pub(crate) struct PendingRecovery {
    pub received_at: Instant,
    pub challenge: RecoveryChallenge,
    pub record: RecoveryRecord,
    pub ciphertext: [u8; RECOVERY_CIPHERTEXT_BYTES],
}

pub(crate) struct Records<'a> {
    http: &'a LocalHttp,
    session: RecordSession,
    selected: Option<tokio::sync::Mutex<Option<Admission>>>,
    binding_lease: Option<Arc<File>>,
    #[cfg(any(target_vendor = "apple", windows))]
    dispatch_allowed: Option<&'a (dyn Fn() -> bool + Sync)>,
}

struct Admission {
    lock: File,
    bearer: String,
    // A started blocking write may outlive its cancelled caller.
    _binding_lease: Option<Arc<File>>,
    permit: OwnedSemaphorePermit,
}

impl Admission {
    fn bearer_binding(&self) -> Digest {
        use sha2::{Digest as _, Sha256};

        Sha256::digest(self.bearer.as_bytes()).into()
    }
}

struct QueuedAdmission(Arc<Mutex<Option<Admission>>>);

impl Drop for QueuedAdmission {
    fn drop(&mut self) {
        let admission = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        drop(admission);
    }
}

async fn prepare_admitted<T: Send + 'static>(
    admission: Admission,
    prepare: impl FnOnce() -> T + Send + 'static,
) -> Result<(Admission, T), NewReservationError> {
    // Drop the handoff before aborting the task: the blocking pool may retain an aborted closure.
    let mut worker = JoinSet::new();
    let handoff = QueuedAdmission(Arc::new(Mutex::new(Some(admission))));
    let queued = Arc::clone(&handoff.0);
    worker.spawn_blocking(move || {
        let admission = queued.lock().ok()?.take()?;
        // A running write keeps the lock, but only the awaiting exchange can dispatch.
        Some((admission, prepare()))
    });
    worker
        .join_next()
        .await
        .ok_or(NewReservationError::PrepareWorker)?
        .map_err(|_| NewReservationError::PrepareWorker)?
        .ok_or(NewReservationError::PrepareWorker)
}

#[derive(Debug)]
pub(super) enum NewReservationError {
    Transport(RecordError),
    OwnerMismatch,
    PrepareWorker,
}

impl From<RecordError> for NewReservationError {
    fn from(error: RecordError) -> Self {
        Self::Transport(error)
    }
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Only the native sync coordinator may dispatch records."
    )
)]
impl<'a> Records<'a> {
    pub(super) fn new(http: &'a LocalHttp, session: RecordSession) -> Self {
        Self {
            http,
            session,
            selected: None,
            binding_lease: None,
            #[cfg(any(target_vendor = "apple", windows))]
            dispatch_allowed: None,
        }
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) fn with_binding_lease(mut self, lease: Arc<File>) -> Self {
        self.binding_lease = Some(lease);
        self
    }

    /// Recheck before each HTTPS request, including session identification.
    /// The callback must release any workspace locks before returning.
    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) fn with_dispatch_check<'b>(
        self,
        check: &'b (dyn Fn() -> bool + Sync),
    ) -> Result<Records<'b>, RecordError>
    where
        'a: 'b,
    {
        if !self.http.is_https() || self.selected.is_some() {
            return Err(RecordError::InvalidInput);
        }
        Ok(Records {
            dispatch_allowed: Some(check),
            ..self
        })
    }

    pub(super) async fn select_owner(
        self,
        scope: Scope,
        device: UuidV4,
    ) -> Result<Self, RecordError> {
        let (records, owner) = self.select_session(scope.service).await?;
        if owner.account != scope.account || owner.device != device {
            return Err(RecordError::InvalidInput);
        }
        Ok(records)
    }

    pub(super) async fn select_session(
        mut self,
        service: Id,
    ) -> Result<(Self, SessionIdentity), RecordError> {
        let admission = self.admit(service).await?;
        let (admission, owner) = self.identify_admitted(admission).await?;
        self.selected = Some(tokio::sync::Mutex::new(Some(admission)));
        Ok((self, owner))
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) async fn selected_binding(&self) -> Result<Digest, RecordError> {
        self.selected
            .as_ref()
            .ok_or(RecordError::InvalidInput)?
            .lock()
            .await
            .as_ref()
            .map(Admission::bearer_binding)
            .ok_or(RecordError::SessionExpired)
    }

    // Only the authenticated member read can confirm access. A different bearer
    // needs fresh identification even when it belongs to the same account.
    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) async fn poll_member(
        &self,
        binding: Digest,
        request: RecoveryLogRequest,
    ) -> Result<Option<RecoveryLogPage>, RecordError> {
        let admission = self.admit(request.scope().service).await?;
        if admission.bearer_binding() != binding {
            return Ok(None);
        }
        let (_, bytes) = self
            .post_admitted(admission, request.encode(), false, MAX_RECOVERY_LOG_BYTES)
            .await?;
        RecoveryLogPage::decode(request, &bytes, None)
            .map(Some)
            .map_err(|_| RecordError::ReadFailed)
    }

    /// Local capture must not keep other account actions from reading their session.
    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) async fn prepare_unlocked<T, E>(
        &self,
        prepare: impl FnOnce() -> Result<T, E>,
    ) -> Result<Result<T, E>, RecordError> {
        let mut slot = self
            .selected
            .as_ref()
            .ok_or(RecordError::InvalidInput)?
            .lock()
            .await;
        let admission = slot.take().ok_or(RecordError::SessionExpired)?;
        let bearer = admission.bearer_binding();
        drop(admission);
        let prepared = prepare();
        if prepared.is_err() {
            return Ok(prepared);
        }
        if self.dispatch_allowed.is_some_and(|check| !check()) {
            return Err(RecordError::AdmissionClosed);
        }
        let admission = self.admit(self.http.service_namespace()).await?;
        if admission.bearer_binding() != bearer {
            return Err(RecordError::SessionExpired);
        }
        *slot = Some(admission);
        Ok(prepared)
    }

    pub(super) async fn prepare_selected<T: Send + 'static>(
        &self,
        prepare: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, RecordError> {
        let mut slot = self
            .selected
            .as_ref()
            .ok_or(RecordError::InvalidInput)?
            .lock()
            .await;
        let admission = slot.take().ok_or(RecordError::SessionExpired)?;
        let (admission, result) = prepare_admitted(admission, prepare)
            .await
            .map_err(|_| RecordError::LocalStorage)?;
        *slot = Some(admission);
        Ok(result)
    }

    pub(crate) async fn identify(&self) -> Result<SessionIdentity, RecordError> {
        let request = ReservationRequest::Identify {
            service: self.http.service_namespace(),
        };
        let ReservationResponse::Identity(identity) = self.reservation(request).await? else {
            return Err(RecordError::ReadFailed);
        };
        Ok(identity)
    }

    pub(crate) async fn reserve(
        &self,
        scope: AccountScope,
        operation: Id,
    ) -> Result<ReservationReceipt, RecordError> {
        self.reservation_receipt(ReservationRequest::Reserve { scope, operation })
            .await
    }

    /// Keep one saved session from owner verification through first dispatch.
    pub(super) async fn reserve_new<T: Send + 'static>(
        &self,
        scope: AccountScope,
        device: UuidV4,
        operation: Id,
        prepare: impl FnOnce() -> ControlFlow<T> + Send + 'static,
    ) -> Result<ControlFlow<T, ReservationReceipt>, NewReservationError> {
        let admission = self.admit(scope.service).await?;
        let (admission, owner) = self.identify_admitted(admission).await?;
        if owner
            != (SessionIdentity {
                account: scope.account,
                device,
            })
        {
            return Err(NewReservationError::OwnerMismatch);
        }

        let (admission, result) = prepare_admitted(admission, prepare).await?;
        if let ControlFlow::Break(outcome) = result {
            return Ok(ControlFlow::Break(outcome));
        }

        let request = ReservationRequest::Reserve { scope, operation };
        let (_, bytes) = self
            .post_admitted(admission, request.encode(), true, MAX_RECEIPT_BYTES)
            .await?;
        let Ok(ReservationResponse::Receipt(receipt)) =
            ReservationResponse::decode(request, &bytes)
        else {
            return Err(RecordError::Indeterminate.into());
        };
        Ok(ControlFlow::Continue(receipt))
    }

    /// An absent receipt does not prove that the original request failed to commit.
    pub(crate) async fn read_reservation_receipt(
        &self,
        scope: AccountScope,
        operation: Id,
    ) -> Result<ReservationReceipt, RecordError> {
        self.reservation_receipt(ReservationRequest::ReadReceipt { scope, operation })
            .await
    }

    pub(crate) async fn submit_genesis(
        &self,
        submission: GenesisSubmission<'_>,
    ) -> Result<GenesisReceipt, RecordError> {
        if !matches!(
            submission.entry().body().transition,
            Transition::Genesis { restart: None, .. }
        ) {
            return Err(RecordError::InvalidInput);
        }
        self.genesis(GenesisRequest::Submit(Box::new(submission)))
            .await
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(in crate::sync_account) async fn submit_restart_genesis(
        &self,
        submission: GenesisSubmission<'_>,
    ) -> Result<GenesisReceipt, RecordError> {
        if !matches!(
            submission.entry().body().transition,
            Transition::Genesis {
                restart: Some(_),
                ..
            }
        ) {
            return Err(RecordError::InvalidInput);
        }
        self.genesis(GenesisRequest::Submit(Box::new(submission)))
            .await
    }

    /// Compare a committed hash with the original journaled entry. Absence is not a rejection.
    pub(crate) async fn read_genesis_receipt(
        &self,
        scope: Scope,
        operation: Id,
    ) -> Result<GenesisReceipt, RecordError> {
        self.genesis(GenesisRequest::ReadReceipt { scope, operation })
            .await
    }

    pub(crate) async fn open_recovery(
        &self,
        scope: Scope,
        recipient: DeviceRecord,
    ) -> Result<PendingRecovery, RecordError> {
        let request = OpenRecoveryRequest { scope, recipient };
        let bytes = self
            .post(
                scope.service,
                request.encode(),
                false,
                MAX_RECOVERY_OPENING_BYTES,
            )
            .await?;
        let received_at = Instant::now();
        let opening =
            RecoveryOpening::decode(request, &bytes).map_err(|_| RecordError::ReadFailed)?;
        Ok(PendingRecovery {
            received_at,
            challenge: opening.challenge,
            record: opening.attachment.record,
            ciphertext: *opening.attachment.ciphertext,
        })
    }

    pub(crate) async fn read_recovery_log(
        &self,
        request: RecoveryLogRequest,
        challenge_tip: Option<Digest>,
    ) -> Result<RecoveryLogPage, RecordError> {
        if request.challenge().is_some() != challenge_tip.is_some() {
            return Err(RecordError::InvalidInput);
        }
        let bytes = self
            .post(
                request.scope().service,
                request.encode(),
                false,
                MAX_RECOVERY_LOG_BYTES,
            )
            .await?;
        RecoveryLogPage::decode(request, &bytes, challenge_tip).map_err(|_| RecordError::ReadFailed)
    }

    /// Journal the signed entry before dispatch. Resolve that operation before opening a new challenge.
    pub(crate) async fn submit_recovery_admission(
        &self,
        scope: Scope,
        entry: SignedEntry,
    ) -> Result<EntryReceipt, RecordError> {
        let request =
            RecoveryAdmissionRequest::admit(scope, entry).map_err(|_| RecordError::InvalidInput)?;
        self.recovery_admission(request).await
    }

    pub(crate) async fn read_recovery_receipt(
        &self,
        scope: Scope,
        operation: Id,
    ) -> Result<EntryReceipt, RecordError> {
        self.recovery_admission(RecoveryAdmissionRequest::read_receipt(scope, operation))
            .await
    }

    async fn recovery_admission(
        &self,
        request: RecoveryAdmissionRequest,
    ) -> Result<EntryReceipt, RecordError> {
        let packet = request.encode();
        self.post_recovery_packet(&request, &packet).await
    }

    pub(super) async fn post_recovery_packet(
        &self,
        request: &RecoveryAdmissionRequest,
        packet: &[u8],
    ) -> Result<EntryReceipt, RecordError> {
        if request.encode() != packet {
            return Err(RecordError::InvalidInput);
        }
        let mutation = request.entry().is_some();
        let bytes = self
            .post(
                request.scope().service,
                packet.to_vec(),
                mutation,
                MAX_RECEIPT_BYTES,
            )
            .await?;
        request
            .decode_receipt(&bytes)
            .map_err(|_| unconfirmed(mutation))
    }

    pub(super) async fn read_replacement_receipt(
        &self,
        scope: Scope,
        operation: Id,
    ) -> Result<EntryReceipt, RecordError> {
        let request = RecoveryReplacementRequest::read_receipt(scope, operation);
        self.post_replacement_packet(&request, &request.encode())
            .await
    }

    pub(super) async fn post_replacement_packet(
        &self,
        request: &RecoveryReplacementRequest,
        packet: &[u8],
    ) -> Result<EntryReceipt, RecordError> {
        if request.encode() != packet {
            return Err(RecordError::InvalidInput);
        }
        let mutation = request.submission().is_some();
        let bytes = self
            .post(
                request.scope().service,
                packet.to_vec(),
                mutation,
                MAX_RECEIPT_BYTES,
            )
            .await?;
        request
            .decode_receipt(&bytes)
            .map_err(|_| unconfirmed(mutation))
    }

    /// Reads only the initial genesis and first head, before any admission.
    pub(crate) async fn read_initial_creator_log(
        &self,
        scope: Scope,
    ) -> Result<CreatorLogPage, RecordError> {
        let request = creator_log_request(scope);
        let bytes = self
            .post(
                request.scope().service,
                request.encode(),
                false,
                MAX_CREATOR_LOG_PAGE_BYTES,
            )
            .await?;
        CreatorLogPage::decode(request, &bytes).map_err(|_| RecordError::ReadFailed)
    }

    /// Persist the exact sealed bytes before sending. A lost reply does not prove rejection.
    pub(crate) async fn put_staged_unit(
        &self,
        scope: Scope,
        id: Id,
        bytes: &[u8],
    ) -> Result<UnitRef, RecordError> {
        self.staged_unit(StagedUnitRequest::Put { scope, id, bytes })
            .await
    }

    pub(crate) async fn inspect_staged_unit(
        &self,
        scope: Scope,
        id: Id,
    ) -> Result<UnitRef, RecordError> {
        self.staged_unit(StagedUnitRequest::Inspect { scope, id })
            .await
    }

    pub(crate) async fn download_lease(
        &self,
        request: DownloadLeaseRequest,
    ) -> Result<(), RecordError> {
        let scope = match request {
            DownloadLeaseRequest::Protect(lease) | DownloadLeaseRequest::Release(lease) => {
                lease.scope
            }
        };
        let expected = request.encode();
        let response = self
            .post(scope.service, expected.clone(), false, MAX_REFERENCE_BYTES)
            .await?;
        if response != expected {
            return Err(RecordError::ReadFailed);
        }
        Ok(())
    }

    /// Reads the exact ciphertext named by an authenticated reference, not plaintext.
    pub(crate) async fn read_retained_unit(
        &self,
        scope: Scope,
        epoch: NonZeroU64,
        expected: &UnitRef,
    ) -> Result<Vec<u8>, RecordError> {
        let request = RetainedUnitRequest {
            scope,
            id: expected.id,
        };
        let bytes = self
            .post(
                scope.service,
                request.encode(),
                false,
                MAX_RETAINED_UNIT_RESPONSE_BYTES,
            )
            .await?;
        request
            .decode_unit(&bytes, epoch, expected)
            .map(<[u8]>::to_vec)
            .map_err(|_| RecordError::ReadFailed)
    }

    async fn staged_unit(&self, request: StagedUnitRequest<'_>) -> Result<UnitRef, RecordError> {
        let mutation = matches!(request, StagedUnitRequest::Put { .. });
        let record = request.encode().map_err(|_| RecordError::InvalidInput)?;
        let bytes = self
            .post(
                request.scope().service,
                record,
                mutation,
                MAX_REFERENCE_BYTES,
            )
            .await?;
        request
            .decode_reference(&bytes)
            .map_err(|_| unconfirmed(mutation))
    }

    /// A committed receipt must be verified against the signed log before local integration.
    pub(crate) async fn publish(
        &self,
        scope: Scope,
        entry: SignedEntry,
    ) -> Result<EntryReceipt, RecordError> {
        let request =
            PublicationRequest::publish(scope, entry).map_err(|_| RecordError::InvalidInput)?;
        let packet = request.encode();
        self.post_publication_packet(&request, &packet).await
    }

    pub(crate) async fn read_publication_receipt(
        &self,
        scope: Scope,
        operation: Id,
    ) -> Result<EntryReceipt, RecordError> {
        let request = PublicationRequest::read_receipt(scope, operation);
        let packet = request.encode();
        self.post_publication_packet(&request, &packet).await
    }

    pub(super) async fn post_publication_packet(
        &self,
        request: &PublicationRequest,
        packet: &[u8],
    ) -> Result<EntryReceipt, RecordError> {
        if request.encode() != packet {
            return Err(RecordError::InvalidInput);
        }
        let mutation = request.entry().is_some();
        let bytes = self
            .post(
                request.scope().service,
                packet.to_vec(),
                mutation,
                MAX_RECEIPT_BYTES,
            )
            .await?;
        request
            .decode_receipt(&bytes)
            .map_err(|_| unconfirmed(mutation))
    }

    async fn reservation_receipt(
        &self,
        request: ReservationRequest,
    ) -> Result<ReservationReceipt, RecordError> {
        let ReservationResponse::Receipt(receipt) = self.reservation(request).await? else {
            return Err(unconfirmed(matches!(
                request,
                ReservationRequest::Reserve { .. }
            )));
        };
        Ok(receipt)
    }

    async fn reservation(
        &self,
        request: ReservationRequest,
    ) -> Result<ReservationResponse, RecordError> {
        let mutation = matches!(request, ReservationRequest::Reserve { .. });
        let bytes = self
            .post(
                request.service(),
                request.encode(),
                mutation,
                MAX_RECEIPT_BYTES,
            )
            .await?;
        ReservationResponse::decode(request, &bytes).map_err(|_| unconfirmed(mutation))
    }

    async fn genesis(&self, request: GenesisRequest<'_>) -> Result<GenesisReceipt, RecordError> {
        let mutation = matches!(request, GenesisRequest::Submit(_));
        let bytes = self
            .post(
                request.scope().service,
                request.encode(),
                mutation,
                MAX_RECEIPT_BYTES,
            )
            .await?;
        GenesisReceipt::decode(&request, &bytes).map_err(|_| unconfirmed(mutation))
    }

    async fn post(
        &self,
        service: Id,
        record: Vec<u8>,
        mutation: bool,
        max_response_bytes: usize,
    ) -> Result<Vec<u8>, RecordError> {
        if let Some(selected) = &self.selected {
            if service != self.http.service_namespace() {
                return Err(RecordError::InvalidInput);
            }
            let mut slot = selected.lock().await;
            let admission = slot.take().ok_or(RecordError::SessionExpired)?;
            let (admission, bytes) = self
                .post_admitted(admission, record, mutation, max_response_bytes)
                .await?;
            *slot = Some(admission);
            return Ok(bytes);
        }
        let admission = self.admit(service).await?;
        self.post_admitted(admission, record, mutation, max_response_bytes)
            .await
            .map(|(_, bytes)| bytes)
    }

    async fn admit(&self, service: Id) -> Result<Admission, RecordError> {
        if service != self.http.service_namespace() {
            return Err(RecordError::InvalidInput);
        }
        let (lock, bearer, permit) = self.session.admit().await?;
        Ok(Admission {
            lock,
            bearer,
            permit,
            _binding_lease: self.binding_lease.clone(),
        })
    }

    async fn identify_admitted(
        &self,
        admission: Admission,
    ) -> Result<(Admission, SessionIdentity), RecordError> {
        let request = ReservationRequest::Identify {
            service: self.http.service_namespace(),
        };
        let (admission, bytes) = self
            .post_admitted(admission, request.encode(), false, MAX_RECEIPT_BYTES)
            .await?;
        let ReservationResponse::Identity(owner) =
            ReservationResponse::decode(request, &bytes).map_err(|_| RecordError::ReadFailed)?
        else {
            return Err(RecordError::ReadFailed);
        };
        Ok((admission, owner))
    }

    async fn send_admitted(
        &self,
        mut admission: Admission,
        mut record: Vec<u8>,
        mutation: bool,
    ) -> Result<(Admission, reqwest::Response), RecordError> {
        // Only a published member poll can ask for another verification step.
        // Never repeat a mutation or a time-sensitive recovery challenge.
        let poll = if mutation {
            None
        } else {
            RecoveryLogRequest::decode(&record)
                .ok()
                .filter(|request| request.challenge().is_none())
        };
        let mut remaining = 128;
        loop {
            #[cfg(any(target_vendor = "apple", windows))]
            if self.dispatch_allowed.is_some_and(|check| !check()) {
                return Err(RecordError::AdmissionClosed);
            }
            let response = self
                .http
                .request(Method::POST, PATH)
                .bearer_auth(&admission.bearer)
                .header(header::CONTENT_TYPE, MEDIA_TYPE)
                .header(header::ACCEPT, MEDIA_TYPE)
                .header(header::ACCEPT_ENCODING, "identity")
                .body(record)
                .send()
                .await
                .map_err(|error| request_failure(mutation, &error))?;
            if response.status() != StatusCode::ACCEPTED {
                return Ok((admission, response));
            }
            let request = poll.ok_or_else(|| unconfirmed(mutation))?;
            if response.content_length() != Some(0)
                || response.headers().contains_key(header::CONTENT_TYPE)
                || response.headers().contains_key(header::CONTENT_ENCODING)
            {
                return Err(RecordError::ReadFailed);
            }
            remaining -= 1;
            if remaining == 0 {
                return Err(RecordError::Busy);
            }
            let bearer = admission.bearer_binding();
            drop(admission);
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            admission = self.admit(request.scope().service).await?;
            if admission.bearer_binding() != bearer {
                return Err(RecordError::SessionExpired);
            }
            record = request.encode();
        }
    }

    async fn post_admitted(
        &self,
        admission: Admission,
        record: Vec<u8>,
        mutation: bool,
        max_response_bytes: usize,
    ) -> Result<(Admission, Vec<u8>), RecordError> {
        let failed = unconfirmed(mutation);
        let (admission, mut response) = self.send_admitted(admission, record, mutation).await?;
        match response.status() {
            StatusCode::OK => (),
            StatusCode::UNAUTHORIZED => {
                self.session
                    .retire(admission.lock, admission.permit)
                    .await?;
                return Err(RecordError::Rejected(StatusCode::UNAUTHORIZED));
            }
            status @ (StatusCode::BAD_REQUEST
            | StatusCode::FORBIDDEN
            | StatusCode::NOT_FOUND
            | StatusCode::CONFLICT
            | StatusCode::PAYLOAD_TOO_LARGE
            | StatusCode::UNSUPPORTED_MEDIA_TYPE
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::INSUFFICIENT_STORAGE) => return Err(RecordError::Rejected(status)),
            _ => return Err(failed),
        }
        let headers = response.headers();
        let mut media = headers.get_all(header::CONTENT_TYPE).iter();
        if !media
            .next()
            .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(MEDIA_TYPE.as_bytes()))
            || media.next().is_some()
            || headers.contains_key(header::CONTENT_ENCODING)
            || response
                .content_length()
                .is_some_and(|len| len > max_response_bytes as u64)
        {
            return Err(failed);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| request_failure(mutation, &error))?
        {
            if chunk.len() > max_response_bytes - bytes.len() {
                return Err(failed);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((admission, bytes))
    }
}

pub(super) fn creator_log_request(scope: Scope) -> ProvisionalLogRequest {
    ProvisionalLogRequest::new(scope, None, 128).expect("fixed creator log limit is valid")
}

fn request_failure(mutation: bool, error: &reqwest::Error) -> RecordError {
    if !mutation && error.is_timeout() {
        RecordError::ReadTimeout
    } else if !mutation && error.is_connect() {
        RecordError::ReadConnectionFailed
    } else {
        unconfirmed(mutation)
    }
}

fn unconfirmed(mutation: bool) -> RecordError {
    if mutation {
        RecordError::Indeterminate
    } else {
        RecordError::ReadFailed
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs::TryLockError,
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::Duration,
    };

    use futures_util::FutureExt as _;
    use tokio::{
        sync::{Semaphore, oneshot},
        time::timeout,
    };

    use super::*;

    #[test]
    fn cancellation_releases_queued_admission_but_keeps_started_write_locked() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        let queued_ran = Arc::new(AtomicBool::new(false));
        runtime.block_on(async {
            let lockfile = tempfile::NamedTempFile::new().unwrap();
            let budget = Arc::new(Semaphore::new(1));
            let binding_lock = tempfile::NamedTempFile::new().unwrap();
            let admit = || {
                let binding_lease = binding_lock.reopen().unwrap();
                binding_lease.try_lock_shared().unwrap();
                let lock = lockfile.reopen().unwrap();
                lock.try_lock().unwrap();
                Admission {
                    lock,
                    bearer: String::new(),
                    permit: Arc::clone(&budget).try_acquire_owned().unwrap(),
                    _binding_lease: Some(Arc::new(binding_lease)),
                }
            };
            let probe = lockfile.reopen().unwrap();
            let retire = binding_lock.reopen().unwrap();
            let (occupied, occupying) = oneshot::channel();
            let (free_thread, wait) = mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                occupied.send(()).unwrap();
                let _ = wait.recv();
            });
            timeout(Duration::from_secs(5), occupying)
                .await
                .unwrap()
                .unwrap();

            let observed = Arc::clone(&queued_ran);
            let queued = prepare_admitted(admit(), move || observed.store(true, Ordering::Relaxed));
            assert!(queued.now_or_never().is_none());
            // The pool is still occupied: an aborted closure cannot have been drained yet.
            probe.try_lock().unwrap();
            probe.unlock().unwrap();
            retire.try_lock().unwrap();
            retire.unlock().unwrap();
            assert!(budget.try_acquire().is_ok());
            free_thread.send(()).unwrap();
            blocker.await.unwrap();

            let (started, running) = oneshot::channel();
            let (finish_write, wait) = mpsc::channel();
            let mut active = Box::pin(prepare_admitted(admit(), move || {
                started.send(()).unwrap();
                let _ = wait.recv();
            }));
            tokio::select! {
                ready = timeout(Duration::from_secs(5), running) => ready.unwrap().unwrap(),
                _ = &mut active => panic!("preparation finished before the write was released"),
            }
            drop(active);
            assert!(matches!(probe.try_lock(), Err(TryLockError::WouldBlock)));
            assert!(matches!(retire.try_lock(), Err(TryLockError::WouldBlock)));
            assert!(budget.try_acquire().is_err());
            finish_write.send(()).unwrap();
            let _permit = timeout(Duration::from_secs(5), budget.acquire())
                .await
                .unwrap()
                .unwrap();
            probe.try_lock().unwrap();
            retire.try_lock().unwrap();
        });
        drop(runtime);
        assert!(!queued_ran.load(Ordering::Relaxed));
    }
}
