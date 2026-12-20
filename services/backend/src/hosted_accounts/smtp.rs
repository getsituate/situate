use std::time::Duration;

use lettre::{
    Address, Message, SmtpTransport, Transport,
    message::{Mailbox, header::ContentType},
    transport::smtp::{
        authentication::Credentials,
        client::{Certificate, CertificateStore, Tls, TlsParameters},
    },
};
use rustls_pki_types::ServerName;

use crate::account::{DeliveryFailed, MailDelivery, Secret};

/// Authenticated implicit TLS with an explicit trust anchor. No value is read from the
/// environment and constructing a transport does not contact the relay.
pub struct HostedSmtpConfig<'a> {
    pub host: &'a str,
    pub port: u16,
    pub ca_der: &'a [u8],
    pub sender: &'a str,
    pub username: &'a str,
    pub password: &'a str,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SmtpConfigError {
    #[error("invalid SMTP relay host or port")]
    Endpoint,
    #[error("invalid SMTP relay trust anchor")]
    TrustAnchor,
    #[error("invalid SMTP sender address")]
    Sender,
    #[error("invalid SMTP relay credentials")]
    Credentials,
}

impl HostedSmtpConfig<'_> {
    pub fn build(self) -> Result<HostedSmtp, SmtpConfigError> {
        if self.port == 0 || ServerName::try_from(self.host).is_err() {
            return Err(SmtpConfigError::Endpoint);
        }
        if [self.username, self.password]
            .iter()
            .any(|value| value.trim().is_empty() || value.chars().any(char::is_control))
        {
            return Err(SmtpConfigError::Credentials);
        }
        let sender = address(self.sender).ok_or(SmtpConfigError::Sender)?;
        let ca = Certificate::from_der(self.ca_der.to_vec())
            .map_err(|_| SmtpConfigError::TrustAnchor)?;
        let tls = TlsParameters::builder(self.host.to_owned())
            .certificate_store(CertificateStore::None)
            .add_root_certificate(ca)
            .build_rustls()
            .map_err(|_| SmtpConfigError::TrustAnchor)?;
        let transport = SmtpTransport::builder_dangerous(self.host)
            .port(self.port)
            .tls(Tls::Wrapper(tls))
            .credentials(Credentials::new(
                self.username.to_owned(),
                self.password.to_owned(),
            ))
            .timeout(Some(Duration::from_secs(5)))
            .build();
        Ok(HostedSmtp { transport, sender })
    }
}

pub struct HostedSmtp {
    transport: SmtpTransport,
    sender: Address,
}

impl MailDelivery for HostedSmtp {
    fn deliver(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        self.send(email, code.expose(), "Situate sign-in code")
    }

    fn deliver_restart(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        self.send(email, code.expose(), "Situate sync restart code")
    }

    fn deliver_deletion(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        self.send(email, code.expose(), "Situate synced copy deletion code")
    }

    fn deliver_account_deletion(
        &mut self,
        email: &str,
        code: &Secret,
    ) -> Result<(), DeliveryFailed> {
        self.send(email, code.expose(), "Situate account deletion code")
    }
}

impl HostedSmtp {
    fn send(&self, email: &str, code: &str, subject: &str) -> Result<(), DeliveryFailed> {
        let recipient = address(email).ok_or(DeliveryFailed)?;
        let message = Message::builder()
            .from(Mailbox::new(None, self.sender.clone()))
            .to(Mailbox::new(None, recipient))
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(code.to_owned())
            .map_err(|_| DeliveryFailed)?;
        self.transport.send(&message).map_err(|_| DeliveryFailed)?;
        Ok(())
    }
}

fn address(value: &str) -> Option<Address> {
    if value.trim() != value || value.chars().any(char::is_control) {
        return None;
    }
    value.parse().ok()
}

#[cfg(test)]
mod tests;
