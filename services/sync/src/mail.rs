use std::time::Duration;

use lettre::{
    Message, SmtpTransport, Transport,
    message::{Mailbox, header::ContentType},
};
use situate_sync::account::{DeliveryFailed, MailDelivery, Secret};

pub(crate) fn is_synthetic(email: &str) -> bool {
    email
        .trim()
        .split_once('@')
        .is_some_and(|(_, domain)| domain.eq_ignore_ascii_case("example.test"))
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
    if !is_synthetic(email) {
        return Err(DeliveryFailed);
    }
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
    fn mail_has_only_the_synthetic_recipient_and_a_plain_text_code() {
        let subject = "Situate sync restart code";
        assert!(code_message("user@external.invalid", "012345", subject).is_err());
        let Ok(message) = code_message("user@example.test", "012345", subject) else {
            panic!("valid synthetic message was rejected");
        };
        assert_eq!(
            message.envelope().from().unwrap().to_string(),
            "sync@example.test"
        );
        assert_eq!(message.envelope().to().len(), 1);
        assert_eq!(message.envelope().to()[0].to_string(), "user@example.test");
        let formatted = String::from_utf8(message.formatted()).unwrap();
        let (headers, body) = formatted.split_once("\r\n\r\n").unwrap();
        assert!(headers.contains("Subject: Situate sync restart code"));
        assert!(headers.contains("Content-Type: text/plain"));
        assert_eq!(body.trim_end(), "012345");
    }
}
