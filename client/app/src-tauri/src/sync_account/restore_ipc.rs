use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[serde(rename_all = "camelCase")]
pub(crate) struct Selection {
    account: Uuid,
    device: Uuid,
    copy: Uuid,
}

#[derive(Deserialize)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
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
    OpenExisting {
        email: String,
        selected: Selection,
        binding: Uuid,
    },
    Retire {
        email: String,
        selected: Selection,
    },
    Download {
        email: String,
        selected: Selection,
        parent: String,
        name: String,
        destination: String,
        #[serde(rename = "separateFrom")]
        separate_from: Option<Uuid>,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Reply {
    Availability {
        available: bool,
    },
    #[cfg(target_os = "macos")]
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
    #[cfg(target_os = "macos")]
    Access {
        unlocked: bool,
    },
    #[cfg(target_os = "macos")]
    Existing {
        binding: Uuid,
        folder: String,
    },
    #[cfg(target_os = "macos")]
    ApprovalPending,
    #[cfg(target_os = "macos")]
    Opened,
    #[cfg(target_os = "macos")]
    Retired,
}

#[tauri::command]
pub(crate) async fn sync_restore(app: tauri::AppHandle, request: Action) -> Result<Reply, String> {
    #[cfg(target_os = "macos")]
    {
        #[cfg(feature = "native-smoke")]
        let observe =
            crate::native_smoke::sync::active() && matches!(&request, Action::Download { .. });
        let result = macos::restore(app, request).await;
        #[cfg(feature = "native-smoke")]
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
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        match request {
            Action::Availability => Ok(Reply::Availability { available: false }),
            _ => Err("syncRestore.unavailable".into()),
        }
    }
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(test, target_os = "macos"))]
pub(super) use macos::check_access;
#[cfg(all(test, target_os = "macos"))]
pub(super) use macos::finish_install;

#[cfg(target_os = "macos")]
impl Selection {
    pub(super) fn target(
        self,
        service: [u8; 32],
    ) -> Result<super::recovery::RecoveryTarget, &'static str> {
        macos::target(service, self)
    }
}
