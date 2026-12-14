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
use transport::{Download, Target};

const LIMIT: usize = 1 << 20;
const TRANSFER_LIMIT: usize = 32 * LIMIT;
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
        size: usize,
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
    Upload {
        target: Target,
        size: usize,
        bytes: Vec<u8>,
    },
}

struct Active {
    id: Uuid,
    check: bool,
    transfer: Transfer,
}

#[derive(Default)]
pub(super) struct State {
    active: Mutex<Option<Active>>,
    stopped: CancellationToken,
}

impl State {
    pub(super) fn stop(&self) {
        self.stopped.cancel();
        if let Ok(mut active) = self.active.lock() {
            active.take();
        }
    }

    pub(super) async fn execute(
        &self,
        request: Value,
        access: &Access<'_>,
    ) -> Result<Value, String> {
        self.run(request, access.responses).await
    }

    fn store(&self, transfer: Active) -> Result<(), String> {
        let mut active = self.active.lock().map_err(|_| FAILED)?;
        if self.stopped.is_cancelled() {
            return Err(CANCELLED.into());
        }
        if active.is_some() {
            return Err(TOO_LARGE.into());
        }
        *active = Some(transfer);
        Ok(())
    }

    fn take(&self, id: Uuid, check: bool) -> Result<Transfer, String> {
        self.active
            .lock()
            .map_err(|_| FAILED)?
            .take_if(|active| active.id == id && active.check == check)
            .map(|active| active.transfer)
            .ok_or_else(|| INVALID.into())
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
                if self.active.lock().map_err(|_| FAILED)?.is_some() {
                    return Err(TOO_LARGE.into());
                }
                let download = target.send(bytes, responses).await?;
                let id = Uuid::new_v4();
                let result =
                    json!({"id": id, "status": download.status, "headers": download.headers});
                self.store(Active {
                    id,
                    check,
                    transfer: Transfer::Download(download),
                })?;
                Ok(result)
            }
            Action::Read { id } => {
                let Transfer::Download(mut download) = self.take(id, check)? else {
                    return Err(INVALID.into());
                };
                let Some(bytes) = download.read(TRANSFER_LIMIT).await? else {
                    return Ok(Value::Null);
                };
                self.store(Active {
                    id,
                    check,
                    transfer: Transfer::Download(download),
                })?;
                Ok(Value::String(STANDARD.encode(bytes)))
            }
            Action::OpenUpload {
                url,
                method,
                headers,
                size,
            } => {
                if size > TRANSFER_LIMIT {
                    return Err(TOO_LARGE.into());
                }
                let target = Target::new(url, method, headers, false)?;
                if !target.is_write() {
                    return Err(INVALID.into());
                }
                let id = Uuid::new_v4();
                self.store(Active {
                    id,
                    check,
                    transfer: Transfer::Upload {
                        target,
                        size,
                        bytes: Vec::new(),
                    },
                })?;
                Ok(json!(id))
            }
            Action::Write { id, chunk } => {
                let Transfer::Upload {
                    target,
                    size,
                    mut bytes,
                } = self.take(id, check)?
                else {
                    return Err(INVALID.into());
                };
                let chunk = decode(&chunk)?;
                if chunk.is_empty() || bytes.len() + chunk.len() > size {
                    return Err(INVALID.into());
                }
                bytes.extend_from_slice(&chunk);
                self.store(Active {
                    id,
                    check,
                    transfer: Transfer::Upload {
                        target,
                        size,
                        bytes,
                    },
                })?;
                Ok(Value::Null)
            }
            Action::Finish { id } => {
                // Consume before sending: even an ambiguous network failure is terminal.
                let Transfer::Upload {
                    target,
                    size,
                    bytes,
                } = self.take(id, check)?
                else {
                    return Err(INVALID.into());
                };
                if bytes.len() != size {
                    return Err(INVALID.into());
                }
                target.send(bytes, responses).await?.collect(true).await
            }
            Action::Abort { id } => {
                self.take(id, check)?;
                Ok(Value::Null)
            }
        }
    }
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
