use std::{io, path::Path, sync::Arc};

use situate_core::sync_pin::PinStore;
use situate_sync_protocol::Id;
use tauri::AppHandle;
use uuid::Uuid;

use super::{CLOSED, Check, FAILED, Reply, Sessions, pairing_failure, run_start};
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
        setup::{binding::OpenLinkedBinding, creator::lookup_creator_device_keys},
    },
    workspaces::{self, AuthorizationSession},
};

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
                if location.kind != "path" {
                    return Err(CLOSED.into());
                }
                OpenLinkedBinding::load(&data, &location.id, Path::new(&location.handle), service)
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

impl Approver {
    pub(super) fn references(&self) -> Reply {
        Reply::References {
            copy: Uuid::from_bytes(*self.held.linked.scope().copy.as_bytes()),
            device: Uuid::from_bytes(*self.held.linked.actor().as_bytes()),
        }
    }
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
            .workspace_pairing(held.linked.data(), email, target, check.clone())
            .map_err(pairing_failure)?;
        Ok((pairing, target, check))
    }

    pub(super) async fn inbox(
        &self,
        service: &Service,
        email: &str,
        after: Option<Id>,
    ) -> Result<Reply, String> {
        let (pairing, _, check) = self.context(service, email)?;
        let offers = pairing.inbox(after, PAGE).await.map_err(pairing_failure)?;
        if !check() {
            return Err(CLOSED.into());
        }
        let next = if offers.len() == usize::from(PAGE) {
            offers.last().map(|offer| offer.attempt())
        } else {
            None
        };
        Ok(Reply::Offers {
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
