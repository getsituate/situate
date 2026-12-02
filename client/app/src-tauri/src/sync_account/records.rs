use std::fs::File;

use reqwest::{Method, StatusCode, header};
use situate_sync_protocol::{
    AccountScope, GenesisReceipt, GenesisRequest, GenesisSubmission, Id, MAX_GENESIS_REQUEST_BYTES,
    ProvisionalLogPage, ProvisionalLogRequest, ReservationReceipt, ReservationRequest,
    ReservationResponse, Scope, SessionIdentity, Transition,
};

use super::local_http::LocalHttp;

const PATH: &str = "/v1/sync/records";
const MEDIA_TYPE: &str = "application/vnd.situate.sync+cbor";
const MAX_RECEIPT_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RecordError {
    InvalidInput,
    /// This HTTP request was refused; the status is not a durable operation receipt.
    Rejected(StatusCode),
    ReadFailed,
    /// No confirmed outcome. Resolve the original journaled operation before replacing it.
    Indeterminate,
}

pub(crate) struct Records<'a> {
    http: &'a LocalHttp,
    bearer: String,
    // Do not race dispatch with sign-out or session replacement in another app process.
    _account_lock: File,
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Only the native sync coordinator may dispatch records."
    )
)]
impl<'a> Records<'a> {
    pub(super) fn new(http: &'a LocalHttp, bearer: String, account_lock: File) -> Self {
        Self {
            http,
            bearer,
            _account_lock: account_lock,
        }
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

    /// The caller must verify the returned entry against its own trust anchor.
    pub(crate) async fn read_provisional_log(
        &self,
        request: ProvisionalLogRequest,
    ) -> Result<ProvisionalLogPage, RecordError> {
        let bytes = self
            .post(
                request.scope().service,
                request.encode(),
                false,
                MAX_GENESIS_REQUEST_BYTES,
            )
            .await?;
        ProvisionalLogPage::decode(request, &bytes).map_err(|_| RecordError::ReadFailed)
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
        if service != self.http.service_namespace() {
            return Err(RecordError::InvalidInput);
        }
        let failed = unconfirmed(mutation);
        let mut response = self
            .http
            .request(Method::POST, PATH)
            .bearer_auth(&self.bearer)
            .header(header::CONTENT_TYPE, MEDIA_TYPE)
            .header(header::ACCEPT, MEDIA_TYPE)
            .header(header::ACCEPT_ENCODING, "identity")
            .body(record)
            .send()
            .await
            .map_err(|_| failed)?;
        match response.status() {
            StatusCode::OK => (),
            status @ (StatusCode::BAD_REQUEST
            | StatusCode::UNAUTHORIZED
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
        Ok(bytes)
    }
}

fn unconfirmed(mutation: bool) -> RecordError {
    if mutation {
        RecordError::Indeterminate
    } else {
        RecordError::ReadFailed
    }
}
