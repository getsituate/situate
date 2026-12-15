use super::{INVALID, MAX_RECIPIENTS, address, field, mime};
use crate::plugin_checks::HttpFixture;
#[path = "session.rs"]
pub(super) mod session;
#[path = "smtp_spool.rs"]
mod spool;
#[path = "smtp_transport.rs"]
mod transport;
use lettre::{
    Address,
    transport::smtp::{
        authentication::{Credentials, Mechanism},
        client::AsyncSmtpConnection,
        commands::{Data, Mail, Rcpt},
        extension::{ClientId, Extension, MailBodyParameter, MailParameter},
    },
};
use serde::Deserialize;
pub(super) use spool::{Spool, Target};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::time::timeout;
use tokio_rustls::rustls::pki_types::ServerName;
use transport::{Encryption, Guarded};

#[cfg(test)]
#[path = "smtp_tests.rs"]
mod tests;

pub(super) const IDLE: Duration = Duration::from_secs(60);
pub(super) const FAILED: &str = "native.plugins.smtpFailed";
const UNCERTAIN: &str = "native.plugins.smtpUncertain";

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Security {
    Tls,
    Starttls,
}

use super::super::MailAuth as Auth;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    from: String,
    to: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    host: String,
    port: u16,
    security: Security,
    username: String,
    credential: String,
    #[serde(default)]
    auth: Auth,
    envelope: Option<Envelope>,
}

struct Message<I> {
    chunks: I,
    eight_bit: bool,
    utf8_headers: bool,
    failed: Arc<AtomicBool>,
}

enum Authenticated<'a> {
    Server(Box<AsyncSmtpConnection>),
    Check(&'a HttpFixture),
}

impl Settings {
    pub(super) async fn secret(&self, access: &super::super::Access<'_>) -> Result<String, String> {
        let security = match self.security {
            Security::Tls => "tls",
            Security::Starttls => "starttls",
        };
        self.auth
            .secret(
                access,
                &self.credential,
                "smtp",
                &self.host,
                self.port,
                security,
            )
            .await
    }

    fn validate_connection(&self) -> Result<(), String> {
        field(&self.username, 512)?;
        field(&self.credential, 256)?;
        if self.port == 0
            || ServerName::try_from(self.host.as_str()).is_err()
            || self.username.is_empty()
            || self.credential.is_empty()
        {
            return Err(INVALID.into());
        }
        Ok(())
    }

    fn validate(&self) -> Result<(Address, Vec<Address>), String> {
        self.validate_connection()?;
        let envelope = self.envelope.as_ref().ok_or(INVALID)?;
        if envelope.to.is_empty() || envelope.to.len() > MAX_RECIPIENTS {
            return Err(INVALID.into());
        }
        let sender = address(&envelope.from)?;
        let recipients = envelope
            .to
            .iter()
            .map(|to| address(to))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((sender, recipients))
    }

    async fn send<F: Future<Output = Result<String, String>>>(
        &self,
        responses: Option<&HashMap<String, HttpFixture>>,
        credential: impl FnOnce() -> F,
        (sender, recipients): (Address, Vec<Address>),
        message: Message<impl Iterator<Item = Vec<u8>>>,
    ) -> Result<(), String> {
        match self
            .open(responses, credential, message.failed.clone())
            .await?
        {
            Authenticated::Server(mut connection) => {
                submit(&mut connection, sender, recipients, message).await
            }
            Authenticated::Check(fixture) => match fixture.status {
                250 => Ok(()),
                400..=599 => Err(FAILED.into()),
                354 => Err(UNCERTAIN.into()),
                _ => Err(INVALID.into()),
            },
        }
    }

    async fn open<'a, F: Future<Output = Result<String, String>>>(
        &self,
        responses: Option<&'a HashMap<String, HttpFixture>>,
        credential: impl FnOnce() -> F,
        failed: Arc<AtomicBool>,
    ) -> Result<Authenticated<'a>, String> {
        let credential = || async { timeout(IDLE, credential()).await.map_err(|_| FAILED)? };
        if let Some(responses) = responses {
            let scheme = match self.security {
                Security::Tls => "smtps",
                Security::Starttls => "smtp+starttls",
            };
            let key = format!("{scheme}://{}:{}", self.host, self.port);
            let fixture = responses
                .get(&key)
                .ok_or("native.plugins.testNetworkBlocked")?;
            if matches!(self.auth, Auth::Oauth) {
                credential().await?;
            }
            return Ok(Authenticated::Check(fixture));
        }
        let secret = credential().await?;
        if secret.is_empty() || secret.len() > 16384 || secret.chars().any(char::is_control) {
            return Err(FAILED.into());
        }
        let encryption = Encryption::new(&self.security, &self.host)?;
        let connection = self.authenticate(encryption, secret, failed).await?;
        Ok(Authenticated::Server(Box::new(connection)))
    }

    async fn authenticate(
        &self,
        encryption: Encryption,
        secret: String,
        failed: Arc<AtomicBool>,
    ) -> Result<AsyncSmtpConnection, String> {
        let mut connection = self.connect(encryption, failed).await?;
        let mechanisms: &[Mechanism] = match self.auth {
            Auth::Password => &[Mechanism::Plain, Mechanism::Login],
            Auth::Xoauth2 | Auth::Oauth => &[Mechanism::Xoauth2],
        };
        let credentials = Credentials::new(self.username.clone(), secret);
        let auth = connection
            .auth(mechanisms, &credentials)
            .await
            .map_err(|_| FAILED)?;
        if !auth.has_code(235) {
            return Err(FAILED.into());
        }
        Ok(connection)
    }

    async fn connect(
        &self,
        encryption: Encryption,
        failed: Arc<AtomicBool>,
    ) -> Result<AsyncSmtpConnection, String> {
        let hello = ClientId::default();
        let tcp = timeout(
            Duration::from_secs(10),
            tokio::net::TcpStream::connect((self.host.as_str(), self.port)),
        )
        .await
        .map_err(|_| FAILED)?
        .map_err(|_| FAILED)?;
        tcp.set_nodelay(true).map_err(|_| FAILED)?;
        let peer = tcp.peer_addr().map_err(|_| FAILED)?;
        let tcp = Guarded::new(tcp, peer, failed.clone());
        let connection = match encryption {
            Encryption::Implicit(config) => {
                let name = ServerName::try_from(self.host.clone()).map_err(|_| FAILED)?;
                let tls = tokio_rustls::TlsConnector::from(config)
                    .connect(name, tcp)
                    .await
                    .map_err(|_| FAILED)?;
                return AsyncSmtpConnection::connect_with_transport(
                    Box::new(Guarded::over_tls(tls, peer, failed)),
                    &hello,
                )
                .await
                .map_err(|_| FAILED.into());
            }
            Encryption::StartTls(parameters) => {
                let mut connection =
                    AsyncSmtpConnection::connect_with_transport(Box::new(tcp), &hello)
                        .await
                        .map_err(|_| FAILED)?;
                connection
                    .starttls(parameters, &hello)
                    .await
                    .map_err(|_| FAILED)?;
                connection
            }
        };
        if !connection.is_encrypted() {
            return Err(FAILED.into());
        }
        Ok(connection)
    }
}

async fn submit(
    connection: &mut AsyncSmtpConnection,
    sender: Address,
    recipients: Vec<Address>,
    message: Message<impl Iterator<Item = Vec<u8>>>,
) -> Result<(), String> {
    let mut options = vec![];
    if message.eight_bit {
        if !connection
            .server_info()
            .supports_feature(Extension::EightBitMime)
        {
            return Err(FAILED.into());
        }
        options.push(MailParameter::Body(MailBodyParameter::EightBitMime));
        if message.utf8_headers {
            if !connection
                .server_info()
                .supports_feature(Extension::SmtpUtfEight)
            {
                return Err(FAILED.into());
            }
            options.push(MailParameter::SmtpUtfEight);
        }
    }
    let reply = connection
        .command(Mail::new(Some(sender), options))
        .await
        .map_err(|_| FAILED)?;
    if !reply.has_code(250) {
        return Err(FAILED.into());
    }
    for recipient in recipients {
        let reply = connection
            .command(Rcpt::new(recipient, vec![]))
            .await
            .map_err(|_| FAILED)?;
        if !matches!(u16::from(reply.code()), 250..=252) {
            return Err(FAILED.into());
        }
    }
    if !connection
        .command(Data)
        .await
        .map_err(|_| FAILED)?
        .has_code(354)
    {
        return Err(FAILED.into());
    }
    deliver(connection, message).await
}

async fn deliver(
    connection: &mut AsyncSmtpConnection,
    message: Message<impl Iterator<Item = Vec<u8>>>,
) -> Result<(), String> {
    // Only the terminator can commit DATA. A disconnect before EOF is a definite failure.
    let mut eof = false;
    let chunks = message.chunks.chain(std::iter::from_fn(|| {
        eof = true;
        None
    }));
    let result = connection.message_iter(chunks).await;
    if !eof || message.failed.load(Ordering::Relaxed) {
        return Err(FAILED.into());
    }
    match result {
        Ok(reply) if reply.has_code(250) => Ok(()),
        Err(error) if error.is_transient() || error.is_permanent() => Err(FAILED.into()),
        _ => Err(UNCERTAIN.into()),
    }
}
