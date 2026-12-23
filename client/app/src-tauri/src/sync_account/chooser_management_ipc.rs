use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::management_ipc as management;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Owner {
    account: Uuid,
    device: Uuid,
}

#[derive(Deserialize)]
#[cfg_attr(not(any(target_vendor = "apple", windows)), allow(dead_code))]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Catalog {
        email: String,
        after: Option<Uuid>,
        owner: Option<Owner>,
    },
    Manage {
        owner: Owner,
        copy_id: Uuid,
        request: management::Request,
    },
    CheckDeletion {
        email: String,
        owner: Owner,
    },
    AcknowledgeDeletion {
        email: String,
        owner: Owner,
        operation_id: [u8; 32],
    },
}

#[cfg(any(target_vendor = "apple", windows))]
#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum CatalogReply {
    Catalog {
        owner: Owner,
        copies: Vec<Uuid>,
        #[serde(flatten)]
        names: super::records::labels::DisplayNames,
        next: Option<Uuid>,
    },
    NoPendingDeletion,
    Deletion {
        copy_id: Uuid,
        outcome: management::Reply,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Reply {
    #[cfg(any(target_vendor = "apple", windows))]
    Account(CatalogReply),
    #[cfg(any(target_vendor = "apple", windows))]
    Management(management::Reply),
}

#[tauri::command]
pub(crate) async fn sync_chooser_management(
    webview: tauri::Webview,
    request: Request,
) -> Result<Reply, management::Failure> {
    #[cfg(any(target_vendor = "apple", windows))]
    {
        use tauri::Manager;
        let app = webview.app_handle().clone();
        let window = webview.window().label().to_owned();
        let runtime = tauri::async_runtime::handle();
        tauri::async_runtime::spawn_blocking(move || {
            runtime.block_on(native::dispatch(app, &window, request))
        })
        .await
        .map_err(|_| management::Failure::Storage)?
    }
    #[cfg(not(any(target_vendor = "apple", windows)))]
    {
        let _ = (webview, request);
        Err(management::Failure::Unavailable)
    }
}

#[cfg(any(target_vendor = "apple", windows))]
mod native;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chooser_requires_explicit_opaque_selection_and_no_path_or_key() {
        let owner = json!({"account": Uuid::new_v4(), "device": Uuid::new_v4()});
        let request = json!({"action":"lookup", "email":"fixture@example.test"});
        let copy = Uuid::new_v4();
        for invalid in [
            json!({"action":"manage", "owner":owner, "request":request}),
            json!({"action":"manage", "owner":owner, "copyId":copy, "path":"/fixture", "request":request}),
            json!({"action":"manage", "owner":owner, "copyId":copy, "key":"synthetic", "request":request}),
            json!({"action":"checkDeletion", "owner":owner, "copyId":copy, "email":"fixture@example.test"}),
        ] {
            assert!(serde_json::from_value::<Request>(invalid).is_err());
        }
        assert!(
            serde_json::from_value::<Request>(
                json!({"action":"manage", "owner":owner, "copyId":copy, "request":request})
            )
            .is_ok()
        );
    }
}
