use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Deserialize)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    List {
        email: String,
    },
    PrepareFence {
        email: String,
        device_id: Uuid,
    },
    ConfirmFence {
        email: String,
        confirmation_id: Uuid,
    },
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
    #[cfg(target_os = "macos")]
    Devices {
        copy_id: Uuid,
        current_device_id: Uuid,
        devices: Vec<Uuid>,
        #[serde(flatten)]
        names: super::records::labels::DisplayNames,
    },
    #[cfg(target_os = "macos")]
    FencePrepared {
        confirmation_id: Uuid,
        device_id: Uuid,
    },
    #[cfg(target_os = "macos")]
    DeletionCode { challenge_id: Uuid, expires_at: u64 },
    #[cfg(target_os = "macos")]
    DeletionVerified { confirmation_id: Uuid },
    #[cfg(target_os = "macos")]
    Idle,
    #[cfg(target_os = "macos")]
    Pending { operation: Operation },
    #[cfg(target_os = "macos")]
    Resolved {
        operation: Operation,
        outcome: Outcome,
    },
    #[cfg(target_os = "macos")]
    Acknowledged,
    #[cfg(target_os = "macos")]
    Cancelled,
}

#[cfg(target_os = "macos")]
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Operation {
    id: [u8; 32],
    intent: Intent,
}

#[cfg(target_os = "macos")]
#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Intent {
    Fence { device_id: Uuid },
    Delete,
}

#[cfg(target_os = "macos")]
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Outcome {
    Committed,
    Rejected { reason: Rejection },
}

#[cfg(target_os = "macos")]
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
    #[cfg(target_os = "macos")]
    Inactive,
    #[cfg(target_os = "macos")]
    NotBound,
    #[cfg(target_os = "macos")]
    InvalidIntent,
    #[cfg(target_os = "macos")]
    Busy,
    #[cfg(target_os = "macos")]
    Pending,
    #[cfg(target_os = "macos")]
    SessionExpired,
    #[cfg(target_os = "macos")]
    Rejected,
    #[cfg(target_os = "macos")]
    Capacity,
    #[cfg(target_os = "macos")]
    Unconfirmed,
    #[cfg(target_os = "macos")]
    Storage,
}

#[tauri::command]
pub(crate) async fn workspace_sync_management<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    scope: String,
    request: Request,
) -> Result<Reply, Failure> {
    #[cfg(target_os = "macos")]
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
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (webview, scope, request);
        Err(Failure::Unavailable)
    }
}

#[cfg(target_os = "macos")]
pub(super) mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::Sessions;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(target_os = "macos")]
    #[test]
    fn devices_reply_keeps_hostnames_separate_from_device_ids() {
        let copy = Uuid::new_v4();
        let current = Uuid::new_v4();
        let other = Uuid::new_v4();
        let reply = Reply::Devices {
            copy_id: copy,
            current_device_id: current,
            devices: vec![other],
            names: super::super::records::labels::DisplayNames {
                device_names: [(other, "garden-mac.local".into())].into(),
                ..Default::default()
            },
        };
        assert_eq!(
            serde_json::to_value(reply).unwrap(),
            json!({
                "kind": "devices", "copyId": copy, "currentDeviceId": current, "devices": [other],
                "workspaceNames": {}, "deviceNames": { (other.to_string()): "garden-mac.local" },
            })
        );
    }

    #[test]
    fn requests_cannot_supply_a_copy_or_skip_preparation() {
        let email = "tester@example.test";
        for input in [
            json!({"action":"list", "email":email, "copyId":Uuid::new_v4()}),
            json!({"action":"confirmFence", "email":email, "deviceId":Uuid::new_v4()}),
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
