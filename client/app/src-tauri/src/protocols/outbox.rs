use base64::{Engine, engine::general_purpose::STANDARD};
use lettre::Address;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::{Semaphore, watch};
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

pub(super) struct State {
    streams: Arc<Mutex<HashMap<Uuid, smtp::Spool>>>,
    slots: Arc<Semaphore>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            streams: Arc::default(),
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
    Compose(mime::Draft),
    Parse {
        #[serde(rename = "rawBase64")]
        raw_base64: String,
    },
    Send(smtp::Submission),
    OpenSendStream(smtp::Settings),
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
        if let Ok(mut streams) = self.streams.lock() {
            streams.clear();
        }
    }

    fn open(&self, settings: smtp::Settings, check: bool) -> Result<Value, String> {
        let permit = self.slots.clone().try_acquire_owned().map_err(|_| LIMIT)?;
        let id = Uuid::new_v4();
        let (progress, mut activity) = watch::channel(());
        let spool = smtp::Spool::new(settings, check, permit, progress)?;
        let mut streams = self.streams.lock().map_err(|_| smtp::FAILED)?;
        if self.slots.is_closed() {
            return Err(super::CANCELLED.into());
        }
        streams.insert(id, spool);
        let weak = Arc::downgrade(&self.streams);
        tokio::spawn(async move {
            loop {
                match tokio::time::timeout(smtp::IDLE, activity.changed()).await {
                    Ok(Ok(())) => continue,
                    Ok(Err(_)) => return,
                    Err(_) => {
                        if let Some(streams) = weak.upgrade()
                            && let Ok(mut streams) = streams.lock()
                        {
                            if matches!(activity.has_changed(), Ok(true)) {
                                continue;
                            }
                            streams.remove(&id);
                        }
                        return;
                    }
                }
            }
        });
        Ok(Value::String(id.to_string()))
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
        let result = decode(chunk).and_then(|bytes| stream.write(&bytes));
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
                self.take(id, check)?
                    .finish(access.responses, async |settings| {
                        settings.secret(access).await
                    })
                    .await?;
                Ok(Value::Null)
            }
            Request::Compose(draft) => mime::compose(draft),
            Request::Parse { raw_base64 } => mime::parse(&decode(&raw_base64)?),
            Request::Send(submission) => {
                submission
                    .send(access.responses, || submission.settings.secret(access))
                    .await?;
                Ok(Value::Null)
            }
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
