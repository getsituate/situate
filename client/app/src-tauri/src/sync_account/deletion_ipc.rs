use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Failure, Reason};

#[derive(Deserialize)]
#[cfg_attr(not(any(target_vendor = "apple", windows)), allow(dead_code))]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Action {
    Review { email: String },
    SendCode { flow: Uuid },
    VerifyCode { flow: Uuid, code: String },
    Confirm { flow: Uuid },
    Cancel { flow: Uuid },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(not(any(target_vendor = "apple", windows)), allow(dead_code))]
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
        #[cfg(any(target_vendor = "apple", windows))]
        #[serde(flatten)]
        names: super::records::labels::DisplayNames,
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
    scope: Option<String>,
    request: Action,
) -> Result<Reply, Failure> {
    #[cfg(any(target_vendor = "apple", windows))]
    {
        use std::sync::Arc;
        use tauri::Manager;
        let label = window.label();
        use crate::workspaces;
        let authorization = scope
            .as_deref()
            .map(|scope| workspaces::control_authorization_session(&app, label, scope))
            .transpose()
            .map_err(|_| Reason::Unavailable)?;
        let origin = native::Origin {
            window: label.to_owned(),
            generation: authorization
                .as_ref()
                .map(workspaces::AuthorizationSession::generation),
        };
        let allowed = || match &authorization {
            Some(session) => workspaces::authorize_sync_setup(&app, label, session).is_ok(),
            None => workspaces::is_sync_chooser(&app, label),
        };
        let service = app.state::<super::Service>();
        let client = service.client.as_deref().ok_or(Reason::Unavailable)?;
        let data = app
            .path()
            .app_local_data_dir()
            .map_err(|_| Reason::Storage)?;
        if !crate::sync_pilot::preference(&data, None).map_err(|_| Reason::Storage)? {
            return Err(Reason::Unavailable.into());
        }
        client
            .deletion
            .perform(
                client,
                &data,
                Arc::new(super::client::VAULT),
                origin,
                &allowed,
                request,
            )
            .await
            .map_err(Into::into)
    }
    #[cfg(not(any(target_vendor = "apple", windows)))]
    {
        let _ = (app, window, scope, request);
        Err(Reason::Unavailable.into())
    }
}

#[cfg(any(target_vendor = "apple", windows))]
mod native;
#[cfg(any(target_vendor = "apple", windows))]
pub(super) mod proof;
#[cfg(any(target_vendor = "apple", windows))]
pub(super) use native::Flow;
#[cfg(all(test, any(target_os = "macos", windows)))]
pub(super) use native::Origin;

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
