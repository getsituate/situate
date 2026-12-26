use std::time::Duration;

use hmac::{KeyInit, Mac};

use super::{
    AccountAuth, CODE_ATTEMPTS, CODE_LIFETIME, CodeMac, MailPurpose, REQUEST_WINDOW, RESEND_DELAY,
    STAFF_RESERVE, Secret, prune_mail_requests, random, sample_code,
};
use crate::{Digest, Result, Store};

pub struct AdminCode {
    id: [u8; 16],
    verifier: Digest,
}

impl AdminCode {
    pub const LIFETIME: Duration = Duration::from_secs(CODE_LIFETIME as u64);
    pub const ATTEMPTS: i64 = CODE_ATTEMPTS;
    pub const COOLDOWN: Duration = Duration::from_secs(RESEND_DELAY as u64);
    pub const WINDOW: Duration = Duration::from_secs(REQUEST_WINDOW as u64);
    pub const ADDRESS_LIMIT: usize = STAFF_RESERVE;

    pub fn issue(key: &[u8; 32], email: &str) -> Result<(Self, Secret)> {
        let id = random()?;
        let code = sample_code(|| Ok(u32::from_ne_bytes(random()?)))?;
        let verifier = admin_mac(key, &id, email, code.expose())
            .finalize()
            .into_bytes()
            .into();
        Ok((Self { id, verifier }, code))
    }

    pub fn id(&self) -> String {
        hex::encode(self.id)
    }

    pub fn matches(&self, key: &[u8; 32], email: &str, code: &str) -> bool {
        code.len() == 6
            && code.bytes().all(|byte| byte.is_ascii_digit())
            && admin_mac(key, &self.id, email, code)
                .verify_slice(&self.verifier)
                .is_ok()
    }
}

fn admin_mac(key: &[u8; 32], id: &[u8; 16], email: &str, code: &str) -> CodeMac {
    let mut mac = CodeMac::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(b"situate-admin/email-sign-in/v1\0");
    mac.update(id);
    mac.update(code.as_bytes());
    mac.update(email.as_bytes());
    mac
}

#[derive(Debug, PartialEq, Eq)]
pub enum AdminReservation {
    Reserved,
    Cooldown(Duration),
    Exhausted,
}

impl AccountAuth {
    /// Charge the shared mail limits before handoff, even if delivery later fails.
    pub fn reserve_admin_email(&self, store: &mut Store, email: &str) -> Result<AdminReservation> {
        self.timed_decision(store, |tx, now| {
            prune_mail_requests(tx, now)?;
            Ok(
                match self.spend_email_request(tx, email, now, MailPurpose::Admin)? {
                    None => AdminReservation::Reserved,
                    Some(wait) if wait <= RESEND_DELAY => {
                        AdminReservation::Cooldown(Duration::from_secs(wait as u64))
                    }
                    Some(_) => AdminReservation::Exhausted,
                },
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_verifier_is_bound_to_the_recipient_challenge_and_purpose() {
        let key = [1; 32];
        let email = "staff@example.test";
        let (mut challenge, secret) = AdminCode::issue(&key, email).unwrap();
        let code = secret.expose();
        assert!(challenge.matches(&key, email, code));
        assert!(!challenge.matches(&key, "other@example.test", code));
        assert!(
            AccountAuth::new(key)
                .code_mac(email, &challenge.id, code)
                .verify_slice(&challenge.verifier)
                .is_err()
        );
        challenge.id[0] ^= 1;
        assert!(!challenge.matches(&key, email, code));
    }
}
