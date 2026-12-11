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

const USAGE: &str = "Usage: situate-backend --listen <IPv4:PORT> [--initialize] [--ready-file <NEW_PATH>] [--allow-local-http]\n       situate-backend --migrate-v1-to-v2 <system-identifier>:<database-oid>\n       situate-backend --migrate-v2-to-v3 <system-identifier>:<database-oid>\n       situate-backend --migrate-v3-to-v4 <system-identifier>:<database-oid>\n       situate-backend --migrate-v4-to-v5 <system-identifier>:<database-oid>\n       situate-backend --migrate-v5-to-v6 <system-identifier>:<database-oid>\n       situate-backend --migrate-v6-to-v7 <system-identifier>:<database-oid>\n       situate-backend --migrate-v7-to-v8 <system-identifier>:<database-oid>\n       situate-backend --migrate-v8-to-v9 <system-identifier>:<database-oid>\n       situate-backend --migrate-v9-to-v10 <system-identifier>:<database-oid>\n       situate-backend --migrate-v10-to-v11 <system-identifier>:<database-oid>\n       situate-backend --migrate-v11-to-v12 <system-identifier>:<database-oid>\n       situate-backend --migrate-v12-to-v13 <system-identifier>:<database-oid>\n       situate-backend --migrate-v13-to-v14 <system-identifier>:<database-oid>\n       situate-backend --migrate-v14-to-v15 <system-identifier>:<database-oid>\n       situate-backend --migrate-v15-to-v16 <system-identifier>:<database-oid>";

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
    let mut args = env::args_os().skip(1).peekable();
    let migration = match args.peek().and_then(|arg| arg.to_str()) {
        Some("--migrate-v1-to-v2") => Some((
            Store::migrate_v1_to_v2
                as fn(&str, situate_backend::DatabaseIdentity) -> situate_backend::Result<()>,
            "v1 to v2",
        )),
        Some("--migrate-v2-to-v3") => Some((Store::migrate_v2_to_v3 as _, "v2 to v3")),
        Some("--migrate-v3-to-v4") => Some((Store::migrate_v3_to_v4 as _, "v3 to v4")),
        Some("--migrate-v4-to-v5") => Some((Store::migrate_v4_to_v5 as _, "v4 to v5")),
        Some("--migrate-v5-to-v6") => Some((Store::migrate_v5_to_v6 as _, "v5 to v6")),
        Some("--migrate-v6-to-v7") => Some((Store::migrate_v6_to_v7 as _, "v6 to v7")),
        Some("--migrate-v7-to-v8") => Some((Store::migrate_v7_to_v8 as _, "v7 to v8")),
        Some("--migrate-v8-to-v9") => Some((Store::migrate_v8_to_v9 as _, "v8 to v9")),
        Some("--migrate-v9-to-v10") => Some((Store::migrate_v9_to_v10 as _, "v9 to v10")),
        Some("--migrate-v10-to-v11") => Some((Store::migrate_v10_to_v11 as _, "v10 to v11")),
        Some("--migrate-v11-to-v12") => Some((Store::migrate_v11_to_v12 as _, "v11 to v12")),
        Some("--migrate-v12-to-v13") => Some((Store::migrate_v12_to_v13 as _, "v12 to v13")),
        Some("--migrate-v13-to-v14") => Some((Store::migrate_v13_to_v14 as _, "v13 to v14")),
        Some("--migrate-v14-to-v15") => Some((Store::migrate_v14_to_v15 as _, "v14 to v15")),
        Some("--migrate-v15-to-v16") => Some((Store::migrate_v15_to_v16 as _, "v15 to v16")),
        _ => None,
    };
    if let Some((migrate, step)) = migration {
        args.next();
        let identity = args.next().ok_or(USAGE)?;
        if args.next().is_some() {
            return Err(USAGE.into());
        }
        let expected = identity.to_str().ok_or(USAGE)?.parse()?;
        let url = database_url()?;
        tracing::info!(event = "store_migration_started", step);
        migrate(url.as_str(), expected).map_err(|error| {
            tracing::error!(
                event = "store_migration_failed",
                step,
                reason = error.diagnostic_code()
            );
            format!("cannot migrate store from {step}: {error}")
        })?;
        tracing::info!(event = "store_migrated", step);
        return Ok(());
    }
    let options = Options::parse(args)?;
    let http_config = http::Config::from_env()?;
    let tls = local_tls::from_env()?;
    match (&http_config, tls.is_some(), options.allow_local_http) {
        (http::Config::LocalMail { .. }, true, false) if options.ready_file.is_none() => {}
        (http::Config::LocalMail { .. }, true, _) => {
            return Err(
                "local TLS cannot be combined with --allow-local-http or --ready-file".into(),
            );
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
        (http::Config::ProbesOnly, false, false) => {}
        (http::Config::ProbesOnly, _, _) => {
            return Err("local TLS and --allow-local-http require local mail".into());
        }
    }
    let database_url = database_url()?;
    let limits = options
        .initialize
        .then(initialization_limits)
        .transpose()
        .map_err(|name| format!("{name} must be a positive decimal byte count"))?;
    let transport = if tls.is_some() { "https" } else { "http" };
    let mode = match &http_config {
        http::Config::ProbesOnly => "probes_only",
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
    let mut store =
        Store::open_for_service_with_limits(&database_url, limits).map_err(|error| {
            tracing::error!(
                event = "store_open_failed",
                reason = error.diagnostic_code()
            );
            format!("cannot open store: {error}")
        })?;
    retention::sweep(&mut store);
    if let Some(path) = options.ready_file {
        let std::net::SocketAddr::V4(bound) = listener.local_addr()? else {
            unreachable!("listener bound to an IPv4 address");
        };
        write_ready(&path, bound).map_err(|error| format!("cannot publish readiness: {error}"))?;
    }
    tracing::info!(event = "service_listening", mode, transport);
    http::serve(listener, store, http_config, tls)?;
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
