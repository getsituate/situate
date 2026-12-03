use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(crate) mod chooser_management_ipc;
#[cfg(desktop)]
mod client;
pub(crate) mod deletion_ipc;
#[cfg(desktop)]
#[cfg_attr(not(target_os = "macos"), expect(dead_code))]
mod download;
#[cfg(desktop)]
pub(crate) mod local_http;
#[cfg(desktop)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) mod management;
pub(crate) mod management_ipc;
#[cfg(desktop)]
#[expect(dead_code, reason = "Native pairing has no workspace IPC caller yet.")]
pub(crate) mod pairing;
pub(crate) mod pairing_ipc;
#[cfg(desktop)]
mod portable;
#[cfg(target_os = "macos")]
mod recipient_keys;
#[cfg(target_os = "macos")]
pub(crate) mod reconnect_ipc;
#[cfg(desktop)]
#[cfg_attr(not(target_os = "macos"), expect(dead_code))]
mod reconstruct;
#[cfg(desktop)]
pub(crate) mod records;
#[cfg(desktop)]
#[expect(
    dead_code,
    reason = "Recovery admission has no workspace activation caller yet."
)]
pub(crate) mod recovery;
#[cfg(desktop)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod replacement;
pub(crate) mod replacement_ipc;
#[cfg(desktop)]
pub(crate) mod reservation;
#[cfg(desktop)]
#[allow(
    dead_code,
    reason = "Native restart has no workspace replacement caller yet."
)]
pub(crate) mod restart;
pub(crate) mod restart_ipc;
pub(crate) mod restore_ipc;
#[cfg(desktop)]
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
pub(crate) mod setup;
pub(crate) mod setup_ipc;
#[cfg(desktop)]
#[expect(
    dead_code,
    reason = "Ordinary publication is not connected to workspace activation yet."
)]
pub(crate) mod upload;

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Action {
    Availability,
    Cancel {
        attempt_id: Uuid,
    },
    RequestCode {
        email: String,
        attempt_id: Uuid,
    },
    VerifyCode {
        email: String,
        challenge_id: String,
        code: String,
    },
    ConfirmCreation {
        email: String,
        challenge_id: String,
    },
    Session {
        email: String,
    },
    SignOutAll {
        email: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Reply {
    Availability {
        available: bool,
    },
    CodeSent {
        challenge_id: String,
    },
    CreationRequired,
    SignedIn,
    Session {
        has_saved_session: bool,
    },
    Cancelled,
    SignedOutAll {
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        credential_cleanup_pending: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Reason {
    Unavailable,
    InvalidInput,
    Busy,
    Rejected,
    Cancelled,
    Expired,
    SessionExpired,
    #[cfg(target_os = "macos")]
    DeletionUnconfirmed,
    Conflict,
    Throttled,
    Timeout,
    RequestFailed,
    InvalidResponse,
    Storage,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Failure {
    message: &'static str,
    reason: Reason,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    credential_cleanup_pending: bool,
}

impl From<Reason> for Failure {
    fn from(reason: Reason) -> Self {
        Self {
            message: "native.unavailable",
            reason,
            credential_cleanup_pending: false,
        }
    }
}

pub(crate) struct Service {
    #[cfg(desktop)]
    client: Option<std::sync::Arc<client::Client>>,
}

impl Service {
    pub(crate) fn capture() -> Self {
        #[cfg(desktop)]
        return Self::from_local_http(local_http::LocalHttp::capture());
        #[cfg(not(desktop))]
        Self {}
    }

    #[cfg(desktop)]
    pub(crate) fn from_local_http(http: Option<local_http::LocalHttp>) -> Self {
        Self {
            client: http.map(|http| {
                std::sync::Arc::new(client::Client::new(
                    http,
                    env!("CARGO_MANIFEST_DIR").as_bytes(),
                ))
            }),
        }
    }

    #[cfg(desktop)]
    pub(crate) fn local_http(&self) -> Option<&local_http::LocalHttp> {
        self.client.as_ref().map(|client| &client.http)
    }

    /// Each exchange checks the current saved session and holds the account lock through its reply.
    #[cfg(desktop)]
    #[cfg(target_os = "macos")]
    pub(crate) fn records(
        &self,
        data: &std::path::Path,
        email: &str,
    ) -> Result<records::Records<'_>, Failure> {
        let client = self.client.as_deref().ok_or(Reason::Unavailable)?;
        client
            .records(data, std::sync::Arc::new(client::VAULT), email)
            .map_err(Into::into)
    }
}

#[tauri::command]
pub(crate) async fn sync_account(app: tauri::AppHandle, request: Action) -> Result<Reply, Failure> {
    #[cfg(desktop)]
    {
        use tauri::Manager;
        let service = app.state::<Service>();
        if matches!(request, Action::Availability) {
            return Ok(Reply::Availability {
                available: service.local_http().is_some(),
            });
        }
        let client = service.client.clone().ok_or(Reason::Unavailable)?;
        let request = match client.prepare(request).await {
            client::Prepared::Complete(reply) => return Ok(reply),
            request => request,
        };
        let data = app
            .path()
            .app_local_data_dir()
            .map_err(|_| Reason::Storage)?;
        let runtime = tauri::async_runtime::handle();
        tauri::async_runtime::spawn_blocking(move || {
            runtime.block_on(client.perform(&data, &client::VAULT, request))
        })
        .await
        .map_err(|_| Failure::from(Reason::RequestFailed))?
    }
    #[cfg(not(desktop))]
    {
        let _ = app;
        if matches!(request, Action::Availability) {
            Ok(Reply::Availability { available: false })
        } else {
            Err(Reason::Unavailable.into())
        }
    }
}
