use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::restore_ipc::Selection;

#[derive(Deserialize)]
#[cfg_attr(not(any(target_vendor = "apple", windows)), allow(dead_code))]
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

#[cfg(any(target_vendor = "apple", windows))]
#[derive(Serialize)]
pub(crate) struct Offer {
    attempt: [u8; 32],
    requester: Uuid,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Reply {
    #[cfg(any(target_vendor = "apple", windows))]
    Offers {
        offers: Vec<Offer>,
        #[serde(flatten)]
        names: super::records::labels::DisplayNames,
        next: Option<[u8; 32]>,
    },
    #[cfg(any(target_vendor = "apple", windows))]
    GrantSent,
    #[cfg(any(target_vendor = "apple", windows))]
    Started { attempt: Uuid, request: [u8; 32] },
    #[cfg(any(target_vendor = "apple", windows))]
    References { copy: Uuid, device: Uuid },
    #[cfg(any(target_vendor = "apple", windows))]
    Comparing { code: String },
    #[cfg(any(target_vendor = "apple", windows))]
    WaitingForCode,
    #[cfg(any(target_vendor = "apple", windows))]
    AwaitingDecision,
    #[cfg(any(target_vendor = "apple", windows))]
    WaitingForPeer,
    #[cfg(any(target_vendor = "apple", windows))]
    AccountBusy,
    #[cfg(any(target_vendor = "apple", windows))]
    Admitted,
    #[cfg(any(target_vendor = "apple", windows))]
    Declined,
    #[cfg(any(target_vendor = "apple", windows))]
    Closed,
}

#[tauri::command]
pub(crate) async fn sync_pairing(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    request: Request,
) -> Result<Reply, String> {
    #[cfg(any(target_vendor = "apple", windows))]
    {
        #[cfg(sync_smoke)]
        let trace =
            matches!(request, Request::References { .. }) && crate::native_smoke::sync::publisher();
        #[cfg(sync_smoke)]
        if trace {
            crate::native_smoke::progress(
                window.label(),
                "sync-approver-references-requested",
                serde_json::Value::Null,
            );
        }
        let result = native::dispatch(&app, window.label(), request).await;
        #[cfg(sync_smoke)]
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
    #[cfg(not(any(target_vendor = "apple", windows)))]
    {
        let _ = (app, window, request);
        Err("syncPairing.unavailable".into())
    }
}

#[cfg(any(target_vendor = "apple", windows))]
mod native;
#[cfg(any(target_vendor = "apple", windows))]
pub(crate) use native::Sessions;
