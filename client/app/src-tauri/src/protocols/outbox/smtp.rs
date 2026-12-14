use super::{INVALID, MAX_RECIPIENTS, address, decode, field, mime};
use crate::plugin_checks::HttpFixture;
use lettre::{
    Address,
    transport::smtp::{
        authentication::{Credentials, Mechanism},
        client::{AsyncSmtpConnection, TlsParameters},
        commands::{Data, Mail, Rcpt},
        extension::{ClientId, Extension, MailBodyParameter, MailParameter},
    },
};
use serde::Deserialize;
use std::{collections::HashMap, time::Duration};
use tokio_rustls::rustls::pki_types::ServerName;

#[cfg(test)]
#[path = "smtp_tests.rs"]
mod tests;

const FAILED: &str = "native.plugins.smtpFailed";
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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Submission {
    host: String,
    port: u16,
    security: Security,
    username: String,
    credential: String,
    #[serde(default)]
    auth: Auth,
    envelope: Envelope,
    raw_base64: String,
}

impl Submission {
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

    pub(super) async fn send<F: Future<Output = Result<String, String>>>(
        &self,
        responses: Option<&HashMap<String, HttpFixture>>,
        credential: impl FnOnce() -> F,
    ) -> Result<(), String> {
        field(&self.username, 512)?;
        field(&self.credential, 256)?;
        if self.port == 0
            || ServerName::try_from(self.host.as_str()).is_err()
            || self.username.is_empty()
            || self.credential.is_empty()
            || self.envelope.to.is_empty()
            || self.envelope.to.len() > MAX_RECIPIENTS
        {
            return Err(INVALID.into());
        }
        let sender = address(&self.envelope.from)?;
        let recipients = self
            .envelope
            .to
            .iter()
            .map(|to| address(to))
            .collect::<Result<Vec<_>, _>>()?;
        let raw = decode(&self.raw_base64)?;
        mime::validate(&raw, true)?;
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
            return match fixture.status {
                250 => Ok(()),
                400..=599 => Err(FAILED.into()),
                354 => Err(UNCERTAIN.into()),
                _ => Err(INVALID.into()),
            };
        }
        let secret = credential().await?;
        if secret.is_empty() || secret.len() > 16384 || secret.chars().any(char::is_control) {
            return Err(FAILED.into());
        }
        let parameters = TlsParameters::new(self.host.clone()).map_err(|_| FAILED)?;
        let mut connection = self.authenticate(parameters, secret).await?;
        submit(&mut connection, sender, recipients, &raw).await
    }

    async fn authenticate(
        &self,
        parameters: TlsParameters,
        secret: String,
    ) -> Result<AsyncSmtpConnection, String> {
        let mut connection = self.connect(parameters).await?;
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

    async fn connect(&self, parameters: TlsParameters) -> Result<AsyncSmtpConnection, String> {
        let hello = ClientId::default();
        let (implicit, tls) = match self.security {
            Security::Tls => (Some(parameters), None),
            Security::Starttls => (None, Some(parameters)),
        };
        let mut connection = AsyncSmtpConnection::connect_tokio1(
            (self.host.as_str(), self.port),
            Some(Duration::from_secs(10)),
            &hello,
            implicit,
            None,
        )
        .await
        .map_err(|_| FAILED)?;
        if let Some(parameters) = tls {
            connection
                .starttls(parameters, &hello)
                .await
                .map_err(|_| FAILED)?;
        }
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
    raw: &[u8],
) -> Result<(), String> {
    let mut options = vec![];
    if !raw.is_ascii() {
        if !connection
            .server_info()
            .supports_feature(Extension::EightBitMime)
        {
            return Err(FAILED.into());
        }
        options.push(MailParameter::Body(MailBodyParameter::EightBitMime));
        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n")
            && !raw[..end].is_ascii()
        {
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
    // After DATA, a lost reply cannot distinguish acceptance from a failed transfer.
    match connection.message(raw).await {
        Ok(reply) if reply.has_code(250) => Ok(()),
        Err(error) if error.is_transient() || error.is_permanent() => Err(FAILED.into()),
        _ => Err(UNCERTAIN.into()),
    }
}
