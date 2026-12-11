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
fn assert_unready_after_disconnect(db: &TestDatabase, address: SocketAddrV4) {
    let terminated: bool = connect(db.url())
        .query_one(
            "SELECT pg_terminate_backend(pid, 5000) FROM pg_stat_activity
             WHERE datname = current_database() AND pid <> pg_backend_pid()",
            &[],
        )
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
                "SELECT account_bytes, staging_bytes FROM limits WHERE id = 1",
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
    let mut service = Service::start("127.0.0.1:0", db.url(), &new_ready, false);
    let new_address = service.wait_ready(&new_ready);
    assert_eq!(
        request(
            new_address,
            b"GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n"
        ),
        "HTTP/1.1 200 OK"
    );
    assert_eq!(fs::read(&ready).unwrap(), original);
    assert_unready_after_disconnect(&db, new_address);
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
                command.arg("--allow-local-http");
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
    assert_unready_after_disconnect(&db, address);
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
    let copy = store
        .create_copy(&session, "setup", b"recovery record")
        .unwrap();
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
    assert_eq!(
        store.recovery_record(&session, &copy).unwrap(),
        b"recovery record"
    );
}

#[test]
#[cfg(feature = "postgres-tests")]
fn offline_upgrade_preserves_v1_data_and_rolls_back_on_interruption() {
    use situate_backend::{Error, PublicationOutcome, Rejection};

    let db = TestDatabase::new();
    let mut pg = connect(db.url());
    let mut fixture = pg.transaction().unwrap();
    fixture
        .batch_execute(include_str!("../src/schema/v1.sql"))
        .unwrap();
    fixture
        .batch_execute(
            "INSERT INTO store_format VALUES (1, 1, decode(CASE
             WHEN current_setting('server_version_num')::int >= 180000
               THEN 'b58ce8876336a63670468373602d15047aaf809275fb0894e7a3b9adb157e39f'
             ELSE 'aeb12692e9c51487c9269cb5e9611c21a652284ab5071e7d8c68b0dcb4551c3e' END, 'hex'));
         INSERT INTO limits VALUES (1, 1000000000, 134217728, 6);
         INSERT INTO auth_clock VALUES (1, 42);
         INSERT INTO accounts VALUES ('account');
         INSERT INTO devices VALUES ('account', 'device', sha256('device'::bytea));
         INSERT INTO sessions VALUES (sha256(decode(repeat('ab', 32), 'hex')), 'account', 'device');
         INSERT INTO copies VALUES ('copy', 'account', 'device', 'setup', 'record');
         INSERT INTO grants VALUES ('copy', 'account', 'device', FALSE);
         INSERT INTO units VALUES
             ('copy', 'retained', 3, sha256('abc'::bytea), 'abc', TRUE),
             ('copy', 'staged', 3, sha256('def'::bytea), 'def', FALSE);
         INSERT INTO publications VALUES
             ('copy', 'device', 'committed', sha256('committed'::bytea), 'revision', NULL),
             ('copy', 'device', 'rejected', sha256('rejected'::bytea), NULL, 'missing_material');
         INSERT INTO revision_units VALUES ('copy', 'revision', 0, 'retained');
         UPDATE copies SET head = 'revision';",
        )
        .unwrap();
    fixture.commit().unwrap();

    let identity = |client: &mut postgres::Client| {
        let row = client.query_one(
            "SELECT system_identifier, oid FROM pg_control_system(), pg_database WHERE datname = current_database()",
            &[],
        ).unwrap();
        (row.get::<_, i64>(0), row.get::<_, u32>(1))
    };
    let (system, oid) = identity(&mut pg);
    let expected = format!("{system}:{oid}");
    let spawn_upgrade = |step: &str, target: &str| {
        Service::spawn(
            Command::new(env!("CARGO_BIN_EXE_situate-backend"))
                .args([step, target])
                .env("SITUATE_SYNC_DATABASE_URL", db.url()),
        )
    };
    let migrate = || spawn_upgrade("--migrate-v1-to-v2", &expected);
    let refused_target = |target: &str, message: &str| {
        let mut service = spawn_upgrade("--migrate-v1-to-v2", target);
        assert!(!service.wait_exit().success());
        let stderr = service.stderr();
        assert!(stderr.contains(message), "{stderr}");
    };
    let refused = |message| refused_target(&expected, message);
    let other_db = TestDatabase::new();
    let (same_system, other_oid) = identity(&mut connect(other_db.url()));
    assert_eq!(same_system, system);
    assert_ne!(other_oid, oid);
    for wrong in [
        format!("{system}:{other_oid}"),
        format!("{}:{oid}", !system),
    ] {
        refused_target(
            &wrong,
            "database identity does not match the upgrade target",
        );
    }
    refused_target("0:bad", "invalid database identity");
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(matches!(
        Store::open(db.url(), true),
        Err(Error::NonEmptyDatabase)
    ));
    let service_lock = 0x5359_4e43_0000_0002_i64;
    pg.query_one("SELECT pg_advisory_lock($1)", &[&service_lock])
        .unwrap();
    refused("locked by another service instance");
    pg.query_one("SELECT pg_advisory_unlock($1)", &[&service_lock])
        .unwrap();
    pg.batch_execute("UPDATE store_format SET version = 42")
        .unwrap();
    refused("incompatible synchronization store");
    pg.batch_execute("UPDATE store_format SET version = 1; CREATE TABLE unknown (id int)")
        .unwrap();
    refused("incompatible synchronization store");
    pg.batch_execute("DROP TABLE unknown").unwrap();

    let interrupt = |pg: &mut postgres::Client, step| {
        // Block the marker update after the migration has changed the schema.
        let mut blocker = pg.transaction().unwrap();
        blocker
            .batch_execute("LOCK TABLE store_format IN SHARE MODE")
            .unwrap();
        let mut interrupted = spawn_upgrade(step, &expected);
        let mut monitor = connect(db.url());
        let deadline = Instant::now() + TIMEOUT;
        let pid = loop {
            if let Some(row) = monitor
                .query_opt(
                    "SELECT pid FROM pg_locks WHERE relation = 'store_format'::regclass
                     AND mode = 'RowExclusiveLock' AND NOT granted",
                    &[],
                )
                .unwrap()
            {
                break row.get::<_, i32>(0);
            }
            assert!(Instant::now() < deadline && interrupted.0.try_wait().unwrap().is_none());
            thread::sleep(Duration::from_millis(10));
        };
        assert!(
            monitor
                .query_one("SELECT pg_terminate_backend($1, 5000)", &[&pid])
                .unwrap()
                .get::<_, bool>(0)
        );
        assert!(!interrupted.wait_exit().success());
        blocker.rollback().unwrap();
    };
    interrupt(&mut pg, "--migrate-v1-to-v2");
    assert_eq!(
        pg.query_one("SELECT version FROM store_format", &[])
            .unwrap()
            .get::<_, i32>(0),
        1
    );
    assert!(!pg.query_one("SELECT EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid = 'units'::regclass AND attname = 'expires_at')", &[]).unwrap().get::<_, bool>(0));

    assert!(migrate().wait_exit().success());
    refused("incompatible synchronization store");
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    let mut wrong_v3 = spawn_upgrade("--migrate-v2-to-v3", &format!("{system}:{other_oid}"));
    assert!(!wrong_v3.wait_exit().success());
    assert!(
        wrong_v3
            .stderr()
            .contains("database identity does not match the upgrade target")
    );
    interrupt(&mut pg, "--migrate-v2-to-v3");
    assert!(
        pg.query_one(
            "SELECT version = 2 AND to_regclass('v1_deployment') IS NULL
             AND to_regclass('v1_reservations') IS NULL FROM store_format",
            &[],
        )
        .unwrap()
        .get::<_, bool>(0)
    );
    let mut upgrade = spawn_upgrade("--migrate-v2-to-v3", &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    pg.batch_execute(
        "UPDATE v1_deployment SET clock_floor = 100000;
         INSERT INTO v1_reservations VALUES
             ('10000000-0000-4000-8000-000000000001', 'account', 'device', decode(repeat('ee', 32), 'hex'), 186400)",
    )
    .unwrap();
    let v3_state = |pg: &mut postgres::Client| {
        let row = pg.query_one(
            "SELECT namespace, clock_floor, copy_id, account_id, creator_id, creation_id, expires_at
             FROM v1_deployment CROSS JOIN v1_reservations", &[],
        ).unwrap();
        (
            row.get::<_, Vec<u8>>(0),
            row.get::<_, i64>(1),
            row.get::<_, String>(2),
            row.get::<_, String>(3),
            row.get::<_, String>(4),
            row.get::<_, Vec<u8>>(5),
            row.get::<_, i64>(6),
        )
    };
    let reservation = v3_state(&mut pg);
    let assert_v3 = |pg: &mut postgres::Client| {
        assert!(
            pg.query_one(
                "SELECT version = 3 AND to_regclass('v1_genesis') IS NULL
                 AND to_regclass('v1_genesis_rejections') IS NULL FROM store_format",
                &[],
            )
            .unwrap()
            .get::<_, bool>(0)
        );
        assert_eq!(v3_state(pg), reservation);
    };
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert_v3(&mut pg);
    let step = "--migrate-v3-to-v4";
    let refuse_v4 = |target: &str, message: &str| {
        let mut service = spawn_upgrade(step, target);
        assert!(!service.wait_exit().success());
        assert!(service.stderr().contains(message));
    };
    refuse_v4(
        &format!("{system}:{other_oid}"),
        "database identity does not match the upgrade target",
    );
    pg.query_one("SELECT pg_advisory_lock($1)", &[&service_lock])
        .unwrap();
    refuse_v4(&expected, "locked by another service instance");
    pg.query_one("SELECT pg_advisory_unlock($1)", &[&service_lock])
        .unwrap();
    pg.batch_execute("CREATE INDEX unexpected ON v1_reservations(expires_at)")
        .unwrap();
    refuse_v4(&expected, "incompatible synchronization store");
    pg.batch_execute("DROP INDEX unexpected").unwrap();
    pg.batch_execute("UPDATE store_format SET version = 42")
        .unwrap();
    refuse_v4(&expected, "incompatible synchronization store");
    assert_eq!(
        pg.query_one("SELECT version FROM store_format", &[])
            .unwrap()
            .get::<_, i32>(0),
        42
    );
    pg.batch_execute("UPDATE store_format SET version = 3")
        .unwrap();
    interrupt(&mut pg, step);
    assert_v3(&mut pg);
    let mut upgrade = spawn_upgrade(step, &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    assert_eq!(v3_state(&mut pg), reservation);
    assert!(
        pg.query_one(
            "SELECT version = 4 AND NOT EXISTS (SELECT 1 FROM v1_genesis)
             AND NOT EXISTS (SELECT 1 FROM v1_genesis_rejections) FROM store_format",
            &[]
        )
        .unwrap()
        .get::<_, bool>(0)
    );
    refuse_v4(&expected, "incompatible synchronization store");

    let step = "--migrate-v4-to-v5";
    let assert_v4 = |pg: &mut postgres::Client| {
        assert!(matches!(
            Store::open(db.url(), false),
            Err(Error::IncompatibleStore)
        ));
        assert!(
            pg.query_one(
                "SELECT version = 4 AND to_regclass('v1_staged_units') IS NULL
             AND to_regclass('v1_genesis_rejections_v4') IS NULL FROM store_format",
                &[],
            )
            .unwrap()
            .get::<_, bool>(0)
        );
        assert_eq!(v3_state(pg), reservation);
    };
    let mut wrong = spawn_upgrade(step, &format!("{system}:{other_oid}"));
    assert!(!wrong.wait_exit().success());
    assert!(
        wrong
            .stderr()
            .contains("database identity does not match the upgrade target")
    );
    interrupt(&mut pg, step);
    assert_v4(&mut pg);
    let mut upgrade = spawn_upgrade(step, &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    assert_eq!(v3_state(&mut pg), reservation);
    assert!(!spawn_upgrade(step, &expected).wait_exit().success());
    Store::migrate_v5_to_v6(db.url(), expected.parse().unwrap()).unwrap();
    let step = "--migrate-v6-to-v7";
    assert!(
        !spawn_upgrade(step, &format!("{system}:{other_oid}"))
            .wait_exit()
            .success()
    );
    interrupt(&mut pg, step);
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(pg.query_one(
        "SELECT version = 6 AND to_regclass('v1_recovery_admissions') IS NULL
             AND to_regclass('v1_recovery_challenges') IS NULL AND to_regclass('v1_device_fences') IS NULL
         FROM store_format", &[],
    ).unwrap().get::<_, bool>(0));
    let mut upgrade = spawn_upgrade(step, &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    assert!(!spawn_upgrade(step, &expected).wait_exit().success());
    let step = "--migrate-v7-to-v8";
    assert!(
        !spawn_upgrade(step, &format!("{system}:{other_oid}"))
            .wait_exit()
            .success()
    );
    interrupt(&mut pg, step);
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(pg.query_one(
        "SELECT version = 7 AND to_regclass('v1_following_publications') IS NULL FROM store_format",
        &[],
    ).unwrap().get::<_, bool>(0));
    let mut upgrade = spawn_upgrade(step, &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    assert!(!spawn_upgrade(step, &expected).wait_exit().success());
    let step = "--migrate-v8-to-v9";
    assert!(
        !spawn_upgrade(step, &format!("{system}:{other_oid}"))
            .wait_exit()
            .success()
    );
    interrupt(&mut pg, step);
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(
        pg.query_one(
            "SELECT version = 8 AND to_regclass('v1_restarts') IS NULL
            AND to_regclass('v1_restart_verifications') IS NULL FROM store_format",
            &[],
        )
        .unwrap()
        .get::<_, bool>(0)
    );
    let mut upgrade = spawn_upgrade(step, &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    assert!(!spawn_upgrade(step, &expected).wait_exit().success());
    let step = "--migrate-v9-to-v10";
    assert!(
        !spawn_upgrade(step, &format!("{system}:{other_oid}"))
            .wait_exit()
            .success()
    );
    interrupt(&mut pg, step);
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(
        pg.query_one(
            "SELECT version = 9 AND to_regclass('v1_restart_cutovers') IS NULL FROM store_format",
            &[],
        )
        .unwrap()
        .get::<_, bool>(0)
    );
    let mut upgrade = spawn_upgrade(step, &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    assert!(!spawn_upgrade(step, &expected).wait_exit().success());
    let step = "--migrate-v10-to-v11";
    assert!(
        !spawn_upgrade(step, &format!("{system}:{other_oid}"))
            .wait_exit()
            .success()
    );
    interrupt(&mut pg, step);
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(
        pg.query_one(
            "SELECT version = 10 AND to_regclass('v1_pairing_attempts') IS NULL FROM store_format",
            &[],
        )
        .unwrap()
        .get::<_, bool>(0)
    );
    let mut upgrade = spawn_upgrade(step, &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    assert!(!spawn_upgrade(step, &expected).wait_exit().success());
    let step = "--migrate-v11-to-v12";
    assert!(
        !spawn_upgrade(step, &format!("{system}:{other_oid}"))
            .wait_exit()
            .success()
    );
    interrupt(&mut pg, step);
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(pg.query_one(
        "SELECT version = 11 AND to_regclass('v1_management_receipts') IS NULL FROM store_format", &[],
    ).unwrap().get::<_, bool>(0));
    let mut upgrade = spawn_upgrade(step, &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    assert!(!spawn_upgrade(step, &expected).wait_exit().success());
    let step = "--migrate-v12-to-v13";
    assert!(
        !spawn_upgrade(step, &format!("{system}:{other_oid}"))
            .wait_exit()
            .success()
    );
    interrupt(&mut pg, step);
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(pg.query_one(
        "SELECT version = 12 AND to_regclass('v1_deletion_verifications') IS NULL FROM store_format", &[],
    ).unwrap().get::<_, bool>(0));
    let mut upgrade = spawn_upgrade(step, &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    assert!(!spawn_upgrade(step, &expected).wait_exit().success());
    let step = "--migrate-v13-to-v14";
    assert!(
        !spawn_upgrade(step, &format!("{system}:{other_oid}"))
            .wait_exit()
            .success()
    );
    interrupt(&mut pg, step);
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(pg.query_one(
        "SELECT version = 13 AND to_regclass('v1_recovery_replacements') IS NULL FROM store_format", &[],
    ).unwrap().get::<_, bool>(0));
    let mut upgrade = spawn_upgrade(step, &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    assert!(!spawn_upgrade(step, &expected).wait_exit().success());
    let step = "--migrate-v14-to-v15";
    assert!(
        !spawn_upgrade(step, &format!("{system}:{other_oid}"))
            .wait_exit()
            .success()
    );
    interrupt(&mut pg, step);
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(pg.query_one(
        "SELECT version = 14 AND to_regclass('account_deletion_challenges') IS NULL FROM store_format", &[],
    ).unwrap().get::<_, bool>(0));
    let mut upgrade = spawn_upgrade(step, &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    assert!(!spawn_upgrade(step, &expected).wait_exit().success());
    let step = "--migrate-v15-to-v16";
    assert!(
        !spawn_upgrade(step, &format!("{system}:{other_oid}"))
            .wait_exit()
            .success()
    );
    interrupt(&mut pg, step);
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(
        pg.query_one(
            "SELECT version = 15 AND to_regclass('v1_download_leases') IS NULL FROM store_format",
            &[]
        )
        .unwrap()
        .get::<_, bool>(0)
    );
    let mut upgrade = spawn_upgrade(step, &expected);
    assert!(upgrade.wait_exit().success(), "{}", upgrade.stderr());
    assert!(!spawn_upgrade(step, &expected).wait_exit().success());
    drop(Store::open(other_db.url(), true).unwrap());
    let installed_layout = |pg: &mut postgres::Client| {
        let row = pg.query_one(
            "SELECT fingerprint, pg_get_indexdef('revision_units_reference'::regclass) FROM store_format",
            &[],
        ).unwrap();
        (row.get::<_, Vec<u8>>(0), row.get::<_, String>(1))
    };
    let upgraded = installed_layout(&mut pg);
    assert!(upgraded.1.ends_with("USING btree (copy_id, unit_id)"));
    assert_eq!(upgraded, installed_layout(&mut connect(other_db.url())));
    let row = pg
        .query_one(
            "SELECT account_bytes, staging_bytes, ciphertext_bytes,
            (SELECT floor FROM auth_clock),
            (SELECT expires_at BETWEEN clock_timestamp() + interval '167 hours 59 minutes'
                                   AND clock_timestamp() + interval '168 hours'
              AND ciphertext = 'def'::bytea FROM units WHERE id = 'staged'),
            (SELECT expires_at IS NULL FROM units WHERE id = 'retained') FROM limits",
            &[],
        )
        .unwrap();
    assert_eq!(
        (row.get(0), row.get(1), row.get(2), row.get(3)),
        (1_000_000_000_i64, 134_217_728_i64, 6_i64, 42_i64)
    );
    assert!(row.get::<_, bool>(4) && row.get::<_, bool>(5));
    let mut store = Store::open(db.url(), false).unwrap();
    let session = store.authenticate(&"ab".repeat(32)).unwrap();
    assert_eq!(store.recovery_record(&session, "copy").unwrap(), b"record");
    assert_eq!(
        store.head(&session, "copy").unwrap().unwrap().revision,
        "revision"
    );
    assert_eq!(
        store
            .read_unit(&session, "copy", "retained")
            .unwrap()
            .unwrap(),
        b"abc"
    );
    assert_eq!(
        store
            .publication_status(&session, "copy", "committed")
            .unwrap(),
        PublicationOutcome::Committed {
            revision: "revision".into()
        }
    );
    assert_eq!(
        store
            .publication_status(&session, "copy", "rejected")
            .unwrap(),
        PublicationOutcome::Rejected(Rejection::MissingMaterial)
    );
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
