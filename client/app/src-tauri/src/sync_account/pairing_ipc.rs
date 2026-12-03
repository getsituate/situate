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
    return macos::dispatch(&app, window.label(), request).await;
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
