use super::{Access, HttpFixture, oauth::HttpGrant};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(super) mod secrets;
mod transport;
mod upload;
use transport::{Download, Target};
use upload::{Deferred, Destination, Direct};

const LIMIT: usize = 1 << 20;
pub(super) const SLOTS: usize = 8;
const UNCERTAIN: &str = "native.plugins.httpUncertain";
const FAILED: &str = "native.plugins.networkFailed";
const INVALID: &str = "ipc_invalid_arguments";
const TOO_LARGE: &str = "native.plugins.networkLimit";
const BLOCKED: &str = "native.plugins.testNetworkBlocked";
const CANCELLED: &str = "native.plugins.hostCancelled";
type Responses = HashMap<String, HttpFixture>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    url: String,
    #[serde(default = "get")]
    method: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    follow_same_origin: bool,
    #[serde(default = "default_idle_ms")]
    idle_timeout_ms: u64,
    #[serde(default)]
    body_base64: String,
    #[serde(default)]
    auth: Auth,
}

#[derive(Default, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
enum Auth {
    #[default]
    #[serde(skip)]
    None,
    #[serde(rename = "oauth")]
    Oauth { connection: String },
}

trait Grants {
    async fn binding(&self, connection: &str, url: &url::Url) -> Result<String, String>;
    async fn grant(
        &self,
        connection: &str,
        url: &url::Url,
        expected: Option<&str>,
    ) -> Result<HttpGrant, String>;
}

impl Grants for Access<'_> {
    async fn binding(&self, connection: &str, url: &url::Url) -> Result<String, String> {
        super::oauth::http_binding(self, connection, url).await
    }

    async fn grant(
        &self,
        connection: &str,
        url: &url::Url,
        expected: Option<&str>,
    ) -> Result<HttpGrant, String> {
        super::oauth::http_grant(self, connection, url, expected).await
    }
}

const fn default_idle_ms() -> u64 {
    30_000
}

fn get() -> String {
    "GET".into()
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    content = "input",
    rename_all = "camelCase",
    deny_unknown_fields
)]
enum Action {
    OpenDownload(Request),
    OpenUpload(Destination),
    OpenStream(Destination),
    WriteStream { id: Uuid, chunk: String },
    FinishStream { id: Uuid },
    Write { id: Uuid, chunk: String },
    Read { id: Uuid },
    Finish { id: Uuid },
    Abort { id: Uuid },
}

enum Transfer {
    Download(Box<Download>),
    Upload(Box<Deferred>),
    Stream(Direct),
}

// The direct pump may race an abort while connecting. Only one can win
// the transition from pending to dispatched or closed.
#[derive(Clone, Default)]
struct Dispatch(Arc<AtomicU8>);

impl Dispatch {
    const PENDING: u8 = 0;
    const SENT: u8 = 1;
    const CLOSED: u8 = 2;

    fn start(&self, write: bool) -> Result<(), String> {
        // Reads also respect a pre-dispatch abort, but may follow redirects
        // and must never report an uncertain write on cancellation.
        self.0
            .compare_exchange(
                Self::PENDING,
                if write { Self::SENT } else { Self::PENDING },
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .map(|_| ())
            .map_err(|_| CANCELLED.into())
    }

    fn prevent_send(&self) {
        let _ = self.0.compare_exchange(
            Self::PENDING,
            Self::CLOSED,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }

    fn close(&self) -> bool {
        self.0.swap(Self::CLOSED, Ordering::SeqCst) == Self::SENT
    }
}

struct Slot {
    dispatch: Dispatch,
    check: bool,
    cancel: CancellationToken,
    transfer: Option<Transfer>,
}

struct Lease<'a> {
    state: &'a State,
    id: Uuid,
    cancel: CancellationToken,
    dispatch: Dispatch,
    retained: bool,
}

impl Lease<'_> {
    fn outcome(&self, result: Result<Value, String>) -> Result<Value, String> {
        result.map_err(|error| {
            if self.dispatch.close() {
                UNCERTAIN.into()
            } else {
                error
            }
        })
    }

    fn download(&mut self, download: Download) -> Result<Value, String> {
        let result = json!({"id":self.id,"status":download.status,"headers":download.headers});
        self.store(Transfer::Download(Box::new(download)))?;
        Ok(result)
    }

    fn store(&mut self, transfer: Transfer) -> Result<(), String> {
        let mut active = self.state.active.lock().map_err(|_| FAILED)?;
        let slot = active.get_mut(&self.id).ok_or(CANCELLED)?;
        if self.cancel.is_cancelled() {
            return Err(CANCELLED.into());
        }
        if matches!(transfer, Transfer::Download(_)) {
            self.dispatch.close();
        }
        slot.transfer = Some(transfer);
        self.retained = true;
        Ok(())
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        // A pre-gate abort still needs to consume the cancelled slot.
        if !self.retained
            && !self.cancel.is_cancelled()
            && let Ok(mut active) = self.state.active.lock()
        {
            if self.dispatch.close() {
                self.state.lost.store(true, Ordering::SeqCst);
            }
            active.remove(&self.id);
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    active: Mutex<HashMap<Uuid, Slot>>,
    stopped: CancellationToken,
    lost: AtomicBool,
    pub(super) source: super::SourceActivity,
}

impl State {
    pub(super) fn stop(&self) -> bool {
        self.stopped.cancel();
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let mut interrupted = self.lost.swap(false, Ordering::SeqCst);
        for slot in active.values() {
            interrupted |= slot.dispatch.close();
        }
        active.clear();
        interrupted
    }

    pub(super) fn interrupt(&self, request: &Value) {
        if request["action"] == "abort"
            && let Ok(Action::Abort { id }) = serde_json::from_value(request.clone())
            && let Ok(active) = self.active.lock()
            && let Some(slot) = active.get(&id)
        {
            slot.dispatch.prevent_send();
            slot.cancel.cancel();
        }
    }

    pub(super) async fn execute(
        &self,
        request: Value,
        access: &Access<'_>,
    ) -> Result<Value, String> {
        self.run(request, access.responses, access).await
    }

    fn reserve(&self, check: bool) -> Result<Lease<'_>, String> {
        let mut active = self.active.lock().map_err(|_| FAILED)?;
        if self.stopped.is_cancelled() {
            return Err(CANCELLED.into());
        }
        if active.len() >= SLOTS {
            return Err(TOO_LARGE.into());
        }
        let id = Uuid::new_v4();
        let cancel = self.stopped.child_token();
        let dispatch = Dispatch::default();
        active.insert(
            id,
            Slot {
                dispatch: dispatch.clone(),
                check,
                cancel: cancel.clone(),
                transfer: None,
            },
        );
        Ok(Lease {
            state: self,
            id,
            dispatch,
            cancel,
            retained: false,
        })
    }

    fn take(&self, id: Uuid, check: bool) -> Result<(Lease<'_>, Transfer), String> {
        let mut active = self.active.lock().map_err(|_| FAILED)?;
        let slot = active
            .get_mut(&id)
            .filter(|slot| slot.check == check)
            .ok_or(INVALID)?;
        let transfer = slot.transfer.take().ok_or(INVALID)?;
        Ok((
            Lease {
                state: self,
                id,
                dispatch: slot.dispatch.clone(),
                cancel: slot.cancel.clone(),
                retained: false,
            },
            transfer,
        ))
    }

    async fn run(
        &self,
        request: Value,
        responses: Option<&Responses>,
        grants: &impl Grants,
    ) -> Result<Value, String> {
        let action: Action = serde_json::from_value(request).map_err(|_| INVALID)?;
        tokio::select! {
            biased;
            _ = self.stopped.cancelled() => Err(CANCELLED.into()),
            result = self.dispatch(action, responses, grants) => result,
        }
    }

    async fn dispatch(
        &self,
        action: Action,
        responses: Option<&Responses>,
        grants: &impl Grants,
    ) -> Result<Value, String> {
        let check = responses.is_some();
        match action {
            Action::OpenDownload(input) => {
                let Request {
                    url,
                    method,
                    headers,
                    follow_same_origin,
                    idle_timeout_ms,
                    auth,
                    body_base64,
                } = input;
                let mut lease = self.reserve(check)?;
                let target = Target::new(
                    url,
                    method,
                    headers,
                    follow_same_origin,
                    idle_timeout_ms,
                    lease.dispatch.clone(),
                )?;
                let bytes = decode(&body_base64)?;
                if !bytes.is_empty() && target.forbids_body() {
                    return Err(INVALID.into());
                }
                let target = target.authorize(auth, grants, None).await?;
                let result = target
                    .send(bytes, responses)
                    .await
                    .and_then(|download| lease.download(download));
                lease.outcome(result)
            }
            Action::OpenUpload(input) => {
                let mut lease = self.reserve(check)?;
                let (target, auth) = input.target(lease.dispatch.clone())?;
                let upload = Deferred::open(target, auth, grants, check).await?;
                lease.store(Transfer::Upload(Box::new(upload)))?;
                Ok(json!(lease.id))
            }
            Action::OpenStream(input) => {
                let mut lease = self.reserve(check)?;
                let (target, auth) = input.target(lease.dispatch.clone())?;
                let target = target.authorize(auth, grants, None).await?;
                let result = lease
                    .store(Transfer::Stream(Direct::open(
                        target,
                        check,
                        self.source.clone(),
                    )))
                    .map(|_| json!(lease.id));
                lease.outcome(result)
            }
            Action::Abort { id } => {
                let mut active = self.active.lock().map_err(|_| FAILED)?;
                let Some(slot) = active.get(&id) else {
                    return Ok(Value::Null);
                };
                if slot.check != check {
                    return Err(INVALID.into());
                }
                slot.cancel.cancel();
                let interrupted = slot.dispatch.close();
                active.remove(&id);
                if interrupted {
                    return Err(UNCERTAIN.into());
                }
                Ok(Value::Null)
            }
            Action::Read { id }
            | Action::Write { id, .. }
            | Action::Finish { id }
            | Action::WriteStream { id, .. }
            | Action::FinishStream { id } => {
                let (mut lease, transfer) = self.take(id, check)?;
                let cancel = lease.cancel.clone();
                let result = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => Err(CANCELLED.into()),
                    result = advance(&mut lease, transfer, action, responses, grants) => result,
                };
                lease.outcome(result)
            }
        }
    }
}

async fn advance(
    lease: &mut Lease<'_>,
    transfer: Transfer,
    action: Action,
    responses: Option<&Responses>,
    grants: &impl Grants,
) -> Result<Value, String> {
    match (transfer, action) {
        (Transfer::Download(mut download), Action::Read { .. }) => {
            let Some(bytes) = download.read().await? else {
                return Ok(Value::Null);
            };
            lease.store(Transfer::Download(download))?;
            Ok(Value::String(STANDARD.encode(bytes)))
        }
        (Transfer::Upload(mut upload), Action::Write { chunk, .. }) => {
            upload.write(nonempty(&chunk)?).await?;
            lease.store(Transfer::Upload(upload))?;
            Ok(Value::Null)
        }
        (Transfer::Stream(mut stream), Action::WriteStream { chunk, .. }) => {
            if let Some(response) = stream.write(&nonempty(&chunk)?).await? {
                return lease.download(response);
            }
            lease.store(Transfer::Stream(stream))?;
            Ok(Value::Null)
        }
        (Transfer::Upload(upload), Action::Finish { .. }) => {
            lease.download(upload.finish(responses, grants).await?)
        }
        (Transfer::Stream(stream), Action::FinishStream { .. }) => {
            lease.download(stream.finish(responses).await?)
        }
        _ => Err(INVALID.into()),
    }
}

fn nonempty(chunk: &str) -> Result<Vec<u8>, String> {
    if chunk.is_empty() {
        return Err(INVALID.into());
    }
    decode(chunk)
}

fn decode(value: &str) -> Result<Vec<u8>, String> {
    if value.len() > LIMIT.div_ceil(3) * 4 {
        return Err(TOO_LARGE.into());
    }
    let bytes = STANDARD.decode(value).map_err(|_| INVALID)?;
    if bytes.len() > LIMIT {
        return Err(TOO_LARGE.into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests;
