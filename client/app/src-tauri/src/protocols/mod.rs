mod formats;
mod http;
mod imap;
mod oauth;
mod pop3;
pub(super) use oauth::invalidate_scope;
mod outbox;
mod spool;
mod websocket;

use super::{CANCELLED, Context, Generation, INVALID, native_host_request};
use crate::plugin_checks::HttpFixture;
use crate::plugin_host::Request;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::{sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum MailAuth {
    #[default]
    Password,
    Xoauth2,
    Oauth,
}

impl MailAuth {
    async fn secret(
        &self,
        access: &Access<'_>,
        name: &str,
        protocol: &str,
        host: &str,
        port: u16,
        security: &str,
    ) -> Result<String, String> {
        match self {
            Self::Oauth => oauth::mail_token(access, name, protocol, host, port, security).await,
            Self::Password | Self::Xoauth2 => access.password(name).await,
        }
    }
}

pub(super) struct Access<'a> {
    pub context: &'a Context,
    pub plugin: &'a str,
    pub responses: Option<&'a HashMap<String, HttpFixture>>,
    pub interactive: bool,
    pub cancel: &'a CancellationToken,
    generation: &'a Arc<Generation>,
    host: &'a Arc<tokio::sync::OnceCell<crate::plugin_host::NativeHost>>,
    storage: Arc<Mutex<()>>,
    refreshing: std::sync::atomic::AtomicBool,
    revoking: std::sync::atomic::AtomicBool,
    pop3_writing: std::sync::atomic::AtomicBool,
}

impl Access<'_> {
    async fn secret_request(&self, request: Request) -> Result<Value, String> {
        // A timeout may drop the protocol future. Drain admitted keychain work before
        // releasing the invocation lease.
        let guard = self.storage.clone().lock_owned().await;
        let context = self.context.clone();
        let generation = self.generation.clone();
        let host = self.host.clone();
        let cancel = self.cancel.clone();
        tauri::async_runtime::spawn(async move {
            let _guard = guard;
            native_host_request(&host, &context, &generation, request, cancel, None).await
        })
        .await
        .map_err(|_| super::UNAVAILABLE)?
    }

    pub async fn password(&self, name: &str) -> Result<String, String> {
        self.read_secret(Request::CredentialGet { name: name.into() })
            .await
    }

    pub async fn credential(&self, name: &str) -> Result<String, String> {
        self.read_secret(Request::OAuthGet { name: name.into() })
            .await
    }

    async fn read_secret(&self, request: Request) -> Result<String, String> {
        self.secret_request(request)
            .await?
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "native.plugins.credentialMissing".into())
    }

    pub async fn save_credential(&self, name: &str, value: &str) -> Result<(), String> {
        self.secret_request(Request::OAuthSet {
            name: name.into(),
            value: value.into(),
        })
        .await
        .map(|_| ())
    }

    pub async fn remove_credential(&self, name: &str) -> Result<(), String> {
        self.secret_request(Request::OAuthRemove { name: name.into() })
            .await
            .map(|_| ())
    }
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
enum RequestEnvelope {
    Protocol { protocol: Protocol, request: Value },
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Protocol {
    Http,
    Oauth,
    Imap,
    Pop3,
    Outbox,
    Formats,
    Websocket,
}

// Host operations share the invocation gate. While an upstream read owns
// it, the worker cannot submit the next upload block. The upstream transport
// still enforces its own idle deadline.
#[derive(Clone, Default)]
struct SourceActivity(Arc<std::sync::Mutex<ReadState>>);

#[derive(Default)]
struct ReadState {
    pending: usize,
    completed: Option<tokio::time::Instant>,
}

pub(super) struct Reading(SourceActivity);

impl SourceActivity {
    fn begin(&self) -> Reading {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).pending += 1;
        Reading(self.clone())
    }

    fn active(&self, duration: Duration) -> bool {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.pending > 0 || state.completed.is_some_and(|at| at.elapsed() < duration)
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        let mut state = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        state.pending -= 1;
        state.completed = Some(tokio::time::Instant::now());
    }
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn upstream_activity_reaches_only_transfers_owned_by_the_current_call() {
    let first = super::tests::invocation();
    let mut other = super::tests::invocation();
    other.connections = first.connections.clone();
    let open = |owner: &super::Invocation| {
        let id = owner
            .connection_control(
                serde_json::json!({"action":"open","account":"mail","idleTimeoutMs":300000}),
            )
            .unwrap();
        let lease = owner.connection(id.as_str().unwrap()).unwrap();
        owner.connection_done(id.as_str().unwrap(), true);
        lease
    };
    let managed = open(&first);
    let unrelated = open(&other);
    let guard = first.source_reads();
    let idle = Duration::from_secs(30);
    tokio::time::advance(idle).await;
    assert!(first.protocols.http.source.active(idle));
    assert!(managed.protocols.http.source.active(idle));
    assert!(managed.protocols.outbox.source.active(idle));
    assert!(!unrelated.protocols.outbox.source.active(idle));
    drop(guard);
    tokio::time::advance(idle).await;
    assert!(!managed.protocols.http.source.active(idle));
}

#[derive(Default)]
pub(super) struct Protocols {
    interactive: bool,
    stopped: CancellationToken,
    http: http::State,
    oauth: oauth::State,
    imap: imap::State,
    pop3: pop3::State,
    outbox: outbox::State,
    formats: formats::State,
    websocket: websocket::State,
}

impl Protocols {
    pub(super) fn new(interactive: bool) -> Self {
        Self {
            interactive,
            ..Self::default()
        }
    }

    pub(super) fn managed(idle: Duration) -> Self {
        let mut protocols = Self::default();
        protocols.pop3.session_idle = idle;
        protocols.outbox.session_idle = idle;
        protocols
    }

    pub(super) fn interrupt(&self, message: &Value) {
        if message["protocol"] == "http" {
            self.http.interrupt(&message["request"]);
        }
    }

    pub(super) fn mailbox_write_pending(&self) -> bool {
        self.imap.write_pending()
    }

    pub(super) fn stop(&self) -> Option<&'static str> {
        self.stopped.cancel();
        let interrupted_upload = self.http.stop();
        self.oauth.stop();
        let interrupted_mail = self.imap.stop();
        self.pop3.stop();
        self.outbox.stop();
        self.websocket.stop();
        if interrupted_mail {
            Some("native.plugins.imapUncertain")
        } else {
            interrupted_upload.then_some("native.plugins.httpUncertain")
        }
    }

    pub(super) fn begin_read(&self) -> [Reading; 2] {
        [self.http.source.begin(), self.outbox.source.begin()]
    }

    pub(super) async fn execute(
        &self,
        context: &Context,
        generation: &Arc<Generation>,
        message: Value,
        responses: Option<&HashMap<String, HttpFixture>>,
        invocation: &super::Invocation,
    ) -> Result<Value, String> {
        let cancel = &invocation.cancel;
        let RequestEnvelope::Protocol { protocol, request } =
            serde_json::from_value(message).map_err(|_| INVALID)?;
        let _read = matches!(
            (protocol, request["action"].as_str()),
            (Protocol::Http, Some("read"))
                | (Protocol::Imap, Some("fetchRaw" | "next"))
                | (Protocol::Pop3, Some("retr" | "top" | "next"))
        )
        .then(|| invocation.source_reads());
        let token = cancel.child_token();
        let access = Access {
            context,
            plugin: &generation.plugin_id,
            responses,
            interactive: self.interactive && responses.is_none(),
            cancel: &token,
            generation,
            host: &invocation.host,
            storage: Arc::default(),
            refreshing: false.into(),
            revoking: false.into(),
            pop3_writing: false.into(),
        };
        // Streaming transports own their idle deadlines. A fixed outer deadline
        // would cancel even a transfer making continuous progress.
        let idle_managed = matches!(
            protocol,
            Protocol::Http | Protocol::Websocket | Protocol::Imap | Protocol::Pop3
        ) || (matches!(protocol, Protocol::Outbox)
            && request["action"] == "finishSendStream");
        let duration = Duration::from_secs(if matches!(protocol, Protocol::Oauth) {
            600
        } else {
            60
        });
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(CANCELLED.into()),
            _ = self.stopped.cancelled() => Err(CANCELLED.into()),
            _ = tokio::time::sleep(duration), if !idle_managed => Err("native.plugins.protocolTimeout".into()),
            result = self.dispatch(protocol,request,&access) => result,
        };
        token.cancel();
        let _drained = access.storage.lock().await;
        if matches!(protocol, Protocol::Imap) && result.is_err() && self.imap.write_pending() {
            return Err("native.plugins.imapUncertain".into());
        }
        if access.pop3_writing.into_inner() {
            return Err(pop3::UNCERTAIN.into());
        }
        // A read can rotate a refresh token before cancellation drops the reply.
        if access.revoking.into_inner() {
            return Err("native.plugins.oauthRevokeUncertain".into());
        }
        if access.refreshing.into_inner() {
            return Err("native.plugins.oauthRefreshUncertain".into());
        }
        result
    }

    async fn dispatch(
        &self,
        protocol: Protocol,
        request: Value,
        access: &Access<'_>,
    ) -> Result<Value, String> {
        match protocol {
            Protocol::Http => self.http.execute(request, access).await,
            Protocol::Oauth => self.oauth.execute(request, access).await,
            Protocol::Imap => self.imap.execute(request, access).await,
            Protocol::Pop3 => self.pop3.execute(request, access).await,
            Protocol::Outbox => self.outbox.execute(request, access).await,
            Protocol::Formats => self.formats.execute(request, access).await,
            Protocol::Websocket => self.websocket.execute(request, access).await,
        }
    }
}
