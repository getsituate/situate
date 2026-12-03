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
        next: Option<Uuid>,
    },
    #[cfg(target_os = "macos")]
    Access {
        unlocked: bool,
    },
    #[cfg(target_os = "macos")]
    Opened,
    #[cfg(target_os = "macos")]
    Retired,
}

#[tauri::command]
pub(crate) async fn sync_restore(app: tauri::AppHandle, request: Action) -> Result<Reply, String> {
    #[cfg(target_os = "macos")]
    return macos::restore(app, request).await;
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

#[cfg(target_os = "macos")]
impl Selection {
    pub(super) fn target(
        self,
        service: [u8; 32],
    ) -> Result<super::recovery::RecoveryTarget, &'static str> {
        macos::target(service, self)
    }
}
