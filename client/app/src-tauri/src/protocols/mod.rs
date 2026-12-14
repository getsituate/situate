use super::{Context, Generation, native_host_request};
use crate::plugin_checks::HttpFixture;
use crate::plugin_host::Request;
use serde_json::Value;
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

pub(super) struct Access<'a> {
    pub context: &'a Context,
    pub plugin: &'a str,
    pub responses: Option<&'a HashMap<String, HttpFixture>>,
    pub interactive: bool,
    pub cancel: &'a CancellationToken,
    generation: &'a Generation,
}

impl Access<'_> {
    async fn secret_request(&self, request: Request) -> Result<Value, String> {
        native_host_request(
            self.context,
            self.generation,
            request,
            self.cancel.clone(),
            None,
        )
        .await
    }

    pub async fn credential(&self, name: &str) -> Result<String, String> {
        self.secret_request(Request::CredentialGet { name: name.into() })
            .await?
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "native.plugins.credentialMissing".into())
    }

    pub async fn save_credential(&self, name: &str, value: &str) -> Result<(), String> {
        self.secret_request(Request::CredentialSet {
            name: name.into(),
            value: value.into(),
        })
        .await
        .map(|_| ())
    }

    pub async fn remove_credential(&self, name: &str) -> Result<(), String> {
        self.secret_request(Request::CredentialRemove { name: name.into() })
            .await
            .map(|_| ())
    }
}
