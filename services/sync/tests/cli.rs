use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use situate_sync::Store;
use tempfile::tempdir;

mod support;

const TIMEOUT: Duration = Duration::from_secs(8);

struct Service(Child);

impl Service {
    fn start(listen: &str, data: &Path, ready: &Path, initialize: bool) -> Self {
        Self::start_with_mail_env(listen, data, ready, initialize, None, None)
    }

    fn start_with_mail_env(
        listen: &str,
        data: &Path,
        ready: &Path,
        initialize: bool,
        local_mail: Option<&str>,
        code_key: Option<&str>,
    ) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_situate-sync"));
        for (name, value) in [
            ("SITUATE_SYNC_LOCAL_MAIL", local_mail),
            ("SITUATE_SYNC_CODE_KEY", code_key),
        ] {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        command
            .args(["--listen", listen, "--data-dir"])
            .arg(data)
            .arg("--ready-file")
            .arg(ready);
        if initialize {
            command.arg("--initialize");
        }
        Self(
            command
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    }

    fn wait_ready(&mut self, path: &Path) -> SocketAddrV4 {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match fs::read_to_string(path) {
                Ok(line) => {
                    let address = line
                        .strip_prefix("http://")
                        .unwrap()
                        .strip_suffix('\n')
                        .unwrap();
                    let bound: SocketAddrV4 = address.parse().unwrap();
                    assert_eq!(*bound.ip(), Ipv4Addr::LOCALHOST);
                    assert_ne!(bound.port(), 0);
                    return bound;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => panic!("cannot read readiness file: {error}"),
            }
            assert!(Instant::now() < deadline, "service did not become ready");
            if let Some(status) = self.0.try_wait().unwrap() {
                panic!(
                    "service exited before readiness: {status}: {}",
                    self.stderr()
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "service did not exit");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn stderr(&mut self) -> String {
        let mut stderr = String::new();
        self.0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        stderr
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn request(address: SocketAddrV4, request: &[u8]) -> String {
    let mut stream = TcpStream::connect_timeout(&address.into(), TIMEOUT).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    stream.write_all(request).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response.lines().next().unwrap().into()
}

#[test]
fn initializes_binds_and_restarts_without_replacing_readiness() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("parent").join("data dir");
    let ready = dir.path().join("first.ready");
    let mut service = Service::start("127.0.0.1:0", &data, &ready, true);
    let address = service.wait_ready(&ready);
    assert_eq!(
        request(address, b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        "HTTP/1.1 200 OK"
    );
    assert_eq!(
        request(address, b"GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        "HTTP/1.1 200 OK"
    );
    assert_eq!(
        request(address, b"GET /sync HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        "HTTP/1.1 404 Not Found"
    );
    assert_eq!(
        request(
            address,
            b"POST /bootstrap HTTP/1.1\r\nHost: localhost\r\n\r\n"
        ),
        "HTTP/1.1 405 Method Not Allowed"
    );
    assert_eq!(
        request(address, &[b'A'; 4096]),
        "HTTP/1.1 431 Request Header Fields Too Large"
    );
    drop(service);

    let original = fs::read(&ready).unwrap();
    let db = data.join("sync.sqlite3");
    let original_db = fs::read(&db).unwrap();
    let mut service = Service::start("127.0.0.1:0", &data, &ready, false);
    assert!(!service.wait_exit().success());
    assert!(service.stderr().contains("cannot publish readiness"));
    assert_eq!(fs::read(&ready).unwrap(), original);
    assert_eq!(fs::read(&db).unwrap(), original_db);

    let new_ready = dir.path().join("second.ready");
    let mut service = Service::start("127.0.0.1:0", &data, &new_ready, false);
    let new_address = service.wait_ready(&new_ready);
    assert_eq!(
        request(
            new_address,
            b"GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n"
        ),
        "HTTP/1.1 200 OK"
    );
    assert_eq!(fs::read(&ready).unwrap(), original);
}

#[test]
fn local_account_routes_require_exact_opt_in_and_a_hex_key() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let ready = dir.path().join("ready");
    let email = r#"{"email":"user@external.invalid"}"#;
    let post = format!(
        "POST /v1/account/email-code HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{email}",
        email.len()
    );
    for flag in [None, Some("true"), Some("1 ")] {
        let mut disabled =
            Service::start_with_mail_env("127.0.0.1:0", &data, &ready, true, flag, None);
        let address = disabled.wait_ready(&ready);
        assert_eq!(
            request(address, post.as_bytes()),
            "HTTP/1.1 405 Method Not Allowed"
        );
        drop(disabled);
        fs::remove_file(&ready).unwrap();
    }
    let non_hex_key = "z".repeat(64);
    let short_key = "ab".repeat(31);
    for key in [None, Some(short_key.as_str()), Some(non_hex_key.as_str())] {
        let mut invalid =
            Service::start_with_mail_env("127.0.0.1:0", &data, &ready, false, Some("1"), key);
        assert!(!invalid.wait_exit().success());
        assert_eq!(
            invalid.stderr(),
            "situate-sync: SITUATE_SYNC_CODE_KEY must contain 32 random bytes encoded as hex\n"
        );
        assert!(!ready.exists());
    }
    let mut enabled = Service::start_with_mail_env(
        "127.0.0.1:0",
        &data,
        &ready,
        false,
        Some("1"),
        Some(&support::fresh_device()),
    );
    let address = enabled.wait_ready(&ready);
    assert_eq!(
        request(address, post.as_bytes()),
        "HTTP/1.1 400 Bad Request"
    );
    assert_eq!(
        request(
            address,
            b"GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        ),
        "HTTP/1.1 200 OK"
    );
}

#[test]
fn failed_bind_or_open_never_reports_readiness() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let ready = dir.path().join("ready");
    let mut missing = Service::start("127.0.0.1:0", &data, &ready, false);
    assert!(!missing.wait_exit().success());
    assert_eq!(
        missing.stderr(),
        "situate-sync: cannot open store: synchronization store is not initialized\n"
    );
    assert!(!ready.exists());
    assert!(!data.exists());

    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut bad_bind = Service::start(
        &occupied.local_addr().unwrap().to_string(),
        &data,
        &ready,
        true,
    );
    assert!(!bad_bind.wait_exit().success());
    assert!(bad_bind.stderr().contains("cannot bind listener"));
    assert!(!ready.exists());
    assert!(!data.exists());

    fs::create_dir(&data).unwrap();
    let mut empty = Service::start("127.0.0.1:0", &data, &ready, false);
    assert!(!empty.wait_exit().success());
    assert_eq!(
        empty.stderr(),
        "situate-sync: cannot open store: synchronization store is not initialized\n"
    );
    assert!(!ready.exists());
    assert_eq!(fs::read_dir(&data).unwrap().count(), 0);

    fs::write(data.join("sync.sqlite3"), b"not a database").unwrap();
    let mut corrupt = Service::start("127.0.0.1:0", &data, &ready, true);
    assert!(!corrupt.wait_exit().success());
    let error = corrupt.stderr();
    assert_eq!(
        error,
        "situate-sync: cannot open store: stored synchronization data failed validation\n"
    );
    assert!(!ready.exists());
    assert_eq!(
        fs::read(data.join("sync.sqlite3")).unwrap(),
        b"not a database"
    );
    assert_eq!(fs::read_dir(&data).unwrap().count(), 1);

    let foreign_db = data.join("sync.sqlite3");
    fs::remove_file(&foreign_db).unwrap();
    rusqlite::Connection::open(&foreign_db)
        .unwrap()
        .execute("CREATE TABLE foreign_contents (value TEXT)", [])
        .unwrap();
    let original_db = fs::read(&foreign_db).unwrap();
    let mut wrong = Service::start("127.0.0.1:0", &data, &ready, true);
    assert!(!wrong.wait_exit().success());
    assert_eq!(
        wrong.stderr(),
        "situate-sync: cannot open store: incompatible synchronization store\n"
    );
    assert!(!ready.exists());
    assert_eq!(fs::read(&foreign_db).unwrap(), original_db);
    assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
}

#[test]
fn a_running_service_excludes_other_instances_until_exit() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    let ready = dir.path().join("first.ready");
    let denied_ready = dir.path().join("denied.ready");
    let db = data.join("sync.sqlite3");
    let mut store = Store::open(&data, true).unwrap();
    let session = support::register(&mut store, "owner@example.test");
    let copy = store
        .create_copy(&session, "setup", b"recovery record")
        .unwrap();
    drop(store);
    let original_db = fs::read(&db).unwrap();

    let mut first = Service::start("127.0.0.1:0", &data, &ready, false);
    let address = first.wait_ready(&ready);
    for initialize in [false, true] {
        let mut second = Service::start("127.0.0.1:0", &data, &denied_ready, initialize);
        assert!(!second.wait_exit().success());
        assert!(
            second
                .stderr()
                .contains("synchronization store is locked by another service instance")
        );
        assert!(!denied_ready.exists());
    }
    for path in ["/healthz", "/readyz"] {
        let probe = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert_eq!(request(address, probe.as_bytes()), "HTTP/1.1 200 OK");
    }
    assert_eq!(fs::read(&db).unwrap(), original_db);
    assert_eq!(fs::read_dir(&data).unwrap().count(), 1);
    drop(first);

    let mut restarted = Service::start("127.0.0.1:0", &data, &denied_ready, false);
    restarted.wait_ready(&denied_ready);
    assert_eq!(fs::read(&db).unwrap(), original_db);
    drop(restarted);
    let mut store = Store::open(&data, false).unwrap();
    assert_eq!(
        store.recovery_record(&session, &copy).unwrap(),
        b"recovery record"
    );
}

#[test]
fn initialization_requires_the_runtime_lock_before_writing() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir(&data).unwrap();
    let guard = fs::File::open(&data).unwrap();
    guard.try_lock().unwrap();
    let ready = dir.path().join("ready");
    let mut blocked = Service::start("127.0.0.1:0", &data, &ready, true);
    assert!(!blocked.wait_exit().success());
    assert!(
        blocked
            .stderr()
            .contains("synchronization store is locked by another service instance")
    );
    assert!(!ready.exists());
    assert_eq!(fs::read_dir(&data).unwrap().count(), 0);

    drop(guard);
    let mut initialized = Service::start("127.0.0.1:0", &data, &ready, true);
    initialized.wait_ready(&ready);
}
