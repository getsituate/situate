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
    #[cfg(any(target_vendor = "apple", windows))]
    Ready,
    #[cfg(any(target_vendor = "apple", windows))]
    Key {
        key: DisplayKey,
        expires_in_seconds: u64,
    },
    #[cfg(any(target_vendor = "apple", windows))]
    Pending { operation_id: [u8; 32] },
    #[cfg(any(target_vendor = "apple", windows))]
    Committed,
    #[cfg(any(target_vendor = "apple", windows))]
    RejectedStale,
    #[cfg(any(target_vendor = "apple", windows))]
    Unconfirmed,
    #[cfg(any(target_vendor = "apple", windows))]
    Cancelled,
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) struct DisplayKey(zeroize::Zeroizing<String>);

#[cfg(any(target_vendor = "apple", windows))]
impl Serialize for DisplayKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Failure {
    Unavailable,
    #[cfg(any(target_vendor = "apple", windows))]
    Inactive,
    #[cfg(any(target_vendor = "apple", windows))]
    InvalidIntent,
    #[cfg(any(target_vendor = "apple", windows))]
    Busy,
    #[cfg(any(target_vendor = "apple", windows))]
    SessionExpired,
    #[cfg(any(target_vendor = "apple", windows))]
    Storage,
    #[cfg(any(target_vendor = "apple", windows))]
    Unconfirmed,
}

#[tauri::command]
pub(crate) async fn workspace_sync_replacement<R: tauri::Runtime>(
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
mod native;
#[cfg(any(target_vendor = "apple", windows))]
pub(crate) use native::Sessions;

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
