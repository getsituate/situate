use std::sync::Arc;

use axum::{
    Extension, Json, Router,
    body::{Body, Bytes, to_bytes},
    extract::{DefaultBodyLimit, FromRequest, Path, Request, State, rejection::PathRejection},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest as _, Sha256};
use situate_backend::{
    Digest, Error, Head, MAX_UNIT_BYTES, Publication, PublicationOutcome, Rejection, Session,
    StagedUnit, Store, UnitInfo, account::MailDelivery,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::{
    AccountState, HttpError, HttpResult, bearer_token, blocking,
    request_log::{outcome, reason},
};

const SHA256: &str = "x-situate-sha256";
const UNIT_LENGTH: &str = "x-situate-unit-length";
const OCTET_STREAM: &str = "application/octet-stream";
const MAX_JSON_BYTES: usize = 1024 * 1024;
const BODY_SLOTS: usize = 4;
const DOWNLOAD_SLOTS: usize = 4;
const BAD_REQUEST: HttpError = HttpError(StatusCode::BAD_REQUEST);
const TOO_LARGE: HttpError = HttpError(StatusCode::PAYLOAD_TOO_LARGE);
const NOT_FOUND: HttpError = HttpError(StatusCode::NOT_FOUND);

pub(super) fn routes<M: MailDelivery + Send + 'static>(state: AccountState<M>) -> Router {
    Router::new()
        .route("/v1/copies", get(list_copies::<M>).post(create_copy::<M>))
        .route("/v1/copies/{copy}/head", get(head::<M>))
        .route("/v1/copies/{copy}/devices", get(devices::<M>))
        .route(
            "/v1/copies/{copy}/devices/{device}",
            delete(revoke_device::<M>),
        )
        .route(
            "/v1/copies/{copy}/units/{unit}",
            get(download::<M>).head(unit_status::<M>).put(upload::<M>),
        )
        .route(
            "/v1/copies/{copy}/publications/{operation}",
            get(publication_status::<M>).put(publish::<M>),
        )
        .layer(Extension(Arc::new(Semaphore::new(BODY_SLOTS))))
        .layer(Extension(DownloadSlots(Arc::new(Semaphore::new(
            DOWNLOAD_SLOTS,
        )))))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            authorize::<M>,
        ))
        .with_state(state)
}

#[derive(Clone)]
struct Authorized {
    bearer: String,
    session: Session,
}

fn authentication_error(error: Error) -> HttpError {
    match error {
        Error::Denied => {
            reason("session_rejected");
            HttpError(StatusCode::UNAUTHORIZED)
        }
        other => other.into(),
    }
}

async fn authorize<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    mut request: Request,
    next: Next,
) -> HttpResult<Response> {
    let bearer = bearer_token(request.headers())?.to_owned();
    let authorized = blocking(state, move |account| {
        let session = account
            .store
            .authenticate(&bearer)
            .map_err(authentication_error)?;
        Ok(Authorized { bearer, session })
    })
    .await?;
    if matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::DELETE
    ) {
        let (parts, body) = request.into_parts();
        if declared_length(&parts.headers)?.is_some_and(|length| length != 0)
            || parts.headers.contains_key(header::TRANSFER_ENCODING)
            || to_bytes(body, 0).await.is_err()
        {
            return Err(BAD_REQUEST);
        }
        request = Request::from_parts(parts, Body::empty());
    }
    request.extensions_mut().insert(authorized);
    Ok(next.run(request).await)
}

impl Authorized {
    async fn check_transfer_scope<M: Send + 'static>(
        &self,
        state: &AccountState<M>,
        (copy, id): (String, String),
    ) -> HttpResult<(String, String)> {
        self.clone()
            .run(state.clone(), move |store, session| {
                store.check_transfer_scope(session, &copy, &id)?;
                Ok((copy, id))
            })
            .await
    }

    async fn run<M: Send + 'static, T: Send + 'static>(
        self,
        state: AccountState<M>,
        operation: impl FnOnce(&mut Store, &Session) -> situate_backend::Result<T> + Send + 'static,
    ) -> HttpResult<T> {
        blocking(state, move |account| {
            let store = &mut account.store;
            match operation(store, &self.session) {
                // A sign-out between authentication and the transaction is not a missing grant.
                Err(Error::Denied) => {
                    store
                        .authenticate(&self.bearer)
                        .map_err(authentication_error)?;
                    reason("denied");
                    Err(HttpError(StatusCode::FORBIDDEN))
                }
                Err(Error::Capacity(_)) => {
                    reason("capacity");
                    Err(HttpError(StatusCode::INSUFFICIENT_STORAGE))
                }
                result => result.map_err(HttpError::from),
            }
        })
        .await
    }
}

fn single_header(headers: &HeaderMap, name: HeaderName) -> HttpResult<Option<&str>> {
    let mut values = headers.get_all(name).iter();
    match (values.next(), values.next()) {
        (None, _) => Ok(None),
        (Some(value), None) => value.to_str().map(Some).map_err(|_| BAD_REQUEST),
        _ => Err(BAD_REQUEST),
    }
}

fn declared_length(headers: &HeaderMap) -> HttpResult<Option<usize>> {
    let length = single_header(headers, header::CONTENT_LENGTH)?;
    if let Some(encoding) = single_header(headers, header::TRANSFER_ENCODING)?
        && (length.is_some() || !encoding.eq_ignore_ascii_case("chunked"))
    {
        return Err(BAD_REQUEST);
    }
    length
        .map(|length| {
            if length.is_empty() || !length.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(BAD_REQUEST);
            }
            length.parse().map_err(|_| TOO_LARGE)
        })
        .transpose()
}

async fn collect(
    mut request: Request,
    limit: usize,
    slots: Arc<Semaphore>,
) -> HttpResult<(OwnedSemaphorePermit, Bytes)> {
    let length = declared_length(request.headers())?;
    if request.headers().contains_key(header::CONTENT_ENCODING) {
        return Err(BAD_REQUEST);
    }
    if length.is_some_and(|length| length > limit) {
        return Err(TOO_LARGE);
    }
    let slot = slots
        .acquire_owned()
        .await
        .map_err(|_| HttpError(StatusCode::SERVICE_UNAVAILABLE))?;
    DefaultBodyLimit::max(limit).apply(&mut request);
    let bytes = Bytes::from_request(request, &())
        .await
        .map_err(|rejection| {
            if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
                TOO_LARGE
            } else {
                BAD_REQUEST
            }
        })?;
    if length.is_some_and(|length| bytes.len() != length) {
        return Err(BAD_REQUEST);
    }
    Ok((slot, bytes))
}

async fn json<T: DeserializeOwned>(
    request: Request,
    slots: Arc<Semaphore>,
) -> HttpResult<(OwnedSemaphorePermit, T)> {
    single_header(request.headers(), header::CONTENT_TYPE)?.ok_or(BAD_REQUEST)?;
    let media_type = request.headers()[header::CONTENT_TYPE].clone();
    let (slot, bytes) = collect(request, MAX_JSON_BYTES, slots).await?;
    if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
        return Err(BAD_REQUEST);
    }
    let mut request = Request::new(Body::from(bytes));
    request
        .headers_mut()
        .insert(header::CONTENT_TYPE, media_type);
    Json::from_request(request, &())
        .await
        .map(|Json(value)| (slot, value))
        .map_err(|_| BAD_REQUEST)
}

fn path<T>(path: Result<Path<T>, PathRejection>) -> HttpResult<T> {
    path.map(|Path(value)| value).map_err(|_| BAD_REQUEST)
}

#[derive(Serialize)]
struct CopiesResponse {
    copies: Vec<String>,
}

async fn list_copies<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(auth): Extension<Authorized>,
) -> HttpResult<Json<CopiesResponse>> {
    let copies = auth.run(state, Store::published_copies).await?;
    Ok(Json(CopiesResponse { copies }))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DevicesResponse {
    devices: Vec<String>,
    current_device_id: String,
}

async fn devices<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(auth): Extension<Authorized>,
    copy: Result<Path<String>, PathRejection>,
) -> HttpResult<Json<DevicesResponse>> {
    let copy = path(copy)?;
    let response = auth
        .run(state, move |store, session| {
            Ok(DevicesResponse {
                devices: store.granted_devices(session, &copy)?,
                current_device_id: session.device_id().to_owned(),
            })
        })
        .await?;
    Ok(Json(response))
}

async fn revoke_device<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(auth): Extension<Authorized>,
    scope: Result<Path<(String, String)>, PathRejection>,
) -> HttpResult<StatusCode> {
    let (copy, device) = path(scope)?;
    auth.run(state, move |store, session| {
        store.revoke_grant(session, &copy, &device)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateCopy {
    creation_id: String,
    recovery_record_hex: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CopyResponse {
    copy_id: String,
}

async fn create_copy<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(auth): Extension<Authorized>,
    Extension(slots): Extension<Arc<Semaphore>>,
    request: Request,
) -> HttpResult<Json<CopyResponse>> {
    let (slot, input) = json::<CreateCopy>(request, slots).await?;
    let copy_id = auth
        .run(state, move |store, session| {
            let _slot = slot;
            let record = hex::decode(input.recovery_record_hex)
                .map_err(|_| Error::Invalid("recovery record"))?;
            store.create_copy(session, &input.creation_id, &record)
        })
        .await?;
    Ok(Json(CopyResponse { copy_id }))
}

#[derive(Serialize)]
struct HeadResponse {
    head: Option<HeadFields>,
}

#[derive(Serialize)]
struct HeadFields {
    revision: String,
    manifest: String,
    payloads: Vec<String>,
}

async fn head<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(auth): Extension<Authorized>,
    copy: Result<Path<String>, PathRejection>,
) -> HttpResult<Json<HeadResponse>> {
    let copy = path(copy)?;
    let head = auth
        .run(state, move |store, session| store.head(session, &copy))
        .await?;
    Ok(Json(HeadResponse {
        head: head.map(
            |Head {
                 revision,
                 manifest,
                 payloads,
             }| HeadFields {
                revision,
                manifest,
                payloads,
            },
        ),
    }))
}

fn upload_digest(headers: &HeaderMap) -> HttpResult<Digest> {
    if !single_header(headers, header::CONTENT_TYPE)?
        .is_some_and(|value| value.eq_ignore_ascii_case(OCTET_STREAM))
    {
        return Err(BAD_REQUEST);
    }
    let mut digest = [0; 32];
    let hex = single_header(headers, HeaderName::from_static(SHA256))?.ok_or(BAD_REQUEST)?;
    hex::decode_to_slice(hex, &mut digest).map_err(|_| BAD_REQUEST)?;
    Ok(digest)
}

async fn upload<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(auth): Extension<Authorized>,
    Extension(slots): Extension<Arc<Semaphore>>,
    unit: Result<Path<(String, String)>, PathRejection>,
    request: Request,
) -> HttpResult<StatusCode> {
    let unit = path(unit)?;
    let digest = upload_digest(request.headers())?;
    let (copy, unit) = auth.check_transfer_scope(&state, unit).await?;
    let (slot, bytes) = collect(request, MAX_UNIT_BYTES, slots).await?;
    auth.run(state, move |store, session| {
        // A timed-out reply does not cancel a write already dispatched to the worker.
        let (_slot, bytes) = (slot, bytes);
        store.stage_unit(
            session,
            &copy,
            StagedUnit {
                id: &unit,
                info: UnitInfo {
                    byte_length: bytes.len(),
                    digest,
                },
                ciphertext: &bytes,
            },
        )
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn unit_headers(info: UnitInfo) -> [(HeaderName, HeaderValue); 2] {
    [
        (
            HeaderName::from_static(SHA256),
            HeaderValue::from_str(&hex::encode(info.digest)).expect("hex header"),
        ),
        (
            HeaderName::from_static(UNIT_LENGTH),
            HeaderValue::from(info.byte_length),
        ),
    ]
}

async fn unit_status<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(auth): Extension<Authorized>,
    unit: Result<Path<(String, String)>, PathRejection>,
) -> HttpResult<impl IntoResponse> {
    let (copy, unit) = path(unit)?;
    let info = auth
        .run(state, move |store, session| {
            store.unit_info(session, &copy, &unit)
        })
        .await?
        .ok_or(NOT_FOUND)?;
    Ok(unit_headers(info))
}

#[derive(Clone)]
struct DownloadSlots(Arc<Semaphore>);

struct DownloadBuffer {
    bytes: Vec<u8>,
    _slot: OwnedSemaphorePermit,
}

impl AsRef<[u8]> for DownloadBuffer {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

pub(super) fn buffered_download(bytes: Vec<u8>, slot: OwnedSemaphorePermit) -> Bytes {
    Bytes::from_owner(DownloadBuffer { bytes, _slot: slot })
}

async fn download<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(auth): Extension<Authorized>,
    Extension(DownloadSlots(slots)): Extension<DownloadSlots>,
    unit: Result<Path<(String, String)>, PathRejection>,
) -> HttpResult<impl IntoResponse> {
    let (copy, unit) = auth.check_transfer_scope(&state, path(unit)?).await?;
    let slot = slots
        .try_acquire_owned()
        .map_err(|_| HttpError(StatusCode::SERVICE_UNAVAILABLE))?;
    let download = auth
        .run(state, move |store, session| {
            Ok(store.read_unit(session, &copy, &unit)?.map(|bytes| {
                let info = UnitInfo {
                    byte_length: bytes.len(),
                    digest: Sha256::digest(&bytes).into(),
                };
                (info, buffered_download(bytes, slot))
            }))
        })
        .await?;
    let (info, bytes) = download.ok_or(NOT_FOUND)?;
    Ok((
        unit_headers(info),
        [(header::CONTENT_TYPE, OCTET_STREAM)],
        bytes,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Publish {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    expected_head: Option<String>,
    manifest: String,
    payloads: Vec<String>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Outcome {
    Committed { revision: String },
    Rejected { reason: Reason },
    NotRecorded,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum Reason {
    StaleHead,
    MissingMaterial,
}

impl From<PublicationOutcome> for Outcome {
    fn from(publication: PublicationOutcome) -> Self {
        match publication {
            PublicationOutcome::Committed { revision } => {
                outcome("committed");
                Self::Committed { revision }
            }
            PublicationOutcome::Rejected(rejection) => {
                outcome("rejected");
                let (code, response_reason) = match rejection {
                    Rejection::StaleHead => ("stale_head", Reason::StaleHead),
                    Rejection::MissingMaterial => ("missing_material", Reason::MissingMaterial),
                };
                reason(code);
                Self::Rejected {
                    reason: response_reason,
                }
            }
            PublicationOutcome::NotRecorded => {
                outcome("not_recorded");
                Self::NotRecorded
            }
        }
    }
}

async fn publish<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(auth): Extension<Authorized>,
    Extension(slots): Extension<Arc<Semaphore>>,
    operation: Result<Path<(String, String)>, PathRejection>,
    request: Request,
) -> HttpResult<Json<Outcome>> {
    let (copy, operation) = auth.check_transfer_scope(&state, path(operation)?).await?;
    let (slot, input) = json::<Publish>(request, slots).await?;
    let outcome = auth
        .run(state, move |store, session| {
            let _slot = slot;
            store.publish(
                session,
                &copy,
                Publication {
                    id: &operation,
                    expected_head: input.expected_head.as_deref(),
                    manifest: &input.manifest,
                    payloads: &input
                        .payloads
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>(),
                },
            )
        })
        .await?;
    Ok(Json(outcome.into()))
}

async fn publication_status<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(auth): Extension<Authorized>,
    operation: Result<Path<(String, String)>, PathRejection>,
) -> HttpResult<Json<Outcome>> {
    let (copy, operation) = path(operation)?;
    let outcome = auth
        .run(state, move |store, session| {
            store.publication_status(session, &copy, &operation)
        })
        .await?;
    Ok(Json(outcome.into()))
}

#[cfg(test)]
mod tests {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Waker},
    };

    use super::*;

    #[test]
    fn collection_accepts_the_exact_transfer_limit_and_waits_for_a_free_slot() {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                let slots = Arc::new(Semaphore::new(1));
                let full_size = 8 * 1024 * 1024;
                let request = Request::new(Body::from(vec![0; full_size]));
                let (permit, bytes) = collect(request, MAX_UNIT_BYTES, slots.clone())
                    .await
                    .unwrap();
                assert_eq!(bytes.len(), full_size);
                let mut pending = pin!(collect(
                    Request::new(Body::from("abc")),
                    MAX_UNIT_BYTES,
                    slots
                ));
                assert!(
                    pending
                        .as_mut()
                        .poll(&mut Context::from_waker(Waker::noop()))
                        .is_pending()
                );
                drop(bytes);
                drop(permit);
                assert_eq!(pending.await.unwrap().1, "abc");
            });
    }

    #[test]
    fn digest_header_is_one_hex_value_and_octet_stream_has_no_parameters() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("Application/Octet-Stream"),
        );
        headers.insert(SHA256, HeaderValue::from_str(&"aB".repeat(32)).unwrap());
        assert_eq!(upload_digest(&headers).unwrap(), [0xab; 32]);
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream; charset=utf-8"),
        );
        assert_eq!(
            upload_digest(&headers).unwrap_err().0,
            StatusCode::BAD_REQUEST
        );
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(OCTET_STREAM));
        headers.insert(
            SHA256,
            HeaderValue::from_str(&format!("{},{}", "ab".repeat(32), "00".repeat(32))).unwrap(),
        );
        assert_eq!(
            upload_digest(&headers).unwrap_err().0,
            StatusCode::BAD_REQUEST
        );
    }
}
