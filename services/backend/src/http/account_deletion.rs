use axum::{
    Extension, Json, Router,
    extract::{Request, State, rejection::JsonRejection},
    http::StatusCode,
    middleware::{self, Next},
    response::Response,
    routing::post,
};
use serde::Deserialize;
use situate_backend::{
    Error, Session,
    account::{CodeRequest, MailDelivery},
};
use tower_http::limit::RequestBodyLimitLayer;

use super::{
    AccountState, EmailCodeResponse, HttpError, HttpResult, LocalAccount, MAX_BODY_BYTES,
    bearer_token, blocking, json_body, request_log::reason,
};

pub(super) fn routes<M: MailDelivery + Send + 'static>(state: AccountState<M>) -> Router {
    Router::new()
        .route("/v1/account/deletion/email-code", post(request_code::<M>))
        .route("/v1/account/deletion/verify-code", post(verify_code::<M>))
        .route("/v1/account/deletion/confirm", post(confirm::<M>))
        .layer(RequestBodyLimitLayer::new(MAX_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            authenticate::<M>,
        ))
        .with_state(state)
}

async fn authenticate<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    mut request: Request,
    next: Next,
) -> HttpResult<Response> {
    let bearer = bearer_token(request.headers())?.to_owned();
    let session = blocking(state, move |account| {
        account
            .store
            .authenticate(&bearer)
            .map_err(|error| match error {
                Error::Denied => {
                    reason("session_rejected");
                    HttpError(StatusCode::UNAUTHORIZED)
                }
                other => other.into(),
            })
    })
    .await?;
    request.extensions_mut().insert(session);
    Ok(next.run(request).await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Start {
    account_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Verify {
    account_id: String,
    challenge_id: String,
    code: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Confirm {
    account_id: String,
    challenge_id: String,
}

async fn request_code<M: MailDelivery + Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(session): Extension<Session>,
    body: Result<Json<Start>, JsonRejection>,
) -> HttpResult<Json<EmailCodeResponse>> {
    let request = json_body(body)?;
    blocking(state, move |LocalAccount { store, auth, mail }| match auth
        .request_account_deletion_code(store, mail, &session, &request.account_id)?
    {
        CodeRequest::Sent(challenge_id) => Ok(Json(EmailCodeResponse { challenge_id })),
        CodeRequest::Throttled => {
            reason("code_throttled");
            Err(HttpError(StatusCode::TOO_MANY_REQUESTS))
        }
        CodeRequest::Unavailable => {
            reason("code_unavailable");
            Err(HttpError(StatusCode::SERVICE_UNAVAILABLE))
        }
    })
    .await
}

async fn verify_code<M: MailDelivery + Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(session): Extension<Session>,
    body: Result<Json<Verify>, JsonRejection>,
) -> HttpResult<StatusCode> {
    let request = json_body(body)?;
    blocking(state, move |LocalAccount { store, auth, .. }| {
        auth.verify_account_deletion_code(
            store,
            &session,
            &request.account_id,
            &request.challenge_id,
            &request.code,
        )?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn confirm<M: MailDelivery + Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(session): Extension<Session>,
    body: Result<Json<Confirm>, JsonRejection>,
) -> HttpResult<StatusCode> {
    let request = json_body(body)?;
    blocking(state, move |LocalAccount { store, auth, .. }| {
        auth.confirm_account_deletion(store, &session, &request.account_id, &request.challenge_id)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
