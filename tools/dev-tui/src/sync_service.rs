use crate::{actions::CommandSpec, text};
use std::{
    env,
    fs::{self, DirBuilder, File, Permissions},
    io::{self, Read},
    net::{Ipv4Addr, SocketAddrV4},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::TempDir;
use tokio::process::Command;

const MAX_READY_BYTES: u64 = 32;

#[derive(Clone, Debug)]
pub struct Launch {
    ready_dir: Arc<TempDir>,
    home: PathBuf,
    rustup_home: PathBuf,
}

pub fn prepare(root: &Path) -> io::Result<CommandSpec> {
    let state = root.join("tools/dev-tui/.sync");
    private_directory(&state)?;
    let data = state.join("data");
    let home = state.join("home");
    private_directory(&data)?;
    private_directory(&home)?;
    let rustup_home = env::var_os("RUSTUP_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".rustup")))
        .ok_or_else(|| io::Error::other(text::SYNC_RUSTUP_HOME))?;
    let ready_dir = tempfile::Builder::new()
        .prefix("run-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(&state)?;
    let launch = Launch {
        ready_dir: Arc::new(ready_dir),
        home,
        rustup_home,
    };
    let mut spec = CommandSpec::new(
        "rustup",
        &[
            "run",
            "1.98.1",
            "cargo",
            "run",
            "--locked",
            "--bin",
            "situate-sync",
            "--",
            "--listen",
            "127.0.0.1:0",
            "--data-dir",
            path_arg(&data)?,
            "--initialize",
            "--ready-file",
            path_arg(&launch.ready_file())?,
        ],
        &root.join("services/sync"),
    );
    spec.sync_service = Some(launch);
    Ok(spec)
}

fn path_arg(path: &Path) -> io::Result<&str> {
    path.to_str()
        .filter(|path| !path.chars().any(char::is_control))
        .ok_or_else(|| io::Error::other(text::SYNC_INVALID_PATH))
}

fn private_directory(path: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(path)?;
            if metadata.is_dir() && metadata.permissions().mode() & 0o777 == 0o700 {
                Ok(())
            } else {
                Err(io::Error::other(format!(
                    "{}: {}",
                    text::SYNC_PRIVATE_DIRECTORY,
                    path.display()
                )))
            }
        }
        Err(error) => Err(error),
    }
}

impl Launch {
    fn ready_file(&self) -> PathBuf {
        self.ready_dir.path().join("ready")
    }

    pub fn configure(&self, command: &mut Command) {
        // Keep access to the installed toolchain without sharing the user's Cargo configuration.
        command
            .env_clear()
            .env("HOME", &self.home)
            .env("CARGO_HOME", self.home.join(".cargo"))
            .env("RUSTUP_HOME", &self.rustup_home);
        if let Some(path) = env::var_os("PATH") {
            command.env("PATH", path);
        }
    }

    pub fn ready_url(&self) -> io::Result<Option<String>> {
        let invalid = || io::Error::other(text::SYNC_INVALID_READY);
        let path = self.ready_file();
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_READY_BYTES => {}
            Ok(_) => return Err(invalid()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        let mut line = String::new();
        File::open(path)?
            .take(MAX_READY_BYTES + 1)
            .read_to_string(&mut line)?;
        let address = line
            .strip_suffix('\n')
            .unwrap_or(&line)
            .strip_prefix("http://")
            .and_then(|address| address.parse::<SocketAddrV4>().ok())
            .filter(|address| *address.ip() == Ipv4Addr::LOCALHOST && address.port() != 0)
            .ok_or_else(invalid)?;
        Ok(Some(format!("http://{address}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn refuses_storage_redirected_outside_the_checkout() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let state = root.path().join("tools/dev-tui/.sync");
        fs::create_dir_all(state.parent().unwrap()).unwrap();
        private_directory(&state).unwrap();
        symlink(outside.path(), state.join("data")).unwrap();

        let error = prepare(root.path()).unwrap_err();
        assert!(error.to_string().contains(text::SYNC_PRIVATE_DIRECTORY));
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}
