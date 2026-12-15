use base64::{Engine, engine::general_purpose::STANDARD};
use lettre::Address;
use serde::Deserialize;
use serde_json::Value;
use smtp::session::Session;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use uuid::Uuid;

mod mime;
mod smtp;
#[cfg(test)]
mod tests;

const INVALID: &str = "ipc_invalid_arguments";
const MALFORMED: &str = "native.plugins.mimeInvalid";
const LIMIT: &str = "native.plugins.networkLimit";
pub(super) const SLOTS: usize = 4;
const MAX_BYTES: usize = 1024 * 1024;
const MAX_RECIPIENTS: usize = 100;

struct Connected {
    session: Session,
    progress: watch::Sender<()>,
    _permit: OwnedSemaphorePermit,
}

pub(super) struct State {
    pub(super) session_idle: std::time::Duration,
    sessions: Arc<Mutex<HashMap<Uuid, Connected>>>,
    connections: Arc<Semaphore>,
    pub(super) source: super::SourceActivity,
    streams: Arc<Mutex<HashMap<Uuid, smtp::Spool>>>,
    slots: Arc<Semaphore>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            session_idle: smtp::IDLE,
            source: super::SourceActivity::default(),
            streams: Arc::default(),
            sessions: Arc::default(),
            connections: Arc::new(Semaphore::new(SLOTS)),
            slots: Arc::new(Semaphore::new(SLOTS)),
        }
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
    ComposeHeaders(mime::Draft),
    Parse {
        #[serde(rename = "rawBase64")]
        raw_base64: String,
    },
    OpenSendStream(smtp::Settings),
    Connect(smtp::Settings),
    OpenSessionStream {
        id: Uuid,
        envelope: smtp::session::Envelope,
    },
    Command {
        id: Uuid,
        verb: String,
        argument: Option<String>,
    },
    Noop {
        id: Uuid,
    },
    Reset {
        id: Uuid,
    },
    Close {
        id: Uuid,
    },
    WriteSendStream {
        id: Uuid,
        chunk: String,
    },
    AbortSendStream {
        id: Uuid,
    },
    FinishSendStream {
        id: Uuid,
    },
}

impl State {
    pub(super) fn stop(&self) {
        self.slots.close();
        self.connections.close();
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.clear();
        }
        if let Ok(mut streams) = self.streams.lock() {
            streams.clear();
        }
    }

    fn open(&self, settings: smtp::Settings, check: bool) -> Result<Value, String> {
        self.stage(smtp::Target::Once(settings), check)
    }

    fn stage(&self, target: smtp::Target, check: bool) -> Result<Value, String> {
        let permit = self.slots.clone().try_acquire_owned().map_err(|_| LIMIT)?;
        let id = Uuid::new_v4();
        let (progress, activity) = watch::channel(());
        let spool = smtp::Spool::new(target, check, permit, progress)?;
        let mut streams = self.streams.lock().map_err(|_| smtp::FAILED)?;
        if self.slots.is_closed() {
            return Err(super::CANCELLED.into());
        }
        streams.insert(id, spool);
        self.expire(&self.streams, id, activity, smtp::IDLE);
        Ok(Value::String(id.to_string()))
    }

    fn expire<T: Send + 'static>(
        &self,
        store: &Arc<Mutex<HashMap<Uuid, T>>>,
        id: Uuid,
        mut activity: watch::Receiver<()>,
        idle: std::time::Duration,
    ) {
        let weak = Arc::downgrade(store);
        let source = self.source.clone();
        tokio::spawn(async move {
            loop {
                match tokio::time::timeout(idle, activity.changed()).await {
                    Ok(Ok(())) => continue,
                    Ok(Err(_)) => return,
                    Err(_) if source.active(smtp::IDLE) => continue,
                    Err(_) => {
                        if let Some(streams) = weak.upgrade()
                            && let Ok(mut streams) = streams.lock()
                        {
                            if matches!(activity.has_changed(), Ok(true)) {
                                continue;
                            }
                            if streams.remove(&id).is_none() {
                                // A busy session is outside the map until the reply arrives.
                                continue;
                            }
                        }
                        return;
                    }
                }
            }
        });
    }

    fn register(&self, session: Session, permit: OwnedSemaphorePermit) -> Result<Value, String> {
        let id = Uuid::new_v4();
        let reply = serde_json::json!({"id":id,"capabilities":session.capabilities});
        let (progress, activity) = watch::channel(());
        self.restore(
            id,
            Connected {
                session,
                progress,
                _permit: permit,
            },
        )?;
        self.expire(&self.sessions, id, activity, self.session_idle);
        Ok(reply)
    }

    fn restore(&self, id: Uuid, entry: Connected) -> Result<(), String> {
        let mut sessions = self.sessions.lock().map_err(|_| smtp::FAILED)?;
        if self.connections.is_closed() {
            return Err(super::CANCELLED.into());
        }
        entry.progress.send_replace(());
        sessions.insert(id, entry);
        Ok(())
    }

    fn touch(&self, id: Uuid, check: bool) -> Result<(), String> {
        let sessions = self.sessions.lock().map_err(|_| smtp::FAILED)?;
        sessions
            .get(&id)
            .filter(|entry| entry.session.check() == check)
            .ok_or(INVALID)?
            .progress
            .send_replace(());
        Ok(())
    }

    async fn run(
        &self,
        id: Uuid,
        check: bool,
        operation: impl AsyncFnOnce(&mut Session) -> Result<Value, String>,
    ) -> Result<Value, String> {
        // Taking the connection prevents overlap and drops a desynchronized
        // socket if the future is cancelled mid-command or DATA.
        let mut entry = self
            .sessions
            .lock()
            .map_err(|_| smtp::FAILED)?
            .remove(&id)
            .filter(|entry| entry.session.check() == check)
            .ok_or(INVALID)?;
        let reply = operation(&mut entry.session).await?;
        // Never replace a confirmed acceptance with a cleanup error.
        let _ = self.restore(id, entry);
        Ok(reply)
    }

    async fn close(&self, id: Uuid, check: bool) -> Result<Value, String> {
        let entry = self.sessions.lock().map_err(|_| smtp::FAILED)?.remove(&id);
        let Some(mut entry) = entry else {
            // A failed command already discarded the transport.
            return Ok(Value::Null);
        };
        if entry.session.check() != check {
            return Err(INVALID.into());
        }
        entry.session.control("QUIT").await
    }

    fn take(&self, id: Uuid, check: bool) -> Result<smtp::Spool, String> {
        self.streams
            .lock()
            .map_err(|_| smtp::FAILED)?
            .remove(&id)
            .filter(|stream| stream.check == check)
            .ok_or_else(|| INVALID.into())
    }

    fn write(&self, id: Uuid, check: bool, chunk: &str) -> Result<(), String> {
        let mut streams = self.streams.lock().map_err(|_| smtp::FAILED)?;
        let stream = streams
            .get_mut(&id)
            .filter(|stream| stream.check == check)
            .ok_or(INVALID)?;
        let result = decode(chunk).and_then(|bytes| {
            if let Some(session) = stream.session_id() {
                self.touch(session, check)?;
            }
            stream.write(&bytes)
        });
        if result.is_err() {
            streams.remove(&id);
        }
        result
    }

    pub(super) async fn execute(
        &self,
        request: Value,
        access: &super::Access<'_>,
    ) -> Result<Value, String> {
        let check = access.responses.is_some();
        match serde_json::from_value(request).map_err(|_| INVALID)? {
            Request::Connect(settings) => {
                let permit = self
                    .connections
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| LIMIT)?;
                self.register(Session::connect(settings, access).await?, permit)
            }
            Request::OpenSessionStream { id, envelope } => {
                self.touch(id, check)?;
                self.stage(smtp::Target::Session(id, envelope), check)
            }
            Request::Noop { id } => {
                self.run(id, check, async |session| session.control("NOOP").await)
                    .await
            }
            Request::Reset { id } => {
                self.run(id, check, async |session| session.control("RSET").await)
                    .await
            }
            Request::Command { id, verb, argument } => {
                self.run(id, check, async move |session| {
                    session.command(verb, argument).await
                })
                .await
            }
            Request::Close { id } => self.close(id, check).await,
            Request::OpenSendStream(settings) => self.open(settings, check),
            Request::WriteSendStream { id, chunk } => {
                self.write(id, check, &chunk)?;
                Ok(Value::Null)
            }
            Request::AbortSendStream { id } => {
                self.take(id, check)?;
                Ok(Value::Null)
            }
            Request::FinishSendStream { id } => {
                let spool = self.take(id, check)?;
                if let Some(session) = spool.session_id() {
                    return self
                        .run(session, check, async move |peer| spool.send(peer).await)
                        .await;
                }
                spool
                    .finish(access.responses, async |settings| {
                        settings.secret(access).await
                    })
                    .await?;
                Ok(Value::Null)
            }
            Request::ComposeHeaders(draft) => mime::compose_headers(draft),
            Request::Parse { raw_base64 } => mime::parse(&decode(&raw_base64)?),
        }
    }
}

fn decode(encoded: &str) -> Result<Vec<u8>, String> {
    if encoded.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err(LIMIT.into());
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| MALFORMED)?;
    if bytes.len() > MAX_BYTES {
        return Err(LIMIT.into());
    }
    Ok(bytes)
}

fn field(value: &str, max: usize) -> Result<(), String> {
    if value.len() > max || value.chars().any(char::is_control) {
        return Err(INVALID.into());
    }
    Ok(())
}

fn address(value: &str) -> Result<Address, String> {
    field(value, 254)?;
    if !value.is_ascii() || value.contains(['<', '>', ' ']) {
        return Err(INVALID.into());
    }
    value.parse().map_err(|_| INVALID.into())
}
