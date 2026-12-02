#[cfg(test)]
mod tests;

use std::time::{SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use rusqlite::{OptionalExtension, Transaction, params};
use sha2::{Digest as _, Sha256};

use crate::{Digest, Error, Result, Session, Store, check_session, new_id};

const MAX_ACCOUNTS: i64 = 256;
const MAX_DEVICES_PER_ACCOUNT: i64 = 64;
const CODE_LIFETIME: i64 = 10 * 60;
const TICKET_LIFETIME: i64 = 10 * 60;
const RESEND_DELAY: i64 = 60;
const REQUEST_WINDOW: i64 = 60 * 60;
const REQUESTS_PER_ADDRESS: i64 = 5;
const REQUESTS_PER_STORE: i64 = 512;
const CODE_ATTEMPTS: i64 = 5;

type CodeMac = Hmac<Sha256>;

/// The plaintext is for delivery or the caller's credential store, never diagnostics.
pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

pub struct DeliveryFailed;

pub trait MailDelivery {
    /// Acknowledge handoff of the six-digit code, not arrival in the inbox. An uncertain handoff is a failure.
    fn deliver(&mut self, email: &str, code: &Secret) -> std::result::Result<(), DeliveryFailed>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum CodeRequest {
    /// The public challenge identifier to send back with the code and address.
    Sent(String),
    Throttled,
    Unavailable,
}

pub enum VerifiedCode {
    SignedIn(IssuedSession),
    CreationRequired(Secret),
}

pub struct IssuedSession {
    pub bearer: Secret,
    /// Present on enrollment only. Resuming a device needs this credential AND a fresh email code.
    pub new_device_credential: Option<Secret>,
}

/// The caller supplies a dedicated, high-entropy server key kept outside SQLite. Reuse it across
/// restarts to verify outstanding codes; replacing it does not revoke sessions or creation tickets.
pub struct AccountAuth {
    code_key: [u8; 32],
    #[cfg(test)]
    time: Option<std::cell::Cell<i64>>,
}

impl AccountAuth {
    pub fn new(code_key: [u8; 32]) -> Self {
        Self {
            code_key,
            #[cfg(test)]
            time: None,
        }
    }

    /// Does not look up the account. Admission spends the request budget and replaces the previous
    /// code before calling mail. Failed, interrupted, expired or superseded sends cannot verify.
    /// Accepts ASCII dot-atom addresses with DNS domains; only the domain is case-insensitive.
    pub fn request_code(
        &self,
        store: &mut Store,
        mail: &mut impl MailDelivery,
        email: &str,
    ) -> Result<CodeRequest> {
        let email = canonical_email(email)?;
        let tx = store.write()?;
        let now = self.now()?;
        prune(&tx, now)?;
        let (count, latest): (i64, Option<i64>) = tx.query_row(
            "SELECT count(*), max(requested_at) FROM email_requests WHERE email = ?1",
            [&email],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let total: i64 =
            tx.query_row("SELECT count(*) FROM email_requests", [], |row| row.get(0))?;
        if count >= REQUESTS_PER_ADDRESS
            || total >= REQUESTS_PER_STORE
            || latest.is_some_and(|latest| latest > now - RESEND_DELAY)
        {
            tx.commit()?;
            return Ok(CodeRequest::Throttled);
        }
        let challenge = random::<16>()?;
        let code = sample_code(|| Ok(u32::from_ne_bytes(random()?)))?;
        let verifier = self
            .code_mac(&email, &challenge, code.expose())
            .finalize()
            .into_bytes();
        tx.execute(
            "INSERT INTO email_requests (email, requested_at) VALUES (?1, ?2)",
            params![email, now],
        )?;
        tx.execute(
            "INSERT INTO email_challenges VALUES (?1, ?2, ?3, ?4, ?5, 0)
             ON CONFLICT(email) DO UPDATE SET id = excluded.id, verifier = excluded.verifier,
                 expires_at = excluded.expires_at, attempts_left = excluded.attempts_left, delivered = 0",
            params![email, challenge, verifier.as_slice(), now + CODE_LIFETIME, CODE_ATTEMPTS],
        )?;
        tx.commit()?;

        if mail.deliver(&email, &code).is_err() {
            return Ok(CodeRequest::Unavailable);
        }
        let tx = store.write()?;
        let changed = tx.execute(
            "UPDATE email_challenges SET delivered = 1 WHERE email = ?1 AND id = ?2 AND expires_at > ?3",
            params![email, challenge, self.now()?],
        )?;
        tx.commit()?;
        Ok(if changed == 1 {
            CodeRequest::Sent(hex::encode(challenge))
        } else {
            CodeRequest::Unavailable
        })
    }

    /// Pass no device credential to enroll a fresh device without existing workspace grants.
    /// A supplied credential must belong to this verified account; it is not an account identifier.
    /// A successful sign-in on an enrolled device replaces that device's previous bearer.
    pub fn verify_code(
        &self,
        store: &mut Store,
        email: &str,
        challenge: &str,
        code: &str,
        device_credential: Option<&str>,
    ) -> Result<VerifiedCode> {
        let email = canonical_email(email)?;
        let mut id = [0; 16];
        hex::decode_to_slice(challenge, &mut id).map_err(|_| Error::Denied)?;
        let tx = store.write()?;
        let now = self.now()?;
        let (verifier, attempts): (Vec<u8>, i64) = tx
            .query_row(
                "SELECT verifier, attempts_left FROM email_challenges
             WHERE email = ?1 AND id = ?2 AND delivered = 1 AND expires_at > ?3",
                params![email, id, now],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        let valid = code.len() == 6
            && code.bytes().all(|byte| byte.is_ascii_digit())
            && self
                .code_mac(&email, &id, code)
                .verify_slice(&verifier)
                .is_ok();
        if valid || attempts == 1 {
            tx.execute("DELETE FROM email_challenges WHERE email = ?1", [&email])?;
        } else {
            tx.execute(
                "UPDATE email_challenges SET attempts_left = attempts_left - 1 WHERE email = ?1",
                [&email],
            )?;
        }
        if !valid {
            tx.commit()?;
            return Err(Error::Denied);
        }
        let outcome = match find_account(&tx, &email)? {
            Some(account) => {
                issue_session(&tx, &account, device_credential).map(VerifiedCode::SignedIn)
            }
            None if device_credential.is_some() => Err(Error::Denied),
            None => {
                let (ticket, digest) = generate_token()?;
                tx.execute(
                    "INSERT INTO creation_tickets VALUES (?1, ?2, ?3)
                     ON CONFLICT(email) DO UPDATE SET digest = excluded.digest, expires_at = excluded.expires_at",
                    params![email, digest, now + TICKET_LIFETIME],
                )?;
                Ok(VerifiedCode::CreationRequired(ticket))
            }
        };
        // Retryable infrastructure failures roll back. A correct code is spent even if device
        // enrollment is refused or a supplied continuity credential does not match the account.
        match outcome {
            Ok(_) | Err(Error::Denied | Error::Capacity(_)) => tx.commit()?,
            _ => {}
        }
        outcome
    }

    /// Leaving the ticket unused creates no account. A successful confirmation consumes it.
    pub fn confirm_creation(&self, store: &mut Store, ticket: &str) -> Result<IssuedSession> {
        let digest = token_digest(ticket)?;
        let tx = store.write()?;
        let email: String = tx
            .query_row(
                "SELECT email FROM creation_tickets WHERE digest = ?1 AND expires_at > ?2",
                params![digest, self.now()?],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        if find_account(&tx, &email)?.is_some() {
            return Err(Error::Denied);
        }
        let count: i64 = tx.query_row("SELECT count(*) FROM accounts", [], |row| row.get(0))?;
        if count >= MAX_ACCOUNTS {
            return Err(Error::Capacity("accounts"));
        }
        let account = new_id();
        tx.execute("INSERT INTO accounts VALUES (?1)", [&account])?;
        tx.execute(
            "INSERT INTO account_emails VALUES (?1, ?2)",
            params![email, account],
        )?;
        let issued = issue_session(&tx, &account, None)?;
        tx.execute("DELETE FROM creation_tickets WHERE email = ?1", [&email])?;
        tx.commit()?;
        Ok(issued)
    }

    /// Run during idle periods if request-driven cleanup is not sufficient.
    pub fn prune_expired(&self, store: &mut Store) -> Result<()> {
        let tx = store.write()?;
        prune(&tx, self.now()?)?;
        tx.commit()?;
        Ok(())
    }

    fn code_mac(&self, email: &str, id: &[u8; 16], code: &str) -> CodeMac {
        let mut mac = CodeMac::new_from_slice(&self.code_key).expect("HMAC accepts any key length");
        mac.update(b"situate-sync/email-sign-in/v1\0");
        mac.update(id);
        mac.update(code.as_bytes());
        mac.update(email.as_bytes());
        mac
    }

    fn now(&self) -> Result<i64> {
        #[cfg(test)]
        if let Some(time) = &self.time {
            return Ok(time.get());
        }
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::InvalidClock)?
            .as_secs();
        i64::try_from(seconds)
            .ok()
            .filter(|now| *now <= i64::MAX - REQUEST_WINDOW)
            .ok_or(Error::InvalidClock)
    }
}

impl Store {
    /// Resolves an opaque bearer, not a caller-supplied account or device ID.
    pub fn authenticate(&self, bearer: &str) -> Result<Session> {
        let digest = token_digest(bearer)?;
        self.db
            .query_row(
                "SELECT account_id, device_id FROM sessions WHERE digest = ?1",
                [digest],
                |row| {
                    Ok(Session {
                        account: row.get(0)?,
                        device: row.get(1)?,
                        digest,
                    })
                },
            )
            .optional()?
            .ok_or(Error::Denied)
    }

    /// Revokes all current bearers for the authenticated account, without changing workspace grants.
    pub fn sign_out_all(&mut self, session: &Session) -> Result<()> {
        let tx = self.write()?;
        check_session(&tx, session)?;
        tx.execute(
            "DELETE FROM sessions WHERE account_id = ?1",
            [&session.account],
        )?;
        tx.commit()?;
        Ok(())
    }
}

fn find_account(tx: &Transaction<'_>, email: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT account_id FROM account_emails WHERE email = ?1",
            [email],
            |row| row.get(0),
        )
        .optional()?)
}

fn issue_session(
    tx: &Transaction<'_>,
    account: &str,
    device_credential: Option<&str>,
) -> Result<IssuedSession> {
    let (bearer, digest) = generate_token()?;
    let (device, new_device_credential) = if let Some(credential) = device_credential {
        let device = tx
            .query_row(
                "SELECT id FROM devices WHERE account_id = ?1 AND credential_digest = ?2",
                params![account, token_digest(credential)?],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        (device, None)
    } else {
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM devices WHERE account_id = ?1",
            [account],
            |row| row.get(0),
        )?;
        if count >= MAX_DEVICES_PER_ACCOUNT {
            return Err(Error::Capacity("devices"));
        }
        let device = new_id();
        let (credential, credential_digest) = generate_token()?;
        tx.execute(
            "INSERT INTO devices VALUES (?1, ?2, ?3)",
            params![account, device, credential_digest],
        )?;
        (device, Some(credential))
    };
    tx.execute(
        "INSERT INTO sessions VALUES (?1, ?2, ?3)
         ON CONFLICT(account_id, device_id) DO UPDATE SET digest = excluded.digest",
        params![digest, account, device],
    )?;
    Ok(IssuedSession {
        bearer,
        new_device_credential,
    })
}

fn prune(tx: &Transaction<'_>, now: i64) -> Result<()> {
    tx.execute(
        "DELETE FROM email_requests WHERE requested_at <= ?1",
        [now - REQUEST_WINDOW],
    )?;
    tx.execute("DELETE FROM email_challenges WHERE expires_at <= ?1", [now])?;
    tx.execute("DELETE FROM creation_tickets WHERE expires_at <= ?1", [now])?;
    Ok(())
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| Error::RandomUnavailable)?;
    Ok(bytes)
}

fn sample_code(mut draw: impl FnMut() -> Result<u32>) -> Result<Secret> {
    const VALUES: u32 = 1_000_000;
    const ACCEPT_BELOW: u32 = u32::MAX - u32::MAX % VALUES;
    loop {
        let sample = draw()?;
        // Reject the incomplete final range so each code has the same number of inputs.
        if sample < ACCEPT_BELOW {
            let digits = sample % VALUES;
            return Ok(Secret(format!("{digits:06}")));
        }
    }
}

fn generate_token() -> Result<(Secret, Digest)> {
    let bytes = random::<32>()?;
    Ok((Secret(hex::encode(bytes)), Sha256::digest(bytes).into()))
}

fn token_digest(token: &str) -> Result<Digest> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(token, &mut bytes).map_err(|_| Error::Denied)?;
    Ok(Sha256::digest(bytes).into())
}

fn canonical_email(email: &str) -> Result<String> {
    let email = email.trim();
    let (local, domain) = email
        .split_once('@')
        .ok_or(Error::Invalid("email address"))?;
    if email.len() > 254
        || local.len() > 64
        || !local.split('.').all(|atom| {
            !atom.is_empty()
                && atom
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&b))
        })
        || !domain.contains('.')
        || !domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(Error::Invalid("email address"));
    }
    // Only the domain is case-insensitive across mail providers.
    Ok(format!("{local}@{}", domain.to_ascii_lowercase()))
}
