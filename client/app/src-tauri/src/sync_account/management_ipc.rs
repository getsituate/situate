use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Deserialize)]
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    StartDeletion {
        email: String,
    },
    VerifyDeletionCode {
        email: String,
        challenge_id: Uuid,
        code: String,
    },
    ConfirmDeletion {
        email: String,
        confirmation_id: Uuid,
    },
    Lookup {
        email: String,
    },
    RetryOriginal {
        email: String,
        operation_id: [u8; 32],
    },
    Acknowledge {
        email: String,
        operation_id: [u8; 32],
    },
    Cancel {
        id: Uuid,
    },
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Reply {
    #[cfg(target_vendor = "apple")]
    DeletionCode { challenge_id: Uuid, expires_at: u64 },
    #[cfg(target_vendor = "apple")]
    DeletionVerified { confirmation_id: Uuid },
    #[cfg(target_vendor = "apple")]
    Idle,
    #[cfg(target_vendor = "apple")]
    Pending { operation: Operation },
    #[cfg(target_vendor = "apple")]
    Resolved {
        operation: Operation,
        outcome: Outcome,
    },
    #[cfg(target_vendor = "apple")]
    Acknowledged,
    #[cfg(target_vendor = "apple")]
    Cancelled,
}

#[cfg(target_vendor = "apple")]
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Operation {
    id: [u8; 32],
    intent: Intent,
}

#[cfg(target_vendor = "apple")]
#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Intent {
    Delete,
}

#[cfg(target_vendor = "apple")]
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Outcome {
    Committed,
    Rejected { reason: Rejection },
}

#[cfg(target_vendor = "apple")]
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Rejection {
    StaleState,
    UnusableProof,
    InvalidTransition,
    MissingMaterial,
    Capacity,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Failure {
    Unavailable,
    #[cfg(target_vendor = "apple")]
    Inactive,
    #[cfg(target_vendor = "apple")]
    NotBound,
    #[cfg(target_vendor = "apple")]
    InvalidIntent,
    #[cfg(target_vendor = "apple")]
    Busy,
    #[cfg(target_vendor = "apple")]
    Pending,
    #[cfg(target_vendor = "apple")]
    SessionExpired,
    #[cfg(target_vendor = "apple")]
    Rejected,
    #[cfg(target_vendor = "apple")]
    Capacity,
    #[cfg(target_vendor = "apple")]
    Unconfirmed,
    #[cfg(target_vendor = "apple")]
    Storage,
}

#[tauri::command]
pub(crate) async fn workspace_sync_management<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    scope: String,
    request: Request,
) -> Result<Reply, Failure> {
    #[cfg(target_vendor = "apple")]
    {
        use tauri::Manager;
        let app = webview.app_handle().clone();
        let window = webview.window().label().to_owned();
        let runtime = tauri::async_runtime::handle();
        tauri::async_runtime::spawn_blocking(move || {
            runtime.block_on(macos::dispatch(app, &window, &scope, request))
        })
        .await
        .map_err(|_| Failure::Storage)?
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = (webview, scope, request);
        Err(Failure::Unavailable)
    }
}

#[cfg(target_vendor = "apple")]
pub(super) mod macos;
#[cfg(target_vendor = "apple")]
pub(crate) use macos::Sessions;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requests_cannot_supply_a_copy_or_skip_preparation() {
        let email = "tester@example.test";
        for input in [
            json!({"action":"lookup", "email":email, "copyId":Uuid::new_v4()}),
            json!({"action":"confirmFence", "email":email, "confirmationId":Uuid::new_v4()}),
            json!({"action":"confirmDeletion", "email":email, "code":"123456"}),
            json!({"action":"retryOriginal", "email":email}),
        ] {
            assert!(serde_json::from_value::<Request>(input).is_err());
        }
        assert!(
            serde_json::from_value::<Request>(
                json!({"action":"confirmDeletion", "email":email, "confirmationId":Uuid::new_v4()})
            )
            .is_ok()
        );
    }
}
