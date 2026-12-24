use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[cfg(all(windows, hosted_sync))]
compile_error!("Hosted sync on Windows requires native release qualification on x64 and ARM64.");

pub(crate) mod chooser_management_ipc;
#[cfg(any(desktop, target_os = "ios"))]
mod client;
pub(crate) mod deletion_ipc;
#[cfg(any(desktop, target_os = "ios"))]
#[cfg_attr(not(any(target_vendor = "apple", windows)), expect(dead_code))]
mod download;
#[cfg(any(desktop, target_os = "ios"))]
pub(crate) mod local_http;
#[cfg(any(desktop, target_os = "ios"))]
#[cfg_attr(not(any(target_vendor = "apple", windows)), allow(dead_code))]
pub(crate) mod management;
pub(crate) mod management_ipc;
#[cfg(any(desktop, target_os = "ios"))]
#[expect(dead_code, reason = "Native pairing has no workspace IPC caller yet.")]
pub(crate) mod pairing;
pub(crate) mod pairing_ipc;
#[cfg(any(desktop, target_os = "ios"))]
mod portable;
#[cfg(any(target_vendor = "apple", windows))]
mod recipient_keys;
#[cfg(any(target_vendor = "apple", windows))]
pub(crate) mod reconnect_ipc;
#[cfg(any(desktop, target_os = "ios"))]
#[cfg_attr(not(any(target_vendor = "apple", windows)), expect(dead_code))]
mod reconstruct;
#[cfg(any(desktop, target_os = "ios"))]
pub(crate) mod records;
#[cfg(any(desktop, target_os = "ios"))]
#[expect(
    dead_code,
    reason = "Recovery admission has no workspace activation caller yet."
)]
pub(crate) mod recovery;
#[cfg(any(desktop, target_os = "ios"))]
#[cfg_attr(not(any(target_vendor = "apple", windows)), allow(dead_code))]
mod replacement;
pub(crate) mod replacement_ipc;
#[cfg(any(desktop, target_os = "ios"))]
pub(crate) mod reservation;
#[cfg(any(desktop, target_os = "ios"))]
#[allow(
    dead_code,
    reason = "Native restart has no workspace replacement caller yet."
)]
pub(crate) mod restart;
pub(crate) mod restart_ipc;
pub(crate) mod restore_ipc;
#[cfg(any(desktop, target_os = "ios"))]
#[cfg_attr(not(any(test, target_vendor = "apple", windows)), allow(dead_code))]
pub(crate) mod setup;
pub(crate) mod setup_ipc;
#[cfg(any(desktop, target_os = "ios"))]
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
    SavedAccounts {
        scope: Option<String>,
    },
    SignOut {
        email: String,
    },
    ListSessions {
        email: String,
    },
    SignOutSession {
        email: String,
        #[serde(deserialize_with = "session_id")]
        caller_session_id: Uuid,
        #[serde(deserialize_with = "session_id")]
        session_id: Uuid,
    },
    SignOutAll {
        email: String,
    },
}

fn session_id<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Uuid, D::Error> {
    let text = String::deserialize(input)?;
    Uuid::parse_str(&text)
        .ok()
        .filter(|id| {
            id.get_version_num() == 4
                && id.get_variant() == uuid::Variant::RFC4122
                && id.hyphenated().to_string() == text
        })
        .ok_or_else(|| serde::de::Error::custom("invalid session ID"))
}

// A session must include the hostname field, even when its value is null.
#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
struct SessionHostname(Option<String>);

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AccountSession {
    #[serde(deserialize_with = "session_id")]
    session_id: Uuid,
    hostname: SessionHostname,
    current: bool,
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
    SavedAccounts {
        emails: Vec<String>,
    },
    Cancelled,
    SignedOut,
    Sessions {
        sessions: Vec<AccountSession>,
    },
    SessionEnded,
    SessionChanged,
    SignedOutAll {
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        credential_cleanup_pending: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "reason",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Reason {
    Unavailable,
    #[cfg(any(desktop, target_os = "ios"))]
    NotConfigured,
    InvalidInput,
    Busy,
    Rejected,
    Cancelled,
    Expired,
    SessionExpired,
    #[cfg(any(target_vendor = "apple", windows))]
    DeletionUnconfirmed,
    Conflict,
    Throttled {
        #[serde(skip_serializing_if = "Option::is_none")]
        retry_after_seconds: Option<u16>,
    },
    Timeout,
    RequestFailed,
    InvalidResponse,
    Storage,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Failure {
    message: &'static str,
    #[serde(flatten)]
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

// Release build paths change between versions. Test checkouts must keep separate Keychain entries.
#[cfg(any(desktop, target_os = "ios"))]
const CREDENTIAL_SCOPE: &[u8] = if cfg!(hosted_sync) {
    b"com.getsituate.app.sync.v1"
} else {
    env!("CARGO_MANIFEST_DIR").as_bytes()
};

// iOS can relocate the sandbox across upgrades. The Keychain access group is app-specific.
#[cfg(any(target_vendor = "apple", windows))]
fn credential_directory(data: &std::path::Path) -> &[u8] {
    if cfg!(target_os = "ios") {
        b"ios-app-data"
    } else {
        data.as_os_str().as_encoded_bytes()
    }
}

pub(crate) struct Service {
    #[cfg(any(desktop, target_os = "ios"))]
    client: Option<std::sync::Arc<client::Client>>,
}

impl Service {
    pub(crate) fn capture() -> Self {
        #[cfg(any(desktop, target_os = "ios"))]
        return Self::from_local_http(if crate::sync_pilot::available() {
            local_http::LocalHttp::capture()
        } else {
            None
        });
        #[cfg(not(any(desktop, target_os = "ios")))]
        Self {}
    }

    #[cfg(any(desktop, target_os = "ios"))]
    pub(crate) fn from_local_http(http: Option<local_http::LocalHttp>) -> Self {
        Self {
            client: http
                .map(|http| std::sync::Arc::new(client::Client::new(http, CREDENTIAL_SCOPE))),
        }
    }

    #[cfg(any(desktop, target_os = "ios"))]
    pub(crate) fn local_http(&self) -> Option<&local_http::LocalHttp> {
        self.client.as_ref().map(|client| &client.http)
    }

    #[cfg(sync_smoke)]
    pub(crate) fn hold_account_for_smoke(
        &self,
        data: &std::path::Path,
        hide_email: Option<&str>,
    ) -> Result<Option<std::fs::File>, Failure> {
        if !crate::native_smoke::sync::active() {
            return Err(Reason::Unavailable.into());
        }
        let client = self.client.as_deref().ok_or(Reason::Unavailable)?;
        Ok(client.hold_account_for_smoke(data, hide_email)?)
    }

    /// Each exchange checks the current saved session and holds the account lock through its reply.
    #[cfg(any(desktop, target_os = "ios"))]
    #[cfg(any(target_vendor = "apple", windows))]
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

#[cfg(any(desktop, target_os = "ios"))]
pub(crate) fn resume_sign_outs(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(client) = app.state::<Service>().client.clone()
        && let Ok(data) = app.path().app_local_data_dir()
    {
        tauri::async_runtime::spawn(client.resume_sign_outs(data));
    }
}

#[cfg(any(desktop, target_os = "ios"))]
fn saved_accounts(
    app: &tauri::AppHandle,
    window: &str,
    client: &client::Client,
    data: &std::path::Path,
    scope: Option<&str>,
) -> Result<Reply, Failure> {
    if !crate::sync_pilot::preference(data, None).map_err(|_| Reason::Storage)? {
        return Err(Reason::Unavailable.into());
    }
    let locator = match scope {
        None => None,
        Some(scope) => match workspace_account_locator(app, window, client, data, scope)? {
            Some(locator) => Some(locator),
            None => return Ok(Reply::SavedAccounts { emails: vec![] }),
        },
    };
    let emails = client.saved_accounts(data, &client::VAULT, locator)?;
    Ok(Reply::SavedAccounts { emails })
}

#[cfg(any(desktop, target_os = "ios"))]
fn workspace_account_locator(
    app: &tauri::AppHandle,
    window: &str,
    client: &client::Client,
    data: &std::path::Path,
    scope: &str,
) -> Result<Option<[u8; 32]>, Reason> {
    #[cfg(any(target_vendor = "apple", windows))]
    {
        use crate::workspaces;
        use setup::{binding::OpenLinkedBinding, exchange::runtime::saved_account_locator};
        use std::io::ErrorKind;

        let authorization = workspaces::authorization_session(app, window, scope)
            .map_err(|_| Reason::Unavailable)?;
        let linked =
            workspaces::with_authorization_session(app, window, &authorization, |location| {
                authorization.check_sync_capture_open()?;
                if !location.supports_sync() {
                    return Ok(Err(ErrorKind::NotFound.into()));
                }
                Ok(OpenLinkedBinding::load(
                    data,
                    &location.id,
                    &location
                        .sync_root()
                        .map_err(|_| "native.workspace.folder.accessFailed")?,
                    client.http.service_namespace(),
                ))
            })
            .map_err(|_| Reason::Unavailable)?;
        match linked {
            Ok(binding) => saved_account_locator(binding.data(), binding.scope(), binding.actor()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) if error.kind() == ErrorKind::WouldBlock => Err(Reason::Busy),
            Err(_) => Err(Reason::Storage),
        }
    }
    #[cfg(not(any(target_vendor = "apple", windows)))]
    {
        let _ = (app, window, client, data, scope);
        Ok(None)
    }
}

#[tauri::command]
pub(crate) async fn sync_account(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    request: Action,
) -> Result<Reply, Failure> {
    #[cfg(any(desktop, target_os = "ios"))]
    {
        use tauri::Manager;
        let service = app.state::<Service>();
        if matches!(request, Action::Availability) {
            return Ok(Reply::Availability {
                available: service.local_http().is_some(),
            });
        }
        let Some(client) = service.client.clone() else {
            return match request {
                Action::Cancel { .. } => Ok(Reply::Cancelled),
                _ => Err(Reason::NotConfigured.into()),
            };
        };
        if let Action::SavedAccounts { scope } = request {
            let data = app
                .path()
                .app_local_data_dir()
                .map_err(|_| Reason::Storage)?;
            let window = window.label().to_owned();
            return tauri::async_runtime::spawn_blocking(move || {
                saved_accounts(&app, &window, &client, &data, scope.as_deref())
            })
            .await
            .map_err(|_| Failure::from(Reason::RequestFailed))?;
        }
        if !matches!(request, Action::Cancel { .. }) {
            let data = app
                .path()
                .app_local_data_dir()
                .map_err(|_| Reason::Storage)?;
            if !crate::sync_pilot::preference(&data, None).map_err(|_| Reason::Storage)? {
                return Err(Reason::Unavailable.into());
            }
        }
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
    #[cfg(not(any(desktop, target_os = "ios")))]
    {
        let _ = (app, window);
        if matches!(request, Action::Availability) {
            Ok(Reply::Availability { available: false })
        } else {
            Err(Reason::Unavailable.into())
        }
    }
}
