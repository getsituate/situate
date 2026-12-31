use std::{
    collections::HashSet,
    fs::File,
    io::Read,
    net::{IpAddr, SocketAddr},
    num::{NonZeroU32, NonZeroUsize},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    extract::{ConnectInfo, MatchedPath, Request, State, connect_info::Connected},
    http::StatusCode,
    middleware::{self, Next},
    response::Response,
    serve::IncomingStream,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use situate_backend::hosted_accounts::{
    AdmissionDenied, HostedSmtp, HostedSmtpConfig, IngressAdmission,
};
use situate_sync_protocol::canonical_account_email;

use super::{HttpError, HttpResult, write_deadline::WriteDeadline};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostedFile {
    trusted_peer: IpAddr,
    allowed_emails: AllowedEmails,
    #[serde(default, deserialize_with = "configured_address")]
    admin_email: Option<String>,
    posthog_token: Option<String>,
    smtp: Smtp,
}

fn configured_address<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<String>, D::Error> {
    let raw = String::deserialize(input)?;
    admin_address(&raw)
        .map(Some)
        .ok_or_else(|| serde::de::Error::custom("invalid admin address"))
}

pub(super) fn admin_address(raw: &str) -> Option<String> {
    if raw.contains(['*', '?']) || raw.chars().any(char::is_control) {
        return None;
    }
    let email = canonical_account_email(raw)?;
    email.parse::<lettre::Address>().ok()?;
    Some(email)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AllowedEmails {
    Mode(String),
    List(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Smtp {
    host: String,
    port: u16,
    ca_der_base64: String,
    sender: String,
    username: String,
    password: String,
}

pub(crate) struct Settings {
    pub(super) ingress: Ingress,
    pub(super) allowed_emails: Option<HashSet<String>>,
    pub(super) smtp: HostedSmtp,
    pub(super) admin_email: Option<String>,
    pub(super) posthog_token: Option<String>,
}

impl Settings {
    pub(crate) fn policy(&self, key: &[u8; 32]) -> [u8; 32] {
        use hmac::{Hmac, KeyInit, Mac};
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key).expect("fixed key");
        mac.update(b"situate-sync/overlap/v1\0");
        let allowed = self.allowed_emails.as_ref().map(|emails| {
            let mut list = emails.iter().collect::<Vec<_>>();
            list.sort_unstable();
            list
        });
        mac.update(&serde_json::to_vec(&(allowed, &self.admin_email)).expect("email strings"));
        mac.finalize().into_bytes().into()
    }

    pub(super) fn load(path: &Path) -> Result<Self, &'static str> {
        const ERROR: &str = "invalid SITUATE_SYNC_HOSTED_FILE";
        const MAX_BYTES: u64 = 64 * 1024;
        let file = File::open(path).map_err(|_| ERROR)?;
        if !file.metadata().map_err(|_| ERROR)?.is_file() {
            return Err(ERROR);
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ERROR)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(ERROR);
        }
        let HostedFile {
            trusted_peer,
            allowed_emails,
            admin_email,
            posthog_token,
            smtp,
        } = serde_json::from_slice(&bytes).map_err(|_| ERROR)?;
        if let Some(token) = &posthog_token {
            let suffix = token.strip_prefix("phc_").ok_or(ERROR)?;
            if !(20..=200).contains(&suffix.len())
                || !suffix.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                return Err(ERROR);
            }
        }
        let ingress = Ingress::new(trusted_peer).ok_or(ERROR)?;
        let allowed_emails = match allowed_emails {
            AllowedEmails::Mode(mode) if mode == "all" => None,
            AllowedEmails::List(emails) if !emails.is_empty() => {
                let mut allowed = HashSet::new();
                for raw in emails {
                    let email = canonical_account_email(&raw).ok_or(ERROR)?;
                    email.parse::<lettre::Address>().map_err(|_| ERROR)?;
                    allowed.insert(email);
                }
                Some(allowed)
            }
            _ => return Err(ERROR),
        };
        let ca_der = STANDARD.decode(smtp.ca_der_base64).map_err(|_| ERROR)?;
        let smtp = HostedSmtpConfig {
            host: &smtp.host,
            port: smtp.port,
            ca_der: &ca_der,
            sender: &smtp.sender,
            username: &smtp.username,
            password: &smtp.password,
        }
        .build()
        .map_err(|_| ERROR)?;
        Ok(Self {
            ingress,
            allowed_emails,
            admin_email,
            posthog_token,
            smtp,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Peer(pub(super) SocketAddr);

impl Connected<IncomingStream<'_, WriteDeadline<tokio::net::TcpListener>>> for Peer {
    fn connect_info(stream: IncomingStream<'_, WriteDeadline<tokio::net::TcpListener>>) -> Self {
        Self(*stream.remote_addr())
    }
}

#[derive(Clone)]
pub(super) struct Ingress {
    accounts: Arc<Mutex<IngressAdmission>>,
    reports: Arc<Mutex<IngressAdmission>>,
}

impl Ingress {
    pub(super) fn new(peer: IpAddr) -> Option<Self> {
        let budget = |seconds, attempts| {
            let admission = IngressAdmission::for_peer(
                peer,
                Duration::from_secs(seconds),
                NonZeroU32::new(attempts)?,
                NonZeroUsize::new(4096)?,
            )?;
            Some(Arc::new(Mutex::new(admission)))
        };
        Some(Self {
            accounts: budget(60, 60)?,
            reports: budget(3600, 5)?,
        })
    }

    #[cfg(test)]
    pub(super) fn protect(self, router: Router) -> Router {
        self.protect_with::<()>(router, None)
    }

    pub(super) fn protect_with<M: Send + 'static>(
        self,
        router: Router,
        shared: Option<super::AccountState<M>>,
    ) -> Router {
        router.layer(middleware::from_fn_with_state((self, shared), check::<M>))
    }
}

#[derive(Clone)]
pub(super) struct Source {
    kind: &'static str,
    budget: Arc<Mutex<IngressAdmission>>,
    peer: SocketAddr,
    pub(super) ip: IpAddr,
}

impl Source {
    fn admission(&self) -> HttpResult<std::sync::MutexGuard<'_, IngressAdmission>> {
        self.budget
            .lock()
            .map_err(|_| HttpError(StatusCode::SERVICE_UNAVAILABLE))
    }

    pub(super) fn spend(&self, store: &mut situate_backend::Store) -> HttpResult<()> {
        if !store.overlaps() {
            return self.spend_local();
        }
        let admission = self.admission()?.clone();
        match admission.admit_shared(store, self.kind, self.peer, self.ip) {
            Ok(true) => Ok(()),
            Ok(false) => Err(HttpError(StatusCode::TOO_MANY_REQUESTS)),
            Err(situate_backend::Error::Denied) => Err(HttpError(StatusCode::FORBIDDEN)),
            Err(_) => Err(HttpError(StatusCode::SERVICE_UNAVAILABLE)),
        }
    }

    fn spend_local(&self) -> HttpResult<()> {
        self.admission()?
            .admit(Some(self.peer), Some(self.ip))
            .map_err(|error| {
                HttpError(match error {
                    AdmissionDenied::UntrustedSource => StatusCode::FORBIDDEN,
                    AdmissionDenied::RateLimited => StatusCode::TOO_MANY_REQUESTS,
                })
            })
    }
}

pub(super) fn single_header(headers: &axum::http::HeaderMap, name: &str, expected: &str) -> bool {
    let mut values = headers.get_all(name).iter();
    values.next().is_some_and(|value| value == expected) && values.next().is_none()
}

async fn check<M: Send + 'static>(
    State((ingress, shared)): State<(Ingress, Option<super::AccountState<M>>)>,
    mut request: Request,
    next: Next,
) -> HttpResult<Response> {
    let forbidden = HttpError(StatusCode::FORBIDDEN);
    let Some(ConnectInfo(Peer(peer))) = request.extensions().get::<ConnectInfo<Peer>>().copied()
    else {
        return Err(forbidden);
    };
    let mut values = request.headers().get_all("x-situate-source").iter();
    let ip: Option<IpAddr> = values
        .next()
        .and_then(|value| value.to_str().ok()?.parse().ok());
    if values.next().is_some() {
        return Err(forbidden);
    }
    let path = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("", MatchedPath::as_str);
    let headers = request.headers();
    let admin_route = path == "/" || path.starts_with("/assets/") || path.starts_with("/api/");
    if admin_route {
        if !single_header(headers, "host", "admin.getsituate.com")
            || !single_header(headers, "x-situate-admin", "1")
            || request.uri().authority().is_some()
            || request.uri().query().is_some()
        {
            return Err(HttpError(StatusCode::NOT_FOUND));
        }
    } else if headers.contains_key("x-situate-admin")
        || headers.get_all("host").iter().any(|value| {
            value
                .to_str()
                .ok()
                .and_then(|host| host.split(':').next())
                .is_some_and(|host| host.eq_ignore_ascii_case("admin.getsituate.com"))
        })
    {
        return Err(HttpError(StatusCode::NOT_FOUND));
    }
    let (kind, budget) = if path == super::REPORT_PATH {
        ("reports", ingress.reports)
    } else {
        ("accounts", ingress.accounts)
    };
    let source = Source {
        kind,
        budget,
        peer,
        ip: ip.ok_or(forbidden)?.to_canonical(),
    };
    source
        .admission()?
        .verify_source(Some(peer), Some(source.ip))
        .map_err(|_| HttpError(StatusCode::FORBIDDEN))?;
    if path.starts_with("/v1/account/") {
        if let Some(state) = shared {
            tokio::time::timeout(
                super::REQUEST_TIMEOUT,
                super::blocking(state, move |account| source.spend(&mut account.store)),
            )
            .await
            .map_err(|_| HttpError(StatusCode::SERVICE_UNAVAILABLE))??;
        } else {
            source.spend_local()?;
        }
    } else {
        if admin_route {
            request.extensions_mut().insert(source.ip);
        }
        request.extensions_mut().insert(source);
    }
    Ok(next.run(request).await)
}

#[cfg(test)]
mod tests;
