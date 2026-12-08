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
        records::{RecordError, Records},
        setup::binding::OpenLinkedBinding,
    },
    workspaces::{self, AuthorizationSession},
};

const MAX_DRAFTS: usize = 64;
const DRAFT_LIFETIME: Duration = Duration::from_secs(600);

#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<DraftKey, Draft>>);

#[derive(Clone, Hash, Eq, PartialEq)]
enum DraftKey {
    Workspace(String),
    Chooser(String),
}

#[derive(Clone)]
enum DraftOwner {
    Workspace {
        authorization: AuthorizationSession,
        binding: Uuid,
    },
    Chooser(ManagementSelection),
}

impl DraftOwner {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Workspace {
                    authorization: left,
                    binding,
                },
                Self::Workspace {
                    authorization: right,
                    binding: other_binding,
                },
            ) => left.identity() == right.identity() && binding == other_binding,
            (Self::Chooser(left), Self::Chooser(right)) => left == right,
            _ => false,
        }
    }
}

struct Draft {
    owner: DraftOwner,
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
    let check = || held.check();
    let target = Target {
        data: held.binding.data(),
        selection: ManagementSelection::new(held.binding.scope(), held.binding.actor()),
        key: DraftKey::Workspace(scope.to_owned()),
        owner: DraftOwner::Workspace {
            authorization: held.authorization.clone(),
            binding: held.binding.id(),
        },
        check: &check,
    };
    drive(&service, &app.state::<Sessions>(), target, request).await
}

pub(in crate::sync_account) struct Target<'a> {
    data: &'a Path,
    selection: ManagementSelection,
    key: DraftKey,
    owner: DraftOwner,
    check: &'a (dyn Fn() -> Result<(), Failure> + Sync),
}

impl<'a> Target<'a> {
    pub(in crate::sync_account) fn chooser(
        data: &'a Path,
        window: &str,
        selection: ManagementSelection,
        check: &'a (dyn Fn() -> Result<(), Failure> + Sync),
    ) -> Self {
        Self {
            data,
            selection,
            key: DraftKey::Chooser(window.to_owned()),
            owner: DraftOwner::Chooser(selection),
            check,
        }
    }

    fn draft(&self, id: Uuid, now: Instant, stage: Stage) -> Draft {
        Draft {
            owner: self.owner.clone(),
            id,
            expires: now + DRAFT_LIFETIME,
            stage,
        }
    }
}

pub(in crate::sync_account) async fn drive(
    service: &Service,
    sessions: &Sessions,
    target: Target<'_>,
    request: Request,
) -> Result<Reply, Failure> {
    let Target {
        data,
        selection,
        check: recheck,
        ref key,
        ..
    } = target;
    let (selection, deletion) = match key {
        DraftKey::Workspace(_) => (selection, selection),
        DraftKey::Chooser(_) => (
            selection.for_chooser_fence(),
            selection.for_chooser_deletion(),
        ),
    };
    let check = || recheck().is_ok();
    let records = |email: &str| checked_records(service, data, email, &check);
    let request = match request {
        Request::List { email } => {
            let devices = retry_busy_read(async || {
                eligible_devices(records(&email)?, selection)
                    .await
                    .map_err(Failure::from)
            })
            .await?;
            recheck()?;
            return Ok(Reply::Devices {
                copy_id: to_uuid(selection.scope.copy),
                current_device_id: to_uuid(selection.actor),
                devices: devices.into_iter().map(to_uuid).collect(),
            });
        }
        Request::Lookup { email } => {
            let state = retry_busy_read(async || {
                manage_copy(records(&email)?, data, selection, ManagementAttempt::Lookup)
                    .await
                    .map_err(Failure::from)
            })
            .await?;
            recheck()?;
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
            recheck()?;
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
            recheck()?;
            receipt.acknowledge(data).await?;
            return Ok(Reply::Acknowledged);
        }
        draft_request => draft_request,
    };
    let mut drafts = sessions.0.try_lock().map_err(|_| Failure::Busy)?;
    let now = Instant::now();
    drafts.retain(|_, draft| draft.expires > now);
    recheck()?;
    if drafts
        .get(key)
        .is_some_and(|draft| !target.owner.same(&draft.owner))
    {
        drafts.remove(key);
    }
    let require_slot = || {
        if drafts.contains_key(key) || drafts.len() >= MAX_DRAFTS {
            Err(Failure::Busy)
        } else {
            Ok(())
        }
    };
    let require_draft = |id, phase| {
        drafts
            .get(key)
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
            recheck()?;
            let confirmation_id = Uuid::new_v4();
            drafts.insert(
                key.clone(),
                target.draft(confirmation_id, now, Stage::Fence(device)),
            );
            Ok(Reply::FencePrepared {
                confirmation_id,
                device_id,
            })
        }
        Request::StartDeletion { email } => {
            require_slot()?;
            let challenge = request_deletion_code(records(&email)?, data, deletion).await?;
            recheck()?;
            let challenge_id = Uuid::new_v4();
            let expires_at = challenge.deadline().expires.get();
            drafts.insert(
                key.clone(),
                target.draft(challenge_id, now, Stage::Code(challenge)),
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
            recheck()?;
            let confirmation_id = Uuid::new_v4();
            let expires = draft.expires;
            let mut draft = target.draft(confirmation_id, now, Stage::Delete(verified));
            draft.expires = expires;
            drafts.insert(key.clone(), draft);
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
            let stage = drafts.remove(key).ok_or(Failure::InvalidIntent)?.stage;
            let (selection, confirmation) = match stage {
                Stage::Fence(device) => (selection, ConfirmedManagement::fence(selection, device)?),
                Stage::Delete(verified) => {
                    (deletion, ConfirmedManagement::delete(deletion, verified)?)
                }
                Stage::Code(_) => return Err(Failure::InvalidIntent),
            };
            let state = manage_copy(
                records,
                data,
                selection,
                ManagementAttempt::Confirm(confirmation),
            )
            .await?;
            recheck()?;
            Ok(state.into())
        }
        Request::Cancel { id } => {
            if drafts.get(key).is_some_and(|draft| draft.id == id) {
                drafts.remove(key);
            }
            Ok(Reply::Cancelled)
        }
        _ => Err(Failure::InvalidIntent),
    }
}

// Opening a copy can hold the account lease while validating the incoming snapshot.
// A read can wait for that lease without repeating a confirmation or a mutation.
async fn retry_busy_read<T>(read: impl AsyncFn() -> Result<T, Failure>) -> Result<T, Failure> {
    for delay_ms in [100, 200, 400, 800, 1600, 2000, 2000] {
        match read().await {
            Err(Failure::Busy) => tokio::time::sleep(Duration::from_millis(delay_ms)).await,
            result => return result,
        }
    }
    read().await
}

pub(in crate::sync_account) fn checked_records<'a>(
    service: &'a Service,
    data: &Path,
    email: &str,
    check: &'a (dyn Fn() -> bool + Sync),
) -> Result<Records<'a>, Failure> {
    service
        .records(data, email)
        .map_err(|failure| match failure.reason {
            crate::sync_account::Reason::InvalidInput => Failure::InvalidIntent,
            _ => Failure::Unavailable,
        })?
        .with_dispatch_check(check)
        .map_err(Failure::from)
}

pub(in crate::sync_account) fn to_uuid(id: UuidV4) -> Uuid {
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
            RecordError::SessionRetirementFailed
            | RecordError::LocalStorage
            | RecordError::SessionReadTimeout => Self::Storage,
            RecordError::ReadFailed
            | RecordError::ReadTimeout
            | RecordError::ReadConnectionFailed
            | RecordError::Indeterminate => Self::Unconfirmed,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_busy_management_read_can_finish_after_the_exchange_releases_its_lease() {
        let reads = Cell::new(0);
        let result = retry_busy_read(async || {
            reads.set(reads.get() + 1);
            if reads.get() < 4 {
                Err(Failure::Busy)
            } else {
                Ok("device list")
            }
        })
        .await;
        assert!(matches!(result, Ok("device list")));
        assert_eq!(reads.get(), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn a_management_read_does_not_retry_a_rejected_session() {
        let reads = Cell::new(0);
        let result = retry_busy_read::<()>(async || {
            reads.set(reads.get() + 1);
            Err(Failure::SessionExpired)
        })
        .await;
        assert!(matches!(result, Err(Failure::SessionExpired)));
        assert_eq!(reads.get(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_management_read_reports_a_lease_that_stays_busy() {
        let started = tokio::time::Instant::now();
        let result = retry_busy_read::<()>(async || Err(Failure::Busy)).await;
        assert!(matches!(result, Err(Failure::Busy)));
        assert!(started.elapsed() < Duration::from_secs(8));
    }
}
