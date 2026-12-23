use std::{collections::HashMap, io, sync::Arc, time::Duration};

use ring::signature::Ed25519KeyPair;
use situate_core::sync_pin::PinStore;
use situate_sync_protocol::UuidV4;
use tauri::Manager;
use tokio::{sync::Mutex, time::Instant};
use zeroize::Zeroizing;

use super::*;
use crate::{
    sync_account::{
        Service,
        records::RecordError,
        recovery::{RecoveryError, RecoveryTarget, key_handoff::KEY_VAULT},
        replacement::{self, Outcome, ReplacementConsent, Resume},
        setup::{binding::OpenLinkedBinding, creator::lookup_creator_device_keys},
    },
    workspaces::{self, AuthorizationSession},
};

const LIFETIME: Duration = Duration::from_secs(300);
const MAX_PREVIEWS: usize = 64;

#[derive(Default)]
pub(crate) struct Sessions(Arc<Mutex<HashMap<Uuid, Preview>>>);

struct Preview {
    authorization: AuthorizationSession,
    window: String,
    scope: String,
    attempt: Uuid,
    expires: Instant,
    email: String,
    consent: ReplacementConsent,
}

struct Authorized<'a, R: tauri::Runtime> {
    app: &'a tauri::AppHandle<R>,
    window: &'a str,
    authorization: AuthorizationSession,
    binding: OpenLinkedBinding,
}

impl<R: tauri::Runtime> Authorized<'_, R> {
    fn recheck(&self) -> Result<(), Failure> {
        self.binding.recheck().map_err(|_| Failure::Inactive)?;
        workspaces::with_authorized_control(self.app, self.window, &self.authorization, || {
            self.authorization.check_sync_capture_open()
        })
        .map_err(|_| Failure::Inactive)
    }

    fn target(&self) -> RecoveryTarget {
        RecoveryTarget {
            binding: self.binding.id(),
            scope: self.binding.scope(),
            device: self.binding.actor(),
            returning: true,
        }
    }

    fn signing(&self) -> Result<Ed25519KeyPair, Failure> {
        self.recheck()?;
        let target = self.target();
        if self.binding.is_creator() {
            let pin = PinStore::open(self.binding.data(), target.pin_scope())
                .and_then(|store| store.load())
                .map_err(|_| Failure::Storage)?;
            return lookup_creator_device_keys(&pin)
                .map(|keys| keys.signing)
                .map_err(|_| Failure::Storage);
        }
        super::super::recipient_keys::RecipientKeys::load(
            &super::super::recipient_keys::VAULT,
            target.scope,
            target.device,
            false,
        )
        .map(|keys| keys.signing)
        .map_err(|_| Failure::Storage)
    }
}

pub(super) async fn dispatch<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    window: &str,
    scope: &str,
    request: Request,
) -> Result<Reply, Failure> {
    let sessions = app.state::<Sessions>();
    if let Request::Cancel { attempt_id } = request {
        // A window can discard its own preview even after the workspace closes.
        sessions.0.lock().await.retain(|_, preview| {
            preview.window != window || preview.scope != scope || preview.attempt != attempt_id
        });
        return Ok(Reply::Cancelled);
    }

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
            if !location.supports_sync() {
                return Ok(Err(io::ErrorKind::NotFound.into()));
            }
            Ok(OpenLinkedBinding::load(
                &data,
                &location.id,
                &location
                    .sync_root()
                    .map_err(|_| "native.workspace.folder.accessFailed")?,
                http.service_namespace(),
            ))
        })
        .map_err(|_| Failure::Inactive)?
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::InvalidData => Failure::Unavailable,
            io::ErrorKind::WouldBlock => Failure::Busy,
            _ => Failure::Storage,
        })?;
    let _lease = binding.dispatch_lease().map_err(|_| Failure::Inactive)?;
    let held = Authorized {
        app: &app,
        window,
        authorization,
        binding,
    };
    held.recheck()?;
    let data = held.binding.data();
    let target = held.target();
    let check = || held.recheck().is_ok();
    let records = |email: &str| {
        service
            .records(data, email)
            .map_err(|failure| match failure.reason {
                super::super::Reason::InvalidInput => Failure::InvalidIntent,
                _ => Failure::Unavailable,
            })?
            .with_dispatch_check(&check)
            .map_err(Failure::from)
    };

    match request {
        Request::Status => Ok(match replacement::pending_operation(data, target)? {
            Some(operation_id) => Reply::Pending { operation_id },
            None => Reply::Ready,
        }),
        Request::Prepare { email, attempt_id } => {
            UuidV4::from_bytes(*attempt_id.as_bytes()).map_err(|_| Failure::InvalidIntent)?;
            if let Some(operation_id) = replacement::pending_operation(data, target)? {
                return Ok(Reply::Pending { operation_id });
            }
            let mut previews = sessions.0.try_lock().map_err(|_| Failure::Busy)?;
            previews.retain(|_, preview| preview.expires > Instant::now());
            if previews.contains_key(&target.binding) || previews.len() >= MAX_PREVIEWS {
                return Err(Failure::Busy);
            }
            let consent = replacement::prepare(
                records(&email)?,
                Arc::new(KEY_VAULT),
                data,
                target,
                &held.signing()?,
            )
            .await?;
            held.recheck()?;
            let mut key = Zeroizing::new(String::new());
            consent.with_key_for_display(|secret| key.push_str(secret));
            let expires = Instant::now() + LIFETIME;
            previews.insert(
                target.binding,
                Preview {
                    authorization: held.authorization.clone(),
                    window: window.to_owned(),
                    scope: scope.to_owned(),
                    attempt: attempt_id,
                    expires,
                    email,
                    consent,
                },
            );
            let drafts = Arc::clone(&sessions.0);
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep_until(expires).await;
                drafts
                    .lock()
                    .await
                    .retain(|_, preview| preview.expires > Instant::now());
            });
            Ok(Reply::Key {
                key: DisplayKey(key),
                expires_in_seconds: LIFETIME.as_secs(),
            })
        }
        Request::ConfirmSaved { attempt_id } => {
            let preview = {
                let mut previews = sessions.0.try_lock().map_err(|_| Failure::Busy)?;
                let valid = previews.get(&target.binding).is_some_and(|preview| {
                    preview.expires > Instant::now()
                        && preview.attempt == attempt_id
                        && preview.authorization.identity() == held.authorization.identity()
                        && preview.window == window
                        && preview.scope == scope
                });
                if !valid {
                    return Err(Failure::InvalidIntent);
                }
                previews
                    .remove(&target.binding)
                    .ok_or(Failure::InvalidIntent)?
            };
            let signing = held.signing()?;
            Ok(preview
                .consent
                .confirm_saved(records(&preview.email)?, &signing)
                .await?
                .into())
        }
        Request::Check {
            email,
            operation_id,
        } => Ok(
            replacement::resume(records(&email)?, data, target, operation_id, Resume::Lookup)
                .await?
                .into(),
        ),
        Request::RetryOriginal {
            email,
            operation_id,
        } => Ok(
            replacement::resume(records(&email)?, data, target, operation_id, Resume::Retry)
                .await?
                .into(),
        ),
        Request::Cancel { .. } => unreachable!(),
    }
}

impl From<Outcome> for Reply {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Committed => Self::Committed,
            Outcome::RejectedStale => Self::RejectedStale,
            Outcome::Unconfirmed => Self::Unconfirmed,
        }
    }
}

impl From<RecoveryError> for Failure {
    fn from(error: RecoveryError) -> Self {
        match error {
            RecoveryError::Unavailable => Self::Unavailable,
            RecoveryError::NoPending
            | RecoveryError::InvalidPacket
            | RecoveryError::AttemptClosed => Self::InvalidIntent,
            RecoveryError::Pending => Self::Busy,
            RecoveryError::Storage(error) if error.kind() == io::ErrorKind::WouldBlock => {
                Self::Busy
            }
            RecoveryError::Storage(_) | RecoveryError::KeyStorageTimeout => Self::Storage,
            RecoveryError::Transport(error) => error.into(),
            _ => Self::Unconfirmed,
        }
    }
}

impl From<RecordError> for Failure {
    fn from(error: RecordError) -> Self {
        match error {
            RecordError::AdmissionClosed => Self::Inactive,
            RecordError::InvalidInput => Self::InvalidIntent,
            RecordError::Busy => Self::Busy,
            RecordError::SessionExpired
            | RecordError::Rejected(reqwest::StatusCode::UNAUTHORIZED) => Self::SessionExpired,
            RecordError::LocalStorage
            | RecordError::SessionReadTimeout
            | RecordError::SessionRetirementFailed => Self::Storage,
            _ => Self::Unconfirmed,
        }
    }
}
