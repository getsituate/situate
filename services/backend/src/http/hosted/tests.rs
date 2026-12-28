use axum::{body::Body, routing::get};
use tower::ServiceExt;

use super::*;

#[test]
fn hosted_access_requires_explicit_all_or_a_nonempty_valid_list() {
    use serde_json::json;

    let file = tempfile::NamedTempFile::new().unwrap();
    let ca = rcgen::generate_simple_self_signed(vec!["relay.example.test".to_owned()]).unwrap();
    let mut config = json!({
        "trusted_peer": "172.30.94.2",
        "smtp": {
            "host": "relay.example.test", "port": 465, "ca_der_base64": STANDARD.encode(ca.cert.der()),
            "sender": "sync@example.test", "username": "synthetic", "password": "synthetic"
        }
    });
    let load = |config: &serde_json::Value| {
        std::fs::write(file.path(), config.to_string()).unwrap();
        Settings::load(file.path())
    };
    assert!(load(&config).is_err());
    for invalid in [
        json!(null),
        json!(true),
        json!(""),
        json!("ALL"),
        json!([]),
        json!(["Owner@example.test", "all"]),
    ] {
        config["allowed_emails"] = invalid;
        assert!(load(&config).is_err(), "{}", config["allowed_emails"]);
    }

    config["allowed_emails"] = json!(["Owner@EXAMPLE.test"]);
    assert_eq!(
        load(&config).unwrap().allowed_emails,
        Some(HashSet::from(["Owner@example.test".to_owned()]))
    );
    config["allowed_emails"] = json!("all");
    let settings = load(&config).unwrap();
    assert!(settings.allowed_emails.is_none());
    assert!(settings.posthog_token.is_none());
    assert!(settings.admin_email.is_none());
    for invalid in [
        json!(null),
        json!(""),
        json!("all"),
        json!(["staff@example.test"]),
        json!("*@example.test"),
        json!("staff@*.test"),
        json!("a?b@example.test"),
        json!("staff@example.test,other@example.test"),
        json!("Staff <staff@example.test>"),
        json!("staff@example.test\n"),
    ] {
        config["admin_email"] = invalid;
        assert_eq!(
            load(&config).err(),
            Some("invalid SITUATE_SYNC_HOSTED_FILE")
        );
    }
    config["admin_email"] = json!(" Staff@EXAMPLE.test ");
    assert_eq!(
        load(&config).unwrap().admin_email.as_deref(),
        Some("Staff@example.test")
    );

    for invalid in [
        "",
        "phx_abcdefghijklmnopqrst",
        "phc_tooShort",
        "phc_abcdefghijklmnopqrst!",
    ] {
        config["posthog_token"] = json!(invalid);
        assert_eq!(
            load(&config).err(),
            Some("invalid SITUATE_SYNC_HOSTED_FILE")
        );
    }
    let token = "phc_abcdefghijklmnopqrst";
    config["posthog_token"] = json!(token);
    assert_eq!(load(&config).unwrap().posthog_token.as_deref(), Some(token));

    config["smtp"]["port"] = json!(0);
    assert!(load(&config).is_err());
}

fn app() -> Router {
    let router = [
        "/healthz",
        "/readyz",
        "/v1/account/email-code",
        "/v1/account/sessions",
        "/v1/account/diagnostic-reports",
        "/v1/sync/records",
        "/v1/sync/events",
    ]
    .into_iter()
    .fold(Router::new(), |router, path| {
        router.route(path, get(|| async { StatusCode::OK }))
    });
    Ingress::new("172.30.94.2".parse().unwrap())
        .unwrap()
        .protect(router)
}

const PEER: &str = "172.30.94.2:30000";
const SOURCE: &str = "192.0.2.1";

async fn status(app: &Router, path: &str, peer: &str, sources: &[&str]) -> StatusCode {
    let mut request = Request::get(path)
        .header("Forwarded", "for=192.0.2.9")
        .header("X-Forwarded-For", "192.0.2.9")
        .header("X-Real-IP", "192.0.2.9");
    if let Ok(peer) = peer.parse() {
        request = request.extension(ConnectInfo(Peer(peer)));
    }
    for value in sources {
        request = request.header("X-Situate-Source", *value);
    }
    app.clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn the_plain_listener_uses_the_tcp_peer_even_when_forwarded_headers_disagree() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };
    for (peer, expected) in [("127.0.0.1", "200"), ("172.30.94.2", "403")] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = Ingress::new(peer.parse().unwrap())
            .unwrap()
            .protect(Router::new().route("/healthz", get(|| async { StatusCode::OK })));
        let server = axum::serve(
            WriteDeadline::new(listener, Duration::from_secs(2)),
            router.into_make_service_with_connect_info::<Peer>(),
        );
        let task = tokio::spawn(async move { server.await.unwrap() });
        let mut socket = TcpStream::connect(address).await.unwrap();
        socket.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 172.30.94.2\r\nX-Situate-Source: 192.0.2.1\r\nConnection: close\r\n\r\n").await.unwrap();
        let mut response = String::new();
        tokio::time::timeout(Duration::from_secs(2), socket.read_to_string(&mut response))
            .await
            .unwrap()
            .unwrap();
        task.abort();
        assert!(response.starts_with(&format!("HTTP/1.1 {expected} ")));
    }
}

#[tokio::test]
async fn only_the_socket_peer_and_one_source_address_admit_requests() {
    let app = app();
    for path in [
        "/healthz",
        "/readyz",
        "/v1/account/email-code",
        "/v1/account/diagnostic-reports",
        "/v1/sync/records",
        "/v1/sync/events",
    ] {
        assert_eq!(status(&app, path, PEER, &[SOURCE]).await, StatusCode::OK);
        for peer in ["", "172.30.94.3:30000"] {
            assert_eq!(
                status(&app, path, peer, &[SOURCE]).await,
                StatusCode::FORBIDDEN
            );
        }
        for sources in [
            &[][..],
            &[SOURCE, SOURCE],
            &["192.0.2.1, 192.0.2.2"],
            &["192.0.2.1:123"],
            &["::"],
        ] {
            assert_eq!(
                status(&app, path, PEER, sources).await,
                StatusCode::FORBIDDEN
            );
        }
    }
}

#[tokio::test]
async fn reports_have_a_separate_budget_per_verified_source() {
    let app = app();
    let path = "/v1/account/diagnostic-reports";
    for _ in 0..5 {
        assert_eq!(status(&app, path, PEER, &[SOURCE]).await, StatusCode::OK);
    }
    assert_eq!(
        status(&app, path, PEER, &["::ffff:192.0.2.1"]).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        status(&app, path, PEER, &["192.0.2.2"]).await,
        StatusCode::OK
    );
    assert_eq!(
        status(&app, "/v1/account/email-code", PEER, &[SOURCE]).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn account_attempts_share_a_source_budget_without_throttling_sync_or_probes() {
    let app = app();
    for _ in 0..60 {
        assert_eq!(
            status(&app, "/v1/account/email-code", PEER, &[SOURCE]).await,
            StatusCode::OK
        );
    }
    assert_eq!(
        status(&app, "/v1/account/sessions", PEER, &["::ffff:192.0.2.1"]).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        status(&app, "/v1/account/sessions", PEER, &["2001:db8::1"]).await,
        StatusCode::OK
    );
    assert_eq!(
        status(&app, "/v1/account/diagnostic-reports", PEER, &[SOURCE]).await,
        StatusCode::OK
    );
    for path in ["/readyz", "/v1/sync/records", "/v1/sync/events"] {
        assert_eq!(status(&app, path, PEER, &[SOURCE]).await, StatusCode::OK);
    }
}
