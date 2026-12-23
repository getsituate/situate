use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize)]
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
#[serde(rename_all = "camelCase")]
pub(crate) struct Selection {
    account: Uuid,
    device: Uuid,
    copy: Uuid,
}

#[derive(Deserialize)]
#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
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
    #[cfg(target_vendor = "apple")]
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
    #[cfg(target_vendor = "apple")]
    Access {
        unlocked: bool,
    },
    #[cfg(target_vendor = "apple")]
    ApprovalPending,
    #[cfg(target_vendor = "apple")]
    Opened,
}

#[tauri::command]
pub(crate) async fn sync_restore(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    request: Action,
) -> Result<Reply, String> {
    #[cfg(target_vendor = "apple")]
    {
        #[cfg(all(feature = "native-smoke", target_os = "macos"))]
        let observe =
            crate::native_smoke::sync::active() && matches!(&request, Action::Download { .. });
        let result = macos::restore(app, window.label().to_owned(), request).await;
        #[cfg(all(feature = "native-smoke", target_os = "macos"))]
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
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = (app, window);
        match request {
            Action::Availability => Ok(Reply::Availability { available: false }),
            _ => Err("syncRestore.unavailable".into()),
        }
    }
}

#[cfg(target_vendor = "apple")]
mod macos;
#[cfg(all(test, target_os = "macos"))]
pub(super) use macos::check_access;
#[cfg(all(test, target_os = "macos"))]
pub(super) use macos::finish_install;

#[cfg(target_vendor = "apple")]
impl Selection {
    pub(super) fn target(
        self,
        service: [u8; 32],
    ) -> Result<super::recovery::RecoveryTarget, &'static str> {
        macos::target(service, self)
    }
}
