mod http;
mod mail;
mod probes;

use std::{
    env,
    fs::{self, File, TryLockError},
    io::{self, Write},
    net::{SocketAddrV4, TcpListener},
    path::{Path, PathBuf},
    process::ExitCode,
};

use situate_sync::{Error, Store};
use tempfile::NamedTempFile;

const USAGE: &str = "Usage: situate-sync --listen <IPv4:PORT> --data-dir <PATH> [--initialize] [--ready-file <NEW_PATH>]";

struct Options {
    listen: SocketAddrV4,
    data_dir: PathBuf,
    initialize: bool,
    ready_file: Option<PathBuf>,
}

impl Options {
    fn parse() -> Result<Self, &'static str> {
        let mut args = env::args_os().skip(1);
        let (mut listen, mut data_dir, mut initialize, mut ready_file) = (None, None, false, None);
        while let Some(flag) = args.next() {
            match flag.to_str() {
                Some("--listen") if listen.is_none() => {
                    listen = Some(
                        args.next()
                            .and_then(|arg| arg.to_str()?.parse().ok())
                            .ok_or(USAGE)?,
                    );
                }
                Some("--data-dir") if data_dir.is_none() => {
                    data_dir = Some(path_argument(args.next())?)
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
            data_dir: data_dir.ok_or(USAGE)?,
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

fn lock_data_dir(path: &Path, initialize: bool) -> Result<File, Box<dyn std::error::Error>> {
    if initialize {
        fs::create_dir_all(path)?;
    }
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(io::Error::from(io::ErrorKind::NotADirectory).into()),
        Err(error) if !initialize && error.kind() == io::ErrorKind::NotFound => {
            return Err(Error::UninitializedStore.into());
        }
        Err(error) => return Err(error.into()),
    }
    // Lock the directory itself so a refused start never leaves a lock file behind.
    let directory = File::open(path)?;
    match directory.try_lock() {
        Ok(()) => Ok(directory),
        Err(TryLockError::WouldBlock) => {
            Err("synchronization store is locked by another service instance".into())
        }
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let options = Options::parse()?;
    let http_config = http::Config::from_env()?;
    let listener = TcpListener::bind(options.listen)
        .map_err(|error| format!("cannot bind listener: {error}"))?;
    let _runtime_lock = lock_data_dir(&options.data_dir, options.initialize)
        .map_err(|error| format!("cannot open store: {error}"))?;
    let store = Store::open_for_service(options.data_dir, options.initialize)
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
