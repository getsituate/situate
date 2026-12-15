mod account_deletion;
mod request_log;
mod reservations;
#[cfg(all(test, feature = "postgres-tests"))]
mod tests;
mod workspace;
pub(crate) mod write_deadline;

use std::{env, ffi::OsStr, io, net::TcpListener, path::Path, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Request, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use situate_backend::{
    Error, Store,
    account::{AccountAuth, CodeRequest, MailDelivery, VerifiedCode},
};
use tokio::sync::Mutex;
use tower_http::{
    limit::RequestBodyLimitLayer, set_header::SetResponseHeaderLayer, timeout::TimeoutLayer,
};

use crate::{
    local_tls::TlsListener,
    mail::{LocalMail, Mailpit},
    probes, retention,
};

const MAX_BODY_BYTES: usize = 4096;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_STALL_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) enum Config {
    ProbesOnly,
    // Local account routes do not implement public ingress admission.
    LocalMail { key: [u8; 32], mail: Box<LocalMail> },
}

impl Config {
    pub(crate) fn from_env() -> Result<Self, &'static str> {
        if env::var_os("SITUATE_SYNC_LOCAL_MAIL").as_deref() != Some(OsStr::new("1")) {
            return Ok(Self::ProbesOnly);
        }
        let error = "SITUATE_SYNC_CODE_KEY must contain 32 random bytes encoded as hex";
        let encoded = env::var("SITUATE_SYNC_CODE_KEY").map_err(|_| error)?;
        let mut key = [0; 32];
        hex::decode_to_slice(encoded, &mut key).map_err(|_| error)?;
        let mail = match env::var_os("SITUATE_SYNC_LOCAL_SMTP_FILE") {
            Some(path) => LocalMail::relay(Path::new(&path))?,
            None => LocalMail::Capture(Mailpit::new()),
        };
        Ok(Self::LocalMail {
            key,
            mail: Box::new(mail),
        })
    }
}

pub(crate) fn serve(
    listener: TcpListener,
    store: Store,
    config: Config,
    tls: Option<tokio_rustls::TlsAcceptor>,
) -> io::Result<()> {
    let Config::LocalMail { key, mail } = config else {
        return probes::serve(listener, store);
    };
    listener.set_nonblocking(true)?;
    // Keep an owner outside the runtime: dropping a synchronous Store can also block.
    let state = Arc::new(Mutex::new(LocalAccount {
        store,
        auth: AccountAuth::new(key),
        mail: *mail,
    }));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let maintenance = state.clone();
        tokio::spawn(async move {
            let interval_start = tokio::time::Instant::now() + retention::SWEEP_INTERVAL;
            let mut interval = tokio::time::interval_at(interval_start, retention::SWEEP_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                let mut account = maintenance.clone().lock_owned().await;
                if tokio::task::spawn_blocking(move || {
                    let LocalAccount { store, auth, .. } = &mut *account;
                    retention::report("account_verifications", auth.prune_expired(store));
                    retention::sweep(store);
                })
                .await
                .is_err()
                {
                    tracing::error!(event = "retention_worker_stopped");
                    break;
                }
            }
        });
        let router = local_router(state.clone());
        match tls {
            Some(tls) => {
                axum::serve(TlsListener::new(listener, tls, WRITE_STALL_TIMEOUT), router).await
            }
            None => {
                axum::serve(
                    write_deadline::WriteDeadline::new(listener, WRITE_STALL_TIMEOUT),
                    router,
                )
                .await
            }
        }
    })
}

struct LocalAccount<M> {
    store: Store,
    auth: AccountAuth,
    mail: M,
}

type AccountState<M> = Arc<Mutex<LocalAccount<M>>>;

type HttpResult<T> = Result<T, HttpError>;

fn local_router<M: MailDelivery + Send + 'static>(state: AccountState<M>) -> Router {
    let account = Router::new()
        .route("/v1/account/email-code", post(request_code::<M>))
        .route("/v1/account/verify-code", post(verify_code::<M>))
        .route("/v1/account/confirm-creation", post(confirm_creation::<M>))
        .route("/v1/account/sign-out", post(sign_out::<M, false>))
        .route("/v1/account/sign-out-all", post(sign_out::<M, true>))
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .with_state(state.clone())
        .merge(account_deletion::routes(state.clone()))
        .merge(workspace::routes(state.clone()))
        .merge(reservations::routes(state.clone()))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ));
    Router::new()
        .route("/healthz", get(|| async { StatusCode::OK }))
        .route(
            "/readyz",
            get(ready::<M>).layer(TimeoutLayer::with_status_code(
                StatusCode::SERVICE_UNAVAILABLE,
                Duration::from_secs(2),
            )),
        )
        .with_state(state)
        .merge(account)
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .layer(middleware::from_fn(request_log::observe))
}

async fn ready<M: Send + 'static>(State(state): State<AccountState<M>>) -> HttpResult<StatusCode> {
    blocking(state, |account| {
        account.store.check_connection().map_err(|error| {
            request_log::reason(error.diagnostic_code());
            HttpError(StatusCode::SERVICE_UNAVAILABLE)
        })?;
        Ok(StatusCode::OK)
    })
    .await
}

async fn blocking<M: Send + 'static, T: Send + 'static>(
    state: AccountState<M>,
    operation: impl FnOnce(&mut LocalAccount<M>) -> HttpResult<T> + Send + 'static,
) -> HttpResult<T> {
    // Wait asynchronously so a timed-out request still waiting for the Store never runs.
    let mut account = state.lock_owned().await;
    let span = tracing::Span::current();
    tokio::task::spawn_blocking(move || span.in_scope(|| operation(&mut account)))
        .await
        .map_err(|_| {
            request_log::reason("store_worker_failed");
            HttpError(StatusCode::INTERNAL_SERVER_ERROR)
        })?
}

#[derive(Debug)]
struct HttpError(StatusCode);

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        let mut response = self.0.into_response();
        if self.0 == StatusCode::UNAUTHORIZED {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        response
    }
}

impl From<Error> for HttpError {
    fn from(error: Error) -> Self {
        request_log::reason(error.diagnostic_code());
        Self(match error {
            Error::Denied => StatusCode::FORBIDDEN,
            Error::NotFound => StatusCode::NOT_FOUND,
            Error::Invalid(_) => StatusCode::BAD_REQUEST,
            Error::Capacity(_) | Error::Conflict => StatusCode::CONFLICT,
            Error::InvalidClock => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        })
    }
}

fn json_body<T>(body: Result<Json<T>, JsonRejection>) -> HttpResult<T> {
    body.map(|Json(value)| value)
        .map_err(|rejection| HttpError(rejection.status()))
}

fn canonical_address(raw: &str) -> HttpResult<String> {
    situate_sync_protocol::canonical_account_email(raw).ok_or(HttpError(StatusCode::BAD_REQUEST))
}

fn require_allowed_recipient(mail: &impl MailDelivery, email: &str) -> HttpResult<()> {
    if !mail.allows_recipient(email) {
        request_log::reason("recipient_not_allowed");
        return Err(HttpError(StatusCode::FORBIDDEN));
    }
    Ok(())
}

#[derive(Deserialize)]
struct EmailCodeRequest {
    email: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EmailCodeResponse {
    challenge_id: String,
}

async fn request_code<M: MailDelivery + Send + 'static>(
    State(state): State<AccountState<M>>,
    body: Result<Json<EmailCodeRequest>, JsonRejection>,
) -> HttpResult<Json<EmailCodeResponse>> {
    let email = canonical_address(&json_body(body)?.email)?;
    blocking(state, move |LocalAccount { store, auth, mail }| {
        require_allowed_recipient(mail, &email)?;
        match auth.request_code(store, mail, &email)? {
            CodeRequest::Sent(challenge_id) => Ok(Json(EmailCodeResponse { challenge_id })),
            CodeRequest::Throttled => {
                request_log::reason("code_throttled");
                Err(HttpError(StatusCode::TOO_MANY_REQUESTS))
            }
            CodeRequest::Unavailable => {
                request_log::reason("code_unavailable");
                Err(HttpError(StatusCode::SERVICE_UNAVAILABLE))
            }
        }
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerifyCodeRequest {
    email: String,
    challenge_id: String,
    code: String,
    device_credential: String,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum VerifyCodeResponse {
    CreationRequired { ticket: String },
    SignedIn { bearer: String },
}

async fn verify_code<M: MailDelivery + Send + 'static>(
    State(state): State<AccountState<M>>,
    body: Result<Json<VerifyCodeRequest>, JsonRejection>,
) -> HttpResult<Json<VerifyCodeResponse>> {
    let request = json_body(body)?;
    let email = canonical_address(&request.email)?;
    blocking(state, move |LocalAccount { store, auth, mail }| {
        require_allowed_recipient(mail, &email)?;
        Ok(Json(
            match auth.verify_code(
                store,
                &email,
                &request.challenge_id,
                &request.code,
                &request.device_credential,
            )? {
                VerifiedCode::CreationRequired(ticket) => {
                    request_log::outcome("creation_required");
                    VerifyCodeResponse::CreationRequired {
                        ticket: ticket.expose().to_owned(),
                    }
                }
                VerifiedCode::SignedIn(bearer) => {
                    request_log::outcome("signed_in");
                    VerifyCodeResponse::SignedIn {
                        bearer: bearer.expose().to_owned(),
                    }
                }
            },
        ))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreationRequest {
    ticket: String,
    device_credential: String,
}

#[derive(Serialize)]
struct CreationResponse {
    bearer: String,
}

async fn confirm_creation<M: MailDelivery + Send + 'static>(
    State(state): State<AccountState<M>>,
    body: Result<Json<CreationRequest>, JsonRejection>,
) -> HttpResult<Json<CreationResponse>> {
    let request = json_body(body)?;
    blocking(state, move |LocalAccount { store, auth, .. }| {
        let bearer = auth.confirm_creation(store, &request.ticket, &request.device_credential)?;
        Ok(Json(CreationResponse {
            bearer: bearer.expose().to_owned(),
        }))
    })
    .await
}

fn bearer_token(headers: &HeaderMap) -> HttpResult<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    values
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer") && values.next().is_none())
        .map(|(_, token)| token.trim_start_matches(' '))
        .filter(|token| {
            !token.is_empty()
                && !token
                    .bytes()
                    .any(|byte| byte.is_ascii_whitespace() || byte == b',')
        })
        .ok_or_else(|| {
            request_log::reason("missing_or_invalid_bearer");
            HttpError(StatusCode::UNAUTHORIZED)
        })
}

async fn sign_out<M: MailDelivery + Send + 'static, const ALL_DEVICES: bool>(
    State(state): State<AccountState<M>>,
    request: Request,
) -> HttpResult<StatusCode> {
    let (parts, body) = request.into_parts();
    let bearer = bearer_token(&parts.headers)?.to_owned();
    let declares_body = parts
        .headers
        .get_all(header::CONTENT_LENGTH)
        .iter()
        .any(|value| {
            let declared = value.as_bytes();
            declared.is_empty() || declared.iter().any(|&byte| byte != b'0')
        });
    // Hyper discards Content-Length when Transfer-Encoding is present.
    if declares_body
        || parts.headers.contains_key(header::TRANSFER_ENCODING)
        || to_bytes(body, 0).await.is_err()
    {
        return Err(HttpError(StatusCode::BAD_REQUEST));
    }
    blocking(state, move |LocalAccount { store, .. }| {
        let auth_error = |error| match error {
            Error::Denied => {
                request_log::reason("session_rejected");
                HttpError(StatusCode::UNAUTHORIZED)
            }
            other => HttpError::from(other),
        };
        let session = store.authenticate(&bearer).map_err(auth_error)?;
        if ALL_DEVICES {
            store.sign_out_all(&session)
        } else {
            store.sign_out(&session)
        }
        .map_err(auth_error)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
