use std::{collections::HashSet, fs::File, io::Read, path::Path, time::Duration};

use lettre::{
    Address, Message, SmtpTransport, Transport,
    message::{Mailbox, header::ContentType},
};
use serde::Deserialize;
use situate_backend::{
    account::{DeliveryFailed, MailDelivery, Secret},
    hosted_accounts::{HostedSmtp, HostedSmtpConfig},
};
use situate_sync_protocol::canonical_account_email;

const MAX_RELAY_CONFIG_BYTES: u64 = 16 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RelayConfig {
    host: String,
    port: u16,
    ca_der_hex: String,
    sender: String,
    username: String,
    password: String,
    recipients: Vec<String>,
}

pub(crate) enum LocalMail {
    Capture(Mailpit),
    Relay {
        smtp: HostedSmtp,
        allowed: HashSet<String>,
    },
}

impl LocalMail {
    pub(crate) fn relay(path: &Path) -> Result<Self, &'static str> {
        let error = "invalid SITUATE_SYNC_LOCAL_SMTP_FILE";
        let file = File::open(path).map_err(|_| error)?;
        if !file.metadata().map_err(|_| error)?.is_file() {
            return Err(error);
        }
        let mut bytes = Vec::new();
        file.take(MAX_RELAY_CONFIG_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| error)?;
        if bytes.len() as u64 > MAX_RELAY_CONFIG_BYTES {
            return Err(error);
        }
        let config: RelayConfig = serde_json::from_slice(&bytes).map_err(|_| error)?;
        let allowed: HashSet<_> = config
            .recipients
            .iter()
            .map(|recipient| {
                let recipient = canonical_account_email(recipient)?;
                recipient.parse::<Address>().ok()?;
                Some(recipient)
            })
            .collect::<Option<_>>()
            .filter(|recipients: &HashSet<_>| !recipients.is_empty())
            .ok_or(error)?;
        let ca_der = hex::decode(config.ca_der_hex).map_err(|_| error)?;
        let smtp = HostedSmtpConfig {
            host: &config.host,
            port: config.port,
            ca_der: &ca_der,
            sender: &config.sender,
            username: &config.username,
            password: &config.password,
        }
        .build()
        .map_err(|_| error)?;
        Ok(Self::Relay { smtp, allowed })
    }

    pub(crate) fn backend(&self) -> &'static str {
        match self {
            Self::Capture(_) => "mailpit",
            Self::Relay { .. } => "smtp",
        }
    }

    fn send_code(
        &mut self,
        email: &str,
        purpose: &'static str,
        send: impl FnOnce(&mut dyn MailDelivery) -> Result<(), DeliveryFailed>,
    ) -> Result<(), DeliveryFailed> {
        let backend = self.backend();
        let result = self.transport(email).and_then(send);
        if result.is_ok() {
            tracing::debug!(
                event = "mail_delivery",
                purpose,
                backend,
                outcome = "accepted"
            );
        } else {
            tracing::warn!(
                event = "mail_delivery",
                purpose,
                backend,
                outcome = "failed"
            );
        }
        result
    }

    fn transport(&mut self, email: &str) -> Result<&mut dyn MailDelivery, DeliveryFailed> {
        if !self.allows_recipient(email) {
            return Err(DeliveryFailed);
        }
        Ok(match self {
            Self::Capture(mailpit) => mailpit,
            Self::Relay { smtp, .. } => smtp,
        })
    }
}

impl MailDelivery for LocalMail {
    fn allows_recipient(&self, email: &str) -> bool {
        match self {
            Self::Capture(_) => true,
            Self::Relay { allowed, .. } => allowed.contains(email),
        }
    }

    fn deliver(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        self.send_code(email, "sign_in", |mail| mail.deliver(email, code))
    }

    fn deliver_restart(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        self.send_code(email, "sync_restart", |mail| {
            mail.deliver_restart(email, code)
        })
    }

    fn deliver_deletion(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        self.send_code(email, "copy_deletion", |mail| {
            mail.deliver_deletion(email, code)
        })
    }

    fn deliver_account_deletion(
        &mut self,
        email: &str,
        code: &Secret,
    ) -> Result<(), DeliveryFailed> {
        self.send_code(email, "account_deletion", |mail| {
            mail.deliver_account_deletion(email, code)
        })
    }
}

pub(crate) struct Mailpit(SmtpTransport);

impl Mailpit {
    pub(crate) fn new() -> Self {
        Self(
            SmtpTransport::builder_dangerous("mailpit")
                .port(1025)
                .timeout(Some(Duration::from_secs(3)))
                .build(),
        )
    }
}

impl MailDelivery for Mailpit {
    fn deliver(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        let message = code_message(email, code.expose(), "Situate sign-in code")?;
        self.0.send(&message).map_err(|_| DeliveryFailed)?;
        Ok(())
    }

    fn deliver_restart(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        let message = code_message(email, code.expose(), "Situate sync restart code")?;
        self.0.send(&message).map_err(|_| DeliveryFailed)?;
        Ok(())
    }
    fn deliver_deletion(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        let message = code_message(email, code.expose(), "Situate synced copy deletion code")?;
        self.0.send(&message).map_err(|_| DeliveryFailed)?;
        Ok(())
    }

    fn deliver_account_deletion(
        &mut self,
        email: &str,
        code: &Secret,
    ) -> Result<(), DeliveryFailed> {
        let message = code_message(email, code.expose(), "Situate account deletion code")?;
        self.0.send(&message).map_err(|_| DeliveryFailed)?;
        Ok(())
    }
}

fn code_message(email: &str, code: &str, subject: &str) -> Result<Message, DeliveryFailed> {
    let address = email.parse().map_err(|_| DeliveryFailed)?;
    Message::builder()
        .from("sync@example.test".parse().expect("valid fixed sender"))
        .to(Mailbox::new(None, address))
        .subject(subject)
        .header(ContentType::TEXT_PLAIN)
        .body(code.to_owned())
        .map_err(|_| DeliveryFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_uses_only_explicitly_allowed_recipients() {
        let path = tempfile::NamedTempFile::new().unwrap();
        let mut params = rcgen::CertificateParams::default();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = params
            .self_signed(&rcgen::KeyPair::generate().unwrap())
            .unwrap();
        let mut config = serde_json::json!({
            "host": "relay.example.test",
            "port": 465,
            "caDerHex": hex::encode(ca.der()),
            "sender": "sync@example.test",
            "username": "synthetic",
            "password": uuid::Uuid::new_v4().to_string(),
            "recipients": ["Owner@SIGNUP.EXAMPLE.TEST"],
        });
        let save = |value: &serde_json::Value| {
            std::fs::write(path.path(), serde_json::to_vec(value).unwrap()).unwrap();
        };
        save(&config);
        let mut mail = LocalMail::relay(path.path()).unwrap();
        assert!(mail.allows_recipient("Owner@signup.example.test"));
        assert!(mail.transport("Owner@signup.example.test").is_ok());
        assert!(mail.transport("owner@signup.example.test").is_err());
        assert!(mail.transport("Owner@example.test").is_err());
        config["recipients"] = serde_json::json!([]);
        save(&config);
        assert!(LocalMail::relay(path.path()).is_err());
    }

    #[test]
    fn mail_capture_preserves_the_recipient_and_the_plain_text_code() {
        let subject = "Situate sync restart code";
        let Ok(message) = code_message("user@signup.example.test", "012345", subject) else {
            panic!("valid message was rejected");
        };
        assert_eq!(
            message.envelope().from().unwrap().to_string(),
            "sync@example.test"
        );
        assert_eq!(message.envelope().to().len(), 1);
        assert_eq!(
            message.envelope().to()[0].to_string(),
            "user@signup.example.test"
        );
        let formatted = String::from_utf8(message.formatted()).unwrap();
        let (headers, body) = formatted.split_once("\r\n\r\n").unwrap();
        assert!(headers.contains("Subject: Situate sync restart code"));
        assert!(headers.contains("Content-Type: text/plain"));
        assert_eq!(body.trim_end(), "012345");
    }
}
