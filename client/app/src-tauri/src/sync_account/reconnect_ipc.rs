use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use situate_core::sync_pin::{Pin, PinStore};
use tauri::{AppHandle, Manager, WebviewWindow};
use uuid::Uuid;

use super::{
    Service,
    recovery::{RecoveryTarget, key_handoff::KEY_VAULT, verify_returning_member},
    setup::{binding::OpenLinkedBinding, exchange::runtime},
};
use crate::workspaces::{self, AuthorizationSession};

const UNVERIFIED: &str = "syncReconnect.unverified";
const FAILED: &str = "syncExchange.actionFailed";
const REVIEW_LIFETIME: Duration = Duration::from_secs(300);

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Prepare { email: String },
    Confirm { confirmation_id: Uuid },
    Cancel { confirmation_id: Uuid },
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Reply {
    Prepared {
        confirmation_id: Uuid,
        folder: String,
        copy: Uuid,
    },
    Resumed,
    Cancelled,
}

#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<String, Candidate>>);

struct Candidate {
    id: Uuid,
    expiry: Instant,
    window: String,
    authorization: AuthorizationSession,
    binding: OpenLinkedBinding,
    email: String,
}

impl Candidate {
    fn live(&self, app: &AppHandle, scope: &str) -> bool {
        !crate::recovery::admission_held(app, Some(scope))
            && runtime::status(app, scope).is_some_and(|status| {
                status.binding_id == self.binding.id() && status.phase == runtime::Phase::Paused
            })
            && self.binding.recheck().is_ok()
            && workspaces::with_authorized_control(app, &self.window, &self.authorization, || {
                self.authorization.check_sync_capture_open()
            })
            .is_ok()
    }

    fn target(&self) -> RecoveryTarget {
        RecoveryTarget {
            binding: self.binding.id(),
            scope: self.binding.scope(),
            device: self.binding.actor(),
            returning: true,
        }
    }

    async fn verify(&self, app: &AppHandle, scope: &str) -> Result<Pin, String> {
        let check = || self.live(app, scope);
        if !check() {
            return Err(UNVERIFIED.into());
        }
        let service = app.state::<Service>();
        let data = self.binding.data();
        let records = service
            .records(data, &self.email)
            .map_err(|_| UNVERIFIED)?
            .with_dispatch_check(&check)
            .map_err(|_| UNVERIFIED)?;
        let pin = verify_returning_member(records, Arc::new(KEY_VAULT), data, self.target())
            .await
            .map_err(|_| UNVERIFIED)?;
        self.recheck(app, scope, &pin)?;
        Ok(pin)
    }

    fn recheck(&self, app: &AppHandle, scope: &str, pin: &Pin) -> Result<(), String> {
        let current = PinStore::open(self.binding.data(), self.target().pin_scope())
            .and_then(|pins| pins.load());
        if !current.is_ok_and(|current| &current == pin) || !self.live(app, scope) {
            return Err(UNVERIFIED.into());
        }
        Ok(())
    }
}

#[tauri::command]
pub(crate) async fn workspace_sync_reconnect(
    app: AppHandle,
    window: WebviewWindow,
    scope: String,
    request: Request,
) -> Result<Reply, String> {
    let window = window.label().to_owned();
    let runtime = tauri::async_runtime::handle();
    tauri::async_runtime::spawn_blocking(move || {
        runtime.block_on(run(&app, window, scope, request))
    })
    .await
    .map_err(|_| FAILED)?
}

async fn run(
    app: &AppHandle,
    window: String,
    scope: String,
    request: Request,
) -> Result<Reply, String> {
    let sessions = app.state::<Sessions>();
    match request {
        Request::Prepare { email } => {
            let data = app.path().app_local_data_dir().map_err(|_| FAILED)?;
            if !crate::sync_pilot::preference(&data, None).map_err(|_| FAILED)? {
                return Err(UNVERIFIED.into());
            }
            let service = app.state::<Service>();
            let http = service
                .local_http()
                .filter(|http| http.is_https())
                .ok_or(UNVERIFIED)?;
            let authorization = workspaces::authorization_session(app, &window, &scope)?;
            let (binding, folder) =
                workspaces::with_authorization_session(app, &window, &authorization, |location| {
                    if !location.supports_sync() {
                        return Err(UNVERIFIED.into());
                    }
                    let binding = OpenLinkedBinding::load(
                        &data,
                        &location.id,
                        &location
                            .sync_root()
                            .map_err(|_| "native.workspace.folder.accessFailed")?,
                        http.service_namespace(),
                    )
                    .map_err(|_| UNVERIFIED)?;
                    Ok((binding, location.display.clone()))
                })?;
            let mut candidate = Candidate {
                id: Uuid::new_v4(),
                expiry: Instant::now(),
                window,
                authorization,
                binding,
                email,
            };
            candidate.verify(app, &scope).await?;
            candidate.expiry = Instant::now() + REVIEW_LIFETIME;
            let reply = Reply::Prepared {
                confirmation_id: candidate.id,
                folder,
                copy: Uuid::from_bytes(*candidate.binding.scope().copy.as_bytes()),
            };
            {
                let mut drafts = sessions.0.lock().map_err(|_| FAILED)?;
                drafts.retain(|_, draft| draft.expiry > Instant::now());
                drafts.insert(scope, candidate);
            }
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(REVIEW_LIFETIME).await;
                if let Ok(mut drafts) = app.state::<Sessions>().0.lock() {
                    drafts.retain(|_, draft| draft.expiry > Instant::now());
                }
            });
            Ok(reply)
        }
        Request::Confirm { confirmation_id } => {
            let candidate = sessions
                .take(&scope, &window, confirmation_id)?
                .ok_or(UNVERIFIED)?;
            let _lease = candidate.binding.dispatch_lease().map_err(|_| UNVERIFIED)?;
            let pin = candidate.verify(app, &scope).await?;
            let target = candidate.target();
            runtime::remember_account(
                app,
                candidate.binding.data(),
                &candidate.email,
                target.scope,
                target.device,
            )
            .map_err(|_| FAILED)?;
            candidate.recheck(app, &scope, &pin)?;
            if candidate.expiry <= Instant::now() {
                return Err(UNVERIFIED.into());
            }
            runtime::resume_confirmed(
                app,
                &window,
                &scope,
                &candidate.authorization,
                target.binding,
            )?;
            Ok(Reply::Resumed)
        }
        Request::Cancel { confirmation_id } => {
            sessions.take(&scope, &window, confirmation_id)?;
            Ok(Reply::Cancelled)
        }
    }
}

impl Sessions {
    fn take(&self, scope: &str, window: &str, id: Uuid) -> Result<Option<Candidate>, String> {
        let mut drafts = self.0.lock().map_err(|_| FAILED)?;
        drafts.retain(|_, draft| draft.expiry > Instant::now());
        if drafts
            .get(scope)
            .is_some_and(|draft| draft.id == id && draft.window == window)
        {
            return Ok(drafts.remove(scope));
        }
        Ok(None)
    }
}
