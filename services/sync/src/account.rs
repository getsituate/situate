//! HTTP adapters must enforce source-based admission before dispatching email authentication.
//! Use the peer or a trusted proxy for source identity, never a request-body field. The store's
//! address and mail budgets do not replace this gate.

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
    SignedIn(Secret),
    CreationRequired(Secret),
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
        let now = self.advance_clock(&tx)?;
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
        let now = self.advance_clock(&tx)?;
        let changed = tx.execute(
            "UPDATE email_challenges SET delivered = 1 WHERE email = ?1 AND id = ?2 AND expires_at > ?3",
            params![email, challenge, now],
        )?;
        tx.commit()?;
        Ok(if changed == 1 {
            CodeRequest::Sent(hex::encode(challenge))
        } else {
            CodeRequest::Unavailable
        })
    }

    /// The client must generate 32 bytes with a CSPRNG, hex-encode them and retain the secret
    /// securely before sending it. After fresh email verification, an unbound secret enrolls a
    /// device without existing grants. The same account can reuse its binding to replace that
    /// device's bearer, including after a lost reply. Another account cannot use the binding.
    pub fn verify_code(
        &self,
        store: &mut Store,
        email: &str,
        challenge: &str,
        code: &str,
        device_credential: &str,
    ) -> Result<VerifiedCode> {
        let email = canonical_email(email)?;
        let mut id = [0; 16];
        hex::decode_to_slice(challenge, &mut id).map_err(|_| Error::Denied)?;
        let device_digest = device_digest(device_credential)?;
        self.timed_decision(store, |tx, now| {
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
                    "UPDATE email_challenges SET attempts_left = attempts_left - 1
                     WHERE email = ?1",
                    [&email],
                )?;
            }
            if !valid {
                return Err(Error::Denied);
            }
            match (find_account(tx, &email)?, find_device(tx, &device_digest)?) {
                (Some(account), Some((owner, device))) if account == owner => {
                    issue_session(tx, &account, &device).map(VerifiedCode::SignedIn)
                }
                (_, Some(_)) => Err(Error::Denied),
                (Some(account), None) => {
                    let count: i64 = tx.query_row(
                        "SELECT count(*) FROM devices WHERE account_id = ?1",
                        [&account],
                        |row| row.get(0),
                    )?;
                    if count >= MAX_DEVICES_PER_ACCOUNT {
                        return Err(Error::Capacity("devices"));
                    }
                    let device = enroll_device(tx, &account, &device_digest)?;
                    issue_session(tx, &account, &device).map(VerifiedCode::SignedIn)
                }
                (None, None) => {
                    let (ticket, digest) = generate_token()?;
                    tx.execute(
                        "INSERT INTO creation_tickets VALUES (?1, ?2, ?3, ?4)
                         ON CONFLICT(email) DO UPDATE SET digest = excluded.digest,
                             device_digest = excluded.device_digest, expires_at = excluded.expires_at",
                        params![email, digest, device_digest, now + TICKET_LIFETIME],
                    )?;
                    Ok(VerifiedCode::CreationRequired(ticket))
                }
            }
        })
    }

    /// Confirm with the same device credential used to obtain the ticket. Leaving the ticket
    /// unused creates no account. Successful confirmation consumes it and returns the bearer.
    pub fn confirm_creation(
        &self,
        store: &mut Store,
        ticket: &str,
        device_credential: &str,
    ) -> Result<Secret> {
        let digest = token_digest(ticket)?;
        let device_digest = device_digest(device_credential)?;
        self.timed_decision(store, |tx, now| {
            let email: String = tx
                .query_row(
                    "SELECT email FROM creation_tickets WHERE digest = ?1 AND device_digest = ?2 AND expires_at > ?3",
                    params![digest, device_digest, now],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(Error::Denied)?;
            if find_account(tx, &email)?.is_some() || find_device(tx, &device_digest)?.is_some() {
                return Err(Error::Denied);
            }
            let count: i64 = tx.query_row("SELECT count(*) FROM accounts", [], |row| row.get(0))?;
            if count >= MAX_ACCOUNTS {
                return Err(Error::Capacity("accounts"));
            }
            let account = new_id();
            tx.execute("INSERT INTO accounts VALUES (?1)", [&account])?;
            tx.execute("INSERT INTO account_emails VALUES (?1, ?2)", params![email, account])?;
            let device = enroll_device(tx, &account, &device_digest)?;
            let bearer = issue_session(tx, &account, &device)?;
            tx.execute("DELETE FROM creation_tickets WHERE email = ?1", [&email])?;
            Ok(bearer)
        })
    }

    /// Run during idle periods if request-driven cleanup is not sufficient.
    pub fn prune_expired(&self, store: &mut Store) -> Result<()> {
        self.timed_decision(store, prune)
    }

    fn timed_decision<T>(
        &self,
        store: &mut Store,
        decide: impl FnOnce(&Transaction<'_>, i64) -> Result<T>,
    ) -> Result<T> {
        let tx = store.write()?;
        let now = self.advance_clock(&tx)?;
        let outcome = decide(&tx, now);
        // Commit observed time and consumed attempts even for denials. Infrastructure errors roll back.
        if matches!(&outcome, Ok(_) | Err(Error::Denied | Error::Capacity(_))) {
            tx.commit()?;
        }
        outcome
    }

    fn advance_clock(&self, tx: &Transaction<'_>) -> Result<i64> {
        let now = self.now()?;
        let floor: i64 = tx.query_row("SELECT floor FROM auth_clock WHERE id = 1", [], |row| {
            row.get(0)
        })?;
        if floor > i64::MAX - REQUEST_WINDOW {
            return Err(Error::CorruptData);
        }
        if now < floor {
            return Err(Error::InvalidClock);
        }
        tx.execute("UPDATE auth_clock SET floor = ?1 WHERE id = 1", [now])?;
        Ok(now)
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

fn find_device(tx: &Transaction<'_>, digest: &Digest) -> Result<Option<(String, String)>> {
    Ok(tx
        .query_row(
            "SELECT account_id, id FROM devices WHERE credential_digest = ?1",
            [digest],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

fn enroll_device(tx: &Transaction<'_>, account: &str, digest: &Digest) -> Result<String> {
    let device = new_id();
    tx.execute(
        "INSERT INTO devices VALUES (?1, ?2, ?3)",
        params![account, device, digest],
    )?;
    Ok(device)
}

fn issue_session(tx: &Transaction<'_>, account: &str, device: &str) -> Result<Secret> {
    let (bearer, digest) = generate_token()?;
    tx.execute(
        "INSERT INTO sessions VALUES (?1, ?2, ?3)
         ON CONFLICT(account_id, device_id) DO UPDATE SET digest = excluded.digest",
        params![digest, account, device],
    )?;
    Ok(bearer)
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
    Ok(Sha256::digest(decode_token(token)?).into())
}

fn device_digest(secret: &str) -> Result<Digest> {
    Ok(Sha256::new()
        .chain_update(b"situate-sync/device-continuity/v1\0")
        .chain_update(decode_token(secret)?)
        .finalize()
        .into())
}

fn decode_token(token: &str) -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(token, &mut bytes).map_err(|_| Error::Denied)?;
    Ok(bytes)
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
