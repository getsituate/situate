use serde::{Deserialize, Serialize};

#[cfg(desktop)]
mod client;
#[cfg(desktop)]
pub(crate) mod local_http;

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Action {
    Availability,
    RequestCode {
        email: String,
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
    Availability { available: bool },
    CodeSent { challenge_id: String },
    CreationRequired,
    SignedIn,
    Session { has_saved_session: bool },
    SignedOutAll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Reason {
    Unavailable,
    InvalidInput,
    Busy,
    Rejected,
    SessionExpired,
    Conflict,
    Throttled,
    Timeout,
    RequestFailed,
    InvalidResponse,
    Storage,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Failure {
    message: &'static str,
    reason: Reason,
}

impl From<Reason> for Failure {
    fn from(reason: Reason) -> Self {
        Self {
            message: "native.unavailable",
            reason,
        }
    }
}

pub(crate) struct Service {
    #[cfg(desktop)]
    client: Option<std::sync::Arc<client::Client>>,
}

impl Service {
    pub(crate) fn capture() -> Self {
        Self {
            #[cfg(desktop)]
            client: local_http::LocalHttp::capture().map(|http| {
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
        let data = app
            .path()
            .app_local_data_dir()
            .map_err(|_| Reason::Storage)?;
        let runtime = tauri::async_runtime::handle();
        tauri::async_runtime::spawn_blocking(move || {
            runtime.block_on(client.execute(&data, &client::VAULT, request))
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
