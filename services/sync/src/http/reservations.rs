use std::sync::Arc;

use axum::{
    Extension, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use situate_sync::{Error, Store, V1AccountScope, account::MailDelivery};
use situate_sync_protocol::{
    AccountScope, ReservationReceipt, ReservationRequest, ReservationResponse, SessionIdentity,
    UuidV4,
};
use tokio::sync::Semaphore;

use super::{AccountState, HttpError, HttpResult, bearer_token, blocking};

const CONTENT_TYPE: &str = "application/vnd.situate.sync+cbor";
const MAX_CONTROL_BYTES: usize = 128;

pub(super) fn routes<M: MailDelivery + Send + 'static>(state: AccountState<M>) -> Router {
    Router::new()
        .route("/v1/sync/records", post(records::<M>))
        .layer(Extension(Arc::new(Semaphore::new(8))))
        .with_state(state)
}

async fn records<M: Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(slots): Extension<Arc<Semaphore>>,
    request: Request,
) -> HttpResult<Response> {
    let bearer = bearer_token(request.headers())?.to_owned();
    let initial = bearer.clone();
    blocking(state.clone(), move |account| {
        account
            .store
            .authenticate(&initial)
            .map_err(auth_error)
            .map(drop)
    })
    .await?;

    let mut media = request.headers().get_all(header::CONTENT_TYPE).iter();
    if media.next().is_none_or(|value| {
        !value
            .as_bytes()
            .eq_ignore_ascii_case(CONTENT_TYPE.as_bytes())
    }) || media.next().is_some()
        || request.headers().contains_key(header::CONTENT_ENCODING)
    {
        return Err(HttpError(StatusCode::UNSUPPORTED_MEDIA_TYPE));
    }
    let slot = slots
        .try_acquire_owned()
        .map_err(|_| HttpError(StatusCode::SERVICE_UNAVAILABLE))?;
    let bytes = to_bytes(request.into_body(), MAX_CONTROL_BYTES)
        .await
        .map_err(|_| HttpError(StatusCode::PAYLOAD_TOO_LARGE))?;
    let input =
        ReservationRequest::decode(&bytes).map_err(|_| HttpError(StatusCode::BAD_REQUEST))?;
    let reply = blocking(state, move |account| {
        let _slot = slot;
        let store = &mut account.store;
        let session = store.authenticate(&bearer).map_err(auth_error)?;
        if input.service() != store.v1_service_namespace() {
            return Err(HttpError(StatusCode::BAD_REQUEST));
        }
        let reply =
            match input {
                ReservationRequest::Identify { .. } => store
                    .v1_session_identity(&session)
                    .and_then(|(account, device)| {
                        Ok(ReservationResponse::Identity(SessionIdentity {
                            account: uuid(account)?,
                            device: uuid(device)?,
                        }))
                    }),
                ReservationRequest::Reserve { scope, operation } => store
                    .reserve_v1_copy(&session, account_scope(scope), operation)
                    .and_then(|copy| {
                        Ok(ReservationResponse::Receipt(
                            ReservationReceipt::Committed { copy: uuid(copy)? },
                        ))
                    }),
                ReservationRequest::ReadReceipt { scope, operation } => store
                    .v1_reservation_receipt(&session, account_scope(scope), operation)
                    .and_then(|copy| {
                        let receipt = match copy {
                            Some(copy) => ReservationReceipt::Committed { copy: uuid(copy)? },
                            None => ReservationReceipt::NotRecorded,
                        };
                        Ok(ReservationResponse::Receipt(receipt))
                    }),
            };
        match reply {
            Err(Error::Denied) => denied(store, &bearer),
            Err(Error::Capacity(_)) => Err(HttpError(StatusCode::INSUFFICIENT_STORAGE)),
            result => result.map_err(HttpError::from),
        }
    })
    .await?;
    let bytes = reply
        .encode(input)
        .map_err(|_| HttpError(StatusCode::INTERNAL_SERVER_ERROR))?;
    Ok(([(header::CONTENT_TYPE, CONTENT_TYPE)], bytes).into_response())
}

fn account_scope(scope: AccountScope) -> V1AccountScope {
    V1AccountScope {
        service: scope.service,
        account: *scope.account.as_bytes(),
    }
}

fn uuid(bytes: [u8; 16]) -> Result<UuidV4, Error> {
    UuidV4::from_bytes(bytes).map_err(|_| Error::CorruptData)
}

fn auth_error(error: Error) -> HttpError {
    match error {
        Error::Denied => HttpError(StatusCode::UNAUTHORIZED),
        error => error.into(),
    }
}

fn denied(store: &Store, bearer: &str) -> HttpResult<ReservationResponse> {
    store.authenticate(bearer).map_err(auth_error)?;
    Err(HttpError(StatusCode::FORBIDDEN))
}
