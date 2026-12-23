use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::restore_ipc::Selection;

#[derive(Deserialize)]
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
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

#[cfg(target_vendor = "apple")]
#[derive(Serialize)]
pub(crate) struct Offer {
    attempt: [u8; 32],
    requester: Uuid,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Reply {
    #[cfg(target_vendor = "apple")]
    Offers {
        offers: Vec<Offer>,
        #[serde(flatten)]
        names: super::records::labels::DisplayNames,
        next: Option<[u8; 32]>,
    },
    #[cfg(target_vendor = "apple")]
    GrantSent,
    #[cfg(target_vendor = "apple")]
    Started { attempt: Uuid, request: [u8; 32] },
    #[cfg(target_vendor = "apple")]
    References { copy: Uuid, device: Uuid },
    #[cfg(target_vendor = "apple")]
    Comparing { code: String },
    #[cfg(target_vendor = "apple")]
    WaitingForCode,
    #[cfg(target_vendor = "apple")]
    AwaitingDecision,
    #[cfg(target_vendor = "apple")]
    WaitingForPeer,
    #[cfg(target_vendor = "apple")]
    AccountBusy,
    #[cfg(target_vendor = "apple")]
    Admitted,
    #[cfg(target_vendor = "apple")]
    Declined,
    #[cfg(target_vendor = "apple")]
    Closed,
}

#[tauri::command]
pub(crate) async fn sync_pairing(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    request: Request,
) -> Result<Reply, String> {
    #[cfg(target_vendor = "apple")]
    {
        #[cfg(all(feature = "native-smoke", target_os = "macos"))]
        let trace =
            matches!(request, Request::References { .. }) && crate::native_smoke::sync::publisher();
        #[cfg(all(feature = "native-smoke", target_os = "macos"))]
        if trace {
            crate::native_smoke::progress(
                window.label(),
                "sync-approver-references-requested",
                serde_json::Value::Null,
            );
        }
        let result = macos::dispatch(&app, window.label(), request).await;
        #[cfg(all(feature = "native-smoke", target_os = "macos"))]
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
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = (app, window, request);
        Err("syncPairing.unavailable".into())
    }
}

#[cfg(target_vendor = "apple")]
mod macos;
#[cfg(target_vendor = "apple")]
pub(crate) use macos::Sessions;
