use std::{
    fs,
    io::Read,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use tempfile::tempdir;

#[cfg(feature = "postgres-tests")]
use std::{
    io::Write,
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::Path,
};

#[cfg(feature = "postgres-tests")]
use situate_backend::Store;

#[cfg(feature = "postgres-tests")]
#[path = "support/postgres.rs"]
mod fixture;
#[cfg(feature = "postgres-tests")]
mod support;

#[cfg(feature = "postgres-tests")]
use fixture::{TestDatabase, connect};

#[cfg(all(unix, feature = "postgres-tests"))]
#[path = "support/overlap.rs"]
mod overlap;

const TIMEOUT: Duration = Duration::from_secs(8);

struct Service(Child);

impl Service {
    #[cfg(feature = "postgres-tests")]
    fn start(listen: &str, database_url: &str, ready: &Path, initialize: bool) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_situate-backend"));
        command
            .args(["--listen", listen])
            .env("SITUATE_SYNC_DATABASE_URL", database_url)
            .arg("--ready-file")
            .arg(ready);
        if initialize {
            command.arg("--initialize");
        }
        Self::spawn(&mut command)
    }

    fn spawn(command: &mut Command) -> Self {
        Self(
            command
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    }

    #[cfg(feature = "postgres-tests")]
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

#[cfg(feature = "postgres-tests")]
fn request(address: SocketAddrV4, request: &[u8]) -> String {
    let mut stream = TcpStream::connect_timeout(&address.into(), TIMEOUT).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    stream.write_all(request).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response.lines().next().unwrap().into()
}

#[cfg(feature = "postgres-tests")]
fn readiness_url(db: &TestDatabase) -> String {
    format!("{}&application_name=test_readiness", db.url())
}

#[cfg(feature = "postgres-tests")]
fn assert_unready_after_disconnect(db: &TestDatabase, address: SocketAddrV4, connections: usize) {
    let mut pg = connect(db.url());
    let sessions = pg
        .query(
            "SELECT pid, EXISTS (SELECT FROM pg_locks l WHERE l.pid = s.pid AND locktype = 'advisory') AS writer
             FROM pg_stat_activity s WHERE datname = current_database() AND application_name = 'test_readiness'
             ORDER BY writer, pid",
            &[],
        )
        .unwrap();
    assert_eq!(sessions.len(), connections);
    assert_eq!(sessions[0].get::<_, bool>(1), connections == 1);
    let pid: i32 = sessions[0].get(0);
    let terminated: bool = pg
        .query_one("SELECT pg_terminate_backend($1, 5000)", &[&pid])
        .unwrap()
        .get(0);
    assert!(terminated);
    for (path, status) in [("healthz", "200 OK"), ("readyz", "503 Service Unavailable")] {
        let get = format!("GET /{path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        assert_eq!(
            request(address, get.as_bytes()),
            format!("HTTP/1.1 {status}")
        );
    }
}

#[test]
#[cfg(feature = "postgres-tests")]
fn initialization_limits_are_validated_and_persisted() {
    let dir = tempdir().unwrap();
    let ready = dir.path().join("ready");
    let start = |db: &TestDatabase, initialize, account, staging| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_situate-backend"));
        command
            .args(["--listen", "127.0.0.1:0", "--ready-file"])
            .arg(&ready)
            .env("SITUATE_SYNC_DATABASE_URL", db.url());
        if initialize {
            command.arg("--initialize");
        }
        for (name, value) in [
            ("SITUATE_SYNC_ACCOUNT_BYTES", account),
            ("SITUATE_SYNC_STAGING_BYTES", staging),
        ] {
            match value {
                Some(value) => {
                    command.env(name, value);
                }
                None => {
                    command.env_remove(name);
                }
            }
        }
        Service::spawn(&mut command)
    };
    for (account, staging, expected) in [
        (None, None, (1_000_000_000_i64, 1_000_000_000_i64)),
        (Some("15"), None, (15, 15)),
        (Some("12"), Some("3"), (12, 3)),
    ] {
        let db = TestDatabase::new();
        for (invalid, too_large) in [
            (Some("+3"), None),
            (Some("0"), None),
            (Some("1"), Some("2")),
        ] {
            let mut refused = start(&db, true, invalid, too_large);
            assert!(!refused.wait_exit().success());
            assert!(!ready.exists());
            assert!(matches!(
                Store::open(db.url(), false),
                Err(situate_backend::Error::UninitializedStore)
            ));
        }
        start(&db, true, account, staging).wait_ready(&ready);
        fs::remove_file(&ready).unwrap();
        let mut reopened = start(&db, false, Some("2"), Some("1"));
        reopened.wait_ready(&ready);
        let row = connect(db.url())
            .query_one(
                "SELECT account_bytes, staging_bytes FROM service_state WHERE id = 1",
                &[],
            )
            .unwrap();
        assert_eq!((row.get(0), row.get(1)), expected);
        fs::remove_file(&ready).unwrap();
    }
}

#[test]
#[cfg(feature = "postgres-tests")]
fn initializes_binds_and_restarts_without_replacing_readiness() {
    let dir = tempdir().unwrap();
    let db = TestDatabase::new();
    let ready = dir.path().join("first.ready");
    let mut service = Service::start("127.0.0.1:0", db.url(), &ready, true);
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
    let mut service = Service::start("127.0.0.1:0", db.url(), &ready, false);
    assert!(!service.wait_exit().success());
    assert!(service.stderr().contains("cannot publish readiness"));
    assert_eq!(fs::read(&ready).unwrap(), original);

    let new_ready = dir.path().join("second.ready");
    let mut service = Service::start("127.0.0.1:0", &readiness_url(&db), &new_ready, false);
    let new_address = service.wait_ready(&new_ready);
    assert_eq!(
        request(
            new_address,
            b"GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n"
        ),
        "HTTP/1.1 200 OK"
    );
    assert_eq!(fs::read(&ready).unwrap(), original);
    assert_unready_after_disconnect(&db, new_address, 1);
}

#[test]
fn the_database_url_is_required_and_legacy_data_paths_are_not_opened() {
    let dir = tempdir().unwrap();
    let ready = dir.path().join("ready");
    for url in [None, Some(" ")] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_situate-backend"));
        command
            .args(["--listen", "127.0.0.1:0", "--ready-file"])
            .arg(&ready);
        match url {
            None => command.env_remove("SITUATE_SYNC_DATABASE_URL"),
            Some(url) => command.env("SITUATE_SYNC_DATABASE_URL", url),
        };
        let mut service = Service::spawn(&mut command);
        assert!(!service.wait_exit().success());
        assert_eq!(
            service.stderr(),
            "situate-backend: SITUATE_SYNC_DATABASE_URL is required\n"
        );
        assert!(!ready.exists());
    }
    let old_store = dir.path().join("sync.sqlite3");
    let original = b"SQLite format 3\0legacy sync fixture";
    fs::write(&old_store, original).unwrap();
    let mut service = Service::spawn(
        Command::new(env!("CARGO_BIN_EXE_situate-backend"))
            .args(["--listen", "127.0.0.1:0", "--data-dir"])
            .arg(dir.path())
            .arg("--initialize")
            .env_remove("SITUATE_SYNC_DATABASE_URL"),
    );
    assert!(!service.wait_exit().success());
    assert!(service.stderr().contains("Usage: situate-backend"));
    assert_eq!(fs::read(&old_store).unwrap(), original);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn backend_log_level_takes_precedence_over_the_sync_setting() {
    let run = |variables: &[(&str, &str)]| {
        let output = Command::new(env!("CARGO_BIN_EXE_situate-backend"))
            .env_clear()
            .envs(variables.iter().copied())
            .arg("--unsupported")
            .output()
            .unwrap();
        assert!(!output.status.success());
        String::from_utf8(output.stderr).unwrap()
    };
    assert!(
        run(&[("SITUATE_SYNC_LOG_LEVEL", "invalid")]).contains("invalid SITUATE_SYNC_LOG_LEVEL")
    );
    assert!(
        run(&[
            ("SITUATE_BACKEND_LOG_LEVEL", "invalid"),
            ("SITUATE_SYNC_LOG_LEVEL", "off")
        ])
        .contains("invalid SITUATE_BACKEND_LOG_LEVEL")
    );
    assert!(
        run(&[
            ("SITUATE_BACKEND_LOG_LEVEL", "off"),
            ("SITUATE_SYNC_LOG_LEVEL", "invalid")
        ])
        .contains("Usage: situate-backend")
    );
}

#[test]
fn connection_errors_never_report_readiness_or_echo_credentials() {
    let dir = tempdir().unwrap();
    let ready = dir.path().join("ready");
    let mut service = Service::spawn(
        Command::new(env!("CARGO_BIN_EXE_situate-backend"))
            .args(["--listen", "127.0.0.1:0", "--ready-file"])
            .arg(&ready)
            .env(
                "SITUATE_SYNC_DATABASE_URL",
                "postgresql://test:fixture-secret@127.0.0.1/db?invalid=fixture-secret",
            ),
    );
    assert!(!service.wait_exit().success());
    assert_eq!(
        service.stderr(),
        "situate-backend: cannot open store: PostgreSQL operation failed\n"
    );
    assert!(!ready.exists());
}

#[test]
fn local_tls_configuration_fails_closed_before_opening_a_store() {
    const CERT: &str = "SITUATE_SYNC_LOCAL_TLS_CERT_FILE";
    const KEY: &str = "SITUATE_SYNC_LOCAL_TLS_KEY_FILE";
    let dir = tempdir().unwrap();
    let cert = dir.path().join("certificate.pem");
    fs::write(&cert, "not a certificate").unwrap();
    for (cert, key, listen, allow_http, expected) in [
        (
            Some(cert.as_path()),
            None,
            "127.0.0.1:0",
            false,
            "SITUATE_SYNC_LOCAL_TLS_CERT_FILE and SITUATE_SYNC_LOCAL_TLS_KEY_FILE must both be absolute file paths",
        ),
        (
            None,
            Some(cert.as_path()),
            "127.0.0.1:0",
            true,
            "SITUATE_SYNC_LOCAL_TLS_CERT_FILE and SITUATE_SYNC_LOCAL_TLS_KEY_FILE must both be absolute file paths",
        ),
        (
            Some(cert.as_path()),
            Some(std::path::Path::new("relative.pem")),
            "127.0.0.1:0",
            false,
            "SITUATE_SYNC_LOCAL_TLS_CERT_FILE and SITUATE_SYNC_LOCAL_TLS_KEY_FILE must both be absolute file paths",
        ),
        (
            Some(cert.as_path()),
            Some(cert.as_path()),
            "127.0.0.1:0",
            false,
            "cannot read local TLS key PEM",
        ),
        (
            None,
            None,
            "127.0.0.1:0",
            false,
            "local mail requires TLS or --allow-local-http on loopback",
        ),
        (
            None,
            None,
            "0.0.0.0:0",
            true,
            "local mail requires TLS or --allow-local-http on loopback",
        ),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_situate-backend"));
        command
            .args(["--listen", listen])
            .env_remove("SITUATE_SYNC_DATABASE_URL")
            .env("SITUATE_SYNC_LOCAL_MAIL", "1")
            .env_remove("SITUATE_SYNC_LOCAL_SMTP_FILE")
            .env("SITUATE_SYNC_CODE_KEY", "ab".repeat(32));
        for (name, value) in [(CERT, cert), (KEY, key)] {
            match value {
                Some(path) => command.env(name, path),
                None => command.env_remove(name),
            };
        }
        if allow_http {
            command.arg("--allow-local-http");
        }
        let mut service = Service::spawn(&mut command);
        assert!(!service.wait_exit().success());
        assert_eq!(service.stderr(), format!("situate-backend: {expected}\n"));
    }
}

#[test]
fn hosted_startup_never_falls_back_to_local_mail_or_reports_private_settings() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let config = tempfile::NamedTempFile::new().unwrap();
    let ca = rcgen::generate_simple_self_signed(vec!["relay.example.test".to_owned()]).unwrap();
    let valid = serde_json::json!({
        "trusted_peer": "172.30.94.2", "allowed_emails": ["Owner@EXAMPLE.test"],
        "smtp": {
            "host": "relay.example.test", "port": 465, "ca_der_base64": STANDARD.encode(ca.cert.der()),
            "sender": "sync@example.test", "username": "synthetic", "password": "private-marker"
        }
    });
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_situate-backend"));
        command
            .env_clear()
            .args(["--listen", "127.0.0.1:0"])
            .env("SITUATE_SYNC_HOSTED_FILE", config.path())
            .env("SITUATE_SYNC_CODE_KEY", "ab".repeat(32));
        command
    };
    let fails = |command: &mut Command, expected: &str| {
        let output = command.output().unwrap();
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            format!("situate-backend: {expected}\n")
        );
        let log = String::from_utf8(output.stdout).unwrap();
        assert!(!log.contains("private-marker") && !log.contains("Owner"));
    };
    fs::write(config.path(), valid.to_string()).unwrap();
    fails(&mut command(), "SITUATE_SYNC_DATABASE_URL is required");
    for version in ["", "v2"] {
        fails(
            command().env("SITUATE_SYNC_OVERLAP", version),
            "SITUATE_SYNC_OVERLAP requires v1 and an initialized store",
        );
    }
    fails(
        command()
            .env("SITUATE_SYNC_OVERLAP", "v1")
            .arg("--initialize"),
        "SITUATE_SYNC_OVERLAP requires v1 and an initialized store",
    );
    fails(
        command()
            .env("SITUATE_SYNC_OVERLAP", "v1")
            .env_remove("SITUATE_SYNC_HOSTED_FILE"),
        "SITUATE_SYNC_OVERLAP requires hosted mode",
    );
    fails(
        command().env_remove("SITUATE_SYNC_CODE_KEY"),
        "SITUATE_SYNC_CODE_KEY must contain 32 random bytes encoded as hex",
    );
    fails(
        command().arg("--allow-local-http"),
        "hosted mode cannot use local TLS or --allow-local-http",
    );
    fails(
        command().env("SITUATE_SYNC_LOCAL_ADMIN_TOKEN", "ab".repeat(32)),
        "the local admin portal requires Mailpit",
    );
    for name in ["SITUATE_SYNC_LOCAL_MAIL", "SITUATE_SYNC_LOCAL_SMTP_FILE"] {
        fails(
            command().env(name, "1"),
            "hosted mode cannot use local mail settings",
        );
    }
    for (field, invalid) in [
        ("trusted_peer", serde_json::json!("0.0.0.0")),
        ("allowed_emails", serde_json::json!([])),
        ("allowed_emails", serde_json::json!(["not-an-email"])),
        ("unexpected", serde_json::json!("private-marker")),
        ("smtp", serde_json::json!({})),
    ] {
        let mut data = valid.clone();
        data[field] = invalid;
        fs::write(config.path(), data.to_string()).unwrap();
        fails(&mut command(), "invalid SITUATE_SYNC_HOSTED_FILE");
    }
}

#[test]
fn the_dev_portal_rejects_plaintext_external_mail_and_invalid_tokens() {
    for (token, relay, expected) in [
        (
            "private-marker".to_owned(),
            false,
            "invalid local admin token",
        ),
        (
            "cd".repeat(32),
            true,
            "the local admin portal requires Mailpit",
        ),
        (
            "cd".repeat(32),
            false,
            "the local admin portal requires TLS",
        ),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_situate-backend"));
        command
            .env_clear()
            .args(["--listen", "127.0.0.1:0", "--allow-local-http"])
            .env("SITUATE_SYNC_LOCAL_MAIL", "1")
            .env("SITUATE_SYNC_LOCAL_ADMIN_TOKEN", token)
            .env("SITUATE_SYNC_CODE_KEY", "ab".repeat(32));
        if relay {
            command.env("SITUATE_SYNC_LOCAL_SMTP_FILE", "/unused");
        }
        let output = command.output().unwrap();
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            format!("situate-backend: {expected}\n")
        );
    }
}

#[test]
fn smtp_delivery_cannot_be_enabled_on_a_plaintext_listener() {
    let private = tempdir().unwrap();
    let config = private.path().join("relay.json");
    let mut params = rcgen::CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = params
        .self_signed(&rcgen::KeyPair::generate().unwrap())
        .unwrap();
    let data = serde_json::json!({
        "host": "relay.example.test", "port": 465, "caDerHex": hex::encode(ca.der()),
        "sender": "sync@example.test", "username": "synthetic", "password": "synthetic",
        "recipients": ["owner@signup.example.test"],
    });
    fs::write(&config, serde_json::to_vec(&data).unwrap()).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_situate-backend"));
    command
        .args(["--listen", "127.0.0.1:0", "--allow-local-http"])
        .env_remove("SITUATE_SYNC_DATABASE_URL")
        .env_remove("SITUATE_SYNC_LOCAL_TLS_CERT_FILE")
        .env_remove("SITUATE_SYNC_LOCAL_TLS_KEY_FILE")
        .env("SITUATE_SYNC_LOCAL_MAIL", "1")
        .env("SITUATE_SYNC_CODE_KEY", "ab".repeat(32))
        .env("SITUATE_SYNC_LOCAL_SMTP_FILE", config);
    let mut service = Service::spawn(&mut command);
    assert!(!service.wait_exit().success());
    assert_eq!(
        service.stderr(),
        "situate-backend: the local SMTP relay requires HTTPS\n"
    );
}

#[test]
#[cfg(feature = "postgres-tests")]
fn local_account_routes_require_exact_opt_in_and_a_hex_key() {
    let dir = tempdir().unwrap();
    let db = TestDatabase::new();
    Store::open(db.url(), true).unwrap();
    let ready = dir.path().join("ready");
    let email = r#"{"email":""}"#;
    let post = format!(
        "POST /v1/account/email-code HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{email}",
        email.len()
    );
    let start = |flag: Option<&str>, key: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_situate-backend"));
        command
            .args(["--listen", "127.0.0.1:0", "--ready-file"])
            .arg(&ready)
            .env("SITUATE_SYNC_DATABASE_URL", db.url())
            .env_remove("SITUATE_SYNC_LOCAL_MAIL")
            .env_remove("SITUATE_SYNC_LOCAL_SMTP_FILE")
            .env_remove("SITUATE_SYNC_CODE_KEY");
        if flag != Some("1") {
            command.env(
                "SITUATE_SYNC_LOCAL_SMTP_FILE",
                dir.path().join("not-configured.json"),
            );
        }
        if let Some(flag) = flag {
            command.env("SITUATE_SYNC_LOCAL_MAIL", flag);
            if flag == "1" {
                command
                    .arg("--allow-local-http")
                    .env("SITUATE_SYNC_DATABASE_URL", readiness_url(&db));
            }
        }
        if let Some(key) = key {
            command.env("SITUATE_SYNC_CODE_KEY", key);
        }
        Service::spawn(&mut command)
    };
    for flag in [None, Some("true"), Some("1 ")] {
        let mut disabled = start(flag, None);
        let address = disabled.wait_ready(&ready);
        assert_eq!(
            request(address, post.as_bytes()),
            "HTTP/1.1 405 Method Not Allowed"
        );
        drop(disabled);
        fs::remove_file(&ready).unwrap();
    }
    for key in [None, Some(&"ab".repeat(31)), Some(&"z".repeat(64))] {
        let mut invalid = start(Some("1"), key.map(String::as_str));
        assert!(!invalid.wait_exit().success());
        assert_eq!(
            invalid.stderr(),
            "situate-backend: SITUATE_SYNC_CODE_KEY must contain 32 random bytes encoded as hex\n"
        );
        assert!(!ready.exists());
    }
    let mut enabled = start(Some("1"), Some(&support::fresh_device()));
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
    let mut observer = connect(db.url());
    assert_unready_after_disconnect(&db, address, 3);
    observer.simple_query("SELECT 1").unwrap();
}

#[test]
#[cfg(feature = "postgres-tests")]
fn failed_bind_or_open_never_reports_readiness() {
    let dir = tempdir().unwrap();
    let db = TestDatabase::new();
    let ready = dir.path().join("ready");
    let mut missing = Service::start("127.0.0.1:0", db.url(), &ready, false);
    assert!(!missing.wait_exit().success());
    assert_eq!(
        missing.stderr(),
        "situate-backend: cannot open store: synchronization store is not initialized\n"
    );
    assert!(!ready.exists());

    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut bad_bind = Service::start(
        &occupied.local_addr().unwrap().to_string(),
        db.url(),
        &ready,
        true,
    );
    assert!(!bad_bind.wait_exit().success());
    assert!(bad_bind.stderr().contains("cannot bind listener"));
    assert!(!ready.exists());
    let mut connection = connect(db.url());
    assert!(
        !connection
            .query_one("SELECT to_regclass('public.store_format') IS NOT NULL", &[])
            .unwrap()
            .get::<_, bool>(0)
    );

    connection
        .batch_execute(
            "CREATE TABLE foreign_contents (value TEXT);
                              INSERT INTO foreign_contents VALUES ('untouched')",
        )
        .unwrap();
    for (initialize, expected) in [
        (false, "incompatible synchronization store"),
        (true, "cannot initialize a store in a non-empty database"),
    ] {
        let mut refused = Service::start("127.0.0.1:0", db.url(), &ready, initialize);
        assert!(!refused.wait_exit().success());
        assert_eq!(
            refused.stderr(),
            format!("situate-backend: cannot open store: {expected}\n")
        );
        assert!(!ready.exists());
    }
    assert_eq!(
        connection
            .query_one("SELECT value FROM foreign_contents", &[])
            .unwrap()
            .get::<_, String>(0),
        "untouched"
    );
    assert!(
        !connection
            .query_one("SELECT to_regclass('public.store_format') IS NOT NULL", &[])
            .unwrap()
            .get::<_, bool>(0)
    );
}

#[test]
#[cfg(feature = "postgres-tests")]
fn a_running_service_excludes_other_instances_until_exit() {
    let dir = tempdir().unwrap();
    let db = TestDatabase::new();
    let ready = dir.path().join("first.ready");
    let denied_ready = dir.path().join("denied.ready");
    let mut store = Store::open(db.url(), true).unwrap();
    let session = support::register(&mut store, "owner@example.test");
    let scope = situate_backend::V1AccountScope {
        service: store.v1_service_namespace(),
        account: store.v1_session_identity(&session).unwrap().0,
    };
    let copy = store.reserve_v1_copy(&session, scope, [1; 32]).unwrap();
    drop(store);

    let mut first = Service::start("127.0.0.1:0", db.url(), &ready, false);
    let address = first.wait_ready(&ready);
    for initialize in [false, true] {
        let mut second = Service::start("127.0.0.1:0", db.url(), &denied_ready, initialize);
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
    drop(first);

    let mut restarted = Service::start("127.0.0.1:0", db.url(), &denied_ready, false);
    restarted.wait_ready(&denied_ready);
    let mut store = Store::open(db.url(), false).unwrap();
    store.check_v1_reservation(&session, scope, copy).unwrap();
}

#[test]
#[cfg(feature = "postgres-tests")]
fn initialization_requires_the_service_lock_before_writing() {
    let dir = tempdir().unwrap();
    let db = TestDatabase::new();
    let mut connection = connect(db.url());
    connection
        .query_one("SELECT pg_advisory_lock($1)", &[&0x5359_4e43_0000_0002_i64])
        .unwrap();
    let ready = dir.path().join("ready");
    let mut blocked = Service::start("127.0.0.1:0", db.url(), &ready, true);
    assert!(!blocked.wait_exit().success());
    assert!(
        blocked
            .stderr()
            .contains("synchronization store is locked by another service instance")
    );
    assert!(!ready.exists());
    assert!(matches!(
        Store::open(db.url(), false),
        Err(situate_backend::Error::UninitializedStore)
    ));

    drop(connection);
    let mut initialized = Service::start("127.0.0.1:0", db.url(), &ready, true);
    initialized.wait_ready(&ready);
}
