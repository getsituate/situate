use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Deserialize)]
#[cfg_attr(not(any(target_vendor = "apple", windows)), allow(dead_code))]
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
    #[cfg(any(target_vendor = "apple", windows))]
    DeletionCode { challenge_id: Uuid, expires_at: u64 },
    #[cfg(any(target_vendor = "apple", windows))]
    DeletionVerified { confirmation_id: Uuid },
    #[cfg(any(target_vendor = "apple", windows))]
    Idle,
    #[cfg(any(target_vendor = "apple", windows))]
    Pending { operation: Operation },
    #[cfg(any(target_vendor = "apple", windows))]
    Resolved {
        operation: Operation,
        outcome: Outcome,
    },
    #[cfg(any(target_vendor = "apple", windows))]
    Acknowledged,
    #[cfg(any(target_vendor = "apple", windows))]
    Cancelled,
}

#[cfg(any(target_vendor = "apple", windows))]
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Operation {
    id: [u8; 32],
    intent: Intent,
}

#[cfg(any(target_vendor = "apple", windows))]
#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Intent {
    Delete,
}

#[cfg(any(target_vendor = "apple", windows))]
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Outcome {
    Committed,
    Rejected { reason: Rejection },
}

#[cfg(any(target_vendor = "apple", windows))]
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
    #[cfg(any(target_vendor = "apple", windows))]
    Inactive,
    #[cfg(any(target_vendor = "apple", windows))]
    NotBound,
    #[cfg(any(target_vendor = "apple", windows))]
    InvalidIntent,
    #[cfg(any(target_vendor = "apple", windows))]
    Busy,
    #[cfg(any(target_vendor = "apple", windows))]
    Pending,
    #[cfg(any(target_vendor = "apple", windows))]
    SessionExpired,
    #[cfg(any(target_vendor = "apple", windows))]
    Rejected,
    #[cfg(any(target_vendor = "apple", windows))]
    Capacity,
    #[cfg(any(target_vendor = "apple", windows))]
    Unconfirmed,
    #[cfg(any(target_vendor = "apple", windows))]
    Storage,
}

#[tauri::command]
pub(crate) async fn workspace_sync_management<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    scope: String,
    request: Request,
) -> Result<Reply, Failure> {
    #[cfg(any(target_vendor = "apple", windows))]
    {
        use tauri::Manager;
        let app = webview.app_handle().clone();
        let window = webview.window().label().to_owned();
        let runtime = tauri::async_runtime::handle();
        tauri::async_runtime::spawn_blocking(move || {
            runtime.block_on(native::dispatch(app, &window, &scope, request))
        })
        .await
        .map_err(|_| Failure::Storage)?
    }
    #[cfg(not(any(target_vendor = "apple", windows)))]
    {
        let _ = (webview, scope, request);
        Err(Failure::Unavailable)
    }
}

#[cfg(any(target_vendor = "apple", windows))]
pub(super) mod native;
#[cfg(any(target_vendor = "apple", windows))]
pub(crate) use native::Sessions;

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
