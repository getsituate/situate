mod flow;

use std::{
    collections::HashSet,
    fmt::Write as _,
    fs::{self, File, TryLockError},
    path::Path,
    sync::Mutex,
};

use rand::{RngCore, rngs::OsRng};
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use flow::{Challenge, LIFETIME, SignIn};

use super::{Action, Failure, Reason, Reply, local_http::LocalHttp};
use crate::device_secret::{Error as SecretError, Store};

type Secret = [u8; 32];
pub(super) const VAULT: Store = Store::new(
    "dev.situate.sync-account.local.v1",
    "Situate local sync account",
);
const MAX_BODY_BYTES: usize = 4096;

pub(super) trait Vault {
    fn read(&self, key: &str) -> Result<Option<Secret>, Reason>;
    fn write(&self, key: &str, secret: &Secret) -> Result<(), Reason>;
    fn remove(&self, key: &str) -> Result<(), Reason>;
}

impl Vault for Store {
    fn read(&self, key: &str) -> Result<Option<Secret>, Reason> {
        match self.get(key) {
            Ok(secret) => Ok(Some(secret)),
            Err(SecretError::Missing) => Ok(None),
            Err(_) => Err(Reason::Storage),
        }
    }

    fn write(&self, key: &str, secret: &Secret) -> Result<(), Reason> {
        self.set(key, secret).map_err(|_| Reason::Storage)
    }

    fn remove(&self, key: &str) -> Result<(), Reason> {
        self.delete(key).map_err(|_| Reason::Storage)
    }
}

pub(super) struct Client {
    pub(super) http: LocalHttp,
    worktree: String,
    sign_in: SignIn,
    retired: Mutex<HashSet<String>>,
}

pub(super) enum Prepared {
    Complete(Reply),
    RequestCode {
        email: String,
        token: CancellationToken,
    },
    UseAccount(Action),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeResponse {
    challenge_id: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Verified {
    CreationRequired { ticket: String },
    SignedIn { bearer: String },
}

#[derive(Deserialize)]
struct Created {
    bearer: String,
}

impl Client {
    pub(super) fn new(http: LocalHttp, worktree: &[u8]) -> Self {
        Self {
            http,
            worktree: format!("{:x}", Sha256::digest(worktree)),
            sign_in: SignIn::default(),
            retired: Mutex::new(HashSet::new()),
        }
    }

    pub(super) fn prepare(&self, action: Action) -> Result<Prepared, Failure> {
        match action {
            Action::Availability => Ok(Prepared::Complete(Reply::Availability { available: true })),
            Action::Cancel => {
                self.sign_in.cancel()?;
                Ok(Prepared::Complete(Reply::Cancelled))
            }
            Action::RequestCode { email } => Ok(Prepared::RequestCode {
                email,
                token: self.sign_in.start()?,
            }),
            action => Ok(Prepared::UseAccount(action)),
        }
    }

    pub(super) async fn perform(
        &self,
        data: &Path,
        vault: &impl Vault,
        request: Prepared,
    ) -> Result<Reply, Failure> {
        let request = match request {
            Prepared::Complete(reply) => return Ok(reply),
            Prepared::RequestCode { email, token } => {
                return self.request_code(data, &email, &token).await;
            }
            Prepared::UseAccount(action) => action,
        };
        let email = match &request {
            Action::Availability | Action::Cancel | Action::RequestCode { .. } => unreachable!(),
            Action::VerifyCode { email, .. }
            | Action::ConfirmCreation { email, .. }
            | Action::Session { email }
            | Action::SignOutAll { email } => canonical_email(email)?,
        };
        let _lock = self.lock(data)?;
        let scope = format!("{}:{:x}", self.worktree, Sha256::digest(email.as_bytes()));
        let continuity = format!("{scope}:continuity");
        let session = format!("{scope}:bearer");
        let retirement = data
            .join("sync-account-local-v1")
            .join(format!("retired-{}", scope.replace(':', "-")));

        match request {
            Action::Availability | Action::Cancel | Action::RequestCode { .. } => unreachable!(),
            Action::VerifyCode {
                challenge_id, code, ..
            } => {
                if !is_hex(&challenge_id, 32)
                    || code.len() != 6
                    || !code.bytes().all(|b| b.is_ascii_digit())
                {
                    return Err(Reason::InvalidInput.into());
                }
                let (token, deadline, _) = self.sign_in.admitted(&email, &challenge_id, false)?;
                let credential = self.continuity(vault, &continuity)?;
                let ticket_deadline = Instant::now() + LIFETIME;
                let request = self
                    .post("/v1/account/verify-code")
                    .json(&serde_json::json!({
                        "email": email, "challengeId": challenge_id, "code": code,
                        "deviceCredential": encode_secret(&credential),
                    }));
                let response = sign_in_reply(&token, deadline, request)
                    .await
                    .and_then(|data| decode(&data));
                match response {
                    Ok(Verified::CreationRequired { ticket }) => {
                        let ticket = decode_secret(&ticket);
                        self.sign_in.update(
                            &token,
                            ticket.as_ref().ok().copied().map(|ticket| Challenge {
                                email,
                                id: challenge_id,
                                deadline: ticket_deadline,
                                ticket: Some(ticket),
                            }),
                        )?;
                        ticket?;
                        Ok(Reply::CreationRequired)
                    }
                    Ok(Verified::SignedIn { bearer }) => {
                        self.sign_in.update(&token, None)?;
                        self.save_session(vault, &session, &retirement, &bearer)
                    }
                    Err(Reason::Rejected) => Err(Reason::Rejected.into()),
                    Err(error) => {
                        self.sign_in.update(&token, None)?;
                        Err(error.into())
                    }
                }
            }
            Action::ConfirmCreation { challenge_id, .. } => {
                let (token, deadline, ticket) =
                    self.sign_in.admitted(&email, &challenge_id, true)?;
                // A lost response must be resolved with a fresh code, not another confirmation.
                self.sign_in.update(&token, None)?;
                let ticket = ticket.ok_or(Reason::Rejected)?;
                let credential = vault.read(&continuity)?.ok_or(Reason::Storage)?;
                let request = self.post("/v1/account/confirm-creation").json(&serde_json::json!({
                    "ticket": encode_secret(&ticket), "deviceCredential": encode_secret(&credential),
                }));
                let result: Created = decode(&sign_in_reply(&token, deadline, request).await?)?;
                self.sign_in.update(&token, None)?;
                self.save_session(vault, &session, &retirement, &result.bearer)
            }
            Action::Session { .. } => Ok(Reply::Session {
                has_saved_session: !self.is_retired(&session, &retirement)?
                    && vault.read(&session)?.is_some(),
            }),
            Action::SignOutAll { .. } => {
                if self.is_retired(&session, &retirement)? {
                    return Err(Reason::SessionExpired.into());
                }
                let bearer = vault.read(&session)?.ok_or(Reason::SessionExpired)?;
                self.sign_in.cancel_for(&email)?;
                let request = self
                    .post("/v1/account/sign-out-all")
                    .bearer_auth(encode_secret(&bearer));
                match body(request, StatusCode::NO_CONTENT).await {
                    Ok(_) => Ok(Reply::SignedOutAll {
                        credential_cleanup_pending: self.retire_session(
                            vault,
                            &session,
                            &retirement,
                        ),
                    }),
                    Err(Reason::SessionExpired) => Err(Failure {
                        credential_cleanup_pending: self.retire_session(
                            vault,
                            &session,
                            &retirement,
                        ),
                        ..Reason::SessionExpired.into()
                    }),
                    Err(error) => Err(error.into()),
                }
            }
        }
    }

    async fn request_code(
        &self,
        data: &Path,
        email: &str,
        token: &CancellationToken,
    ) -> Result<Reply, Failure> {
        if token.is_cancelled() {
            return Err(Reason::Cancelled.into());
        }
        let email = canonical_email(email)?;
        let _lock = self.lock(data)?;
        let deadline = Instant::now() + LIFETIME;
        let request = self
            .post("/v1/account/email-code")
            .json(&serde_json::json!({"email": email}));
        let result: CodeResponse = decode(&sign_in_reply(token, deadline, request).await?)?;
        if !is_hex(&result.challenge_id, 32) {
            return Err(Reason::InvalidResponse.into());
        }
        self.sign_in.update(
            token,
            Some(Challenge {
                email,
                id: result.challenge_id.clone(),
                deadline,
                ticket: None,
            }),
        )?;
        Ok(Reply::CodeSent {
            challenge_id: result.challenge_id,
        })
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.http.request(Method::POST, path)
    }

    fn lock(&self, data: &Path) -> Result<File, Reason> {
        let directory = data.join("sync-account-local-v1");
        fs::create_dir_all(&directory).map_err(|_| Reason::Storage)?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join(&self.worktree))
            .map_err(|_| Reason::Storage)?;
        // Serialize read/create and session replacement across app processes, not just windows.
        file.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => Reason::Busy,
            TryLockError::Error(_) => Reason::Storage,
        })?;
        Ok(file)
    }

    fn continuity(&self, vault: &impl Vault, key: &str) -> Result<Secret, Reason> {
        if let Some(secret) = vault.read(key)? {
            return Ok(secret);
        }
        let mut secret = [0; 32];
        OsRng
            .try_fill_bytes(&mut secret)
            .map_err(|_| Reason::Storage)?;
        vault.write(key, &secret)?;
        Ok(secret)
    }

    fn is_retired(&self, key: &str, marker: &Path) -> Result<bool, Reason> {
        Ok(self
            .retired
            .lock()
            .map_err(|_| Reason::Storage)?
            .contains(key)
            || marker.try_exists().map_err(|_| Reason::Storage)?)
    }

    fn retire_session(&self, vault: &impl Vault, key: &str, marker: &Path) -> bool {
        if vault.remove(key).is_ok() {
            return false;
        }
        // Keep an unusable bearer from becoming the saved session again after restart.
        if File::create(marker)
            .and_then(|file| file.sync_all())
            .is_err()
        {
            self.retired
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(key.to_owned());
        }
        true
    }

    fn save_session(
        &self,
        vault: &impl Vault,
        key: &str,
        marker: &Path,
        bearer: &str,
    ) -> Result<Reply, Failure> {
        vault.write(key, &decode_secret(bearer)?)?;
        match fs::remove_file(marker) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(Reason::Storage.into()),
        }
        self.retired
            .lock()
            .map_err(|_| Reason::Storage)?
            .remove(key);
        Ok(Reply::SignedIn)
    }
}

async fn sign_in_reply(
    token: &CancellationToken,
    deadline: Instant,
    request: reqwest::RequestBuilder,
) -> Result<Vec<u8>, Reason> {
    if Instant::now() >= deadline {
        return Err(Reason::Expired);
    }
    tokio::select! {
        biased;
        () = token.cancelled() => Err(Reason::Cancelled),
        result = body(request, StatusCode::OK) => result,
    }
}

fn canonical_email(raw: &str) -> Result<String, Reason> {
    let (local, domain) = raw.trim().split_once('@').ok_or(Reason::InvalidInput)?;
    // Match the server's dot-atom local part without folding case; the fixed domain is already valid.
    if !domain.eq_ignore_ascii_case("example.test")
        || local.len() > 64
        || !local.split('.').all(|atom| {
            !atom.is_empty()
                && atom
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&b))
        })
    {
        return Err(Reason::InvalidInput);
    }
    Ok(format!("{local}@example.test"))
}

fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn encode_secret(secret: &Secret) -> String {
    let mut hex = String::with_capacity(64);
    for byte in secret {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn decode_secret(hex: &str) -> Result<Secret, Reason> {
    if !is_hex(hex, 64) {
        return Err(Reason::InvalidResponse);
    }
    let mut secret = [0; 32];
    for (index, byte) in secret.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16)
            .map_err(|_| Reason::InvalidResponse)?;
    }
    Ok(secret)
}

async fn body(request: reqwest::RequestBuilder, expected: StatusCode) -> Result<Vec<u8>, Reason> {
    let network_error = |error: reqwest::Error| {
        if error.is_timeout() {
            Reason::Timeout
        } else {
            Reason::RequestFailed
        }
    };
    let mut response = request.send().await.map_err(network_error)?;
    if response.status() != expected {
        return Err(match response.status() {
            StatusCode::BAD_REQUEST => Reason::InvalidInput,
            StatusCode::UNAUTHORIZED => Reason::SessionExpired,
            StatusCode::FORBIDDEN => Reason::Rejected,
            StatusCode::CONFLICT => Reason::Conflict,
            StatusCode::TOO_MANY_REQUESTS => Reason::Throttled,
            StatusCode::REQUEST_TIMEOUT => Reason::Timeout,
            StatusCode::SERVICE_UNAVAILABLE => Reason::Unavailable,
            status if status.is_server_error() => Reason::RequestFailed,
            _ => Reason::InvalidResponse,
        });
    }
    let limit = if expected == StatusCode::NO_CONTENT {
        0
    } else {
        MAX_BODY_BYTES
    };
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(Reason::InvalidResponse);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if chunk.len() > limit - body.len() {
            return Err(Reason::InvalidResponse);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn decode<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, Reason> {
    serde_json::from_slice(body).map_err(|_| Reason::InvalidResponse)
}

#[cfg(test)]
mod tests;
