use crate::{actions::CommandSpec, text};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, Permissions},
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::TempDir;
use tokio::process::Command;
use x509_cert::{Certificate, der::Decode as _, ext::pkix::BasicConstraints};

const MAX_READY_BYTES: u64 = 8 * 1024;
pub const API_URL_ENV: &str = "SITUATE_DEV_SYNC_API_URL";
pub const API_CA_ENV: &str = "SITUATE_DEV_SYNC_API_CA";
pub const SERVICE_NAMESPACE_ENV: &str = "SITUATE_DEV_SYNC_SERVICE_NAMESPACE";

#[derive(Clone, Debug)]
pub struct Launch {
    ready_dir: Arc<TempDir>,
}

#[derive(Clone, Debug)]
pub struct DesktopApi {
    pub url: String,
    pub ca: String,
    pub namespace: String,
}

#[derive(Debug)]
pub struct Endpoints {
    pub api: DesktopApi,
    pub mailpit: String,
    pub target_dir: PathBuf,
}

pub fn uses_mailpit() -> bool {
    env::var_os("SITUATE_SYNC_LOCAL_SMTP_FILE").is_none_or(|value| value.is_empty())
}

pub fn prepare(root: &Path, reset_database: bool) -> io::Result<CommandSpec> {
    let root = root.canonicalize()?;
    let ready_dir = tempfile::Builder::new()
        .prefix("situate-sync-")
        .rand_bytes(24)
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?;
    let digest = Sha256::digest(root.as_os_str().as_bytes());
    let slug: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let project = format!("situate-sync-dev-db-{slug}");
    let launch = Launch {
        ready_dir: Arc::new(ready_dir),
    };
    let ready_file = launch.ready_file();
    let ready_arg = ready_file
        .to_str()
        .filter(|path| !path.chars().any(char::is_control))
        .ok_or_else(|| io::Error::other(text::SYNC_INVALID_PATH))?;
    let mut args = vec![
        "services/backend/local-stack.sh",
        "--debug-logs",
        "--project",
        &project,
        "--ready-file",
        ready_arg,
    ];
    if reset_database {
        args.push("--reset-database");
    }
    let mut spec = CommandSpec::new("bash", &args, &root);
    spec.sync_service = Some(launch);
    Ok(spec)
}

impl Launch {
    fn ready_file(&self) -> PathBuf {
        self.ready_dir.path().join("ready")
    }

    pub fn configure(&self, command: &mut Command) {
        command
            .env_clear()
            .env("COMPOSE_DISABLE_ENV_FILE", "1")
            .env(
                "SITUATE_DEV_DBGATE_TARGET",
                self.ready_dir.path().join("postgres"),
            );
        if uses_mailpit() {
            command.env(
                "SITUATE_DEV_ADMIN_TARGET",
                self.ready_dir.path().join("admin"),
            );
        }
        for name in ["PATH", "HOME", "SITUATE_SYNC_LOCAL_SMTP_FILE"] {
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
        let mut lines = std::str::from_utf8(&bytes)
            .map_err(|_| invalid())?
            .strip_suffix('\n')
            .ok_or_else(invalid)?
            .split('\n');
        let api = lines.next().ok_or_else(invalid)?;
        let mailpit = lines.next().ok_or_else(invalid)?;
        let ca = lines.next().ok_or_else(invalid)?;
        let namespace = lines.next().ok_or_else(invalid)?;
        let api_port = loopback_port(api, "https://127.0.0.1:").ok_or_else(invalid)?;
        let mailpit_port = loopback_port(mailpit, "http://127.0.0.1:").ok_or_else(invalid)?;
        if api_port == mailpit_port
            || lines.next().is_some()
            || !public_ca_der(ca)
            || namespace.len() != 64
            || !namespace
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(invalid());
        }
        Ok(Some(Endpoints {
            api: DesktopApi {
                url: api.into(),
                ca: ca.into(),
                namespace: namespace.into(),
            },
            mailpit: mailpit.into(),
            target_dir: self.ready_dir.path().to_owned(),
        }))
    }
}

pub fn open_target(target: &Path) -> io::Result<File> {
    use nix::fcntl::{OFlag, openat};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let path = target.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        || !matches!(
            target.file_name().and_then(|name| name.to_str()),
            Some("postgres" | "admin")
        )
        || !path
            .file_name()
            .and_then(|s| s.to_str()?.strip_prefix("situate-sync-"))
            .is_some_and(|s| s.len() >= 6 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let dir = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_DIRECTORY)
        .open(path)?;
    let info = dir.metadata()?;
    if info.uid() != nix::unistd::getuid().as_raw() || info.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = openat(
        dir,
        target.file_name().expect("checked target name"),
        OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        nix::sys::stat::Mode::empty(),
    )?;
    let file = File::from(file);
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != info.uid()
        || meta.len() > MAX_READY_BYTES
        || (target.ends_with("admin") && meta.mode() & 0o077 != 0)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

fn loopback_port(line: &str, prefix: &str) -> Option<u16> {
    let digits = line.strip_prefix(prefix)?;
    let port: u16 = digits.parse().ok()?;
    (port != 0 && digits == port.to_string()).then_some(port)
}

fn public_ca_der(encoded: &str) -> bool {
    let Ok(bytes) = STANDARD.decode(encoded) else {
        return false;
    };
    let Ok(cert) = Certificate::from_der(&bytes) else {
        return false;
    };
    matches!(cert.tbs_certificate.get::<BasicConstraints>(), Ok(Some((_, constraints))) if constraints.ca)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_tools_never_follow_a_replaced_receipt() {
        let directory = tempfile::Builder::new()
            .prefix("situate-sync-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let admin = directory.path().join("admin");
        fs::write(&admin, "private").unwrap();
        fs::set_permissions(&admin, Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            open_target(&admin).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::set_permissions(&admin, Permissions::from_mode(0o600)).unwrap();
        assert!(open_target(&admin).is_ok());
        let receipt = directory.path().join("postgres");
        let alias = directory
            .path()
            .join("..")
            .join(directory.path().file_name().unwrap())
            .join("postgres");
        assert_eq!(
            open_target(&alias).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        fs::write(directory.path().join("other"), b"unrelated").unwrap();
        std::os::unix::fs::symlink("other", &receipt).unwrap();
        assert_eq!(
            open_target(&receipt).unwrap_err().raw_os_error(),
            Some(nix::libc::ELOOP)
        );
    }

    #[test]
    fn retained_project_uses_the_canonical_worktree_not_the_readiness_path() {
        let worktrees = tempfile::tempdir().unwrap();
        let first = worktrees.path().join("first");
        let alias = worktrees.path().join("alias");
        let other = worktrees.path().join("other");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(&first, &alias).unwrap();
        let launch = prepare(&first, false).unwrap();
        let restarted = prepare(&alias, false).unwrap();
        let separate_worktree = prepare(&other, false).unwrap();
        let project = &launch.args[3];
        assert_eq!(launch.args[2], "--project");
        assert!(project.starts_with("situate-sync-dev-db-"));
        assert_eq!(project, &restarted.args[3]);
        assert_ne!(project, &separate_worktree.args[3]);
        assert_ne!(launch.args[5], restarted.args[5]);
        assert!(!Path::new(&restarted.args[5]).exists());
        let reset = prepare(&first, true).unwrap();
        assert_eq!(reset.args[..5], launch.args[..5]);
        assert_eq!(launch.args.len(), 6);
        assert_eq!(reset.args[6], "--reset-database");
        assert_ne!(reset.args[5], launch.args[5]);
    }

    #[test]
    fn receipt_requires_exact_origins_and_canonical_ca_and_namespace() {
        let root = tempfile::tempdir().unwrap();
        let launch = prepare(root.path(), false).unwrap().sync_service.unwrap();
        assert!(launch.endpoints().unwrap().is_none());

        let api = "https://127.0.0.1:41231";
        let mailpit = "http://127.0.0.1:48131";
        let ca = include_str!("../tests/fixtures/sync-first-ca.b64").trim_end();
        let namespace = "1a".repeat(32);
        let receipt = format!("{api}\n{mailpit}\n{ca}\n{namespace}\n");
        fs::write(launch.ready_file(), &receipt).unwrap();
        let endpoints = launch.endpoints().unwrap().unwrap();
        assert_eq!(endpoints.api.url, api);
        assert_eq!(endpoints.api.ca, ca);
        assert_eq!(endpoints.api.namespace, namespace);
        assert_eq!(endpoints.mailpit, mailpit);

        for invalid in [
            format!("{api}\n{mailpit}\n"),
            format!("{api}\n{mailpit}\n\n"),
            format!("{receipt}\n"),
            format!("{api}/\n{mailpit}\n{ca}\n{namespace}\n"),
            format!("{api}\r\n{mailpit}\n{ca}\n{namespace}\n"),
            format!("http://127.0.0.1:41231\n{mailpit}\n{ca}\n{namespace}\n"),
            format!("https://127.0.0.1:04123\n{mailpit}\n{ca}\n{namespace}\n"),
            format!("https://127.0.0.1:65536\n{mailpit}\n{ca}\n{namespace}\n"),
            format!("{api}\nhttp://127.0.0.1:41231\n{ca}\n{namespace}\n"),
            format!("{api}\nhttp://127.0.0.1:0\n{ca}\n{namespace}\n"),
            format!("{api}\nhttp://127.0.0.1:48131@192.0.2.1:80\n{ca}\n{namespace}\n"),
            format!("{api}\nhttp://[::1]:48131\n{ca}\n{namespace}\n"),
            format!("{api}\n{mailpit}\n{ca} \n{namespace}\n"),
            format!("{api}\n{mailpit}\nMAMCAQA=\n{namespace}\n"),
            format!("{api}\n{mailpit}\n{ca}=\n{namespace}\n"),
            format!(
                "{api}\n{mailpit}\n{}\n{}\n{namespace}\n",
                &ca[..64],
                &ca[64..]
            ),
            format!("{api}\n{mailpit}\n{ca}\n"),
            format!("{api}\n{mailpit}\n{ca}\n\n"),
            format!("{api}\n{mailpit}\n{ca}\n{namespace}"),
            format!("{api}\n{mailpit}\n{ca}\n{namespace} \n"),
            format!("{api}\n{mailpit}\n{ca}\n{}\n", namespace.to_uppercase()),
            format!("{api}\n{mailpit}\n{ca}\n{}\n", &namespace[..63]),
            format!("{api}\n{mailpit}\n{ca}\ng{}\n", &namespace[..63]),
            format!("{receipt}{}", "x".repeat(MAX_READY_BYTES as usize)),
        ] {
            fs::write(launch.ready_file(), &invalid).unwrap();
            assert!(launch.endpoints().is_err());
        }

        let other_receipt = root.path().join("other-ready");
        fs::write(&other_receipt, receipt).unwrap();
        fs::remove_file(launch.ready_file()).unwrap();
        std::os::unix::fs::symlink(other_receipt, launch.ready_file()).unwrap();
        assert!(launch.endpoints().is_err());
    }
}
