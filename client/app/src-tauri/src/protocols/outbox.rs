use base64::{Engine, engine::general_purpose::STANDARD};
use lettre::Address;
use serde::Deserialize;
use serde_json::Value;

mod mime;
mod smtp;
#[cfg(test)]
mod tests;

const INVALID: &str = "ipc_invalid_arguments";
const MALFORMED: &str = "native.plugins.mimeInvalid";
const LIMIT: &str = "native.plugins.networkLimit";
const MAX_BYTES: usize = 1024 * 1024;
const MAX_RECIPIENTS: usize = 100;

#[derive(Default)]
pub(super) struct State;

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
}

impl State {
    pub(super) async fn execute(
        &self,
        request: Value,
        access: &super::Access<'_>,
    ) -> Result<Value, String> {
        match serde_json::from_value(request).map_err(|_| INVALID)? {
            Request::Compose(draft) => mime::compose(draft),
            Request::Parse { raw_base64 } => mime::parse(&decode(&raw_base64)?),
            Request::Send(submission) => {
                submission
                    .send(access.responses, || submission.secret(access))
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
