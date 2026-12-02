mod http;
mod mail;
mod probes;

use std::{
    env,
    io::{self, Write},
    net::{SocketAddrV4, TcpListener},
    path::{Path, PathBuf},
    process::ExitCode,
};

use situate_sync::{Limits, Store};
use tempfile::NamedTempFile;

const USAGE: &str =
    "Usage: situate-sync --listen <IPv4:PORT> [--initialize] [--ready-file <NEW_PATH>]";

struct Options {
    listen: SocketAddrV4,
    initialize: bool,
    ready_file: Option<PathBuf>,
}

impl Options {
    fn parse() -> Result<Self, &'static str> {
        let mut args = env::args_os().skip(1);
        let (mut listen, mut initialize, mut ready_file) = (None, false, None);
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

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let options = Options::parse()?;
    let http_config = http::Config::from_env()?;
    let database_url = env::var("SITUATE_SYNC_DATABASE_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or("SITUATE_SYNC_DATABASE_URL is required")?;
    let limits = options
        .initialize
        .then(initialization_limits)
        .transpose()
        .map_err(|name| format!("{name} must be a positive decimal byte count"))?;
    let listener = TcpListener::bind(options.listen)
        .map_err(|error| format!("cannot bind listener: {error}"))?;
    let store = Store::open_for_service_with_limits(&database_url, limits)
        .map_err(|error| format!("cannot open store: {error}"))?;
    if let Some(path) = options.ready_file {
        let std::net::SocketAddr::V4(bound) = listener.local_addr()? else {
            unreachable!("listener bound to an IPv4 address");
        };
        write_ready(&path, bound).map_err(|error| format!("cannot publish readiness: {error}"))?;
    }
    http::serve(listener, store, http_config)?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("situate-sync: {error}");
            ExitCode::FAILURE
        }
    }
}
