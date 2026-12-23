use serde::{Deserialize, Serialize};
use uuid::Uuid;
#[cfg(any(target_vendor = "apple", windows))]
use zeroize::Zeroizing;

#[cfg_attr(not(any(target_vendor = "apple", windows)), allow(dead_code))]
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Request {
    Preview,
    Prepare { email: String, preview: Uuid },
    ConfirmSaved { email: String, confirmation: Uuid },
    Resume { email: String },
    SendCode { email: String },
    VerifyCode { email: String, code: String },
    ConfirmReplacement { email: String, confirmation: Uuid },
    RetryOriginal { email: String },
    CancelPreview,
}

impl Request {
    #[cfg(any(target_vendor = "apple", windows))]
    fn email(&self) -> Option<&str> {
        match self {
            Self::Preview | Self::CancelPreview => None,
            Self::Prepare { email, .. }
            | Self::ConfirmSaved { email, .. }
            | Self::Resume { email }
            | Self::SendCode { email }
            | Self::VerifyCode { email, .. }
            | Self::ConfirmReplacement { email, .. }
            | Self::RetryOriginal { email } => Some(email),
        }
    }
}

#[cfg_attr(not(any(target_vendor = "apple", windows)), allow(dead_code))]
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Reply {
    Preview {
        folder: String,
        copy: Uuid,
        preview: Uuid,
    },
    #[cfg(any(target_vendor = "apple", windows))]
    RecoveryKey {
        successor: Uuid,
        confirmation: Uuid,
        #[serde(serialize_with = "serialize_key")]
        key: Zeroizing<String>,
    },
    ResumeUpload {
        successor: Uuid,
    },
    ReadyForCode {
        successor: Uuid,
    },
    CodeRequested {
        successor: Uuid,
    },
    ReadyToReplace {
        successor: Uuid,
        confirmation: Uuid,
    },
    CutoverUnconfirmed,
    OriginalRetained,
    Rebound {
        successor: Uuid,
    },
    Cancelled,
}

#[cfg(any(target_vendor = "apple", windows))]
fn serialize_key<S: serde::Serializer>(key: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(key)
}

#[tauri::command]
pub(crate) async fn workspace_sync_restart<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    scope: String,
    request: Request,
) -> Result<Reply, String> {
    #[cfg(any(target_vendor = "apple", windows))]
    {
        use tauri::Manager;
        let runtime = tauri::async_runtime::handle();
        let app = webview.app_handle().clone();
        let window = webview.window().label().to_owned();
        tauri::async_runtime::spawn_blocking(move || {
            runtime.block_on(native::dispatch(app, &window, &scope, request))
        })
        .await
        .map_err(|_| "syncSetup.prepareFailed")?
    }
    #[cfg(not(any(target_vendor = "apple", windows)))]
    {
        let _ = (webview, scope, request);
        Err("syncSetup.prepareFailed".into())
    }
}

#[cfg(any(target_vendor = "apple", windows))]
mod native;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn verification_and_replacement_are_distinct_requests() {
        assert!(
            serde_json::from_value::<Request>(
                json!({"action":"verifyCode", "email":"fixture@example.invalid", "code":"001234"})
            )
            .is_ok()
        );
        assert!(serde_json::from_value::<Request>(json!({"action":"confirmReplacement", "email":"fixture@example.invalid", "code":"001234"})).is_err());
        assert!(
            serde_json::from_value::<Request>(
                json!({"action":"resume", "email":"fixture@example.invalid", "retry":true})
            )
            .is_err()
        );
    }
}
