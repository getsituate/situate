mod session;
#[cfg(test)]
mod tests;
mod wire;

use super::{Access, MailAuth};
use serde::Deserialize;
use serde_json::{Value, json};
use session::Session;
use std::{
    num::{NonZeroU16, NonZeroU32},
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Duration,
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::Instant,
};
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_util::sync::{CancellationToken, DropGuard};
use uuid::Uuid;

const FAILED: &str = "native.plugins.pop3Failed";
const AUTH: &str = "native.plugins.pop3AuthFailed";
const REJECTED: &str = "native.plugins.pop3Rejected";
pub(super) const UNCERTAIN: &str = "native.plugins.pop3Uncertain";
const LIMIT: &str = "native.plugins.networkLimit";
const TLS: &str = "native.plugins.tlsFailed";
const IDLE: Duration = Duration::from_secs(60);
type Result<T> = std::result::Result<T, String>;

async fn bounded<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(IDLE, work)
        .await
        .map_err(|_| "native.plugins.protocolTimeout")?
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Security {
    Tls,
    StartTls,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Connection {
    host: String,
    port: NonZeroU16,
    security: Security,
    username: String,
    credential: String,
    #[serde(default)]
    auth: MailAuth,
}

impl Connection {
    async fn connect(&self, access: &Access<'_>) -> Result<Session> {
        let name = ServerName::try_from(self.host.clone()).map_err(|_| TLS)?;
        if self.username.is_empty()
            || self.username.len() > 1024
            || self.username.contains(char::is_control)
            || crate::plugin_host::identifier(&self.credential).is_err()
        {
            return Err(FAILED.into());
        }
        let secret = || {
            self.auth.secret(
                access,
                &self.credential,
                "pop3",
                &self.host,
                self.port.get(),
                match self.security {
                    Security::Tls => "tls",
                    Security::StartTls => "starttls",
                },
            )
        };
        if let Some(responses) = access.responses {
            let response = responses
                .get("pop3.connect")
                .ok_or("native.plugins.testNetworkBlocked")?;
            if response.status != 200 {
                return Err(FAILED.into());
            }
            if matches!(self.auth, MailAuth::Oauth) {
                bounded(secret()).await?;
            }
            return Ok(Session::fixture(response.body.as_bytes().to_vec()));
        }
        let secret = bounded(secret()).await?;
        bounded(wire::connect(self, name, &secret)).await
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    content = "input",
    rename_all = "camelCase",
    deny_unknown_fields
)]
enum Request {
    Connect {
        connection: Connection,
    },
    Capabilities {
        id: Uuid,
    },
    Stat {
        id: Uuid,
    },
    List {
        id: Uuid,
        message: Option<NonZeroU32>,
    },
    Uidl {
        id: Uuid,
        message: Option<NonZeroU32>,
    },
    Top {
        id: Uuid,
        message: NonZeroU32,
        lines: u32,
    },
    Retr {
        id: Uuid,
        message: NonZeroU32,
    },
    Dele {
        id: Uuid,
        message: NonZeroU32,
    },
    Rset {
        id: Uuid,
    },
    Noop {
        id: Uuid,
    },
    Extension {
        id: Uuid,
        name: String,
        args: Vec<String>,
        multiline: bool,
    },
    Next {
        id: Uuid,
    },
    Quit {
        id: Uuid,
    },
    Disconnect {
        id: Uuid,
    },
}

struct Active {
    id: Uuid,
    check: bool,
    session: Session,
    _permit: OwnedSemaphorePermit,
}

struct Parked {
    active: Active,
    expires: Instant,
    _timer: DropGuard,
}

pub(super) struct State {
    pub(super) session_idle: Duration,
    entries: Arc<Mutex<Vec<Parked>>>,
    slots: Arc<Semaphore>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            session_idle: IDLE,
            entries: Arc::default(),
            slots: Arc::new(Semaphore::new(2)),
        }
    }
}

impl State {
    pub(super) fn stop(&self) {
        self.slots.close();
        if let Ok(mut entries) = self.entries.lock() {
            entries.clear();
        }
    }

    fn park(&self, active: Active) -> Result<()> {
        let mut entries = self.entries.lock().map_err(|_| FAILED)?;
        if self.slots.is_closed() {
            return Err(super::CANCELLED.into());
        }
        let expires = Instant::now() + self.session_idle;
        let timer = CancellationToken::new();
        entries.push(Parked {
            active,
            expires,
            _timer: timer.clone().drop_guard(),
        });
        let pool = Arc::downgrade(&self.entries);
        tokio::spawn(async move {
            tokio::select! {
                _ = timer.cancelled() => (),
                _ = tokio::time::sleep_until(expires) => {
                    if let Some(pool) = pool.upgrade() && let Ok(mut entries) = pool.lock() {
                        entries.retain(|entry| entry.expires > Instant::now());
                    }
                }
            }
        });
        Ok(())
    }

    fn take(&self, id: Uuid, check: bool) -> Result<Option<Active>> {
        let mut entries = self.entries.lock().map_err(|_| FAILED)?;
        entries.retain(|entry| entry.expires > Instant::now());
        let index = entries
            .iter()
            .position(|entry| entry.active.id == id && entry.active.check == check);
        Ok(index.map(|i| entries.swap_remove(i).active))
    }

    pub(super) async fn execute(&self, request: Value, access: &Access<'_>) -> Result<Value> {
        let request: Request = serde_json::from_value(request).map_err(|_| FAILED)?;
        let check = access.responses.is_some();
        let Request::Connect { connection } = request else {
            return self.command(request, check, &access.pop3_writing).await;
        };
        self.entries
            .lock()
            .map_err(|_| FAILED)?
            .retain(|entry| entry.expires > Instant::now());
        let permit = self.slots.clone().try_acquire_owned().map_err(|_| LIMIT)?;
        let session = connection.connect(access).await?;
        let id = Uuid::new_v4();
        self.park(Active {
            id,
            check,
            session,
            _permit: permit,
        })?;
        Ok(json!({"id":id}))
    }

    async fn command(&self, request: Request, check: bool, writing: &AtomicBool) -> Result<Value> {
        let id = match &request {
            Request::Connect { .. } => return Err(FAILED.into()),
            Request::Disconnect { id } => {
                self.take(*id, check)?;
                return Ok(Value::Null);
            }
            Request::Stat { id }
            | Request::Capabilities { id }
            | Request::List { id, .. }
            | Request::Uidl { id, .. }
            | Request::Top { id, .. }
            | Request::Retr { id, .. }
            | Request::Dele { id, .. }
            | Request::Rset { id }
            | Request::Noop { id }
            | Request::Extension { id, .. }
            | Request::Next { id }
            | Request::Quit { id } => *id,
        };
        // Cancellation drops the owned socket without sending QUIT.
        let mut active = self.take(id, check)?.ok_or(FAILED)?;
        let quit = matches!(request, Request::Quit { .. });
        let result = bounded(active.session.run(request, writing)).await;
        if writing.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(UNCERTAIN.into());
        }
        if !quit && (result.is_ok() || result.as_ref().is_err_and(|e| e == REJECTED)) {
            self.park(active)?;
        }
        result
    }
}
