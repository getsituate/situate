use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::restore_ipc::Selection;

#[derive(Deserialize)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[serde(tag = "action", rename_all = "camelCase")]
pub(crate) enum Request {
    Start {
        email: String,
        selected: Selection,
        approver: Uuid,
    },
    References {
        scope: String,
    },
    Inbox {
        email: String,
        scope: String,
        after: Option<[u8; 32]>,
    },
    Join {
        email: String,
        scope: String,
        after: Option<[u8; 32]>,
        offer: [u8; 32],
    },
    Poll {
        attempt: Uuid,
    },
    ConfirmMatch {
        attempt: Uuid,
    },
    Decline {
        attempt: Uuid,
    },
    Close {
        attempt: Uuid,
    },
}

#[cfg(target_os = "macos")]
#[derive(Serialize)]
pub(crate) struct Offer {
    attempt: [u8; 32],
    requester: Uuid,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Reply {
    #[cfg(target_os = "macos")]
    Offers {
        offers: Vec<Offer>,
        #[serde(flatten)]
        names: super::records::labels::DisplayNames,
        next: Option<[u8; 32]>,
    },
    #[cfg(target_os = "macos")]
    GrantSent,
    #[cfg(target_os = "macos")]
    Started { attempt: Uuid, request: [u8; 32] },
    #[cfg(target_os = "macos")]
    References { copy: Uuid, device: Uuid },
    #[cfg(target_os = "macos")]
    Comparing { code: String },
    #[cfg(target_os = "macos")]
    WaitingForCode,
    #[cfg(target_os = "macos")]
    AwaitingDecision,
    #[cfg(target_os = "macos")]
    WaitingForPeer,
    #[cfg(target_os = "macos")]
    AccountBusy,
    #[cfg(target_os = "macos")]
    Admitted,
    #[cfg(target_os = "macos")]
    Declined,
    #[cfg(target_os = "macos")]
    Closed,
}

#[tauri::command]
pub(crate) async fn sync_pairing(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    request: Request,
) -> Result<Reply, String> {
    #[cfg(target_os = "macos")]
    {
        #[cfg(feature = "native-smoke")]
        let trace =
            matches!(request, Request::References { .. }) && crate::native_smoke::sync::publisher();
        #[cfg(feature = "native-smoke")]
        if trace {
            crate::native_smoke::progress(
                window.label(),
                "sync-approver-references-requested",
                serde_json::Value::Null,
            );
        }
        let result = macos::dispatch(&app, window.label(), request).await;
        #[cfg(feature = "native-smoke")]
        if trace {
            let stage = match &result {
                Ok(Reply::References { .. }) => "sync-approver-references-ready",
                Ok(_) => "sync-approver-references-unexpected-reply",
                Err(error) if error == "syncPairing.referencesBusy" => {
                    "sync-approver-references-busy"
                }
                Err(error) if error == "syncPairing.closed" => "sync-approver-references-closed",
                Err(error) if error == "syncPairing.unavailable" => {
                    "sync-approver-references-unavailable"
                }
                Err(_) => "sync-approver-references-failed",
            };
            crate::native_smoke::progress(window.label(), stage, serde_json::Value::Null);
        }
        result
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, window, request);
        Err("syncPairing.unavailable".into())
    }
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::Sessions;
