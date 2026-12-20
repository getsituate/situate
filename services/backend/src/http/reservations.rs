use std::sync::Arc;

use axum::{
    Extension, Router,
    body::{Bytes, to_bytes},
    extract::{Request, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use situate_backend::{
    Error, MemberLogPoll, Session, Store, V1AccountScope, V1GenesisOutcome, V1PublicationOutcome,
    V1PublicationRejection, account::MailDelivery,
};
use situate_sync_protocol::{
    AccountScope, CopyCatalogRequest, CopyManagementReply, CopyManagementRequest,
    DownloadLeaseRequest, EntryReceipt, GenesisAttachment, GenesisReceipt, GenesisRequest,
    LabelRequest, MAX_STAGED_UNIT_REQUEST_BYTES, OpenRecoveryRequest, PairingAction,
    PairingCancellationReceipt, PairingLogRequest, PairingRequest, PairingResponse,
    PublicationRequest, RecoveryAdmissionRequest, RecoveryLogPage, RecoveryLogRequest,
    RecoveryOpening, RecoveryReplacementRequest, ReservationReceipt, ReservationRejection,
    ReservationRequest, ReservationResponse, RestartReceipt, RestartRequest,
    RestartVerificationReply, RestartVerificationRequest, RetainedUnitRequest, SessionIdentity,
    StagedUnitRequest, UuidV4,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::{
    AccountState, HttpError, HttpResult, auth_error, bearer_token, blocking,
    request_log::{operation, outcome, reason},
};

const CONTENT_TYPE: &str = "application/vnd.situate.sync+cbor";

struct DownloadBuffer {
    bytes: Vec<u8>,
    _slot: OwnedSemaphorePermit,
}

impl AsRef<[u8]> for DownloadBuffer {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

fn buffered_download(bytes: Vec<u8>, slot: OwnedSemaphorePermit) -> Bytes {
    Bytes::from_owner(DownloadBuffer { bytes, _slot: slot })
}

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

async fn read<M, T: Send + 'static>(
    state: &AccountState<M>,
    operation: impl FnOnce(&mut Store) -> HttpResult<T> + Send + 'static,
) -> HttpResult<T> {
    let [first, second] = &state.readers;
    let reader = tokio::select! {
        guard = first.clone().lock_owned() => guard,
        guard = second.clone().lock_owned() => guard,
    };
    super::worker(reader, operation).await
}

async fn records<M: MailDelivery + Send + 'static>(
    State(state): State<AccountState<M>>,
    Extension(slots): Extension<RecordSlots>,
    request: Request,
) -> HttpResult<Response> {
    let bearer = bearer_token(request.headers())?.to_owned();
    let source = request.extensions().get::<super::hosted::Source>().cloned();
    let initial = bearer.clone();
    read(&state, move |store| {
        store.authenticate(&initial).map_err(auth_error).map(drop)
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
        reason("unsupported_media_type");
        return Err(HttpError(StatusCode::UNSUPPORTED_MEDIA_TYPE));
    }
    if request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.parse::<u64>().ok())
        .is_some_and(|length| length > MAX_STAGED_UNIT_REQUEST_BYTES as u64)
    {
        reason("record_body_unavailable");
        return Err(HttpError(StatusCode::PAYLOAD_TOO_LARGE));
    }
    let slot = slots.requests.try_acquire_owned().map_err(|_| {
        reason("request_slots_exhausted");
        HttpError(StatusCode::SERVICE_UNAVAILABLE)
    })?;
    let bytes = to_bytes(request.into_body(), MAX_STAGED_UNIT_REQUEST_BYTES)
        .await
        .map_err(|_| {
            reason("record_body_unavailable");
            HttpError(StatusCode::PAYLOAD_TOO_LARGE)
        })?;
    if let Ok(request) = RecoveryLogRequest::decode(&bytes)
        && request.challenge().is_none()
    {
        operation("read_member_log");
        let token = bearer.clone();
        let (slot, poll) = read(&state, move |store| {
            let session = store.authenticate(&token).map_err(auth_error)?;
            require_deployment(store, request.scope().service)?;
            let poll = store
                .poll_published_member_log(
                    &session,
                    request.scope(),
                    request.anchor(),
                    request.limit().into(),
                )
                .map_err(|error| record_error(store, &token, error))?;
            Ok((slot, poll))
        })
        .await?;
        let page = match poll {
            MemberLogPoll::Ready(page) => Some(page),
            MemberLogPoll::Verifying => None,
            MemberLogPoll::Provisional => {
                blocking(state, move |account| {
                    let _slot = slot;
                    let store = &mut account.store;
                    let session = store.authenticate(&bearer).map_err(auth_error)?;
                    require_deployment(store, request.scope().service)?;
                    store
                        .read_provisional_member_log(
                            &session,
                            request.scope(),
                            request.anchor(),
                            request.limit().into(),
                        )
                        .map_err(|error| record_error(store, &bearer, error))
                })
                .await?
            }
        };
        return match page {
            Some(page) => Ok((
                [(header::CONTENT_TYPE, CONTENT_TYPE)],
                encode_log_page(request, page)?,
            )
                .into_response()),
            None => Ok(StatusCode::ACCEPTED.into_response()),
        };
    }
    let download = match RetainedUnitRequest::decode(&bytes) {
        Ok(read) => {
            operation("retained_unit_download");
            let permit = slots.downloads.try_acquire_owned().map_err(|_| {
                reason("download_slots_exhausted");
                HttpError(StatusCode::SERVICE_UNAVAILABLE)
            })?;
            Some((read, permit))
        }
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
        if let Ok(request) = DownloadLeaseRequest::decode(&bytes) {
            let lease = match request {
                DownloadLeaseRequest::Protect(lease) => {
                    operation("protect_revision_download");
                    lease
                }
                DownloadLeaseRequest::Release(lease) => {
                    operation("release_revision_download");
                    lease
                }
            };
            require_deployment(store, lease.scope.service)?;
            store
                .v1_download_lease(&session, request)
                .map_err(|error| match error {
                    Error::Capacity(_) => HttpError(StatusCode::SERVICE_UNAVAILABLE),
                    other => record_error(store, &bearer, other),
                })?;
            return Ok(request.encode().into());
        }
        if let Ok(request @ CopyManagementRequest::StartDeletion { scope }) =
            CopyManagementRequest::decode(&bytes)
        {
            operation("copy_deletion_request_code");
            if let Some(source) = &source {
                source.spend()?;
            }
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
            if let Some(source) = &source {
                source.spend()?;
            }
            operation(match request {
                RestartVerificationRequest::Start(_) => "restart_request_code",
                RestartVerificationRequest::Verify { .. } => "restart_verify_code",
                RestartVerificationRequest::Status(_) => "restart_verification_status",
            });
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
            outcome(match reply {
                RestartVerificationReply::Issued(_) => "issued",
                RestartVerificationReply::Checked => "verified",
                RestartVerificationReply::NotRecorded => "not_recorded",
                RestartVerificationReply::Recorded { .. } => "recorded",
            });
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
        operation(match input {
            ReservationRequest::Identify { .. } => "identify_session",
            ReservationRequest::Reserve { .. } => "reserve_copy",
            ReservationRequest::ReadReceipt { .. } => "copy_reservation_receipt",
        });
        require_deployment(store, input.service())?;
        let reply =
            reserve(store, session, input).map_err(|error| record_error(store, bearer, error))?;
        if let ReservationResponse::Receipt(receipt) = reply {
            match receipt {
                ReservationReceipt::Committed { .. } => outcome("committed"),
                ReservationReceipt::NotRecorded => outcome("not_recorded"),
                ReservationReceipt::Rejected(cause) => rejection(cause),
            }
        }
        return reply.encode(input).map_err(encoding_error);
    }
    if let Ok(request) = LabelRequest::decode(bytes) {
        operation(match &request {
            LabelRequest::Read { .. } => "read_display_names",
            LabelRequest::Update { .. } => "update_display_names",
        });
        require_deployment(store, request.scope().service)?;
        return match store
            .v1_labels(session, &request)
            .map_err(|error| record_error(store, bearer, error))?
        {
            Some(labels) => labels.encode(&request).map_err(encoding_error),
            None => Ok(Vec::new()),
        };
    }
    if let Ok(request) = CopyCatalogRequest::decode(bytes) {
        operation("list_copies");
        require_deployment(store, request.scope().service)?;
        let page = store
            .list_v1_copies(session, request)
            .map_err(|error| record_error(store, bearer, error))?;
        return page.encode(request).map_err(encoding_error);
    }
    if let Ok(request) = CopyManagementRequest::decode(bytes) {
        operation(match request {
            CopyManagementRequest::Delete { .. } => "delete_copy",
            CopyManagementRequest::ReadReceipt { .. } => "copy_management_receipt",
            CopyManagementRequest::StartDeletion { .. } => "copy_deletion_request_code",
        });
        let scope = request.scope();
        require_deployment(store, scope.service)?;
        let reply = match request {
            CopyManagementRequest::Delete { .. } => store.delete_v1_copy(session, request),
            CopyManagementRequest::ReadReceipt {
                action, operation, ..
            } => store.v1_management_receipt(session, scope, action, operation),
            _ => return Err(HttpError(StatusCode::BAD_REQUEST)),
        }
        .map_err(|error| record_error(store, bearer, error))?;
        match reply {
            CopyManagementReply::Committed => outcome("committed"),
            CopyManagementReply::NotRecorded => outcome("not_recorded"),
            CopyManagementReply::Rejected(cause) => rejection(cause),
            CopyManagementReply::VerificationIssued(_) => outcome("issued"),
        }
        return request.encode_reply(reply).map_err(encoding_error);
    }
    if let Ok(request) = RestartRequest::decode(bytes) {
        operation(match request {
            RestartRequest::Reserve { .. } => "reserve_restart",
            RestartRequest::Cutover { .. } => "commit_restart",
            RestartRequest::ReadReceipt { .. } => "restart_receipt",
        });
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
        match reply {
            RestartReceipt::Reserved { .. } => outcome("reserved"),
            RestartReceipt::Committed { .. } => outcome("committed"),
            RestartReceipt::NotRecorded => outcome("not_recorded"),
            RestartReceipt::Rejected(cause) => rejection(cause),
        }
        return request.encode_receipt(reply).map_err(encoding_error);
    }
    if let Ok(input) = GenesisRequest::decode(bytes) {
        operation(match input {
            GenesisRequest::Submit(_) => "submit_genesis",
            GenesisRequest::ReadReceipt { .. } => "genesis_receipt",
        });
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
        entry_receipt(receipt);
        return receipt.encode(&input).map_err(encoding_error);
    }
    if let Ok(request) = PublicationRequest::decode(bytes) {
        operation(if request.entry().is_some() {
            "publish_revision"
        } else {
            "publication_receipt"
        });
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
        entry_receipt(reply);
        return request.encode_receipt(reply).map_err(encoding_error);
    }
    if let Ok(request) = RecoveryReplacementRequest::decode(bytes) {
        operation(if request.submission().is_some() {
            "replace_recovery_key"
        } else {
            "recovery_key_replacement_receipt"
        });
        require_deployment(store, request.scope().service)?;
        let reply = if request.submission().is_some() {
            store.replace_v1_recovery(session, &request)
        } else {
            store.v1_recovery_replacement_receipt(session, &request)
        }
        .map_err(|error| record_error(store, bearer, error))?;
        entry_receipt(reply);
        return request.encode_receipt(reply).map_err(encoding_error);
    }
    if let Ok(request) = OpenRecoveryRequest::decode(bytes) {
        operation("open_recovery");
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
        operation(if request.entry().is_some() {
            "admit_recovery_device"
        } else {
            "recovery_admission_receipt"
        });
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
        entry_receipt(receipt);
        return request.encode_receipt(receipt).map_err(encoding_error);
    }
    if let Ok(request) = StagedUnitRequest::decode(bytes) {
        operation(match request {
            StagedUnitRequest::Put { .. } => "stage_unit",
            StagedUnitRequest::Inspect { .. } => "inspect_staged_unit",
        });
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
        operation(match request.action {
            PairingAction::Admit(_) => "admit_paired_device",
            PairingAction::Cancel { .. } => "cancel_pairing",
            PairingAction::Open { .. } => "open_pairing",
            PairingAction::Inbox { .. } => "pairing_inbox",
            PairingAction::Write { phase, .. } => {
                super::request_log::pairing_phase(phase);
                "write_pairing_phase"
            }
            PairingAction::Read { phase, .. } => {
                super::request_log::pairing_phase(phase);
                "read_pairing_phase"
            }
            PairingAction::AdmissionReceipt { .. } => "pairing_admission_receipt",
            PairingAction::CancellationReceipt { .. } => "pairing_cancellation_receipt",
        });
        require_deployment(store, request.scope.service)?;
        let reply = store
            .v1_pairing(session, &request)
            .map_err(|error| record_error(store, bearer, error))?;
        match reply {
            PairingResponse::Admission(receipt) => entry_receipt(receipt),
            PairingResponse::Cancellation(receipt) => match receipt {
                PairingCancellationReceipt::Committed => outcome("committed"),
                PairingCancellationReceipt::NotRecorded => outcome("not_recorded"),
                PairingCancellationReceipt::Rejected(cause) => rejection(cause),
            },
            PairingResponse::Opened(_) => outcome("opened"),
            PairingResponse::Written => outcome("recorded"),
            PairingResponse::Phase(Some(_)) => outcome("recorded"),
            PairingResponse::Phase(None) => outcome("not_recorded"),
            PairingResponse::Inbox(_) => (),
        }
        return request.encode_response(&reply).map_err(encoding_error);
    }
    if let Ok(request) = PairingLogRequest::decode(bytes) {
        operation("read_pairing_log");
        require_deployment(store, request.scope().service)?;
        let (view, page) = store
            .read_v1_pairing_log(session, request)
            .map_err(|error| record_error(store, bearer, error))?;
        return request.encode_page(&view, &page).map_err(encoding_error);
    }
    let request = RecoveryLogRequest::decode(bytes).map_err(|_| {
        reason("invalid_record");
        HttpError(StatusCode::BAD_REQUEST)
    })?;
    let challenge = request
        .challenge()
        .ok_or(HttpError(StatusCode::BAD_REQUEST))?;
    operation("read_recovery_log");
    let scope = request.scope();
    require_deployment(store, scope.service)?;
    let page = store
        .read_v1_recovery_log(
            session,
            scope,
            challenge,
            request.anchor(),
            request.limit().into(),
        )
        .map_err(|error| record_error(store, bearer, error))?;
    encode_log_page(request, page)
}

fn encode_log_page(
    request: RecoveryLogRequest,
    page: situate_backend::V1RecoveryLogPage,
) -> HttpResult<Vec<u8>> {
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

fn entry_receipt(receipt: EntryReceipt) {
    match receipt {
        EntryReceipt::Committed { .. } => outcome("committed"),
        EntryReceipt::NotRecorded => outcome("not_recorded"),
        EntryReceipt::Rejected(cause) => rejection(cause),
    }
}

fn rejection(cause: ReservationRejection) {
    outcome("rejected");
    reason(match cause {
        ReservationRejection::StaleState => "stale_state",
        ReservationRejection::UnusableProof => "unusable_proof",
        ReservationRejection::MissingMaterial => "missing_material",
        ReservationRejection::Capacity => "capacity",
        ReservationRejection::InvalidTransition => "invalid_transition",
    });
}

fn require_deployment(store: &Store, service: [u8; 32]) -> HttpResult<()> {
    if service != store.v1_service_namespace() {
        reason("wrong_service_namespace");
        return Err(HttpError(StatusCode::BAD_REQUEST));
    }
    Ok(())
}

fn encoding_error(_: situate_sync_protocol::Error) -> HttpError {
    reason("response_encoding_failed");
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

fn record_error(store: &Store, bearer: &str, error: Error) -> HttpError {
    match error {
        Error::Denied => match store.authenticate(bearer) {
            Ok(_) => {
                reason("denied");
                HttpError(StatusCode::FORBIDDEN)
            }
            Err(error) => auth_error(error),
        },
        Error::Capacity(_) => {
            reason("capacity");
            HttpError(StatusCode::INSUFFICIENT_STORAGE)
        }
        error => error.into(),
    }
}
