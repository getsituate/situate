use super::Access;
use crate::plugin_checks::HttpFixture;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{LazyLock, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[cfg(desktop)]
use tokio::time::timeout;
use tokio::time::{Instant, timeout_at};
use tokio_util::sync::CancellationToken;
use url::Url;

#[cfg(desktop)]
mod browser;
mod extensions;
mod grant;
mod http;
#[cfg(test)]
mod tests;

use grant::{Device, Tokens};
use http::{Auth, Http};

const INVALID: &str = "native.plugins.oauthInvalid";
const FAILED: &str = "native.plugins.oauthFailed";
const REVOKE_UNCERTAIN: &str = "native.plugins.oauthRevokeUncertain";
const BUSY: &str = "native.plugins.oauthConflict";
const EXPIRED: &str = "native.plugins.oauthExpired";
const INTERACTIVE: &str = "native.plugins.oauthInteractive";
const MISSING: &str = "native.plugins.credentialMissing";
const CANCELLED: &str = "native.plugins.hostCancelled";
const LIMIT: &str = "native.plugins.networkLimit";
const WINDOW: Duration = Duration::from_secs(300);

#[derive(Deserialize)]
#[serde(
    tag = "action",
    content = "input",
    rename_all = "camelCase",
    deny_unknown_fields
)]
enum Action {
    Discover {
        issuer: String,
        format: extensions::Format,
    },
    ClientCredentials(Client),
    Introspect {
        client: Client,
        token: extensions::Hint,
    },
    Exchange {
        source: String,
        client: Client,
        audience: Option<String>,
    },
    Authorize(Client),
    BeginDevice(Client),
    FinishDevice {
        attempt: String,
    },
    CancelDevice {
        attempt: String,
    },
    Revoke(Client),
    Remove(Client),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MailServer {
    protocol: String,
    host: String,
    port: u16,
    security: String,
}

impl MailServer {
    fn valid(&self) -> bool {
        matches!(self.protocol.as_str(), "imap" | "smtp" | "pop3")
            && matches!(self.security.as_str(), "tls" | "starttls")
            && self.port != 0
            && self.host.len() <= 253
            && (self.host.parse::<std::net::IpAddr>().is_ok()
                || self.host.split('.').all(|label| {
                    (1..=63).contains(&label.len())
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                }))
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Client {
    connection: String,
    client_id: String,
    scopes: Vec<String>,
    resource_origin: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    additional_resource_origins: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_auth: Option<extensions::ClientAuth>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    authorization_params: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    token_params: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    introspection_url: Option<String>,
    token_url: String,
    authorization_url: Option<String>,
    issuer: Option<String>,
    device_url: Option<String>,
    revocation_url: Option<String>,
    #[serde(default)]
    mail_servers: Vec<MailServer>,
}

fn https(raw: &str) -> Result<Url, String> {
    if raw.len() > 8192
        || !raw.starts_with("https://")
        || raw.contains(['\\', '#'])
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(INVALID.into());
    }
    let url = Url::parse(raw).map_err(|_| INVALID)?;
    if url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err(INVALID.into());
    }
    Ok(url)
}

impl Client {
    fn binding(&self) -> Result<String, String> {
        crate::plugin_host::identifier(&self.connection)?;
        let origin = https(&self.resource_origin)?;
        if self.connection.len() > 110
            || self.client_id.is_empty()
            || self.client_id.len() > 512
            || !self.client_id.bytes().all(|c| c.is_ascii_graphic())
            || self.scopes.is_empty()
            || self.scopes.len() > 64
            || self.scopes.iter().any(|s| {
                s.is_empty()
                    || s.len() > 512
                    || !s
                        .bytes()
                        .all(|c| c.is_ascii_graphic() && c != b'"' && c != b'\\')
            })
            || origin.path() != "/"
            || origin.query().is_some()
        {
            return Err(INVALID.into());
        }
        for raw in [
            Some(&self.token_url),
            self.authorization_url.as_ref(),
            self.issuer.as_ref(),
            self.device_url.as_ref(),
            self.revocation_url.as_ref(),
            self.introspection_url.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if https(raw)?.query().is_some() {
                return Err(INVALID.into());
            }
        }
        if self.mail_servers.len() > 16 || self.mail_servers.iter().any(|server| !server.valid()) {
            return Err(INVALID.into());
        }
        self.validate_extensions()?;
        // V1 uses fixed tuple positions rather than the evolving IPC struct layout.
        let servers: Vec<_> = self
            .mail_servers
            .iter()
            .map(|s| (&s.protocol, &s.host, s.port, &s.security))
            .collect();
        let bytes = serde_json::to_vec(&(
            "oauth.v1",
            &self.connection,
            &self.client_id,
            &self.scopes,
            &self.resource_origin,
            &self.token_url,
            &self.authorization_url,
            &self.issuer,
            &self.device_url,
            &self.revocation_url,
            servers,
        ))
        .map_err(|_| INVALID)?;
        let (version, bytes) = self.extend_binding(bytes)?;
        if bytes.len() > 16_384 {
            return Err("native.plugins.tooLarge".into());
        }
        Ok(format!(
            "{version}:{}",
            URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
        ))
    }
}

pub(super) struct HttpGrant {
    pub(super) access: String,
    pub(super) refresh: Option<String>,
}

trait Credentials {
    async fn password(&self, name: &str) -> Result<String, String>;
    fn set_refreshing(&self, pending: bool);
    fn set_revoking(&self, pending: bool);
    async fn read(&self, name: &str) -> Result<String, String>;
    async fn write(&self, name: &str, value: &str) -> Result<(), String>;
    async fn remove(&self, name: &str) -> Result<(), String>;
}
impl Credentials for Access<'_> {
    async fn password(&self, name: &str) -> Result<String, String> {
        Access::password(self, name).await
    }
    fn set_refreshing(&self, pending: bool) {
        self.refreshing
            .store(pending, std::sync::atomic::Ordering::Relaxed);
    }
    fn set_revoking(&self, pending: bool) {
        self.revoking
            .store(pending, std::sync::atomic::Ordering::Relaxed);
    }
    async fn read(&self, name: &str) -> Result<String, String> {
        self.credential(name).await
    }
    async fn write(&self, name: &str, value: &str) -> Result<(), String> {
        self.save_credential(name, value).await
    }
    async fn remove(&self, name: &str) -> Result<(), String> {
        self.remove_credential(name).await
    }
}

// Invocation gates do not serialize separate invocations using the same account.
#[derive(Clone, Hash, Eq, PartialEq)]
struct Slot {
    authorization: usize,
    scope: String,
    plugin: String,
    name: String,
    installation: String,
    check: Option<String>,
}
static ACTIVE: LazyLock<Mutex<HashSet<Slot>>> = LazyLock::new(Default::default);
struct Reservation(Slot);
impl Drop for Reservation {
    fn drop(&mut self) {
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

struct Pending {
    reservation: Reservation,
    client: Client,
    device: Device,
}

// The settings view receives the prompt only after the initiating invocation ends.
struct Handoff {
    pending: Pending,
    _timer: tokio_util::sync::DropGuard,
}
static PENDING: LazyLock<Mutex<HashMap<String, Handoff>>> = LazyLock::new(Default::default);

pub(in crate::ai_executor) fn invalidate_scope(scope: &str) {
    PENDING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|_, entry| entry.pending.reservation.0.scope != scope);
}

impl Pending {
    fn register(self) -> Result<Value, String> {
        let prompt = self.device.prompt();
        let attempt = self.device.attempt.clone();
        let deadline = self.device.deadline;
        let mut pending = PENDING.lock().map_err(|_| FAILED)?;
        if pending.len() >= 64 {
            return Err(BUSY.into());
        }
        let timer = CancellationToken::new();
        pending.insert(
            attempt.clone(),
            Handoff {
                pending: self,
                _timer: timer.clone().drop_guard(),
            },
        );
        tokio::spawn(async move {
            tokio::select! {
                _ = timer.cancelled() => {},
                _ = tokio::time::sleep_until(deadline) => {
                    PENDING.lock().unwrap_or_else(|e| e.into_inner()).remove(&attempt);
                }
            }
        });
        Ok(prompt)
    }
}

#[derive(Default)]
pub(super) struct State {
    stopped: CancellationToken,
}

struct Session<'a, C> {
    store: &'a C,
    authorization: usize,
    scope: &'a str,
    plugin: &'a str,
    installation: &'a str,
    check: Option<&'a str>,
    interactive: bool,
    http: Http<'a>,
}

fn session<'a, 'b>(access: &'a Access<'b>) -> Result<Session<'a, Access<'b>>, String> {
    Ok(Session {
        authorization: access.context.authorization.identity(),
        store: access,
        scope: &access.context.scope,
        plugin: access.plugin,
        installation: &access.generation.incarnation,
        check: access.generation.test_id.as_deref(),
        interactive: access.interactive,
        http: Http::new(access.responses)?,
    })
}

pub(super) async fn http_binding(
    access: &Access<'_>,
    connection: &str,
    url: &Url,
) -> Result<String, String> {
    let session = session(access)?;
    tokio::select! { biased;
        _ = access.cancel.cancelled() => Err(CANCELLED.into()),
        result = session.http_binding(connection, url) => result,
    }
}

pub(super) async fn http_grant(
    access: &Access<'_>,
    connection: &str,
    url: &Url,
    expected: Option<&str>,
) -> Result<HttpGrant, String> {
    let session = session(access)?;
    tokio::select! { biased;
        _ = access.cancel.cancelled() => Err(CANCELLED.into()),
        result = session.http_grant(connection, url, expected) => result,
    }
}

pub(super) async fn websocket_grant(
    access: &Access<'_>,
    connection: &str,
    url: &Url,
) -> Result<HttpGrant, String> {
    http_grant(access, connection, &websocket_target(url)?, None).await
}

fn websocket_target(url: &Url) -> Result<Url, String> {
    if url.scheme() != "wss" {
        return Err(INVALID.into());
    }
    let mut target = url.clone();
    target.set_scheme("https").map_err(|_| INVALID)?;
    https(target.as_str())
}

pub(super) async fn mail_token(
    access: &Access<'_>,
    connection: &str,
    protocol: &str,
    host: &str,
    port: u16,
    security: &str,
) -> Result<String, String> {
    let session = session(access)?;
    tokio::select! { biased;
        _ = access.cancel.cancelled() => Err(CANCELLED.into()),
        result = session.mail_token(connection, protocol, host, port, security) => result,
    }
}

impl State {
    pub(super) fn stop(&self) {
        self.stopped.cancel();
    }

    pub(super) async fn execute(
        &self,
        request: Value,
        access: &Access<'_>,
    ) -> Result<Value, String> {
        let session = session(access)?;
        tokio::select! { biased;
            _ = access.cancel.cancelled() => Err(CANCELLED.into()),
            _ = self.stopped.cancelled() => Err(CANCELLED.into()),
            result = session.run(request) => result,
        }
    }
}

impl<C: Credentials> Session<'_, C> {
    fn slot(&self, connection: &str) -> Slot {
        Slot {
            authorization: self.authorization,
            scope: self.scope.into(),
            plugin: self.plugin.into(),
            name: format!("oauth.v1.{connection}"),
            installation: self.installation.into(),
            check: self
                .http
                .responses
                .map(|_| self.check.unwrap_or_default().into()),
        }
    }

    fn reserve(&self, connection: &str) -> Result<Reservation, String> {
        crate::plugin_host::identifier(connection)?;
        if connection.len() > 110 {
            return Err(INVALID.into());
        }
        let slot = self.slot(connection);
        if !ACTIVE.lock().map_err(|_| FAILED)?.insert(slot.clone()) {
            return Err(BUSY.into());
        }
        Ok(Reservation(slot))
    }

    async fn http_credential(
        &self,
        connection: &str,
        url: &Url,
    ) -> Result<(Reservation, Tokens, String), String> {
        let reservation = self.reserve(connection)?;
        let original = self.store.read(&reservation.0.name).await?;
        let tokens = Tokens::decode(&original)?;
        if tokens.client.connection != connection || !tokens.client.trusts(url)? {
            return Err(INVALID.into());
        }
        let fingerprint = URL_SAFE_NO_PAD.encode(Sha256::digest(original.as_bytes()));
        Ok((reservation, tokens, fingerprint))
    }

    async fn http_binding(&self, connection: &str, url: &Url) -> Result<String, String> {
        let (_, _, fingerprint) = self.http_credential(connection, url).await?;
        Ok(fingerprint)
    }

    async fn http_grant(
        &self,
        connection: &str,
        url: &Url,
        expected: Option<&str>,
    ) -> Result<HttpGrant, String> {
        let (reservation, tokens, fingerprint) = self.http_credential(connection, url).await?;
        if expected.is_some_and(|expected| expected != fingerprint) {
            return Err(BUSY.into());
        }
        let tokens = self.fresh(&reservation.0.name, tokens).await?;
        Ok(HttpGrant {
            access: tokens.access,
            refresh: tokens.refresh,
        })
    }

    async fn mail_token(
        &self,
        connection: &str,
        protocol: &str,
        host: &str,
        port: u16,
        security: &str,
    ) -> Result<String, String> {
        let reservation = self.reserve(connection)?;
        let name = &reservation.0.name;
        let tokens = Tokens::decode(&self.store.read(name).await?)?;
        if tokens.client.connection != connection
            || !tokens.client.mail_servers.iter().any(|server| {
                server.protocol == protocol
                    && server.host == host
                    && server.port == port
                    && server.security == security
            })
        {
            return Err(INVALID.into());
        }
        Ok(self.fresh(name, tokens).await?.access)
    }

    fn take_device(&self, attempt: &str) -> Result<Pending, String> {
        if attempt.len() != 36 {
            return Err(INVALID.into());
        }
        let mut guard = PENDING.lock().map_err(|_| FAILED)?;
        let pending = &guard.get(attempt).ok_or(EXPIRED)?.pending;
        if pending.reservation.0 != self.slot(&pending.client.connection) {
            return Err(INVALID.into());
        }
        Ok(guard.remove(attempt).ok_or(EXPIRED)?.pending)
    }

    async fn run(&self, request: Value) -> Result<Value, String> {
        let action: Action = serde_json::from_value(request).map_err(|_| INVALID)?;
        if matches!(
            action,
            Action::Authorize(_)
                | Action::BeginDevice(_)
                | Action::FinishDevice { .. }
                | Action::CancelDevice { .. }
        ) && !self.interactive
            && self.http.responses.is_none()
        {
            return Err(INTERACTIVE.into());
        }
        match &action {
            Action::Discover { issuer, format } => self.http.discover(issuer, *format).await,
            Action::FinishDevice { attempt } | Action::CancelDevice { attempt } => {
                let pending = self.take_device(attempt)?;
                if matches!(action, Action::CancelDevice { .. }) {
                    return Ok(json!(true));
                }
                self.require_empty(&pending.reservation.0.name).await?;
                let auth = Auth::load(&pending.client, self.store).await?;
                let tokens = timeout_at(
                    pending.device.deadline,
                    pending.device.poll(&self.http, &auth),
                )
                .await
                .map_err(|_| EXPIRED)??;
                self.save_new(&pending.reservation.0.name, tokens).await
            }

            Action::BeginDevice(client) => {
                let (reservation, auth) = self.start(client).await?;
                let device = Device::begin(&self.http, &auth).await?;
                Pending {
                    reservation,
                    client: client.clone(),
                    device,
                }
                .register()
            }
            Action::Authorize(client) => {
                let (reservation, auth) = self.start(client).await?;
                #[cfg(desktop)]
                {
                    let tokens = timeout(WINDOW, browser::authorize(&self.http, &auth))
                        .await
                        .map_err(|_| EXPIRED)??;
                    self.save_new(&reservation.0.name, tokens).await
                }
                #[cfg(not(desktop))]
                {
                    let _ = (reservation, auth);
                    Err("native.plugins.oauthDeviceRequired".into())
                }
            }
            Action::ClientCredentials(client) => {
                let (reservation, auth) = self.start(client).await?;
                let tokens = self.http.client_credentials(&auth).await?;
                self.save_new(&reservation.0.name, tokens).await
            }
            Action::Exchange {
                source,
                client,
                audience,
            } => {
                let (reservation, auth) = self.start(client).await?;
                let tokens = self.exchange(source, &auth, audience.as_deref()).await?;
                self.save_new(&reservation.0.name, tokens).await
            }
            Action::Introspect { client, token } => {
                let (_reservation, tokens, _) = self.bound(client).await?;
                let auth = Auth::load(client, self.store).await?;
                self.http.introspect(&auth, &tokens, *token).await
            }
            Action::Revoke(client) => {
                let (reservation, tokens, original) = self.bound(client).await?;
                let name = &reservation.0.name;
                let auth = Auth::load(client, self.store).await?;
                tokens.revoke(&self.http, &auth, self.store).await?;
                self.unchanged(name, &original)
                    .await
                    .map_err(|_| REVOKE_UNCERTAIN)?;
                self.store
                    .remove(name)
                    .await
                    .map_err(|_| REVOKE_UNCERTAIN)?;
                self.store.set_revoking(false);

                Ok(json!(true))
            }
            Action::Remove(client) => {
                let (reservation, _, _) = self.bound(client).await?;
                self.store.remove(&reservation.0.name).await?;
                Ok(json!(true))
            }
        }
    }

    async fn start<'a>(&self, client: &'a Client) -> Result<(Reservation, Auth<'a>), String> {
        client.binding()?;
        let reservation = self.reserve(&client.connection)?;
        self.require_empty(&reservation.0.name).await?;
        Ok((reservation, Auth::load(client, self.store).await?))
    }

    async fn bound(&self, client: &Client) -> Result<(Reservation, Tokens, String), String> {
        let binding = client.binding()?;
        let reservation = self.reserve(&client.connection)?;
        let original = self.store.read(&reservation.0.name).await?;
        let tokens = Tokens::decode(&original)?;
        if tokens.binding != binding {
            return Err(INVALID.into());
        }
        Ok((reservation, tokens, original))
    }

    async fn fresh(&self, name: &str, mut tokens: Tokens) -> Result<Tokens, String> {
        if tokens.refresh_pending {
            return Err(EXPIRED.into());
        }
        if tokens.expires_at <= now()? {
            let refresh = tokens.refresh.as_deref().ok_or(EXPIRED)?;
            let auth = Auth::load(&tokens.client, self.store).await?;
            // A lost response may have consumed a rotating refresh token.
            tokens.refresh_pending = true;
            let marked = tokens.encoded()?;
            self.store.write(name, &marked).await?;
            self.store.set_refreshing(true);
            tokens = Tokens::refresh(&self.http, &auth, refresh).await?;
            self.unchanged(name, &marked).await?;
            self.store.write(name, &tokens.encoded()?).await?;
            self.store.set_refreshing(false);
        }
        Ok(tokens)
    }

    async fn unchanged(&self, name: &str, expected: &str) -> Result<(), String> {
        if self.store.read(name).await? != expected {
            return Err(BUSY.into());
        }
        Ok(())
    }
    async fn require_empty(&self, name: &str) -> Result<(), String> {
        match self.store.read(name).await {
            Err(e) if e == MISSING => Ok(()),
            Err(e) => Err(e),
            Ok(_) => Err(BUSY.into()),
        }
    }
    async fn save_new(&self, name: &str, tokens: Tokens) -> Result<Value, String> {
        self.require_empty(name).await?;
        self.store.write(name, &tokens.encoded()?).await?;
        Ok(json!(true))
    }
}

fn now() -> Result<u64, String> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| FAILED)?
        .as_secs())
}
