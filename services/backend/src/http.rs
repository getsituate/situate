mod account_deletion;
mod admin;
mod events;
mod hosted;
mod posthog;
mod request_log;
mod reservations;
#[cfg(all(test, feature = "postgres-tests"))]
mod tests;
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
    account::{AccountAuth, AccountSession, CodeRequest, MailDelivery, VerifiedCode},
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

const REPORT_PATH: &str = "/v1/account/diagnostic-reports";
const MAX_BODY_BYTES: usize = 4096;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_STALL_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) enum Config {
    ProbesOnly,
    Hosted {
        key: [u8; 32],
        settings: Box<hosted::Settings>,
    },
    // Local account routes do not implement public ingress admission.
    LocalMail {
        key: [u8; 32],
        mail: Box<LocalMail>,
        admin_token: Option<Arc<str>>,
    },
}

impl Config {
    pub(crate) fn from_env() -> Result<Self, &'static str> {
        let hosted = env::var_os("SITUATE_SYNC_HOSTED_FILE");
        let local = env::var_os("SITUATE_SYNC_LOCAL_MAIL");
        let relay = env::var_os("SITUATE_SYNC_LOCAL_SMTP_FILE");
        let admin_token = env::var_os("SITUATE_SYNC_LOCAL_ADMIN_TOKEN");
        if admin_token.is_some()
            && (hosted.is_some() || relay.is_some() || local.as_deref() != Some(OsStr::new("1")))
        {
            return Err("the local admin portal requires Mailpit");
        }
        if hosted.is_some() && (local.is_some() || relay.is_some()) {
            return Err("hosted mode cannot use local mail settings");
        }
        if hosted.is_none() && local.as_deref() != Some(OsStr::new("1")) {
            return Ok(Self::ProbesOnly);
        }
        let error = "SITUATE_SYNC_CODE_KEY must contain 32 random bytes encoded as hex";
        let encoded = env::var("SITUATE_SYNC_CODE_KEY").map_err(|_| error)?;
        let mut key = [0; 32];
        hex::decode_to_slice(encoded, &mut key).map_err(|_| error)?;
        if let Some(path) = hosted {
            return Ok(Self::Hosted {
                key,
                settings: Box::new(hosted::Settings::load(Path::new(&path))?),
            });
        }
        let mail = match relay {
            Some(path) => LocalMail::relay(Path::new(&path))?,
            None => LocalMail::Capture(Mailpit::new()),
        };
        Ok(Self::LocalMail {
            key,
            mail: Box::new(mail),
            admin_token: admin_token
                .map(|value| {
                    value
                        .to_str()
                        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                        .map(Arc::from)
                        .ok_or("invalid local admin token")
                })
                .transpose()?,
        })
    }
}

pub(crate) fn serve(
    listener: TcpListener,
    mut store: Store,
    config: Config,
    tls: Option<tokio_rustls::TlsAcceptor>,
    url: &str,
    announce: impl FnOnce(&TcpListener) -> io::Result<()>,
) -> io::Result<()> {
    match config {
        Config::ProbesOnly => {
            announce(&listener)?;
            probes::serve(listener, store)
        }
        Config::LocalMail {
            key,
            mail,
            admin_token,
        } => {
            let routes = match admin_token {
                Some(token) => Some(Routes::LocalAdmin {
                    token,
                    key,
                    portal: admin::data(&store, url)?,
                }),
                None => None,
            };
            let account = LocalAccount {
                store,
                auth: AccountAuth::new(key)
                    .with_admin_mailbox(routes.as_ref().map(|_| admin::LOCAL_EMAIL)),
                mail: *mail,
            };
            serve_accounts(listener, account, tls, routes, None, url, announce)
        }
        Config::Hosted { key, settings } => {
            let admin = match settings.admin_email {
                Some(email) => Some(Box::new(admin::Config {
                    email,
                    key,
                    mail: settings.smtp.clone(),
                    portal: admin::open(&store, url)?,
                })),
                None => None,
            };
            let auth = AccountAuth::for_service(key, &store)
                .with_admin_mailbox(admin.as_ref().map(|admin| admin.email.as_str()));
            let owner = admin
                .as_ref()
                .map(|config| situate_backend::admin::TokenOwner::for_staff(&key, &config.email));
            store
                .retain_report_tokens(owner)
                .map_err(|error| io::Error::other(error.diagnostic_code()))?;
            let account = LocalAccount {
                store: match settings.allowed_emails {
                    Some(emails) => store.with_allowed_emails(emails),
                    None => store,
                },
                auth,
                mail: settings.smtp,
            };
            serve_accounts(
                listener,
                account,
                None,
                Some(Routes::Hosted {
                    ingress: settings.ingress,
                    admin,
                }),
                settings.posthog_token,
                url,
                announce,
            )
        }
    }
}

#[derive(Clone)]
enum Routes {
    Hosted {
        ingress: hosted::Ingress,
        admin: Option<Box<admin::Config<situate_backend::hosted_accounts::HostedSmtp>>>,
    },
    LocalAdmin {
        token: Arc<str>,
        key: [u8; 32],
        portal: admin::Portal,
    },
}

fn serve_accounts<M: MailDelivery + Send + 'static>(
    listener: TcpListener,
    mut account: LocalAccount<M>,
    tls: Option<tokio_rustls::TlsAcceptor>,
    routes: Option<Routes>,
    posthog_token: Option<String>,
    url: &str,
    announce: impl FnOnce(&TcpListener) -> io::Result<()>,
) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    if let Some(token) = posthog_token {
        account.store.set_analytics(posthog::start(&runtime, token));
    }
    // Keep an owner outside the runtime: dropping a synchronous Store can also block.
    let state = ServiceState::open(account, url)
        .map_err(|error| io::Error::other(error.diagnostic_code()))?;
    runtime.block_on(async {
        #[cfg(unix)]
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        // A proxy can still be forwarding an upload when it stops accepting connections.
        // End long-lived streams first without closing the HTTP listener.
        #[cfg(unix)]
        if state.overlap {
            let mut quiesce =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined1())?;
            let streams = state.drain.clone();
            tokio::spawn(async move {
                quiesce.recv().await;
                streams.send_replace(true);
            });
        }
        let drain = state.drain.clone();
        #[cfg(unix)]
        let mut disconnected = state.disconnected.subscribe();
        let shutdown = async move {
            #[cfg(unix)]
            tokio::select! {
                _ = term.recv() => {}
                _ = disconnected.wait_for(|lost| *lost) => {}
            }
            #[cfg(not(unix))]
            std::future::pending::<()>().await;
            drain.send_replace(true);
        };
        announce(&listener)?;
        let listener = tokio::net::TcpListener::from_std(listener)?;
        let maintenance = state.account.clone();
        tokio::spawn(async move {
            let interval_start = tokio::time::Instant::now() + retention::SWEEP_INTERVAL;
            let mut interval = tokio::time::interval_at(interval_start, retention::SWEEP_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                let mut account = maintenance.clone().lock_owned().await;
                if tokio::task::spawn_blocking(move || {
                    let LocalAccount { store, auth, .. } = &mut *account;
                    store.refresh_listeners();
                    match store.owns_maintenance() {
                        Ok(true) => {
                            retention::report("account_verifications", auth.prune_expired(store));
                            retention::sweep(store);
                        }
                        Ok(false) => {}
                        Err(error) => retention::report("maintenance_lock", Err(error)),
                    }
                })
                .await
                .is_err()
                {
                    tracing::error!(event = "retention_worker_stopped");
                    break;
                }
            }
        });
        let router = account_router(state.clone(), routes.clone());
        match tls {
            Some(tls) => {
                axum::serve(TlsListener::new(listener, tls, WRITE_STALL_TIMEOUT), router)
                    .with_graceful_shutdown(shutdown)
                    .await
            }
            None => {
                axum::serve(
                    write_deadline::WriteDeadline::new(listener, WRITE_STALL_TIMEOUT),
                    router.into_make_service_with_connect_info::<hosted::Peer>(),
                )
                .with_graceful_shutdown(shutdown)
                .await
            }
        }?;
        if *state.disconnected.borrow() {
            return Err(io::Error::other("PostgreSQL session closed"));
        }
        Ok(())
    })
}

struct LocalAccount<M> {
    store: Store,
    auth: AccountAuth,
    mail: M,
}

struct ServiceState<M> {
    overlap: bool,
    drain: tokio::sync::watch::Sender<bool>,
    disconnected: tokio::sync::watch::Sender<bool>,
    account: Arc<Mutex<LocalAccount<M>>>,
    readers: [Arc<Mutex<Store>>; 2],
}

type AccountState<M> = Arc<ServiceState<M>>;

impl<M> ServiceState<M> {
    fn open(account: LocalAccount<M>, url: &str) -> Result<AccountState<M>, Error> {
        let reader = || {
            account
                .store
                .open_record_reader(url)
                .map(|store| Arc::new(Mutex::new(store)))
        };
        Ok(Arc::new(Self {
            overlap: account.store.overlaps(),
            drain: tokio::sync::watch::Sender::new(false),
            disconnected: tokio::sync::watch::Sender::new(false),
            readers: [reader()?, reader()?],
            account: Arc::new(Mutex::new(account)),
        }))
    }
}

type HttpResult<T> = Result<T, HttpError>;

fn account_router<M: MailDelivery + Send + 'static>(
    state: AccountState<M>,
    routes: Option<Routes>,
) -> Router {
    let account = Router::new()
        .route("/v1/sync/events", events::route::<M>())
        .route("/v1/account/email-code", post(request_code::<M>))
        .route("/v1/account/verify-code", post(verify_code::<M>))
        .route("/v1/account/confirm-creation", post(confirm_creation::<M>))
        .route("/v1/account/sessions", post(sessions::<M>))
        .route("/v1/account/sign-out-session", post(sign_out_session::<M>))
        .route("/v1/account/sign-out", post(sign_out::<M, false>))
        .route("/v1/account/sign-out-all", post(sign_out::<M, true>))
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .with_state(state.clone())
        .route(
            REPORT_PATH,
            post(submit_report::<M>)
                .layer(RequestBodyLimitLayer::new(64 * 1024))
                .with_state(state.clone()),
        )
        .merge(account_deletion::routes(state.clone()))
        .merge(reservations::routes(state.clone()))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ));
    let portal_reader = match &routes {
        Some(Routes::Hosted { admin, .. }) => {
            admin.as_ref().map(|config| config.portal.reader.clone())
        }
        Some(Routes::LocalAdmin { portal, .. }) => Some(portal.reader.clone()),
        None => None,
    };
    let mut router = Router::new()
        .route("/healthz", get(|| async { StatusCode::OK }))
        .route(
            "/readyz",
            get(ready::<M>).layer(TimeoutLayer::with_status_code(
                StatusCode::SERVICE_UNAVAILABLE,
                Duration::from_secs(2),
            )),
        )
        .with_state((state.clone(), portal_reader))
        .merge(account);
    match routes {
        Some(Routes::Hosted { ingress, admin }) => {
            if let Some(config) = admin {
                router = router.merge(admin::routes(state.clone(), *config, None));
            }
            router = ingress.protect_with(router, state.overlap.then_some(state));
        }
        Some(Routes::LocalAdmin { token, key, portal }) => {
            let config = admin::Config {
                key,
                portal,
                email: admin::LOCAL_EMAIL.into(),
                mail: Mailpit::new(),
            };
            router = router.merge(admin::routes(state, config, Some(token)));
        }
        None => {}
    }
    router
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
        .layer(middleware::from_fn(request_log::observe))
}

async fn submit_report<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    body: Result<Json<situate_backend::reports::Report>, JsonRejection>,
) -> HttpResult<StatusCode> {
    let report = json_body(body)?;
    blocking(state, move |account| {
        account.store.save_report(report).map_err(|error| {
            request_log::reason(error.diagnostic_code());
            HttpError(match error {
                Error::Invalid(_) => StatusCode::BAD_REQUEST,
                Error::Conflict => StatusCode::CONFLICT,
                Error::Capacity(_) => StatusCode::TOO_MANY_REQUESTS,
                _ => StatusCode::SERVICE_UNAVAILABLE,
            })
        })
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn ready<M: Send + 'static>(
    State((state, portal)): State<(AccountState<M>, Option<admin::Reader>)>,
) -> HttpResult<StatusCode> {
    let check = |store: &mut Store, state: &ServiceState<M>| {
        store.check_connection().map_err(|error| {
            // A new tunnel cannot restore the old session locks. Rejoin through
            // normal startup, never by reconnecting a writer in place.
            if state.overlap
                && !*state.drain.borrow()
                && matches!(&error, Error::Database(db) if db.is_closed())
            {
                state.disconnected.send_replace(true);
            }
            request_log::reason(error.diagnostic_code());
            HttpError(StatusCode::SERVICE_UNAVAILABLE)
        })
    };
    let writer = state.clone();
    blocking(state.clone(), move |account| {
        check(&mut account.store, &writer)
    })
    .await?;
    for reader in state.readers.iter().chain(portal.iter()) {
        let owner = state.clone();
        worker(reader.clone().lock_owned().await, move |store| {
            check(store, &owner)
        })
        .await?;
    }
    Ok(StatusCode::OK)
}

async fn blocking<M: Send + 'static, T: Send + 'static>(
    state: AccountState<M>,
    operation: impl FnOnce(&mut LocalAccount<M>) -> HttpResult<T> + Send + 'static,
) -> HttpResult<T> {
    // Wait asynchronously so a timed-out request still waiting for the Store never runs.
    worker(state.account.clone().lock_owned().await, operation).await
}

async fn worker<S: Send + 'static, T: Send + 'static>(
    mut store: tokio::sync::OwnedMutexGuard<S>,
    operation: impl FnOnce(&mut S) -> HttpResult<T> + Send + 'static,
) -> HttpResult<T> {
    let span = tracing::Span::current();
    // Dropping the request aborts a queued worker before it starts running.
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn_blocking(move || span.in_scope(|| operation(&mut store)));
    tasks
        .join_next()
        .await
        .expect("one store worker")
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

fn code_response(result: CodeRequest) -> HttpResult<Response> {
    match result {
        CodeRequest::Sent(challenge_id) => {
            Ok(Json(EmailCodeResponse { challenge_id }).into_response())
        }
        CodeRequest::Throttled {
            retry_after_seconds,
        } => {
            request_log::reason("code_throttled");
            Ok((
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, retry_after_seconds.to_string())],
            )
                .into_response())
        }
        CodeRequest::Unavailable => {
            request_log::reason("code_unavailable");
            Err(HttpError(StatusCode::SERVICE_UNAVAILABLE))
        }
    }
}

async fn request_code<M: MailDelivery + Send + 'static>(
    State(state): State<AccountState<M>>,
    body: Result<Json<EmailCodeRequest>, JsonRejection>,
) -> HttpResult<Response> {
    let email = canonical_address(&json_body(body)?.email)?;
    blocking(state, move |LocalAccount { store, auth, mail }| {
        require_allowed_recipient(mail, &email)?;
        code_response(auth.request_code(store, mail, &email)?)
    })
    .await
}

// Both sign-in requests require an explicit null when the hostname is unknown.
#[derive(Deserialize)]
struct SessionHostname(Option<String>);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VerifyCodeRequest {
    email: String,
    challenge_id: String,
    code: String,
    device_credential: String,
    hostname: SessionHostname,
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
                request.hostname.0.as_deref(),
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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreationRequest {
    ticket: String,
    device_credential: String,
    hostname: SessionHostname,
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
        let bearer = auth.confirm_creation(
            store,
            &request.ticket,
            &request.device_credential,
            request.hostname.0.as_deref(),
        )?;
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

fn auth_error(error: Error) -> HttpError {
    match error {
        Error::Denied => {
            request_log::reason("session_rejected");
            HttpError(StatusCode::UNAUTHORIZED)
        }
        other => other.into(),
    }
}

async fn empty_bearer_request(request: Request) -> HttpResult<String> {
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
    Ok(bearer)
}

#[derive(Serialize)]
struct SessionList {
    sessions: Vec<AccountSession>,
}

async fn sessions<M: MailDelivery + Send + 'static>(
    State(state): State<AccountState<M>>,
    request: Request,
) -> HttpResult<Json<SessionList>> {
    let bearer = empty_bearer_request(request).await?;
    blocking(state, move |LocalAccount { store, .. }| {
        let session = store.authenticate(&bearer).map_err(auth_error)?;
        Ok(Json(SessionList {
            sessions: store.account_sessions(&session).map_err(auth_error)?,
        }))
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum SignOutTarget {
    SessionId(String),
}

async fn sign_out_session<M: MailDelivery + Send + 'static>(
    State(state): State<AccountState<M>>,
    headers: HeaderMap,
    body: Result<Json<SignOutTarget>, JsonRejection>,
) -> HttpResult<StatusCode> {
    let bearer = bearer_token(&headers)?.to_owned();
    let Json(SignOutTarget::SessionId(id)) =
        body.map_err(|_| HttpError(StatusCode::BAD_REQUEST))?;
    blocking(state, move |LocalAccount { store, .. }| {
        let session = store.authenticate(&bearer).map_err(auth_error)?;
        store.sign_out_session(&session, &id).map_err(auth_error)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn sign_out<M: MailDelivery + Send + 'static, const ALL_DEVICES: bool>(
    State(state): State<AccountState<M>>,
    request: Request,
) -> HttpResult<StatusCode> {
    let bearer = empty_bearer_request(request).await?;
    blocking(state, move |LocalAccount { store, .. }| {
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
