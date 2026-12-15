use std::{
    collections::HashMap,
    io,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
};

use serde_json::json;
use situate_core::{
    diagnostics::{EventInput, Level},
    sync_pin::PinStore,
};
use situate_sync_protocol::UuidV4;
use tauri::Manager;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{Reply, Request};
use crate::sync_account::{
    Service,
    client::RECORD_VAULT_TIMEOUT,
    pairing::{
        PairingError, PairingKeys, PairingTarget,
        actor::{Action, AttemptActor, DeviceKeys, Owner, Status, View},
    },
    recipient_keys,
    records::RecordError,
};

mod approver;

type Check = Arc<dyn Fn() -> bool + Send + Sync>;

const UNAVAILABLE: &str = "syncPairing.unavailable";
const FAILED: &str = "syncPairing.failed";
const CLOSED: &str = "syncPairing.closed";
const ACCOUNT_BUSY: &str = "syncManagement.busy";

#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<String, Arc<Slot>>>);

struct Slot {
    attempt: Uuid,
    owner: Owner,
    stopped: CancellationToken,
    check: Check,
    actor: OnceLock<AttemptActor>,
}

impl Slot {
    fn valid(&self) -> bool {
        !self.stopped.is_cancelled() && (self.check)()
    }

    fn stop(&self) {
        self.stopped.cancel();
        if let Some(actor) = self.actor.get() {
            actor.stop();
        }
    }
}

impl Sessions {
    fn reserve(&self, slot: Slot) -> Result<Arc<Slot>, &'static str> {
        let mut slots = self.0.lock().map_err(|_| FAILED)?;
        let name = slot.owner.window.clone();
        let slot = Arc::new(slot);
        if slots.contains_key(&name) {
            return Err("syncPairing.busy");
        }
        slots.insert(name, slot.clone());
        Ok(slot)
    }

    fn get(&self, window: &str, attempt: Uuid) -> Result<Arc<Slot>, &'static str> {
        self.0
            .lock()
            .map_err(|_| FAILED)?
            .get(window)
            .filter(|slot| slot.attempt == attempt)
            .cloned()
            .ok_or(CLOSED)
    }

    fn remove(&self, window: &str, attempt: Option<Uuid>) {
        if let Ok(mut slots) = self.0.lock()
            && let Some(slot) = slots.get(window)
            && attempt.is_none_or(|id| id == slot.attempt)
        {
            slot.stop();
            slots.remove(window);
        }
    }

    pub(crate) fn close(&self, window: &str) {
        self.remove(window, None);
    }
}

struct Starting<'a>(&'a Sessions, &'a Slot);
impl Drop for Starting<'_> {
    fn drop(&mut self) {
        if self.1.actor.get().is_none() {
            self.0.remove(&self.1.owner.window, Some(self.1.attempt));
        }
    }
}

pub(super) async fn dispatch(
    app: &tauri::AppHandle,
    window: &str,
    request: Request,
) -> Result<Reply, String> {
    let sessions = app.state::<Sessions>();
    if let Request::Close { attempt } = request {
        sessions.remove(window, Some(attempt));
        return Ok(Reply::Closed);
    }
    if matches!(request, Request::Start { .. }) {
        crate::diagnostics::application_event(
            app,
            crate::diagnostics::event(
                "sync.started",
                "sync",
                Level::Info,
                0,
                None,
                [("stage".into(), json!("pairing_start"))]
                    .into_iter()
                    .collect(),
            ),
        );
    }
    let service = app.state::<Service>();
    let namespace = service
        .local_http()
        .filter(|http| http.is_https())
        .ok_or(UNAVAILABLE)?
        .service_namespace();
    let data = app.path().app_local_data_dir().map_err(|_| FAILED)?;
    let local = data.clone();
    let enabled =
        tauri::async_runtime::spawn_blocking(move || crate::sync_pilot::preference(&local, None))
            .await
            .map_err(|_| FAILED)?
            .map_err(|_| FAILED)?;
    if !enabled {
        return Err(UNAVAILABLE.into());
    }
    let (attempt, action) = match request {
        Request::Start {
            email,
            selected,
            approver,
        } => {
            if !crate::workspaces::is_sync_chooser(app, window) {
                return Err(CLOSED.into());
            }
            let target = selected.target(namespace)?;
            let approver = UuidV4::from_bytes(*approver.as_bytes()).map_err(|_| FAILED)?;
            if approver == target.device {
                return Err(FAILED.into());
            }
            let attempt = Uuid::new_v4();
            let owner = Owner {
                window: window.to_owned(),
                view: View::Chooser(attempt),
                binding: target.pin_scope(),
            };
            let chooser = app.clone();
            let window = window.to_owned();
            let check = Arc::new(move || crate::workspaces::is_sync_chooser(&chooser, &window));
            return run_start(
                &sessions,
                owner.clone(),
                attempt,
                check,
                start(app, &service, &data, &email, target, approver, &owner),
            )
            .await;
        }
        Request::References { scope } => {
            return approver::references(app, window, &scope, &data, namespace).await;
        }
        Request::Inbox {
            email,
            scope,
            after,
        } => {
            return approver::open(app, window, &scope, &data, namespace)
                .await?
                .inbox(&service, &email, after)
                .await;
        }
        Request::Join {
            email,
            scope,
            after,
            offer,
        } => {
            let result = approver::open(app, window, &scope, &data, namespace)
                .await?
                .join(&service, &sessions, &email, after, offer)
                .await;
            // Local account admission can fail before the approver writes its commitment.
            return match result {
                Err(cause) if cause == ACCOUNT_BUSY => Ok(Reply::AccountBusy),
                result => result,
            };
        }
        Request::Poll { attempt } => (attempt, Action::Poll),
        Request::ConfirmMatch { attempt } => (attempt, Action::ConfirmMatch),
        Request::Decline { attempt } => (attempt, Action::Decline),
        Request::Close { .. } => unreachable!(),
    };
    let slot = sessions.get(window, attempt)?;
    if !slot.valid() {
        sessions.remove(window, Some(attempt));
        return Err(CLOSED.into());
    }
    let result = slot
        .actor
        .get()
        .ok_or(CLOSED)?
        .call(&slot.owner, action)
        .await;
    if !slot.valid() {
        sessions.remove(window, Some(attempt));
        return Err(CLOSED.into());
    }
    let reply = match result {
        Ok(Status::WaitingForCode) => Reply::WaitingForCode,
        Ok(Status::Compare(code)) => Reply::Comparing {
            code: code.as_str().to_owned(),
        },
        Ok(Status::AwaitingDecision) => Reply::AwaitingDecision,
        Ok(Status::WaitingForPeer) => Reply::WaitingForPeer,
        Ok(Status::Admitted) => Reply::Admitted,
        Ok(Status::Declined) => Reply::Declined,
        Ok(Status::GrantSent) => Reply::GrantSent,
        Err(PairingError::AccountBusy) => Reply::AccountBusy,
        Err(error) => {
            if !matches!(error, PairingError::Busy | PairingError::NotCompared) {
                sessions.remove(window, Some(attempt));
            }
            return Err(pairing_failure(error).into());
        }
    };
    if matches!(reply, Reply::Admitted | Reply::Declined | Reply::GrantSent) {
        sessions.remove(window, Some(attempt));
    }
    Ok(reply)
}

async fn run_start(
    sessions: &Sessions,
    owner: Owner,
    attempt: Uuid,
    check: Check,
    start: impl Future<Output = Result<AttemptActor, &'static str>>,
) -> Result<Reply, String> {
    let slot = sessions.reserve(Slot {
        attempt,
        owner,
        stopped: CancellationToken::new(),
        check,
        actor: OnceLock::new(),
    })?;
    let _starting = Starting(sessions, &slot);
    let actor = tokio::select! {
        biased;
        _ = slot.stopped.cancelled() => return Err(CLOSED.into()),
        actor = start => actor?,
    };
    if !slot.valid() {
        return Err(CLOSED.into());
    }
    let request = actor.request_id();
    slot.actor.set(actor).map_err(|_| FAILED)?;
    Ok(Reply::Started { attempt, request })
}

async fn start(
    app: &tauri::AppHandle,
    service: &Service,
    data: &Path,
    email: &str,
    selection: crate::sync_account::recovery::RecoveryTarget,
    approver: UuidV4,
    owner: &Owner,
) -> Result<AttemptActor, &'static str> {
    let records = service
        .records(data, email)
        .map_err(|_| report_failure(app, "pairing_session", PairingError::Unavailable))?
        .select_owner(selection.scope, selection.device)
        .await
        .map_err(|error| report_failure(app, "pairing_session", error.into()))?;
    let directory = data.to_owned();
    let (returning, device) = tokio::time::timeout(
        RECORD_VAULT_TIMEOUT,
        records.prepare_selected(move || {
            let saved = match PinStore::open(&directory, selection.pin_scope())?.load() {
                Ok(pin) if pin.key_ref.is_none() => true,
                Ok(_) => return Err(io::Error::other("Synchronization key already pinned")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => return Err(error),
            };
            let keys = recipient_keys::RecipientKeys::load(
                &recipient_keys::VAULT,
                selection.scope,
                selection.device,
                !saved,
            )?;
            Ok::<_, io::Error>((saved, keys))
        }),
    )
    .await
    .map_err(|_| {
        report_failure(
            app,
            "pairing_keys",
            io::Error::from(io::ErrorKind::TimedOut).into(),
        )
    })?
    .map_err(|error| report_failure(app, "pairing_keys", error.into()))?
    .map_err(|error| report_failure(app, "pairing_keys", error.into()))?;
    drop(records);
    let target = PairingTarget {
        binding: selection.binding,
        scope: selection.scope,
        device: selection.device,
        returning,
    };
    let keys = PairingKeys {
        scope: owner.binding,
        signing: &device.signing,
        hpke: &device.hpke,
    };
    let attempt = service
        .request_pairing(data, email, target, approver, &keys)
        .await
        .map_err(|error| report_failure(app, "pairing_start", error))?;
    AttemptActor::spawn(
        owner.clone(),
        attempt,
        DeviceKeys {
            signing: device.signing,
            hpke: device.hpke,
        },
    )
    .map_err(pairing_failure)
}

fn report_failure(
    app: &tauri::AppHandle,
    stage: &'static str,
    error: PairingError,
) -> &'static str {
    crate::diagnostics::application_event(app, failure_event(stage, &error));
    pairing_failure(error)
}

fn failure_event(stage: &'static str, error: &PairingError) -> EventInput {
    let (code, status) = match error {
        PairingError::Transport(error) => error.diagnostic(),
        PairingError::InvalidReply | PairingError::ScopeMismatch => ("invalid_response", None),
        PairingError::Storage(error) if error.kind() == io::ErrorKind::TimedOut => {
            ("timeout", None)
        }
        PairingError::Storage(_) => ("io", None),
        PairingError::Busy => ("busy", None),
        _ => ("unavailable", None),
    };
    let mut attributes = serde_json::Map::from_iter([
        ("stage".into(), json!(stage)),
        ("outcome".into(), json!("failure")),
        ("error_code".into(), json!(code)),
    ]);
    if let Some(status) = status {
        attributes.insert("http_status".into(), json!(status));
    }
    crate::diagnostics::event("sync.finished", "sync", Level::Warn, 0, None, attributes)
}

fn pairing_failure(error: PairingError) -> &'static str {
    match error {
        PairingError::Busy => "syncPairing.busy",
        PairingError::Transport(RecordError::Busy) => ACCOUNT_BUSY,
        PairingError::Expired => "syncPairing.expired",
        PairingError::Closed => CLOSED,
        PairingError::Unavailable => UNAVAILABLE,
        PairingError::Pending | PairingError::Unconfirmed => "syncPairing.unconfirmed",
        _ => FAILED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use situate_core::sync_pin::PinScope;

    #[test]
    fn chooser_attempts_reject_other_windows_and_stale_ids() {
        let sessions = Sessions::default();
        let slot = |attempt| Slot {
            attempt,
            owner: Owner {
                window: "main".into(),
                view: View::Chooser(attempt),
                binding: PinScope {
                    binding: Uuid::new_v4(),
                    service: [2; 32],
                    account: Uuid::new_v4(),
                    copy: Uuid::new_v4(),
                    device: Uuid::new_v4(),
                },
            },
            stopped: CancellationToken::new(),
            check: Arc::new(|| true),
            actor: OnceLock::new(),
        };
        let first = sessions.reserve(slot(Uuid::new_v4())).unwrap();
        assert!(sessions.get("other-window", first.attempt).is_err());
        assert!(sessions.reserve(slot(Uuid::new_v4())).is_err());
        sessions.close("main");
        assert!(first.stopped.is_cancelled());
        let second = sessions.reserve(slot(Uuid::new_v4())).unwrap();
        sessions.remove("main", Some(first.attempt));
        assert!(sessions.get("main", second.attempt).is_ok());
        assert!(!second.stopped.is_cancelled());
    }
}
