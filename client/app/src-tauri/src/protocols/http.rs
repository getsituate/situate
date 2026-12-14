use super::{Access, HttpFixture};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod transport;
mod upload;
use transport::{Download, Target};
use upload::{Deferred, Destination, Direct};

const LIMIT: usize = 1 << 20;
pub(super) const SLOTS: usize = 8;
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
    #[serde(default)]
    body: String,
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
    Request(Request),
    RequestBytes(Request),
    OpenDownload(Request),
    OpenUpload {
        url: String,
        method: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        size: u64,
    },
    OpenStream(Destination),
    WriteStream {
        id: Uuid,
        chunk: String,
    },
    FinishStream {
        id: Uuid,
    },
    Write {
        id: Uuid,
        chunk: String,
    },
    Read {
        id: Uuid,
    },
    Finish {
        id: Uuid,
    },
    Abort {
        id: Uuid,
    },
}

enum Transfer {
    Download(Download),
    Upload(Deferred),
    Stream(Direct),
}

struct Slot {
    check: bool,
    cancel: CancellationToken,
    transfer: Option<Transfer>,
}

struct Lease<'a> {
    state: &'a State,
    id: Uuid,
    cancel: CancellationToken,
    retained: bool,
}

impl Lease<'_> {
    fn store(mut self, transfer: Transfer) -> Result<(), String> {
        let mut active = self.state.active.lock().map_err(|_| FAILED)?;
        let slot = active.get_mut(&self.id).ok_or(CANCELLED)?;
        if self.cancel.is_cancelled() {
            return Err(CANCELLED.into());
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
            active.remove(&self.id);
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    active: Mutex<HashMap<Uuid, Slot>>,
    stopped: CancellationToken,
}

impl State {
    pub(super) fn stop(&self) -> bool {
        self.stopped.cancel();
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let interrupted = active
            .values()
            .any(|slot| matches!(slot.transfer, Some(Transfer::Stream(Direct::Live(_)))));
        active.clear();
        interrupted
    }

    pub(super) fn interrupt(&self, request: &Value) {
        if request["action"] == "abort"
            && let Ok(Action::Abort { id }) = serde_json::from_value(request.clone())
            && let Ok(active) = self.active.lock()
            && let Some(slot) = active.get(&id)
        {
            slot.cancel.cancel();
        }
    }

    pub(super) async fn execute(
        &self,
        request: Value,
        access: &Access<'_>,
    ) -> Result<Value, String> {
        self.run(request, access.responses).await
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
        active.insert(
            id,
            Slot {
                check,
                cancel: cancel.clone(),
                transfer: None,
            },
        );
        Ok(Lease {
            state: self,
            id,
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
                cancel: slot.cancel.clone(),
                retained: false,
            },
            transfer,
        ))
    }

    async fn run(&self, request: Value, responses: Option<&Responses>) -> Result<Value, String> {
        let action: Action = serde_json::from_value(request).map_err(|_| INVALID)?;
        tokio::select! {
            biased;
            _ = self.stopped.cancelled() => Err(CANCELLED.into()),
            result = self.dispatch(action, responses) => result,
        }
    }

    async fn dispatch(
        &self,
        action: Action,
        responses: Option<&Responses>,
    ) -> Result<Value, String> {
        let check = responses.is_some();
        let binary = matches!(action, Action::RequestBytes(_));
        let streaming = matches!(action, Action::OpenDownload(_));
        match action {
            Action::Request(input) | Action::RequestBytes(input) | Action::OpenDownload(input) => {
                let Request {
                    url,
                    method,
                    headers,
                    follow_same_origin,
                    body,
                } = input;
                let target = Target::new(url, method, headers, follow_same_origin)?;
                let bytes = if binary {
                    decode(&body)?
                } else {
                    body.into_bytes()
                };
                if bytes.len() > LIMIT {
                    return Err(TOO_LARGE.into());
                }
                if !streaming {
                    return target.send(bytes, responses).await?.collect(binary).await;
                }
                let lease = self.reserve(check)?;
                let download = target.send(bytes, responses).await?;
                let result =
                    json!({"id":lease.id,"status":download.status,"headers":download.headers});
                lease.store(Transfer::Download(download))?;
                Ok(result)
            }
            Action::OpenUpload {
                url,
                method,
                headers,
                size,
            } => {
                if size > (1_u64 << 53) - 1 {
                    return Err(INVALID.into());
                }
                let target = Destination {
                    url,
                    method,
                    headers,
                }
                .target()?;
                let lease = self.reserve(check)?;
                let id = lease.id;
                lease.store(Transfer::Upload(Deferred::open(target, size, check).await?))?;
                Ok(json!(id))
            }
            Action::OpenStream(input) => {
                let target = input.target()?;
                let lease = self.reserve(check)?;
                let id = lease.id;
                lease.store(Transfer::Stream(Direct::open(target, check)))?;
                Ok(json!(id))
            }
            Action::Abort { id } => {
                let mut active = self.active.lock().map_err(|_| FAILED)?;
                let slot = active
                    .get(&id)
                    .filter(|slot| slot.check == check)
                    .ok_or(INVALID)?;
                slot.cancel.cancel();
                let closed = active.remove(&id).and_then(|slot| slot.transfer);
                if matches!(closed, Some(Transfer::Stream(Direct::Live(_)))) {
                    return Err("native.plugins.httpUncertain".into());
                }
                Ok(Value::Null)
            }
            Action::Read { id }
            | Action::Write { id, .. }
            | Action::Finish { id }
            | Action::WriteStream { id, .. }
            | Action::FinishStream { id } => {
                let (lease, transfer) = self.take(id, check)?;
                let cancel = lease.cancel.clone();
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => Err(CANCELLED.into()),
                    result = advance(lease, transfer, action, responses) => result,
                }
            }
        }
    }
}

async fn advance(
    lease: Lease<'_>,
    transfer: Transfer,
    action: Action,
    responses: Option<&Responses>,
) -> Result<Value, String> {
    match (transfer, action) {
        (Transfer::Download(mut download), Action::Read { .. }) => {
            let Some(bytes) = download.read(None).await? else {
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
                return Ok(response);
            }
            lease.store(Transfer::Stream(stream))?;
            Ok(Value::Null)
        }
        (Transfer::Upload(upload), Action::Finish { .. }) => upload.finish(responses).await,
        (Transfer::Stream(stream), Action::FinishStream { .. }) => stream.finish(responses).await,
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
