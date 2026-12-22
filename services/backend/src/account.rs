//! HTTP adapters must enforce source-based admission before dispatching email authentication.
//! Use the peer or a trusted proxy for source identity, never a request-body field. The store's
//! address and mail budgets do not replace this gate.

mod account_deletion;
mod deletion;
mod email;
mod restart;
#[cfg(all(test, feature = "postgres-tests"))]
mod tests;

#[cfg(test)]
#[test]
fn a_code_keeps_leading_zeroes_and_rejects_biased_draws() {
    let mut draws = [4_294_000_000, u32::MAX, 42].into_iter();
    assert_eq!(
        sample_code(|| Ok(draws.next().unwrap())).unwrap().expose(),
        "000042"
    );
    assert!(draws.next().is_none());
}

use std::time::{SystemTime, UNIX_EPOCH};

pub use email::CodeEmail;

use hmac::{Hmac, KeyInit, Mac};
use postgres::Transaction;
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
    /// The caller passes a canonical address before accepting a request for delivery.
    fn allows_recipient(&self, _email: &str) -> bool {
        true
    }

    /// Acknowledge handoff of the six-digit code, not arrival in the inbox. An uncertain handoff is a failure.
    fn deliver(&mut self, email: &str, code: &Secret) -> std::result::Result<(), DeliveryFailed>;

    fn deliver_restart(
        &mut self,
        _email: &str,
        _code: &Secret,
    ) -> std::result::Result<(), DeliveryFailed> {
        Err(DeliveryFailed)
    }
    fn deliver_deletion(
        &mut self,
        _email: &str,
        _code: &Secret,
    ) -> std::result::Result<(), DeliveryFailed> {
        Err(DeliveryFailed)
    }

    fn deliver_account_deletion(
        &mut self,
        _email: &str,
        _code: &Secret,
    ) -> std::result::Result<(), DeliveryFailed> {
        Err(DeliveryFailed)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum CodeRequest {
    /// The public challenge identifier to send back with the code and address.
    Sent(String),
    Throttled {
        retry_after_seconds: i64,
    },
    Unavailable,
}

pub enum VerifiedCode {
    SignedIn(Secret),
    CreationRequired(Secret),
}

/// The caller supplies a dedicated, high-entropy server key kept outside PostgreSQL. Reuse it across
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
    /// Only the domain is folded for lookup. The mail transport decides whether it can send.
    pub fn request_code(
        &self,
        store: &mut Store,
        mail: &mut impl MailDelivery,
        email: &str,
    ) -> Result<CodeRequest> {
        let email = canonical_email(email)?;
        require_allowed(store.allowed_emails.as_deref(), &email)?;
        let mut tx = store.write()?;
        let now = self.advance_clock(&mut tx)?;
        prune(&mut tx, now)?;
        if let Some(retry_after_seconds) =
            spend_email_request(&mut tx, &email, now, MailPurpose::SignIn)?
        {
            tx.commit()?;
            return Ok(CodeRequest::Throttled {
                retry_after_seconds,
            });
        }
        let challenge = random::<16>()?;
        let code = sample_code(|| Ok(u32::from_ne_bytes(random()?)))?;
        let verifier = self
            .code_mac(&email, &challenge, code.expose())
            .finalize()
            .into_bytes();
        tx.execute(
            "INSERT INTO email_challenges VALUES ($1, $2, $3, $4, $5, FALSE)
             ON CONFLICT(email) DO UPDATE SET id = excluded.id, verifier = excluded.verifier,
                 expires_at = excluded.expires_at, attempts_left = excluded.attempts_left, delivered = FALSE",
            &[&email, &challenge.as_slice(), &verifier.as_slice(), &(now + CODE_LIFETIME), &CODE_ATTEMPTS],
        )?;
        tx.commit()?;

        if mail.deliver(&email, &code).is_err() {
            return Ok(CodeRequest::Unavailable);
        }
        let mut tx = store.write()?;
        let now = self.advance_clock(&mut tx)?;
        let changed = tx.execute(
            "UPDATE email_challenges SET delivered = TRUE WHERE email = $1 AND id = $2 AND expires_at > $3",
            &[&email, &challenge.as_slice(), &now],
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
        hostname: Option<&str>,
    ) -> Result<VerifiedCode> {
        check_hostname(hostname)?;
        let email = canonical_email(email)?;
        require_allowed(store.allowed_emails.as_deref(), &email)?;
        let mut id = [0; 16];
        hex::decode_to_slice(challenge, &mut id).map_err(|_| Error::Denied)?;
        let device_digest = device_digest(device_credential)?;
        let outcome = self.timed_decision(store, |tx, now| {
            let row = tx.query_opt(
                "SELECT verifier, attempts_left FROM email_challenges
                 WHERE email = $1 AND id = $2 AND delivered AND expires_at > $3",
                &[&email, &id.as_slice(), &now],
            )?.ok_or(Error::Denied)?;
            let verifier: &[u8] = row.try_get(0)?;
            let attempts: i64 = row.try_get(1)?;
            let valid = code.len() == 6
                && code.bytes().all(|byte| byte.is_ascii_digit())
                && self
                    .code_mac(&email, &id, code)
                    .verify_slice(verifier)
                    .is_ok();
            if !valid {
                // Exhausting the guesses must not unlock an immediate resend.
                let update = if attempts == 1 {
                    "UPDATE email_challenges SET delivered = FALSE WHERE email = $1"
                } else {
                    "UPDATE email_challenges SET attempts_left = attempts_left - 1 WHERE email = $1"
                };
                tx.execute(update, &[&email])?;
                return Err(Error::Denied);
            }
            tx.execute("DELETE FROM email_challenges WHERE email = $1", &[&email])?;
            match (find_account(tx, &email)?, find_device(tx, &device_digest)?) {
                (Some(account), Some((owner, device))) if account == owner => {
                    issue_session(tx, &account, &device, hostname).map(VerifiedCode::SignedIn)
                }
                (_, Some(_)) => Err(Error::Denied),
                (Some(account), None) => {
                    let count: i64 = tx.query_one(
                        "SELECT count(*) FROM devices WHERE account_id = $1",
                        &[&account],
                    )?.try_get(0)?;
                    if count >= MAX_DEVICES_PER_ACCOUNT {
                        return Err(Error::Capacity("devices"));
                    }
                    let device = enroll_device(tx, &account, &device_digest)?;
                    issue_session(tx, &account, &device, hostname).map(VerifiedCode::SignedIn)
                }
                (None, None) => {
                    let (ticket, digest) = generate_token()?;
                    tx.execute(
                        "INSERT INTO creation_tickets VALUES ($1, $2, $3, $4)
                         ON CONFLICT(email) DO UPDATE SET digest = excluded.digest,
                             device_digest = excluded.device_digest, expires_at = excluded.expires_at",
                        &[&email, &digest.as_slice(), &device_digest.as_slice(), &(now + TICKET_LIFETIME)],
                    )?;
                    Ok(VerifiedCode::CreationRequired(ticket))
                }
            }
        })?;
        if matches!(outcome, VerifiedCode::SignedIn(_)) {
            store.refresh_listeners();
        }
        Ok(outcome)
    }

    /// Confirm with the same device credential used to obtain the ticket. Leaving the ticket
    /// unused creates no account. Successful confirmation consumes it and returns the bearer.
    pub fn confirm_creation(
        &self,
        store: &mut Store,
        ticket: &str,
        device_credential: &str,
        hostname: Option<&str>,
    ) -> Result<Secret> {
        check_hostname(hostname)?;
        let allowed = store.allowed_emails.clone();
        let digest = token_digest(ticket)?;
        let device_digest = device_digest(device_credential)?;
        let bearer = self.timed_decision(store, |tx, now| {
            let email: String = tx.query_opt(
                "SELECT email FROM creation_tickets WHERE digest = $1 AND device_digest = $2 AND expires_at > $3",
                &[&digest.as_slice(), &device_digest.as_slice(), &now],
            )?.ok_or(Error::Denied)?.try_get(0)?;
            require_allowed(allowed.as_deref(), &email)?;
            if find_account(tx, &email)?.is_some() || find_device(tx, &device_digest)?.is_some() {
                return Err(Error::Denied);
            }
            let count: i64 = tx.query_one("SELECT count(*) FROM accounts", &[])?.try_get(0)?;
            if count >= MAX_ACCOUNTS {
                return Err(Error::Capacity("accounts"));
            }
            let account = new_id();
            if tx.query_opt("SELECT 1 FROM retired_identifiers WHERE kind = 'account' AND id = $1", &[&account])?.is_some() {
                return Err(Error::Conflict);
            }
            tx.execute("INSERT INTO accounts (id, email) VALUES ($1, $2)", &[&account, &email])?;
            let device = enroll_device(tx, &account, &device_digest)?;
            let bearer = issue_session(tx, &account, &device, hostname)?;
            tx.execute("DELETE FROM creation_tickets WHERE email = $1", &[&email])?;
            Ok(bearer)
        })?;
        store.track(crate::AnalyticsEvent::AccountCreated);
        Ok(bearer)
    }

    /// Run during idle periods if request-driven cleanup is not sufficient.
    pub fn prune_expired(&self, store: &mut Store) -> Result<()> {
        self.timed_decision(store, prune)
    }

    fn timed_decision<T>(
        &self,
        store: &mut Store,
        decide: impl FnOnce(&mut Transaction<'_>, i64) -> Result<T>,
    ) -> Result<T> {
        let mut tx = store.write()?;
        let now = self.advance_clock(&mut tx)?;
        let outcome = decide(&mut tx, now);
        // Commit observed time and consumed attempts even for denials. Infrastructure errors roll back.
        if matches!(&outcome, Ok(_) | Err(Error::Denied | Error::Capacity(_))) {
            tx.commit()?;
        }
        outcome
    }

    fn advance_clock(&self, tx: &mut Transaction<'_>) -> Result<i64> {
        let now = self.now()?;
        let floor: i64 = tx
            .query_one("SELECT auth_floor FROM service_state WHERE id = 1", &[])?
            .try_get(0)?;
        if floor > i64::MAX - REQUEST_WINDOW {
            return Err(Error::CorruptData);
        }
        if now < floor {
            return Err(Error::InvalidClock);
        }
        tx.execute(
            "UPDATE service_state SET auth_floor = $1 WHERE id = 1",
            &[&now],
        )?;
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

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSession {
    pub session_id: String,
    pub hostname: Option<String>,
    pub current: bool,
}

impl Store {
    pub fn account_sessions(&mut self, session: &Session) -> Result<Vec<AccountSession>> {
        let mut tx = self.read()?;
        check_session(&mut tx, session)?;
        tx.query(
            "SELECT s.session_id, d.hostname, s.device_id = $2 AS current
             FROM sessions s JOIN devices d ON (d.account_id, d.id) = (s.account_id, s.device_id)
             WHERE s.account_id = $1 ORDER BY current DESC, s.session_id",
            &[&session.account, &session.device],
        )?
        .into_iter()
        .map(|row| {
            Ok(AccountSession {
                session_id: row.try_get(0)?,
                hostname: row.try_get(1)?,
                current: row.try_get(2)?,
            })
        })
        .collect()
    }

    pub fn sign_out_session(&mut self, session: &Session, session_id: &str) -> Result<()> {
        session_id
            .parse::<situate_sync_protocol::UuidV4>()
            .map_err(|_| Error::Invalid("session ID"))?;
        let mut tx = self.write()?;
        check_session(&mut tx, session)?;
        if tx.execute(
            "DELETE FROM sessions WHERE account_id = $1 AND device_id <> $2 AND session_id = $3",
            &[&session.account, &session.device, &session_id],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        tx.commit()?;
        self.refresh_listeners();
        Ok(())
    }

    /// Resolves an opaque bearer, not a caller-supplied account or device ID.
    pub fn authenticate(&self, bearer: &str) -> Result<Session> {
        let digest = token_digest(bearer)?;
        let row = self
            .db
            .borrow_mut()
            .query_opt(
                "SELECT s.account_id, s.device_id, a.email FROM sessions s
                 JOIN accounts a ON a.id = s.account_id WHERE s.digest = $1",
                &[&digest.as_slice()],
            )?
            .ok_or(Error::Denied)?;
        require_allowed(self.allowed_emails.as_deref(), row.try_get(2)?)?;
        Ok(Session {
            account: row.try_get(0)?,
            device: row.try_get(1)?,
            digest,
        })
    }

    pub fn sign_out(&mut self, session: &Session) -> Result<()> {
        let mut tx = self.write()?;
        check_session(&mut tx, session)?;
        tx.execute(
            "DELETE FROM sessions WHERE digest = $1",
            &[&session.digest.as_slice()],
        )?;
        tx.commit()?;
        self.refresh_listeners();
        Ok(())
    }

    /// Revokes all current bearers for the authenticated account, without changing workspace grants.
    pub fn sign_out_all(&mut self, session: &Session) -> Result<()> {
        let mut tx = self.write()?;
        check_session(&mut tx, session)?;
        tx.execute(
            "DELETE FROM sessions WHERE account_id = $1",
            &[&session.account],
        )?;
        tx.commit()?;
        self.refresh_listeners();
        Ok(())
    }
}

fn address(tx: &mut Transaction<'_>, account: &str) -> Result<String> {
    Ok(tx
        .query_opt("SELECT email FROM accounts WHERE id = $1", &[&account])?
        .ok_or(Error::CorruptData)?
        .try_get(0)?)
}

fn find_account(tx: &mut Transaction<'_>, email: &str) -> Result<Option<String>> {
    Ok(tx
        .query_opt("SELECT id FROM accounts WHERE email = $1", &[&email])?
        .map(|row| row.try_get(0))
        .transpose()?)
}

fn find_device(tx: &mut Transaction<'_>, digest: &Digest) -> Result<Option<(String, String)>> {
    Ok(tx
        .query_opt(
            "SELECT account_id, id FROM devices WHERE credential_digest = $1",
            &[&digest.as_slice()],
        )?
        .map(|row| Ok::<_, postgres::Error>((row.try_get(0)?, row.try_get(1)?)))
        .transpose()?)
}

fn enroll_device(tx: &mut Transaction<'_>, account: &str, digest: &Digest) -> Result<String> {
    let device = new_id();
    tx.execute(
        "INSERT INTO devices VALUES ($1, $2, $3)",
        &[&account, &device, &digest.as_slice()],
    )?;
    Ok(device)
}

fn check_hostname(hostname: Option<&str>) -> Result<()> {
    if hostname.is_some_and(|name| !situate_sync_protocol::valid_hostname(name)) {
        return Err(Error::Invalid("hostname"));
    }
    Ok(())
}

fn issue_session(
    tx: &mut Transaction<'_>,
    account: &str,
    device: &str,
    hostname: Option<&str>,
) -> Result<Secret> {
    tx.execute(
        "UPDATE devices SET hostname = $3 WHERE account_id = $1 AND id = $2 AND hostname IS DISTINCT FROM $3",
        &[&account, &device, &hostname],
    )?;
    let (bearer, digest) = generate_token()?;
    tx.execute(
        "INSERT INTO sessions (session_id, digest, account_id, device_id) VALUES ($1, $2, $3, $4)
         ON CONFLICT(account_id, device_id) DO UPDATE SET session_id = excluded.session_id, digest = excluded.digest",
        &[&new_id(), &digest.as_slice(), &account, &device],
    )?;
    Ok(bearer)
}

enum MailPurpose {
    SignIn,
    Verification,
}

// All purposes share the rolling budgets. Only sign-in resends depend on an outstanding code.
fn spend_email_request(
    tx: &mut Transaction<'_>,
    email: &str,
    now: i64,
    purpose: MailPurpose,
) -> Result<Option<i64>> {
    let row = tx.query_one(
        "SELECT count(*) AS total, min(requested_at) AS first_send,
                count(*) FILTER (WHERE email = $1) AS address_count,
                min(requested_at) FILTER (WHERE email = $1) AS first_for_address,
                max(requested_at) FILTER (WHERE email = $1) AS latest_for_address,
                (SELECT expires_at FROM email_challenges WHERE email = $1) AS sign_in_expiry
         FROM email_requests",
        &[&email],
    )?;
    let mut next = now;
    if row.try_get::<_, i64>("total")? >= REQUESTS_PER_STORE {
        next = next.max(row.try_get::<_, i64>("first_send")? + REQUEST_WINDOW);
    }
    if row.try_get::<_, i64>("address_count")? >= REQUESTS_PER_ADDRESS {
        next = next.max(row.try_get::<_, i64>("first_for_address")? + REQUEST_WINDOW);
    }
    let previous = match purpose {
        MailPurpose::SignIn => row
            .try_get::<_, Option<i64>>("sign_in_expiry")?
            .map(|expires| expires - CODE_LIFETIME),
        MailPurpose::Verification => row.try_get::<_, Option<i64>>("latest_for_address")?,
    };
    if let Some(sent) = previous {
        next = next.max(sent + RESEND_DELAY);
    }
    if next > now {
        return Ok(Some(next - now));
    }
    tx.execute(
        "INSERT INTO email_requests (email, requested_at) VALUES ($1, $2)",
        &[&email, &now],
    )?;
    Ok(None)
}

fn prune(tx: &mut Transaction<'_>, now: i64) -> Result<()> {
    tx.execute(
        "DELETE FROM email_requests WHERE requested_at <= $1",
        &[&(now - REQUEST_WINDOW)],
    )?;
    tx.execute(
        "DELETE FROM email_challenges WHERE expires_at <= $1",
        &[&now],
    )?;
    tx.execute(
        "DELETE FROM creation_tickets WHERE expires_at <= $1",
        &[&now],
    )?;
    tx.execute(
        "DELETE FROM account_deletion_challenges c WHERE expires_at <= $1 OR NOT EXISTS (
            SELECT 1 FROM sessions s WHERE s.digest = c.session_digest
                AND s.account_id = c.account_id AND s.device_id = c.device_id)",
        &[&now],
    )?;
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

fn require_allowed(allowed: Option<&std::collections::HashSet<String>>, email: &str) -> Result<()> {
    if allowed.is_some_and(|emails| !emails.contains(email)) {
        return Err(Error::Denied);
    }
    Ok(())
}

fn canonical_email(email: &str) -> Result<String> {
    situate_sync_protocol::canonical_account_email(email).ok_or(Error::Invalid("email address"))
}
