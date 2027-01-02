mod auth;
mod portal;
#[cfg(test)]
mod tests;

use std::{
    net::{IpAddr, Ipv4Addr},
    sync::{Arc, Mutex, MutexGuard},
};

use axum::{
    Extension, Json, Router,
    body::{Body, to_bytes},
    extract::{Request, State, rejection::JsonRejection},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::post,
};
use serde::Deserialize;
use situate_backend::{
    account::{AdminReservation, MailDelivery},
    admin::{ReportAccess, TokenAction},
};
use tokio::sync::mpsc;
use tower_http::timeout::TimeoutLayer;

use super::{
    AccountState, EmailCodeResponse, LocalAccount, MAX_BODY_BYTES, REQUEST_TIMEOUT, blocking,
    hosted::{admin_address, single_header},
};
use auth::{Auth, Delivery, MAX_REQUESTS, Right, SESSION_SECONDS, Staff};

const COOKIE: &str = "__Host-situate-admin";

#[derive(Clone)]
pub(super) struct Config<M> {
    pub email: String,
    pub key: [u8; 32],
    pub mail: M,
    pub portal: Portal,
}

pub(super) const LOCAL_EMAIL: &str = "admin@support.test";
pub(super) use portal::{Portal, Reader, data, open};

#[derive(Clone)]
struct Admin {
    auth: Arc<Mutex<Auth>>,
    queue: mpsc::Sender<Delivery>,
}

impl Admin {
    fn new(staff: Staff, key: [u8; 32]) -> (Self, mpsc::Receiver<Delivery>) {
        let (queue, receiver) = mpsc::channel(MAX_REQUESTS);
        (
            Self {
                auth: Arc::new(Mutex::new(Auth::new(staff, key))),
                queue,
            },
            receiver,
        )
    }

    fn lock(&self) -> Result<MutexGuard<'_, Auth>, Failure> {
        self.auth.lock().map_err(|_| Failure::Unavailable)
    }
}

pub(super) fn routes<M: MailDelivery + Send + 'static>(
    account: AccountState<M>,
    config: Config<impl MailDelivery + Send + 'static>,
    local_token: Option<Arc<str>>,
) -> Router {
    let staff = Staff {
        email: config.email,
        rights: &[Right::Reports, Right::Accounts],
    };
    let (admin, receiver) = Admin::new(staff, config.key);
    tokio::spawn(dispatch(
        account.clone(),
        config.mail,
        admin.auth.clone(),
        receiver,
    ));
    secure(admin, config.portal.router, local_token, Some(account))
}

// Keep the receiver independent of request cancellation. Only budget reservation needs the writer.
async fn dispatch<M: Send + 'static>(
    account: AccountState<M>,
    mut mail: impl MailDelivery + Send + 'static,
    auth: Arc<Mutex<Auth>>,
    mut receiver: mpsc::Receiver<Delivery>,
) {
    'queue: while let Some(delivery) = receiver.recv().await {
        let pending = || auth.lock().is_ok_and(|auth| auth.pending(&delivery));
        loop {
            if !pending() {
                continue 'queue;
            }
            let email = delivery.email.clone();
            let reservation =
                blocking(
                    account.clone(),
                    move |LocalAccount { store, auth, .. }| {
                        Ok(auth.reserve_admin_email(store, &email)?)
                    },
                )
                .await;
            match reservation {
                Ok(AdminReservation::Reserved) if pending() => break,
                // The previous handoff may have started later than its HTTP request.
                Ok(AdminReservation::Cooldown(wait)) => tokio::time::sleep(wait).await,
                _ => continue 'queue,
            }
        }
        let id = delivery.id;
        let result = tokio::task::spawn_blocking(move || {
            let sent = mail.deliver_admin(&delivery.email, &delivery.code).is_ok();
            (mail, sent)
        })
        .await;
        let Ok((transport, sent)) = result else {
            tracing::error!(event = "admin_mail_worker_stopped");
            break;
        };
        mail = transport;
        if sent && let Ok(mut auth) = auth.lock() {
            auth.delivered(&id);
        }
    }
}

fn secure<M: Send + 'static>(
    admin: Admin,
    portal: Router,
    local_token: Option<Arc<str>>,
    account: Option<AccountState<M>>,
) -> Router {
    let shared = account.as_ref().filter(|state| state.overlap).cloned();
    Router::new()
        .route("/api/code", post(code::<M>))
        .route("/api/verify", post(verify::<M>))
        .route(
            "/api/session",
            post(session::<M>).with_state((admin.clone(), account)),
        )
        .route("/api/logout", post(logout))
        .with_state(admin.clone())
        .merge(portal)
        .layer(middleware::from_fn_with_state(
            (admin, local_token),
            guard::<M>,
        ))
        .layer(Extension(shared))
        .layer(middleware::map_response(portal::headers))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ))
}

async fn guard<M: Send + 'static>(
    Extension(shared): Extension<Option<AccountState<M>>>,
    State((admin, local_token)): State<(Admin, Option<Arc<str>>)>,
    mut request: Request,
    next: Next,
) -> Result<Response, Failure> {
    let origin = if let Some(token) = local_token {
        if request.uri().query().is_some()
            || request.uri().authority().is_some()
            || !single_header(request.headers(), "x-situate-local-admin", &token)
        {
            return Err(Failure::NotFound);
        }
        request
            .extensions_mut()
            .insert(IpAddr::V4(Ipv4Addr::LOCALHOST));
        "https://127.0.0.1"
    } else {
        "https://admin.getsituate.com"
    };
    let right = match request.uri().path() {
        "/api/code" | "/api/verify" | "/api/session" | "/api/logout" => None,
        "/api/reports" | "/api/report" => Some(Right::Reports),
        "/api/accounts" | "/api/account" => Some(Right::Accounts),
        path if request.method() == Method::GET
            && (path == "/" || path.starts_with("/assets/")) =>
        {
            return Ok(next.run(request).await);
        }
        _ => return Err(Failure::NotFound),
    };
    if request.method() != Method::POST {
        return Err(Failure::NotFound);
    }
    let headers = request.headers();
    if !single_header(headers, "origin", origin) || !single_header(headers, "x-situate-csrf", "1") {
        return Err(Failure::Forbidden);
    }
    if !single_header(headers, "content-type", "application/json") {
        return Err(Failure::Invalid);
    }
    // Authorize after reading the bounded body so a slow upload cannot extend a session.
    let body = to_bytes(std::mem::take(request.body_mut()), MAX_BODY_BYTES)
        .await
        .map_err(|_| Failure::Invalid)?;
    if request.headers().contains_key(header::AUTHORIZATION) {
        if right != Some(Right::Reports) || request.headers().contains_key(header::COOKIE) {
            return Err(Failure::Unauthorized);
        }
        let source = *request
            .extensions()
            .get::<IpAddr>()
            .ok_or(Failure::Forbidden)?;
        let digest = auth::report_digest(super::bearer_token(request.headers()).ok());
        if let Some(state) = shared {
            charge(state, auth::REPORT_READS, source, digest).await?;
        }
        let access = admin.lock()?.report_access(source, digest)?;
        request.extensions_mut().insert(access);
    } else if let Some(required) = right {
        admin
            .lock()?
            .authorize(cookie(request.headers()), Some(required))?;
        if required == Right::Reports {
            request.extensions_mut().insert(ReportAccess::Browser);
        }
    }
    if !body.trim_ascii_start().starts_with(b"{") {
        return Err(Failure::Invalid);
    }
    *request.body_mut() = Body::from(body);
    Ok(next.run(request).await)
}

fn cookie(headers: &HeaderMap) -> &str {
    let mut tokens = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter_map(|(name, token)| (name == COOKIE).then_some(token));
    match (tokens.next(), tokens.next()) {
        (Some(token), None) => token,
        _ => "",
    }
}

fn set_cookie(token: &str, seconds: u64) -> [(header::HeaderName, String); 1] {
    [(
        header::SET_COOKIE,
        format!("{COOKIE}={token}; Max-Age={seconds}; Path=/; Secure; HttpOnly; SameSite=Strict"),
    )]
}

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Invalid,
    Unauthorized,
    Forbidden,
    NotFound,
    Throttled(u64),
    Unavailable,
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        match self {
            Self::Invalid => StatusCode::BAD_REQUEST,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Throttled(seconds) => {
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    [(header::RETRY_AFTER, seconds.to_string())],
                )
                    .into_response();
            }
            Self::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        }
        .into_response()
    }
}

fn input<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, Failure> {
    body.map(|Json(value)| value).map_err(|_| Failure::Invalid)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CodeRequest {
    email: String,
}

async fn charge<M: Send + 'static>(
    shared: AccountState<M>,
    limits: situate_backend::RollingBudget,
    ip: IpAddr,
    recipient: Option<situate_backend::Digest>,
) -> Result<(), Failure> {
    let retry = blocking(shared, move |account| {
        Ok(account.store.spend_rolling(limits, Some(ip), recipient)?)
    })
    .await
    .map_err(|_| Failure::Unavailable)?;
    match retry {
        Some(seconds) => Err(Failure::Throttled(seconds)),
        None => Ok(()),
    }
}

async fn code<M: Send + 'static>(
    Extension(shared): Extension<Option<AccountState<M>>>,
    State(admin): State<Admin>,
    Extension(ip): Extension<IpAddr>,
    body: Result<Json<CodeRequest>, JsonRejection>,
) -> Result<Json<EmailCodeResponse>, Failure> {
    let email = admin_address(&input(body)?.email).ok_or(Failure::Invalid)?;
    if let Some(state) = shared {
        charge(state, auth::REQUESTS, ip, Some(auth::recipient(&email))).await?;
    }
    let delivery = admin.lock()?.request(ip, email)?;
    let challenge_id = delivery.id.clone();
    // Backpressure and relay failure must not reveal whether the address matched.
    if admin.queue.try_send(delivery).is_err() {
        tracing::warn!(event = "admin_mail_queue_unavailable");
    }
    Ok(Json(EmailCodeResponse { challenge_id }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VerifyRequest {
    challenge_id: String,
    previous_challenge_id: Option<String>,
    code: String,
}

async fn verify<M: Send + 'static>(
    Extension(shared): Extension<Option<AccountState<M>>>,
    State(admin): State<Admin>,
    Extension(ip): Extension<IpAddr>,
    body: Result<Json<VerifyRequest>, JsonRejection>,
) -> Result<Response, Failure> {
    let request = input(body)?;
    if let Some(state) = shared {
        let recipient = admin.lock()?.guess_recipient(&request.challenge_id);
        charge(state, auth::GUESSES, ip, recipient).await?;
    }
    let token = admin.lock()?.verify(
        ip,
        &request.challenge_id,
        request.previous_challenge_id.as_deref(),
        &request.code,
    )?;
    Ok((
        set_cookie(&token, SESSION_SECONDS),
        expires(SESSION_SECONDS),
    )
        .into_response())
}

fn expires(seconds: u64) -> Json<serde_json::Value> {
    Json(serde_json::json!({"expiresIn": seconds}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(untagged)]
enum SessionRequest {
    Check(Empty),
    Tokens(TokenAction),
}

async fn session<M: Send + 'static>(
    State((admin, account)): State<(Admin, Option<AccountState<M>>)>,
    headers: HeaderMap,
    body: Result<Json<SessionRequest>, JsonRejection>,
) -> Result<Response, Failure> {
    let SessionRequest::Tokens(action) = input(body)? else {
        return Ok(expires(admin.lock()?.authorize(cookie(&headers), None)?).into_response());
    };
    let session = cookie(&headers).to_owned();
    admin.lock()?.token_owner(&session)?;
    let account = account.ok_or(Failure::Unavailable)?;
    let result = blocking(account, move |account| {
        let auth = admin
            .auth
            .lock()
            .map_err(|_| super::HttpError(StatusCode::SERVICE_UNAVAILABLE))?;
        let owner = auth
            .token_owner(&session)
            .map_err(|_| super::HttpError(StatusCode::UNAUTHORIZED))?;
        drop(auth);
        super::request_log::operation(match action {
            TokenAction::ListTokens {} => "list_report_tokens",
            TokenAction::CreateToken {} => "create_report_token",
            TokenAction::RevokeToken { .. } => "revoke_report_token",
        });
        Ok(Json(account.store.report_tokens(owner, action)?))
    })
    .await;
    Ok(result.into_response())
}

async fn logout(
    State(admin): State<Admin>,
    headers: HeaderMap,
    body: Result<Json<Empty>, JsonRejection>,
) -> Result<Response, Failure> {
    input(body)?;
    admin.lock()?.logout(cookie(&headers));
    Ok((set_cookie("", 0), StatusCode::NO_CONTENT).into_response())
}
