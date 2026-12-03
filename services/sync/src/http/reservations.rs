use std::sync::Arc;

use axum::{
    Extension, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use situate_sync::{
    Error, Session, Store, V1AccountScope, V1GenesisOutcome, V1PublicationOutcome,
    V1PublicationRejection, account::MailDelivery,
};
use situate_sync_protocol::{
    AccountScope, CopyCatalogRequest, CopyManagementReply, CopyManagementRequest, EntryReceipt,
    GenesisAttachment, GenesisReceipt, GenesisRequest, MAX_STAGED_UNIT_REQUEST_BYTES,
    OpenRecoveryRequest, PairingLogRequest, PairingRequest, PublicationRequest,
    RecoveryAdmissionRequest, RecoveryLogPage, RecoveryLogRequest, RecoveryOpening,
    RecoveryReplacementRequest, ReservationReceipt, ReservationRejection, ReservationRequest,
    ReservationResponse, RestartRequest, RestartVerificationReply, RestartVerificationRequest,
    RetainedUnitRequest, SessionIdentity, StagedUnitRequest, UuidV4,
};
use tokio::sync::Semaphore;

use super::{
    AccountState, HttpError, HttpResult, bearer_token, blocking, workspace::buffered_download,
};

const CONTENT_TYPE: &str = "application/vnd.situate.sync+cbor";

#[derive(Clone)]
struct RecordSlots {
    requests: Arc<Semaphore>,
    downloads: Arc<Semaphore>,
}

pub(super) fn routes<M: MailDelivery + Send + 'static>(state: AccountState<M>) -> Router {
    Router::new()
        .route("/v1/sync/records", post(records::<M>))
        .layer(Extension(RecordSlots {
            requests: Arc::new(Semaphore::new(8)),
            downloads: Arc::new(Semaphore::new(4)),
        }))
        .with_state(state)
}

async fn records<M: MailDelivery + Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(slots): Extension<RecordSlots>,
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
        .requests
        .try_acquire_owned()
        .map_err(|_| HttpError(StatusCode::SERVICE_UNAVAILABLE))?;
    let bytes = to_bytes(request.into_body(), MAX_STAGED_UNIT_REQUEST_BYTES)
        .await
        .map_err(|_| HttpError(StatusCode::PAYLOAD_TOO_LARGE))?;
    let download = match RetainedUnitRequest::decode(&bytes) {
        Ok(read) => Some((
            read,
            slots
                .downloads
                .try_acquire_owned()
                .map_err(|_| HttpError(StatusCode::SERVICE_UNAVAILABLE))?,
        )),
        Err(_) => None,
    };
    let bytes = blocking(state, move |account| {
        let _slot = slot;
        let store = &mut account.store;
        let session = store.authenticate(&bearer).map_err(auth_error)?;
        if let Some((request, permit)) = download {
            require_deployment(store, request.scope.service)?;
            let unit = store
                .read_v1_retained_unit(&session, request.scope, request.id)
                .map_err(|error| record_error(store, &bearer, error))?
                .ok_or(HttpError(StatusCode::NOT_FOUND))?;
            return Ok(buffered_download(
                request.encode_unit(&unit).map_err(encoding_error)?,
                permit,
            ));
        }
        if let Ok(request @ CopyManagementRequest::StartDeletion { scope }) =
            CopyManagementRequest::decode(&bytes)
        {
            require_deployment(store, scope.service)?;
            let deadline = account
                .auth
                .start_deletion_verification(store, &mut account.mail, &session, scope)
                .map_err(|error| record_error(store, &bearer, error))?;
            return request
                .encode_reply(CopyManagementReply::VerificationIssued(deadline))
                .map(Into::into)
                .map_err(encoding_error);
        }
        if let Ok(request) = RestartVerificationRequest::decode(&bytes) {
            require_deployment(store, request.scope().service)?;
            let reply = match &request {
                RestartVerificationRequest::Start(target) => account
                    .auth
                    .start_restart_verification(store, &mut account.mail, &session, *target)
                    .map(RestartVerificationReply::Issued),
                RestartVerificationRequest::Verify {
                    scope,
                    transaction,
                    code,
                } => account
                    .auth
                    .verify_management_code(store, &session, *scope, *transaction, code)
                    .map(|()| RestartVerificationReply::Checked),
                RestartVerificationRequest::Status(target) => {
                    store.v1_restart_verification_status(&session, *target)
                }
            }
            .map_err(|error| record_error(store, &bearer, error))?;
            return reply
                .encode(&request)
                .map(Into::into)
                .map_err(encoding_error);
        }
        dispatch(store, &session, &bearer, &bytes).map(Into::into)
    })
    .await?;
    Ok(([(header::CONTENT_TYPE, CONTENT_TYPE)], bytes).into_response())
}

fn dispatch(
    store: &mut Store,
    session: &Session,
    bearer: &str,
    bytes: &[u8],
) -> HttpResult<Vec<u8>> {
    if let Ok(input) = ReservationRequest::decode(bytes) {
        require_deployment(store, input.service())?;
        let reply =
            reserve(store, session, input).map_err(|error| record_error(store, bearer, error))?;
        return reply.encode(input).map_err(encoding_error);
    }
    if let Ok(request) = CopyCatalogRequest::decode(bytes) {
        require_deployment(store, request.scope().service)?;
        let page = store
            .list_v1_copies(session, request)
            .map_err(|error| record_error(store, bearer, error))?;
        return page.encode(request).map_err(encoding_error);
    }
    if let Ok(request) = CopyManagementRequest::decode(bytes) {
        let scope = request.scope();
        require_deployment(store, scope.service)?;
        let reply = match request {
            CopyManagementRequest::Fence { .. } => store.fence_v1_device(session, request),
            CopyManagementRequest::Delete { .. } => store.delete_v1_copy(session, request),
            CopyManagementRequest::ReadReceipt {
                action, operation, ..
            } => store.v1_management_receipt(session, scope, action, operation),
            _ => return Err(HttpError(StatusCode::BAD_REQUEST)),
        }
        .map_err(|error| record_error(store, bearer, error))?;
        return request.encode_reply(reply).map_err(encoding_error);
    }
    if let Ok(request) = RestartRequest::decode(bytes) {
        let scope = request.scope();
        require_deployment(store, scope.service)?;
        let reply = match &request {
            RestartRequest::Reserve {
                operation,
                old_tip,
                cutover,
                ..
            } => store.reserve_v1_restart(session, scope, *operation, *old_tip, *cutover),
            RestartRequest::Cutover { .. } => store.commit_v1_restart(session, &request),
            RestartRequest::ReadReceipt {
                action, operation, ..
            } => store.v1_restart_receipt(session, scope, *action, *operation),
        }
        .map_err(|error| record_error(store, bearer, error))?;
        return request.encode_receipt(reply).map_err(encoding_error);
    }
    if let Ok(input) = GenesisRequest::decode(bytes) {
        let scope = input.scope();
        require_deployment(store, scope.service)?;
        let result = match &input {
            GenesisRequest::Submit(value) => store
                .install_v1_genesis(session, scope, value.entry(), value.attachment())
                .map(Some),
            GenesisRequest::ReadReceipt { operation, .. } => {
                store.v1_genesis_receipt(session, scope, *operation)
            }
        }
        .map_err(|error| record_error(store, bearer, error))?;
        let receipt = match result {
            Some(V1GenesisOutcome::Committed(entry_hash)) => {
                GenesisReceipt::Committed { entry_hash }
            }
            Some(V1GenesisOutcome::RejectedStaleState) => {
                GenesisReceipt::Rejected(ReservationRejection::StaleState)
            }
            None => GenesisReceipt::NotRecorded,
        };
        return receipt.encode(&input).map_err(encoding_error);
    }
    if let Ok(request) = PublicationRequest::decode(bytes) {
        let scope = request.scope();
        require_deployment(store, scope.service)?;
        let outcome = match request.entry() {
            Some(entry) => store.publish_v1(session, scope, entry).map(Some),
            None => store.v1_publication_receipt(session, scope, request.operation()),
        }
        .map_err(|error| record_error(store, bearer, error))?;
        let reply = match outcome {
            Some(V1PublicationOutcome::Committed(entry_hash)) => {
                EntryReceipt::Committed { entry_hash }
            }
            Some(V1PublicationOutcome::Rejected(reason)) => EntryReceipt::Rejected(match reason {
                V1PublicationRejection::StaleState => ReservationRejection::StaleState,
                V1PublicationRejection::MissingMaterial => ReservationRejection::MissingMaterial,
                V1PublicationRejection::Capacity => ReservationRejection::Capacity,
                V1PublicationRejection::InvalidTransition => {
                    ReservationRejection::InvalidTransition
                }
            }),
            None => EntryReceipt::NotRecorded,
        };
        return request.encode_receipt(reply).map_err(encoding_error);
    }
    if let Ok(request) = RecoveryReplacementRequest::decode(bytes) {
        require_deployment(store, request.scope().service)?;
        let reply = if request.submission().is_some() {
            store.replace_v1_recovery(session, &request)
        } else {
            store.v1_recovery_replacement_receipt(session, &request)
        }
        .map_err(|error| record_error(store, bearer, error))?;
        return request.encode_receipt(reply).map_err(encoding_error);
    }
    if let Ok(request) = OpenRecoveryRequest::decode(bytes) {
        require_deployment(store, request.scope.service)?;
        let opened = store
            .open_v1_recovery(session, request.scope, request.recipient)
            .map_err(|error| record_error(store, bearer, error))?;
        return RecoveryOpening {
            challenge: opened.challenge,
            attachment: GenesisAttachment {
                record: opened.record,
                ciphertext: &opened.ciphertext,
            },
        }
        .encode(request)
        .map_err(encoding_error);
    }
    if let Ok(request) = RecoveryAdmissionRequest::decode(bytes) {
        let scope = request.scope();
        require_deployment(store, scope.service)?;
        let receipt = match request.entry() {
            Some(entry) => store.admit_v1_recovery(session, scope, entry),
            None => store
                .v1_recovery_receipt(session, scope, request.operation())
                .map(|committed| {
                    committed.map_or(EntryReceipt::NotRecorded, |entry_hash| {
                        EntryReceipt::Committed { entry_hash }
                    })
                }),
        }
        .map_err(|error| record_error(store, bearer, error))?;
        return request.encode_receipt(receipt).map_err(encoding_error);
    }
    if let Ok(request) = StagedUnitRequest::decode(bytes) {
        let scope = request.scope();
        require_deployment(store, scope.service)?;
        let reference = match request {
            StagedUnitRequest::Put { id, bytes, .. } => {
                store.put_v1_unit(session, scope, None, id, bytes).map(Some)
            }
            StagedUnitRequest::Inspect { id, .. } => store.inspect_v1_unit(session, scope, id),
        }
        .map_err(|error| record_error(store, bearer, error))?
        .ok_or(HttpError(StatusCode::NOT_FOUND))?;
        return request.encode_reference(reference).map_err(encoding_error);
    }
    if let Ok(request) = PairingRequest::decode(bytes) {
        require_deployment(store, request.scope.service)?;
        let reply = store
            .v1_pairing(session, &request)
            .map_err(|error| record_error(store, bearer, error))?;
        return request.encode_response(&reply).map_err(encoding_error);
    }
    if let Ok(request) = PairingLogRequest::decode(bytes) {
        require_deployment(store, request.scope().service)?;
        let (view, page) = store
            .read_v1_pairing_log(session, request)
            .map_err(|error| record_error(store, bearer, error))?;
        return request.encode_page(&view, &page).map_err(encoding_error);
    }
    let request =
        RecoveryLogRequest::decode(bytes).map_err(|_| HttpError(StatusCode::BAD_REQUEST))?;
    let scope = request.scope();
    require_deployment(store, scope.service)?;
    let anchor = request.anchor();
    let limit = usize::from(request.limit());
    let page = match request.challenge() {
        Some(challenge) => store.read_v1_recovery_log(session, scope, challenge, anchor, limit),
        None => store.read_v1_member_log(session, scope, anchor, limit),
    }
    .map_err(|error| record_error(store, bearer, error))?;
    RecoveryLogPage {
        tip: page.tip.hash,
        entries: page.entries,
    }
    .encode(request)
    .map_err(encoding_error)
}

fn reserve(
    store: &mut Store,
    session: &Session,
    input: ReservationRequest,
) -> Result<ReservationResponse, Error> {
    match input {
        ReservationRequest::Identify { .. } => {
            let (account, device) = store.v1_session_identity(session)?;
            Ok(ReservationResponse::Identity(SessionIdentity {
                account: uuid(account)?,
                device: uuid(device)?,
            }))
        }
        ReservationRequest::Reserve { scope, operation } => {
            let copy = store.reserve_v1_copy(session, account_scope(scope), operation)?;
            Ok(ReservationResponse::Receipt(
                ReservationReceipt::Committed { copy: uuid(copy)? },
            ))
        }
        ReservationRequest::ReadReceipt { scope, operation } => {
            let receipt =
                match store.v1_reservation_receipt(session, account_scope(scope), operation)? {
                    Some(copy) => ReservationReceipt::Committed { copy: uuid(copy)? },
                    None => ReservationReceipt::NotRecorded,
                };
            Ok(ReservationResponse::Receipt(receipt))
        }
    }
}

fn require_deployment(store: &Store, service: [u8; 32]) -> HttpResult<()> {
    if service != store.v1_service_namespace() {
        return Err(HttpError(StatusCode::BAD_REQUEST));
    }
    Ok(())
}

fn encoding_error(_: situate_sync_protocol::Error) -> HttpError {
    HttpError(StatusCode::INTERNAL_SERVER_ERROR)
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

fn record_error(store: &Store, bearer: &str, error: Error) -> HttpError {
    match error {
        Error::Denied => match store.authenticate(bearer) {
            Ok(_) => HttpError(StatusCode::FORBIDDEN),
            Err(error) => auth_error(error),
        },
        Error::Capacity(_) => HttpError(StatusCode::INSUFFICIENT_STORAGE),
        error => error.into(),
    }
}
