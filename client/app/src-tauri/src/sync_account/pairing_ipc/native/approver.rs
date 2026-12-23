use std::{io, path::Path, sync::Arc, time::Duration};

use situate_core::sync_pin::PinStore;
use situate_sync_protocol::{Id, Scope, UuidV4};
use tauri::{AppHandle, Manager};
use uuid::Uuid;

use super::{CLOSED, Check, FAILED, Reply, Sessions, pairing_failure, report_failure, run_start};
use crate::{
    sync_account::{
        Service,
        client::RECORD_VAULT_TIMEOUT,
        pairing::{
            PairingKeys, PairingTarget, WorkspacePairing,
            actor::{AttemptActor, DeviceKeys, Owner, View},
        },
        pairing_ipc::Offer,
        recipient_keys,
        setup::{
            binding::{OpenBindingCandidate, OpenLinkedBinding},
            creator::lookup_creator_device_keys,
        },
    },
    workspaces::{self, AuthorizationSession, Workspaces},
};

#[cfg(test)]
mod tests;

const PAGE: u8 = 32;

struct Held {
    app: AppHandle,
    window: String,
    authorization: AuthorizationSession,
    linked: OpenLinkedBinding,
}

pub(super) struct Approver {
    held: Arc<Held>,
    scope: String,
}

pub(super) async fn open(
    app: &AppHandle,
    window: &str,
    scope: &str,
    data: &Path,
    service: Id,
) -> Result<Approver, String> {
    let app = app.clone();
    let window = window.to_owned();
    let scope = scope.to_owned();
    let data = data.to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let authorization = workspaces::authorization_session(&app, &window, &scope)?;
        let linked =
            workspaces::with_authorization_session(&app, &window, &authorization, |location| {
                authorization.check_sync_capture_open()?;
                if !location.supports_sync() {
                    return Err(CLOSED.into());
                }
                OpenLinkedBinding::load(
                    &data,
                    &location.id,
                    &location
                        .sync_root()
                        .map_err(|_| "native.workspace.folder.accessFailed")?,
                    service,
                )
                .map_err(|_| CLOSED.into())
            })?;
        Ok(Approver {
            held: Arc::new(Held {
                app,
                window,
                authorization,
                linked,
            }),
            scope,
        })
    })
    .await
    .map_err(|_| FAILED)?
}

pub(super) async fn references(
    app: &AppHandle,
    window: &str,
    scope: &str,
    data: &Path,
    service: Id,
) -> Result<Reply, String> {
    let (app, window, scope, data) = (
        app.clone(),
        window.to_owned(),
        scope.to_owned(),
        data.to_owned(),
    );
    tauri::async_runtime::spawn_blocking(move || {
        let authorization =
            workspaces::authorization_session(&app, &window, &scope).map_err(|_| CLOSED)?;
        let (scope, actor) = read_references(
            &app.state::<Workspaces>(),
            &window,
            &authorization,
            (&data, service),
            || {
                crate::lifecycle::quit_pending(&app)
                    || crate::recovery::admission_held(&app, Some(&scope))
            },
            std::thread::sleep,
        )?;
        Ok(Reply::References {
            copy: Uuid::from_bytes(*scope.copy.as_bytes()),
            device: Uuid::from_bytes(*actor.as_bytes()),
        })
    })
    .await
    .map_err(|_| FAILED)?
}

const REFERENCE_RETRIES: usize = 5;
const REFERENCE_RETRY_DELAY: Duration = Duration::from_millis(20);
const REFERENCES_BUSY: &str = "syncPairing.referencesBusy";

fn read_references(
    workspace: &Workspaces,
    window: &str,
    authorization: &AuthorizationSession,
    (data, service): (&Path, Id),
    quit_pending: impl Fn() -> bool,
    mut wait: impl FnMut(Duration),
) -> Result<(Scope, UuidV4), &'static str> {
    let mut candidate = None;
    let mut remaining = REFERENCE_RETRIES;
    loop {
        let read = workspace
            .with_authorization_session(window, authorization, &quit_pending, |location| {
                authorization.check_sync_capture_open()?;
                if !location.supports_sync() {
                    return Err(CLOSED.into());
                }
                // Keep the original source and binding even if the workspace's link changes while waiting.
                let selected = match &candidate {
                    Some(selected) => selected,
                    None => match OpenBindingCandidate::load(
                        data,
                        &location.id,
                        &location
                            .sync_root()
                            .map_err(|_| "native.workspace.folder.accessFailed")?,
                        service,
                    ) {
                        Ok(selected) => candidate.insert(selected),
                        Err(error) => return Ok(Err(error)),
                    },
                };
                Ok(selected.published_references())
            })
            .map_err(|_| CLOSED)?;
        match read {
            Ok(references) => return Ok(references),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && candidate.is_some() => {
                if remaining == 0 {
                    return Err(REFERENCES_BUSY);
                }
                remaining -= 1;
                wait(REFERENCE_RETRY_DELAY);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(CLOSED),
            Err(_) => return Err(FAILED),
        }
    }
}

impl Approver {
    fn context(
        &self,
        service: &Service,
        email: &str,
    ) -> Result<(WorkspacePairing, PairingTarget, Check), &'static str> {
        let held = self.held.clone();
        let target = PairingTarget {
            binding: held.linked.id(),
            scope: held.linked.scope(),
            device: held.linked.actor(),
            returning: true,
        };
        let gate = held.clone();
        let lease = Arc::new(held.linked.dispatch_lease().map_err(|_| CLOSED)?);
        let check: Check = Arc::new(move || {
            gate.linked.recheck().is_ok()
                && workspaces::with_authorized_control(
                    &gate.app,
                    &gate.window,
                    &gate.authorization,
                    || gate.authorization.check_sync_capture_open(),
                )
                .is_ok()
        });
        let pairing = service
            .workspace_pairing(held.linked.data(), email, target, check.clone(), lease)
            .map_err(pairing_failure)?;
        Ok((pairing, target, check))
    }

    pub(super) async fn inbox(
        &self,
        service: &Service,
        email: &str,
        after: Option<Id>,
    ) -> Result<Reply, String> {
        let (pairing, target, check) = self.context(service, email)?;
        let offers = pairing
            .inbox(after, PAGE)
            .await
            .map_err(|error| report_failure(&self.held.app, "pairing_inbox", error))?;
        if !check() {
            return Err(CLOSED.into());
        }
        let next = if offers.len() == usize::from(PAGE) {
            offers.last().map(|offer| offer.attempt())
        } else {
            None
        };
        let devices: Vec<_> = offers
            .iter()
            .map(|offer| Uuid::from_bytes(*offer.requester().as_bytes()))
            .collect();
        let owner = situate_sync_protocol::SessionIdentity {
            account: target.scope.account,
            device: self.held.linked.actor(),
        };
        let mut names = Default::default();
        if let Ok(records) = service
            .records(self.held.linked.data(), email)
            .map_err(|_| CLOSED)?
            .with_dispatch_check(&*check)
            .map_err(|_| CLOSED)?
            .select_owner(target.scope, owner.device)
            .await
        {
            names = records.names_for(owner, &[], &devices).await;
        }
        if !check() {
            return Err(CLOSED.into());
        }
        Ok(Reply::Offers {
            names,
            offers: offers
                .into_iter()
                .map(|offer| Offer {
                    attempt: offer.attempt(),
                    requester: Uuid::from_bytes(*offer.requester().as_bytes()),
                })
                .collect(),
            next,
        })
    }

    pub(super) async fn join(
        &self,
        service: &Service,
        sessions: &Sessions,
        email: &str,
        after: Option<Id>,
        selected: Id,
    ) -> Result<Reply, String> {
        let (pairing, target, check) = self.context(service, email)?;
        let attempt = Uuid::new_v4();
        let owner = Owner {
            window: self.held.window.clone(),
            view: View::Workspace {
                location: self.scope.clone(),
                session: self.held.authorization.identity(),
            },
            binding: target.pin_scope(),
        };
        let data = self.held.linked.data().to_owned();
        let creator = self.held.linked.is_creator();
        run_start(
            sessions,
            owner.clone(),
            attempt,
            check.clone(),
            async move {
                let offer = pairing
                    .select_offer(after, PAGE, selected)
                    .await
                    .map_err(pairing_failure)?;
                let records = pairing.records().await.map_err(pairing_failure)?;
                let keys = tokio::time::timeout(
                    RECORD_VAULT_TIMEOUT,
                    records.prepare_selected(move || {
                        if !check() {
                            return Err(io::Error::other("Workspace no longer open"));
                        }
                        device_keys(&data, target, creator)
                    }),
                )
                .await
                .map_err(|_| FAILED)?
                .map_err(|_| FAILED)?
                .map_err(|_| FAILED)?;
                drop(records);
                let borrowed = PairingKeys {
                    scope: owner.binding,
                    signing: &keys.signing,
                    hpke: &keys.hpke,
                };
                let joined = pairing
                    .join(offer, &borrowed)
                    .await
                    .map_err(pairing_failure)?;
                AttemptActor::spawn(owner, joined, keys).map_err(pairing_failure)
            },
        )
        .await
    }
}

fn device_keys(data: &Path, target: PairingTarget, creator: bool) -> io::Result<DeviceKeys> {
    if creator {
        let pin = PinStore::open(data, target.pin_scope())?.load()?;
        let keys = lookup_creator_device_keys(&pin).map_err(io::Error::other)?;
        Ok(DeviceKeys {
            signing: keys.signing,
            hpke: keys.hpke,
        })
    } else {
        let keys = recipient_keys::RecipientKeys::load(
            &recipient_keys::VAULT,
            target.scope,
            target.device,
            false,
        )?;
        Ok(DeviceKeys {
            signing: keys.signing,
            hpke: keys.hpke,
        })
    }
}
