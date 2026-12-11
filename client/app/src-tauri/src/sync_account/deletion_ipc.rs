use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Failure, Reason};

#[derive(Deserialize)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Action {
    Review { email: String },
    SendCode { flow: Uuid },
    VerifyCode { flow: Uuid, code: String },
    Confirm { flow: Uuid },
    Cancel { flow: Uuid },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Reply {
    Review {
        flow: Uuid,
        account: Uuid,
        device: Uuid,
        copies: Vec<Uuid>,
    },
    CodeSent,
    Verified,
    Deleted {
        credential_cleanup_pending: bool,
    },
    Cancelled,
}

#[tauri::command]
pub(crate) async fn sync_account_deletion(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    request: Action,
) -> Result<Reply, Failure> {
    #[cfg(target_os = "macos")]
    {
        use std::sync::Arc;
        use tauri::Manager;
        let label = window.label();
        let allowed = || crate::workspaces::is_sync_chooser(&app, label);
        let service = app.state::<super::Service>();
        let client = service.client.as_deref().ok_or(Reason::Unavailable)?;
        let data = app
            .path()
            .app_local_data_dir()
            .map_err(|_| Reason::Storage)?;
        client
            .deletion
            .perform(
                client,
                &data,
                Arc::new(super::client::VAULT),
                label,
                &allowed,
                request,
            )
            .await
            .map_err(Into::into)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, window, request);
        Err(Reason::Unavailable.into())
    }
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(super) mod proof;
#[cfg(target_os = "macos")]
pub(super) use macos::Flow;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json};

    #[test]
    fn account_deletion_ipc_does_not_accept_a_confirmation_target_or_proof() {
        let flow = Uuid::new_v4();
        assert!(
            matches!(from_value::<Action>(json!({"action": "confirm", "flow": flow})),
            Ok(Action::Confirm { flow: selected }) if selected == flow)
        );
        for (field, value) in [
            ("accountId", json!(Uuid::new_v4())),
            ("challengeId", json!("0".repeat(64))),
            ("email", json!("other@example.test")),
        ] {
            assert!(
                from_value::<Action>(json!({"action": "confirm", "flow": flow, (field): value}))
                    .is_err()
            );
        }
    }
}
