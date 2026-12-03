use std::{
    collections::HashMap,
    io,
    path::Path,
    time::{Duration, Instant},
};

use reqwest::StatusCode;
use situate_sync_protocol::{ManagementCode, ReservationRejection, UuidV4};
use tauri::Manager;
use tokio::sync::Mutex;
use zeroize::Zeroizing;

use super::*;
use crate::{
    sync_account::{
        Service,
        management::{
            ConfirmedManagement, DeletionChallenge, ManagementAttempt, ManagementError,
            ManagementIntent, ManagementOperation, ManagementResult, ManagementSelection,
            ManagementState, VerifiedDeletion, eligible_devices, manage_copy,
            request_deletion_code, verify_deletion_code,
        },
        records::RecordError,
        setup::binding::OpenLinkedBinding,
    },
    workspaces::{self, AuthorizationSession},
};

const MAX_DRAFTS: usize = 64;
const DRAFT_LIFETIME: Duration = Duration::from_secs(600);

#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<String, Draft>>);

struct Draft {
    authorization: AuthorizationSession,
    binding: Uuid,
    id: Uuid,
    expires: Instant,
    stage: Stage,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Fence,
    Code,
    Delete,
}

enum Stage {
    Fence(UuidV4),
    Code(DeletionChallenge),
    Delete(VerifiedDeletion),
}

impl Stage {
    fn phase(&self) -> Phase {
        match self {
            Self::Fence(_) => Phase::Fence,
            Self::Code(_) => Phase::Code,
            Self::Delete(_) => Phase::Delete,
        }
    }
}

struct Held<'a, R: tauri::Runtime> {
    app: &'a tauri::AppHandle<R>,
    window: &'a str,
    authorization: AuthorizationSession,
    binding: OpenLinkedBinding,
}

impl<R: tauri::Runtime> Held<'_, R> {
    fn check(&self) -> Result<(), Failure> {
        self.binding.recheck().map_err(|_| Failure::Inactive)?;
        workspaces::with_authorized_control(self.app, self.window, &self.authorization, || {
            self.authorization.check_sync_capture_open()
        })
        .map_err(|_| Failure::Inactive)
    }

    fn draft(&self, id: Uuid, now: Instant, stage: Stage) -> Draft {
        Draft {
            authorization: self.authorization.clone(),
            binding: self.binding.id(),
            id,
            expires: now + DRAFT_LIFETIME,
            stage,
        }
    }

    fn owns(&self, draft: &Draft) -> bool {
        draft.authorization.identity() == self.authorization.identity()
            && draft.binding == self.binding.id()
    }
}

pub(super) async fn dispatch<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    window: &str,
    scope: &str,
    request: Request,
) -> Result<Reply, Failure> {
    let service = app.state::<Service>();
    let http = service
        .local_http()
        .filter(|http| http.is_https())
        .ok_or(Failure::Unavailable)?;
    let data = app
        .path()
        .app_local_data_dir()
        .map_err(|_| Failure::Storage)?;
    if !crate::sync_pilot::preference(&data, None).map_err(|_| Failure::Storage)? {
        return Err(Failure::Unavailable);
    }
    let authorization =
        workspaces::authorization_session(&app, window, scope).map_err(|_| Failure::Inactive)?;
    let binding =
        workspaces::with_authorization_session(&app, window, &authorization, |location| {
            authorization.check_sync_capture_open()?;
            if location.kind != "path" {
                return Ok(Err(io::ErrorKind::NotFound.into()));
            }
            Ok(OpenLinkedBinding::load(
                &data,
                &location.id,
                Path::new(&location.handle),
                http.service_namespace(),
            ))
        })
        .map_err(|_| Failure::Inactive)?
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::InvalidData => Failure::NotBound,
            _ => Failure::Storage,
        })?;
    let held = Held {
        app: &app,
        window,
        authorization,
        binding,
    };
    drive(&service, &app.state::<Sessions>(), scope, &held, request).await
}

async fn drive<R: tauri::Runtime>(
    service: &Service,
    sessions: &Sessions,
    scope: &str,
    held: &Held<'_, R>,
    request: Request,
) -> Result<Reply, Failure> {
    let data = held.binding.data();
    let selection = ManagementSelection {
        scope: held.binding.scope(),
        actor: held.binding.actor(),
    };
    let check = || held.check().is_ok();
    let records = |email: &str| {
        service
            .records(data, email)
            .map_err(|failure| match failure.reason {
                crate::sync_account::Reason::InvalidInput => Failure::InvalidIntent,
                _ => Failure::Unavailable,
            })?
            .with_dispatch_check(&check)
            .map_err(Failure::from)
    };
    let request = match request {
        Request::List { email } => {
            let devices = eligible_devices(records(&email)?, selection).await?;
            held.check()?;
            return Ok(Reply::Devices {
                copy_id: to_uuid(selection.scope.copy),
                current_device_id: to_uuid(selection.actor),
                devices: devices.into_iter().map(to_uuid).collect(),
            });
        }
        Request::Lookup { email } => {
            let state =
                manage_copy(records(&email)?, data, selection, ManagementAttempt::Lookup).await?;
            held.check()?;
            return Ok(state.into());
        }
        Request::RetryOriginal {
            email,
            operation_id,
        } => {
            let state = manage_copy(
                records(&email)?,
                data,
                selection,
                ManagementAttempt::RetryOriginal {
                    operation: operation_id,
                },
            )
            .await?;
            held.check()?;
            return Ok(state.into());
        }
        Request::Acknowledge {
            email,
            operation_id,
        } => {
            let ManagementState::Resolved(receipt) =
                manage_copy(records(&email)?, data, selection, ManagementAttempt::Lookup).await?
            else {
                return Err(Failure::InvalidIntent);
            };
            if receipt.operation().operation != operation_id {
                return Err(Failure::InvalidIntent);
            }
            held.check()?;
            receipt.acknowledge(data).await?;
            return Ok(Reply::Acknowledged);
        }
        draft_request => draft_request,
    };
    let mut drafts = sessions.0.try_lock().map_err(|_| Failure::Busy)?;
    let now = Instant::now();
    drafts.retain(|_, draft| draft.expires > now);
    held.check()?;
    if drafts.get(scope).is_some_and(|draft| !held.owns(draft)) {
        drafts.remove(scope);
    }
    let require_slot = || {
        if drafts.contains_key(scope) || drafts.len() >= MAX_DRAFTS {
            Err(Failure::Busy)
        } else {
            Ok(())
        }
    };
    let require_draft = |id, phase| {
        drafts
            .get(scope)
            .filter(|draft| draft.id == id && draft.stage.phase() == phase)
            .ok_or(Failure::InvalidIntent)
    };
    let confirming_fence = matches!(&request, Request::ConfirmFence { .. });
    match request {
        Request::PrepareFence { email, device_id } => {
            require_slot()?;
            let device =
                UuidV4::from_bytes(*device_id.as_bytes()).map_err(|_| Failure::InvalidIntent)?;
            if !eligible_devices(records(&email)?, selection)
                .await?
                .contains(&device)
            {
                return Err(Failure::Rejected);
            }
            held.check()?;
            let confirmation_id = Uuid::new_v4();
            drafts.insert(
                scope.to_owned(),
                held.draft(confirmation_id, now, Stage::Fence(device)),
            );
            Ok(Reply::FencePrepared {
                confirmation_id,
                device_id,
            })
        }
        Request::StartDeletion { email } => {
            require_slot()?;
            let challenge = request_deletion_code(records(&email)?, data, selection).await?;
            held.check()?;
            let challenge_id = Uuid::new_v4();
            let expires_at = challenge.deadline().expires.get();
            drafts.insert(
                scope.to_owned(),
                held.draft(challenge_id, now, Stage::Code(challenge)),
            );
            Ok(Reply::DeletionCode {
                challenge_id,
                expires_at,
            })
        }
        Request::VerifyDeletionCode {
            email,
            challenge_id,
            code,
        } => {
            let code = Zeroizing::new(code);
            let code = ManagementCode::from_bytes(
                code.as_bytes()
                    .try_into()
                    .map_err(|_| Failure::InvalidIntent)?,
            )
            .map_err(|_| Failure::InvalidIntent)?;
            let draft = require_draft(challenge_id, Phase::Code)?;
            let Stage::Code(challenge) = &draft.stage else {
                return Err(Failure::InvalidIntent);
            };
            let verified = verify_deletion_code(records(&email)?, data, challenge, code).await?;
            held.check()?;
            let confirmation_id = Uuid::new_v4();
            let expires = draft.expires;
            let mut draft = held.draft(confirmation_id, now, Stage::Delete(verified));
            draft.expires = expires;
            drafts.insert(scope.to_owned(), draft);
            Ok(Reply::DeletionVerified { confirmation_id })
        }
        Request::ConfirmFence {
            email,
            confirmation_id,
        }
        | Request::ConfirmDeletion {
            email,
            confirmation_id,
        } => {
            let phase = if confirming_fence {
                Phase::Fence
            } else {
                Phase::Delete
            };
            require_draft(confirmation_id, phase)?;
            let records = records(&email)?;
            let stage = drafts.remove(scope).ok_or(Failure::InvalidIntent)?.stage;
            let confirmation = match stage {
                Stage::Fence(device) => ConfirmedManagement::fence(selection, device)?,
                Stage::Delete(verified) => ConfirmedManagement::delete(selection, verified)?,
                Stage::Code(_) => return Err(Failure::InvalidIntent),
            };
            let state = manage_copy(
                records,
                data,
                selection,
                ManagementAttempt::Confirm(confirmation),
            )
            .await?;
            held.check()?;
            Ok(state.into())
        }
        Request::Cancel { id } => {
            if drafts.get(scope).is_some_and(|draft| draft.id == id) {
                drafts.remove(scope);
            }
            Ok(Reply::Cancelled)
        }
        _ => Err(Failure::InvalidIntent),
    }
}

fn to_uuid(id: UuidV4) -> Uuid {
    Uuid::from_bytes(*id.as_bytes())
}

impl From<ManagementOperation> for Operation {
    fn from(operation: ManagementOperation) -> Self {
        let intent = match operation.intent {
            ManagementIntent::Fence { device } => Intent::Fence {
                device_id: to_uuid(device),
            },
            ManagementIntent::Delete => Intent::Delete,
        };
        Self {
            id: operation.operation,
            intent,
        }
    }
}

impl From<ManagementState> for Reply {
    fn from(state: ManagementState) -> Self {
        match state {
            ManagementState::Idle => Self::Idle,
            ManagementState::Pending(operation) => Self::Pending {
                operation: operation.into(),
            },
            ManagementState::Resolved(receipt) => Self::Resolved {
                operation: receipt.operation().into(),
                outcome: match receipt.result() {
                    ManagementResult::Committed => Outcome::Committed,
                    ManagementResult::Rejected(reason) => Outcome::Rejected {
                        reason: match reason {
                            ReservationRejection::StaleState => Rejection::StaleState,
                            ReservationRejection::UnusableProof => Rejection::UnusableProof,
                            ReservationRejection::InvalidTransition => Rejection::InvalidTransition,
                            ReservationRejection::MissingMaterial => Rejection::MissingMaterial,
                            ReservationRejection::Capacity => Rejection::Capacity,
                        },
                    },
                },
            },
        }
    }
}

impl From<ManagementError> for Failure {
    fn from(error: ManagementError) -> Self {
        match error {
            ManagementError::InvalidIntent => Self::InvalidIntent,
            ManagementError::Pending => Self::Pending,
            ManagementError::Storage(error) if error.kind() == io::ErrorKind::WouldBlock => {
                Self::Busy
            }
            ManagementError::RandomUnavailable | ManagementError::Storage(_) => Self::Storage,
            ManagementError::Transport(error) => error.into(),
        }
    }
}

impl From<RecordError> for Failure {
    fn from(error: RecordError) -> Self {
        match error {
            RecordError::AdmissionClosed => Self::Inactive,
            RecordError::InvalidInput => Self::InvalidIntent,
            RecordError::Busy => Self::Busy,
            RecordError::SessionExpired | RecordError::Rejected(StatusCode::UNAUTHORIZED) => {
                Self::SessionExpired
            }
            RecordError::Rejected(StatusCode::INSUFFICIENT_STORAGE) => Self::Capacity,
            RecordError::Rejected(_) => Self::Rejected,
            RecordError::SessionRetirementFailed | RecordError::LocalStorage => Self::Storage,
            RecordError::ReadFailed | RecordError::Indeterminate => Self::Unconfirmed,
        }
    }
}
