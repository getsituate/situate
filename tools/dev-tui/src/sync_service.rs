use crate::{actions::CommandSpec, text};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, Permissions},
    io::{self, Read},
    net::SocketAddr,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::TempDir;
use tokio::process::Command;

const MAX_READY_BYTES: u64 = 128;

#[derive(Clone, Debug)]
pub struct Launch {
    ready_dir: Arc<TempDir>,
}

#[derive(Debug)]
pub struct Endpoints {
    pub api: String,
    pub mailpit: String,
}

pub fn prepare(root: &Path) -> io::Result<CommandSpec> {
    let root = root.canonicalize()?;
    let digest = Sha256::digest(root.as_os_str().as_bytes());
    let slug: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let project = format!("situate-sync-{slug}");
    let ready_dir = tempfile::Builder::new()
        .prefix("situate-sync-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?;
    let launch = Launch {
        ready_dir: Arc::new(ready_dir),
    };
    let ready_file = launch.ready_file();
    let ready_arg = ready_file
        .to_str()
        .filter(|path| !path.chars().any(char::is_control))
        .ok_or_else(|| io::Error::other(text::SYNC_INVALID_PATH))?;
    let mut spec = CommandSpec::new(
        "bash",
        &[
            "services/sync/local-stack.sh",
            "--project",
            &project,
            "--ready-file",
            ready_arg,
        ],
        &root,
    );
    spec.sync_service = Some(launch);
    Ok(spec)
}

impl Launch {
    fn ready_file(&self) -> PathBuf {
        self.ready_dir.path().join("ready")
    }

    pub fn configure(&self, command: &mut Command) {
        command.env_clear().env("COMPOSE_DISABLE_ENV_FILE", "1");
        for name in ["PATH", "HOME"] {
            if let Some(value) = env::var_os(name) {
                command.env(name, value);
            }
        }
    }

    pub fn endpoints(&self) -> io::Result<Option<Endpoints>> {
        let invalid = || io::Error::other(text::SYNC_INVALID_READY);
        let path = self.ready_file();
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_READY_BYTES => {}
            Ok(_) => return Err(invalid()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_READY_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_READY_BYTES {
            return Err(invalid());
        }
        let mut lines = std::str::from_utf8(&bytes).map_err(|_| invalid())?.lines();
        let api = lines.next().ok_or_else(invalid)?;
        let mailpit = lines.next().ok_or_else(invalid)?;
        let api_socket = loopback_socket(api).ok_or_else(invalid)?;
        let mailpit_socket = loopback_socket(mailpit).ok_or_else(invalid)?;
        if api_socket == mailpit_socket || lines.next().is_some() {
            return Err(invalid());
        }
        Ok(Some(Endpoints {
            api: api.into(),
            mailpit: mailpit.into(),
        }))
    }
}

fn loopback_socket(line: &str) -> Option<SocketAddr> {
    let authority = line.strip_prefix("http://")?;
    let address: SocketAddr = authority
        .strip_suffix('/')
        .unwrap_or(authority)
        .parse()
        .ok()?;
    (address.ip().is_loopback() && address.port() != 0).then_some(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_requires_exactly_two_loopback_http_endpoints() {
        let root = tempfile::tempdir().unwrap();
        let launch = prepare(root.path()).unwrap().sync_service.unwrap();
        assert!(launch.endpoints().unwrap().is_none());

        let api = "http://127.0.0.1:41231";
        let mailpit = "http://[::1]:48131/";
        fs::write(launch.ready_file(), format!("{api}\n{mailpit}")).unwrap();
        let endpoints = launch.endpoints().unwrap().unwrap();
        assert_eq!(endpoints.api, api);
        assert_eq!(endpoints.mailpit, mailpit);

        for invalid in [
            format!("{api}\n"),
            format!("{api}\n{api}\n"),
            format!("{api}\n{api}/\n"),
            "http://[::1]:41231\nhttp://[0:0:0:0:0:0:0:1]:41231/\n".into(),
            format!("{api}\n{mailpit}\n\n"),
            format!("{api}\n{mailpit}\n{api}"),
            format!("{api}\nhttps://127.0.0.1:48131"),
            format!("{api}\nhttp://127.0.0.1:0"),
            format!("{api}\nhttp://127.0.0.1:48131@192.0.2.1:80"),
            format!("{api}\nhttp://127.0.0.1:48131/path"),
            "x".repeat(129),
        ] {
            fs::write(launch.ready_file(), &invalid).unwrap();
            assert!(launch.endpoints().is_err(), "accepted {invalid:?}");
        }

        let other_receipt = root.path().join("other-ready");
        fs::write(&other_receipt, format!("{api}\n{mailpit}\n")).unwrap();
        fs::remove_file(launch.ready_file()).unwrap();
        std::os::unix::fs::symlink(other_receipt, launch.ready_file()).unwrap();
        assert!(launch.endpoints().is_err());
    }
}
