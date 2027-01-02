mod http;
mod local_tls;
mod logging;
mod mail;
mod probes;
mod retention;

use std::{
    env,
    io::{self, Write},
    net::{SocketAddrV4, TcpListener},
    path::{Path, PathBuf},
    process::ExitCode,
};

use situate_backend::{Limits, Store};
use tempfile::NamedTempFile;

const USAGE: &str = "Usage: situate-backend --listen <IPv4:PORT> [--initialize] [--ready-file <NEW_PATH>] [--allow-local-http]";

struct Options {
    listen: SocketAddrV4,
    initialize: bool,
    ready_file: Option<PathBuf>,
    allow_local_http: bool,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<Self, &'static str> {
        let (mut listen, mut initialize, mut ready_file) = (None, false, None);
        let mut allow_local_http = false;
        while let Some(flag) = args.next() {
            match flag.to_str() {
                Some("--listen") if listen.is_none() => {
                    listen = Some(
                        args.next()
                            .and_then(|arg| arg.to_str()?.parse().ok())
                            .ok_or(USAGE)?,
                    );
                }
                Some("--initialize") if !initialize => initialize = true,
                Some("--allow-local-http") if !allow_local_http => allow_local_http = true,
                Some("--ready-file") if ready_file.is_none() => {
                    ready_file = Some(path_argument(args.next())?)
                }
                _ => return Err(USAGE),
            }
        }
        Ok(Self {
            listen: listen.ok_or(USAGE)?,
            initialize,
            ready_file,
            allow_local_http,
        })
    }
}

fn path_argument(value: Option<std::ffi::OsString>) -> Result<PathBuf, &'static str> {
    let value =
        value.filter(|value| !value.is_empty() && !value.as_encoded_bytes().starts_with(b"--"));
    value.map(PathBuf::from).ok_or(USAGE)
}

fn write_ready(path: &Path, bound: SocketAddrV4) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = NamedTempFile::new_in(parent)?;
    writeln!(temp, "http://{bound}")?;
    temp.as_file().sync_all()?;
    std::fs::hard_link(temp.path(), path)
}

fn initialization_limits() -> Result<Limits, &'static str> {
    fn bytes(name: &'static str, default: i64) -> Result<i64, &'static str> {
        match env::var(name) {
            Ok(value) if value.bytes().all(|byte| byte.is_ascii_digit()) => value
                .parse::<i64>()
                .ok()
                .filter(|value| *value > 0)
                .ok_or(name),
            Err(env::VarError::NotPresent) => Ok(default),
            _ => Err(name),
        }
    }
    let account_bytes = bytes(
        "SITUATE_SYNC_ACCOUNT_BYTES",
        Limits::default().account_bytes,
    )?;
    let staging_bytes = bytes("SITUATE_SYNC_STAGING_BYTES", account_bytes)?;
    Ok(Limits {
        account_bytes,
        staging_bytes,
    })
}

fn database_url() -> Result<String, &'static str> {
    env::var("SITUATE_SYNC_DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or("SITUATE_SYNC_DATABASE_URL is required")
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let options = Options::parse(env::args_os().skip(1))?;
    let http_config = http::Config::from_env()?;
    let tls = local_tls::from_env()?;
    match (&http_config, tls.is_some(), options.allow_local_http) {
        (http::Config::LocalMail { .. }, true, false) if options.ready_file.is_none() => {}
        (http::Config::LocalMail { .. }, true, _) => {
            return Err(
                "local TLS cannot be combined with --allow-local-http or --ready-file".into(),
            );
        }
        (
            http::Config::LocalMail {
                admin_token: Some(_),
                ..
            },
            false,
            _,
        ) => {
            return Err("the local admin portal requires TLS".into());
        }
        (http::Config::LocalMail { mail, .. }, false, _)
            if matches!(mail.as_ref(), mail::LocalMail::Relay { .. }) =>
        {
            return Err("the local SMTP relay requires HTTPS".into());
        }
        (http::Config::LocalMail { .. }, false, true) if options.listen.ip().is_loopback() => {}
        (http::Config::LocalMail { .. }, false, _) => {
            return Err("local mail requires TLS or --allow-local-http on loopback".into());
        }
        (http::Config::Hosted { .. }, false, false) => {}
        (http::Config::Hosted { .. }, _, _) => {
            return Err("hosted mode cannot use local TLS or --allow-local-http".into());
        }
        (http::Config::ProbesOnly, false, false) => {}
        (http::Config::ProbesOnly, _, _) => {
            return Err("local TLS and --allow-local-http require local mail".into());
        }
    }
    let overlap = match env::var_os("SITUATE_SYNC_OVERLAP") {
        None => None,
        Some(version) if version == "v1" && !options.initialize => {
            let http::Config::Hosted { key, settings } = &http_config else {
                return Err("SITUATE_SYNC_OVERLAP requires hosted mode".into());
            };
            Some(settings.policy(key))
        }
        Some(_) => return Err("SITUATE_SYNC_OVERLAP requires v1 and an initialized store".into()),
    };
    let database_url = database_url()?;
    let limits = options
        .initialize
        .then(initialization_limits)
        .transpose()
        .map_err(|name| format!("{name} must be a positive decimal byte count"))?;
    let transport = if tls.is_some() { "https" } else { "http" };
    let mode = match &http_config {
        http::Config::ProbesOnly => "probes_only",
        http::Config::Hosted { .. } => "hosted",
        http::Config::LocalMail { mail, .. } => mail.backend(),
    };
    tracing::info!(
        event = "service_starting",
        mode,
        transport,
        initialize = options.initialize
    );
    let listener = TcpListener::bind(options.listen)
        .map_err(|error| format!("cannot bind listener: {error}"))?;
    let mut store = match overlap {
        Some(policy) => Store::open_for_overlap(&database_url, policy),
        None => Store::open_for_service_with_limits(&database_url, limits),
    }
    .map_err(|error| {
        tracing::error!(
            event = "store_open_failed",
            reason = error.diagnostic_code()
        );
        format!("cannot open store: {error}")
    })?;
    if store.owns_maintenance()? {
        retention::sweep(&mut store);
    }
    http::serve(
        listener,
        store,
        http_config,
        tls,
        &database_url,
        |listener| {
            if let Some(path) = options.ready_file {
                let std::net::SocketAddr::V4(bound) = listener.local_addr()? else {
                    unreachable!("listener bound to an IPv4 address");
                };
                write_ready(&path, bound).map_err(|error| {
                    io::Error::other(format!("cannot publish readiness: {error}"))
                })?;
            }
            tracing::info!(event = "service_listening", mode, transport);
            Ok(())
        },
    )?;
    Ok(())
}

fn main() -> ExitCode {
    if let Err(error) = logging::init() {
        eprintln!("situate-backend: {error}");
        return ExitCode::FAILURE;
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(event = "service_failed");
            eprintln!("situate-backend: {error}");
            ExitCode::FAILURE
        }
    }
}
