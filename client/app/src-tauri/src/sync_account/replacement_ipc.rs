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
    Status,
    Prepare {
        email: String,
        attempt_id: Uuid,
    },
    ConfirmSaved {
        attempt_id: Uuid,
    },
    Check {
        email: String,
        operation_id: [u8; 32],
    },
    RetryOriginal {
        email: String,
        operation_id: [u8; 32],
    },
    Cancel {
        attempt_id: Uuid,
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
    Ready,
    #[cfg(target_vendor = "apple")]
    Key {
        key: DisplayKey,
        expires_in_seconds: u64,
    },
    #[cfg(target_vendor = "apple")]
    Pending { operation_id: [u8; 32] },
    #[cfg(target_vendor = "apple")]
    Committed,
    #[cfg(target_vendor = "apple")]
    RejectedStale,
    #[cfg(target_vendor = "apple")]
    Unconfirmed,
    #[cfg(target_vendor = "apple")]
    Cancelled,
}

#[cfg(target_vendor = "apple")]
pub(crate) struct DisplayKey(zeroize::Zeroizing<String>);

#[cfg(target_vendor = "apple")]
impl Serialize for DisplayKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Failure {
    Unavailable,
    #[cfg(target_vendor = "apple")]
    Inactive,
    #[cfg(target_vendor = "apple")]
    InvalidIntent,
    #[cfg(target_vendor = "apple")]
    Busy,
    #[cfg(target_vendor = "apple")]
    SessionExpired,
    #[cfg(target_vendor = "apple")]
    Storage,
    #[cfg(target_vendor = "apple")]
    Unconfirmed,
}

#[tauri::command]
pub(crate) async fn workspace_sync_replacement<R: tauri::Runtime>(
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
mod macos;
#[cfg(target_vendor = "apple")]
pub(crate) use macos::Sessions;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn replacement_requests_cannot_set_the_target_or_supply_a_key() {
        let attempt = Uuid::new_v4();
        for input in [
            json!({"action":"prepare", "email":"tester@example.test", "attemptId":attempt, "copyId":Uuid::new_v4()}),
            json!({"action":"confirmSaved", "attemptId":attempt, "key":"synthetic"}),
            json!({"action":"confirmSaved"}),
            json!({"action":"retryOriginal", "email":"tester@example.test"}),
        ] {
            assert!(serde_json::from_value::<Request>(input).is_err());
        }
        assert!(
            serde_json::from_value::<Request>(
                json!({"action":"confirmSaved", "attemptId":attempt})
            )
            .is_ok()
        );
    }
}
