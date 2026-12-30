use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize)]
#[cfg_attr(not(any(target_vendor = "apple", windows)), allow(dead_code))]
#[serde(rename_all = "camelCase")]
pub(crate) struct Selection {
    account: Uuid,
    device: Uuid,
    copy: Uuid,
}

#[derive(Deserialize)]
#[cfg_attr(not(any(target_vendor = "apple", windows)), allow(dead_code))]
#[serde(tag = "action", rename_all = "camelCase")]
pub(crate) enum Action {
    Availability,
    Catalog {
        email: String,
        after: Option<Uuid>,
        account: Option<Uuid>,
        device: Option<Uuid>,
    },
    Access {
        email: String,
        selected: Selection,
    },
    Unlock {
        email: String,
        selected: Selection,
        key: String,
    },
    Download {
        email: String,
        selected: Selection,
        parent: String,
        name: String,
        destination: String,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Reply {
    Availability {
        available: bool,
    },
    #[cfg(any(target_vendor = "apple", windows))]
    Catalog {
        account: Uuid,
        device: Uuid,
        copies: Vec<Uuid>,
        #[serde(rename = "approvingDevices")]
        approving_devices: std::collections::BTreeMap<Uuid, Vec<Uuid>>,
        #[serde(flatten)]
        names: super::records::labels::DisplayNames,
        next: Option<Uuid>,
    },
    #[cfg(any(target_vendor = "apple", windows))]
    Access {
        unlocked: bool,
    },
    #[cfg(any(target_vendor = "apple", windows))]
    ApprovalPending,
    #[cfg(any(target_vendor = "apple", windows))]
    Opened,
}

#[tauri::command]
pub(crate) async fn sync_restore(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    request: Action,
    progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<Reply, String> {
    #[cfg(any(target_vendor = "apple", windows))]
    {
        #[cfg(sync_smoke)]
        let observe =
            crate::native_smoke::sync::active() && matches!(&request, Action::Download { .. });
        let progress = progress.map(|id| id.channel_on(window.as_ref().clone()));
        let result = native::restore(app, window.label().to_owned(), request, progress).await;
        #[cfg(sync_smoke)]
        if observe {
            let outcome = match &result {
                Ok(_) => "opened",
                Err(error)
                    if error.len() < 80
                        && error.strip_prefix("syncRestore.").is_some_and(|code| {
                            code.bytes().all(|byte| byte.is_ascii_alphabetic())
                        }) =>
                {
                    error
                }
                Err(_) => "failed",
            };
            crate::native_smoke::progress(
                "main",
                "sync-download-result",
                serde_json::json!({"outcome": outcome}),
            );
        }
        result
    }
    #[cfg(not(any(target_vendor = "apple", windows)))]
    {
        let _ = (app, window, progress);
        match request {
            Action::Availability => Ok(Reply::Availability { available: false }),
            _ => Err("syncRestore.unavailable".into()),
        }
    }
}

#[cfg(any(target_vendor = "apple", windows))]
mod native;
#[cfg(all(test, any(target_os = "macos", windows)))]
pub(super) use native::{check_access, download_target, finish_install};

#[cfg(any(target_vendor = "apple", windows))]
impl Selection {
    pub(super) fn target(
        self,
        service: [u8; 32],
    ) -> Result<super::recovery::RecoveryTarget, &'static str> {
        native::target(service, self)
    }
}
