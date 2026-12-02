use std::{fs::File, num::NonZeroU64, ops::ControlFlow};

use tokio::{sync::OwnedSemaphorePermit, task::JoinSet};

use reqwest::{Method, StatusCode, header};
use situate_sync_protocol::{
    AccountScope, CreatorLogPage, EntryReceipt, GenesisReceipt, GenesisRequest, GenesisSubmission,
    Id, MAX_CREATOR_LOG_PAGE_BYTES, MAX_RETAINED_UNIT_RESPONSE_BYTES, ProvisionalLogRequest,
    PublicationRequest, ReservationReceipt, ReservationRequest, ReservationResponse,
    RetainedUnitRequest, Scope, SessionIdentity, SignedEntry, StagedUnitRequest, Transition,
    UnitRef, UuidV4,
};

use super::{client::RecordSession, local_http::LocalHttp};

const PATH: &str = "/v1/sync/records";
const MEDIA_TYPE: &str = "application/vnd.situate.sync+cbor";
const MAX_RECEIPT_BYTES: usize = 128;
const MAX_REFERENCE_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RecordError {
    InvalidInput,
    Busy,
    SessionExpired,
    /// The server refused the session, but local retirement was not confirmed.
    SessionRetirementFailed,
    LocalStorage,
    /// This HTTP request was refused; the status is not a durable operation receipt.
    Rejected(StatusCode),
    ReadFailed,
    /// No confirmed outcome. Resolve the original journaled operation before replacing it.
    Indeterminate,
}

pub(crate) struct Records<'a> {
    http: &'a LocalHttp,
    session: RecordSession,
}

struct Admission {
    lock: File,
    bearer: String,
    permit: OwnedSemaphorePermit,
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
        Self { http, session }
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
        let identify = ReservationRequest::Identify {
            service: scope.service,
        };
        let (admission, bytes) = self
            .post_admitted(admission, identify.encode(), false, MAX_RECEIPT_BYTES)
            .await?;
        let response =
            ReservationResponse::decode(identify, &bytes).map_err(|_| RecordError::ReadFailed)?;
        if response
            != ReservationResponse::Identity(SessionIdentity {
                account: scope.account,
                device,
            })
        {
            return Err(NewReservationError::OwnerMismatch);
        }

        // If cancelled after preparation starts, keep the account locked until its disk write ends.
        // The worker never sends a request; only the awaiting exchange can dispatch.
        let mut worker = JoinSet::new();
        worker.spawn_blocking(move || (admission, prepare()));
        let (admission, result) = worker
            .join_next()
            .await
            .ok_or(NewReservationError::PrepareWorker)?
            .map_err(|_| NewReservationError::PrepareWorker)?;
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

    /// Compare a committed hash with the original journaled entry. Absence is not a rejection.
    pub(crate) async fn read_genesis_receipt(
        &self,
        scope: Scope,
        operation: Id,
    ) -> Result<GenesisReceipt, RecordError> {
        self.genesis(GenesisRequest::ReadReceipt { scope, operation })
            .await
    }

    /// Reads the complete creator log. The caller must verify it against its own trust anchor.
    pub(crate) async fn read_creator_log(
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
        self.publication(request).await
    }

    pub(crate) async fn read_publication_receipt(
        &self,
        scope: Scope,
        operation: Id,
    ) -> Result<EntryReceipt, RecordError> {
        self.publication(PublicationRequest::read_receipt(scope, operation))
            .await
    }

    async fn publication(&self, request: PublicationRequest) -> Result<EntryReceipt, RecordError> {
        let mutation = request.entry().is_some();
        let bytes = self
            .post(
                request.scope().service,
                request.encode(),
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
        })
    }

    async fn post_admitted(
        &self,
        admission: Admission,
        record: Vec<u8>,
        mutation: bool,
        max_response_bytes: usize,
    ) -> Result<(Admission, Vec<u8>), RecordError> {
        let failed = unconfirmed(mutation);
        let mut response = self
            .http
            .request(Method::POST, PATH)
            .bearer_auth(&admission.bearer)
            .header(header::CONTENT_TYPE, MEDIA_TYPE)
            .header(header::ACCEPT, MEDIA_TYPE)
            .header(header::ACCEPT_ENCODING, "identity")
            .body(record)
            .send()
            .await
            .map_err(|_| failed)?;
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
        while let Some(chunk) = response.chunk().await.map_err(|_| failed)? {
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

fn unconfirmed(mutation: bool) -> RecordError {
    if mutation {
        RecordError::Indeterminate
    } else {
        RecordError::ReadFailed
    }
}
