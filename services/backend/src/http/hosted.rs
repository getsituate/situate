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
    posthog_token: Option<String>,
    smtp: Smtp,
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
    pub(super) posthog_token: Option<String>,
}

impl Settings {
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
            posthog_token,
            smtp,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Peer(SocketAddr);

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
    fn new(peer: IpAddr) -> Option<Self> {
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

    pub(super) fn protect(self, router: Router) -> Router {
        router.layer(middleware::from_fn_with_state(self, check))
    }
}

#[derive(Clone)]
pub(super) struct Source {
    budget: Arc<Mutex<IngressAdmission>>,
    peer: SocketAddr,
    ip: IpAddr,
}

impl Source {
    fn admission(&self) -> HttpResult<std::sync::MutexGuard<'_, IngressAdmission>> {
        self.budget
            .lock()
            .map_err(|_| HttpError(StatusCode::SERVICE_UNAVAILABLE))
    }

    pub(super) fn spend(&self) -> HttpResult<()> {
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

async fn check(
    State(ingress): State<Ingress>,
    mut request: Request,
    next: Next,
) -> HttpResult<Response> {
    let forbidden = HttpError(StatusCode::FORBIDDEN);
    let Some(ConnectInfo(Peer(peer))) = request.extensions().get::<ConnectInfo<Peer>>().copied()
    else {
        return Err(forbidden);
    };
    let mut values = request.headers().get_all("x-situate-source").iter();
    let ip = values
        .next()
        .and_then(|value| value.to_str().ok()?.parse().ok());
    if values.next().is_some() {
        return Err(forbidden);
    }
    let path = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("", MatchedPath::as_str);
    let source = Source {
        budget: if path == super::REPORT_PATH {
            ingress.reports
        } else {
            ingress.accounts
        },
        peer,
        ip: ip.ok_or(forbidden)?,
    };
    if path.starts_with("/v1/account/") {
        source.spend()?;
    } else {
        source
            .admission()?
            .verify_source(Some(peer), Some(source.ip))
            .map_err(|_| HttpError(StatusCode::FORBIDDEN))?;
        request.extensions_mut().insert(source);
    }
    Ok(next.run(request).await)
}

#[cfg(test)]
mod tests;
