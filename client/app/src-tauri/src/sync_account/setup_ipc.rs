use serde::{Deserialize, Serialize};
use uuid::Uuid;
#[cfg(any(target_vendor = "apple", windows))]
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Status,
    UseLocal(Previous),
    Prepare {
        email: String,
        attempt_id: Uuid,
    },
    StartUpload {
        email: String,
        attempt_id: Uuid,
        confirmation_id: Uuid,
    },
    ResumeUpload {
        email: String,
        attempt_id: Uuid,
    },
    Cancel {
        attempt_id: Uuid,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Reply {
    Status {
        status: Option<Status>,
        #[cfg(any(target_vendor = "apple", windows))]
        #[serde(skip_serializing_if = "Option::is_none")]
        transfer: Option<Transfer>,
        #[cfg(any(target_vendor = "apple", windows))]
        #[serde(skip_serializing_if = "Option::is_none")]
        previous: Option<Previous>,
    },
    #[cfg(any(target_vendor = "apple", windows))]
    Key {
        #[serde(serialize_with = "serialize_key")]
        key: Zeroizing<String>,
        #[serde(rename = "confirmationId")]
        confirmation_id: Uuid,
    },
    #[cfg(any(target_vendor = "apple", windows))]
    Resume,
    #[cfg(any(target_vendor = "apple", windows))]
    Published,
    #[cfg(any(target_vendor = "apple", windows))]
    Cancelled,
}

#[cfg(any(target_vendor = "apple", windows))]
fn serialize_key<S: serde::Serializer>(key: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(key)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Status {
    #[cfg(any(target_vendor = "apple", windows))]
    Local,
    #[cfg(any(target_vendor = "apple", windows))]
    Pending,
    #[cfg(any(target_vendor = "apple", windows))]
    Published,
    #[cfg(any(target_vendor = "apple", windows))]
    Linked,
    #[cfg(any(target_vendor = "apple", windows))]
    PreviousUnavailable,
    #[cfg(any(target_vendor = "apple", windows))]
    LocalAfterPrevious,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Previous {
    pub binding_id: Uuid,
    pub reason: PreviousReason,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder_check: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PreviousReason {
    ServiceChanged,
    FolderChanged,
    AccountChanged,
    AccessUnknown,
    AccountDeleted,
    SyncBlocked,
}

#[cfg(any(target_vendor = "apple", windows))]
#[derive(Clone, Copy, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub(crate) enum Transfer {
    WaitingForReplies,
    Working {
        progress: Option<Progress>,
    },
    Attention {
        progress: Option<Progress>,
        capacity: bool,
    },
}

#[cfg(any(target_vendor = "apple", windows))]
#[derive(Clone, Copy, Serialize)]
pub(crate) struct Progress {
    pub uploaded: u64,
    pub total: u64,
}

#[tauri::command]
pub(crate) async fn workspace_sync_setup<R: tauri::Runtime>(
    webview: tauri::Webview<R>,
    scope: String,
    request: Request,
) -> Result<Reply, String> {
    #[cfg(any(target_vendor = "apple", windows))]
    {
        use tauri::Manager;
        #[cfg(sync_smoke)]
        let first_upload = matches!(request, Request::StartUpload { .. });
        #[cfg(sync_smoke)]
        if first_upload {
            crate::native_smoke::sync::publication_trace("sync-start-upload-received");
        }
        let result = super::setup::product::dispatch(
            webview.app_handle().clone(),
            webview.window().label(),
            &scope,
            request,
        )
        .await;
        #[cfg(sync_smoke)]
        if first_upload {
            use crate::native_smoke::sync::publication_trace;
            publication_trace(match &result {
                Ok(Reply::Published) => "sync-start-upload-published",
                Ok(_) => "sync-start-upload-unexpected-reply",
                Err(error) => match error.as_str() {
                    "syncSetup.capacity" => "sync-start-upload-capacity",
                    "syncSetup.workspaceBusy" => "sync-start-upload-busy",
                    "syncSetup.otherAccount" => "sync-start-upload-other-account",
                    "syncSetup.unsupportedWorkspace" => "sync-start-upload-unsupported",
                    _ => "sync-start-upload-rejected",
                },
            });
        }
        result
    }
    #[cfg(not(any(target_vendor = "apple", windows)))]
    {
        let _ = (webview, scope);
        match request {
            Request::Status => Ok(Reply::Status { status: None }),
            Request::UseLocal(previous) => {
                let _ = previous;
                Err("syncSetup.useLocalFailed".into())
            }
            Request::Prepare { email, attempt_id }
            | Request::ResumeUpload { email, attempt_id } => {
                let _ = (email, attempt_id);
                Err("syncSetup.prepareFailed".into())
            }
            Request::StartUpload {
                email,
                attempt_id,
                confirmation_id,
            } => {
                let _ = (email, attempt_id, confirmation_id);
                Err("syncSetup.prepareFailed".into())
            }
            Request::Cancel { attempt_id } => {
                let _ = attempt_id;
                Err("syncSetup.prepareFailed".into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn setup_ipc_fails_closed_without_a_native_service_or_key_confirmation() {
        #[allow(unused_mut)]
        let mut builder = tauri::test::mock_builder();
        #[cfg(any(target_vendor = "apple", windows))]
        {
            builder = builder.manage(crate::sync_account::Service { client: None });
        }
        let app = builder
            .invoke_handler(tauri::generate_handler![workspace_sync_setup])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let window = tauri::WebviewWindowBuilder::new(&app, "setup-test", Default::default())
            .build()
            .unwrap();
        let invoke = |request| {
            tauri::test::get_ipc_response(
                &window,
                tauri::webview::InvokeRequest {
                    cmd: "workspace_sync_setup".into(),
                    callback: tauri::ipc::CallbackFn(0),
                    error: tauri::ipc::CallbackFn(1),
                    url: window.url().unwrap(),
                    body: tauri::ipc::InvokeBody::Json(
                        json!({ "scope": "synthetic", "request": request }),
                    ),
                    headers: Default::default(),
                    invoke_key: tauri::test::INVOKE_KEY.into(),
                },
            )
        };
        let status: Value = invoke(json!({ "action": "status" }))
            .unwrap()
            .deserialize()
            .unwrap();
        assert_eq!(status, json!({ "kind": "status", "status": null }));
        let attempt = Uuid::new_v4();
        assert_eq!(
            invoke(
                json!({ "action": "useLocal", "bindingId": attempt, "reason": "serviceChanged" })
            )
            .err()
            .unwrap(),
            json!("syncSetup.useLocalFailed")
        );
        let no_reason = invoke(json!({ "action": "useLocal", "bindingId": attempt }));
        assert!(
            no_reason
                .err()
                .unwrap()
                .as_str()
                .unwrap()
                .contains("reason")
        );
        let generic =
            invoke(json!({ "action": "useLocal", "bindingId": attempt, "reason": "unavailable" }));
        assert!(
            generic
                .err()
                .unwrap()
                .as_str()
                .unwrap()
                .contains("unavailable")
        );
        let no_ticket = invoke(json!({ "action": "useLocal", "reason": "serviceChanged" }));
        assert!(
            no_ticket
                .err()
                .unwrap()
                .as_str()
                .unwrap()
                .contains("bindingId")
        );
        let prepared = invoke(
            json!({ "action": "prepare", "email": "tester@example.test", "attemptId": attempt }),
        );
        assert_eq!(prepared.err().unwrap(), json!("syncSetup.prepareFailed"));
        let unconfirmed = invoke(
            json!({ "action": "startUpload", "email": "tester@example.test", "attemptId": attempt }),
        );
        assert!(
            unconfirmed
                .err()
                .unwrap()
                .as_str()
                .unwrap()
                .contains("confirmationId")
        );
    }
}
