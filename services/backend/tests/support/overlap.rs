use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use situate_backend::account::{AccountAuth, VerifiedCode};

fn hosted(address: SocketAddrV4, method: &str, path: &str, bearer: &str) -> TcpStream {
    let mut stream = TcpStream::connect_timeout(&address.into(), TIMEOUT).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: localhost\r\nX-Situate-Source: 192.0.2.1\r\nAuthorization: Bearer {bearer}\r\nConnection: close\r\n\r\n").unwrap();
    stream
}

fn status(mut stream: TcpStream) -> u16 {
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn hosted_pair_shares_admission_and_drains_a_blocked_write_but_not_an_idle_stream() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let credential = support::fresh_device();
    let VerifiedCode::CreationRequired(ticket) =
        support::verify(&mut store, "member@example.test", &credential)
    else {
        panic!("missing creation ticket");
    };
    let token = AccountAuth::new([42; 32])
        .confirm_creation(&mut store, ticket.expose(), &credential, None)
        .unwrap();
    let bearer = token.expose();
    drop(store);

    let dir = tempdir().unwrap();
    let file = dir.path().join("hosted.json");
    let ca = rcgen::generate_simple_self_signed(vec!["relay.example.test".to_owned()]).unwrap();
    let config = serde_json::json!({
        "trusted_peer": "127.0.0.1", "allowed_emails": "all",
        "smtp": {
            "host": "relay.example.test", "port": 465, "ca_der_base64": STANDARD.encode(ca.cert.der()),
            "sender": "sync@example.test", "username": "synthetic", "password": "synthetic"
        }
    });
    fs::write(&file, config.to_string()).unwrap();
    let start = |name: &str| {
        let ready = dir.path().join(name);
        let mut service = Service::spawn(
            Command::new(env!("CARGO_BIN_EXE_situate-backend"))
                .env_clear()
                .args(["--listen", "127.0.0.1:0", "--ready-file"])
                .arg(&ready)
                .env("SITUATE_SYNC_DATABASE_URL", db.url())
                .env("SITUATE_SYNC_CODE_KEY", hex::encode([42; 32]))
                .env("SITUATE_SYNC_HOSTED_FILE", &file)
                .env("SITUATE_SYNC_OVERLAP", "v1"),
        );
        let address = service.wait_ready(&ready);
        (service, address)
    };
    let (mut first, blue) = start("blue");
    let (_second, green) = start("green");
    let reports = "/v1/account/diagnostic-reports";
    for address in [blue, green, blue, green, blue] {
        assert_eq!(status(hosted(address, "POST", reports, bearer)), 415);
    }
    assert_eq!(status(hosted(green, "POST", reports, bearer)), 429);
    let sessions = "/v1/account/sessions";
    assert_eq!(status(hosted(green, "POST", sessions, bearer)), 200);

    let mut events = hosted(blue, "GET", "/v1/sync/events", bearer);
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"event: ready") {
        let mut byte = [0];
        events.read_exact(&mut byte).unwrap();
        bytes.push(byte[0]);
        assert!(bytes.len() < 1024);
    }

    // Use the shell builtin because the slim test image has no kill executable.
    let signal = |name: &str| {
        assert!(
            Command::new("/bin/sh")
                .args([
                    "-c",
                    r#"kill -s "$1" "$2""#,
                    "signal",
                    name,
                    &first.0.id().to_string()
                ])
                .status()
                .unwrap()
                .success()
        );
    };
    signal("USR1");
    events.read_to_end(&mut bytes).unwrap();
    assert_eq!(status(hosted(blue, "POST", sessions, bearer)), 200);

    let mut holder = connect(db.url());
    let mut monitor = connect(db.url());
    let mut tx = holder.transaction().unwrap();
    let pid: i32 = tx
        .query_one("SELECT pg_backend_pid() FROM sessions FOR UPDATE", &[])
        .unwrap()
        .get(0);
    let sign_out = hosted(blue, "POST", "/v1/account/sign-out", bearer);
    let deadline = Instant::now() + TIMEOUT;
    while !monitor.query_one("SELECT EXISTS (SELECT FROM pg_stat_activity WHERE datname = current_database() AND $1 = ANY(pg_blocking_pids(pid)))", &[&pid]).unwrap().get::<_, bool>(0) {
        assert!(Instant::now() < deadline, "sign-out never reached the locked row");
        thread::sleep(Duration::from_millis(10));
    }
    signal("TERM");
    assert!(first.0.try_wait().unwrap().is_none());
    tx.commit().unwrap();
    assert_eq!(status(sign_out), 204);
    assert!(first.wait_exit().success(), "{}", first.stderr());
    assert_eq!(status(hosted(green, "POST", sessions, bearer)), 401);
    let (mut replacement, rollback) = start("rollback");
    assert_eq!(status(hosted(rollback, "POST", sessions, bearer)), 401);
    assert_eq!(status(hosted(rollback, "POST", reports, bearer)), 429);

    drop(_second);
    drop(holder);
    // Simulate losing the tunnel for this isolated database. A new process must
    // reacquire the service locks rather than keep using a dead writer.
    monitor.query(
        "SELECT pg_terminate_backend(pid, 5000) FROM pg_stat_activity
         WHERE datname = current_database() AND pid <> pg_backend_pid() AND backend_type = 'client backend'",
        &[],
    ).unwrap();
    for _ in 0..3 {
        assert_eq!(status(hosted(rollback, "GET", "/readyz", bearer)), 503);
        thread::sleep(Duration::from_millis(100));
        if replacement.0.try_wait().unwrap().is_some() {
            break;
        }
    }
    assert!(!replacement.wait_exit().success());
    assert!(replacement.stderr().contains("PostgreSQL session closed"));
    let (_rejoined, address) = start("rejoined");
    assert_eq!(status(hosted(address, "GET", "/readyz", bearer)), 200);
    assert_eq!(status(hosted(address, "POST", sessions, bearer)), 401);
}
