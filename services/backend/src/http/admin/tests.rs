use std::time::Duration;

use axum::{extract::ConnectInfo, http::request::Builder, routing::get};
use serde_json::{Value, json};
use tokio::time::advance;
use tower::ServiceExt as _;

use super::*;
use crate::http::hosted::{Ingress, Peer};

#[cfg(feature = "postgres-tests")]
#[expect(
    clippy::duplicate_mod,
    reason = "The account router tests keep their database fixture private"
)]
#[path = "../../../tests/support/postgres.rs"]
mod database;
#[cfg(feature = "postgres-tests")]
mod postgres;

const EMAIL: &str = "Owner@example.test";
const SOURCE: &str = "192.0.2.1";
const HOST: &str = "admin.getsituate.com";
const RIGHTS: &[Right] = &[Right::Reports, Right::Accounts];

fn ingress() -> Ingress {
    Ingress::new("172.30.94.2".parse().unwrap()).unwrap()
}

fn secure(admin: Admin, portal: Router, local_token: Option<Arc<str>>) -> Router {
    super::secure::<()>(admin, portal, local_token, None)
}

fn fixture(rights: &'static [Right]) -> (Router, Admin, mpsc::Receiver<Delivery>) {
    let (admin, receiver) = Admin::new(
        Staff {
            email: EMAIL.into(),
            rights,
        },
        [42; 32],
    );
    let ok = || async { StatusCode::OK };
    let portal = Router::new()
        .route("/", get(ok))
        .route("/api/report", post(ok))
        .route("/api/reports", post(ok))
        .route("/api/account", post(ok))
        .route("/api/accounts", post(ok))
        .route("/api/other", post(ok));
    let app = ingress().protect(secure(admin.clone(), portal, None).route("/healthz", get(ok)));
    (app, admin, receiver)
}

#[tokio::test]
async fn local_api_requires_the_stack_token_and_its_own_origin() {
    let (_, admin, _queue) = fixture(RIGHTS);
    let app = secure(admin, Router::new(), Some("per-run".into()));
    let request = || {
        Request::post("/api/session")
            .header("content-type", "application/json")
            .header("x-situate-csrf", "1")
            .header("origin", "https://127.0.0.1")
    };
    let with_token = || request().header("x-situate-local-admin", "per-run");
    for invalid in [
        request(),
        request().header("x-situate-local-admin", "wrong"),
        with_token().header("x-situate-local-admin", "per-run"),
        with_token().uri("/api/session?query"),
    ] {
        assert_eq!(call(&app, invalid, json!({})).await.status(), 404);
    }
    assert_eq!(call(&app, with_token(), json!({})).await.status(), 401);
    assert_eq!(
        call(&app, with_token().uri("/api/reports"), json!({}))
            .await
            .status(),
        401
    );
    let mut foreign = with_token();
    foreign
        .headers_mut()
        .unwrap()
        .insert("origin", "https://admin.getsituate.com".parse().unwrap());
    assert_eq!(call(&app, foreign, json!({})).await.status(), 403);
    assert_eq!(
        call(
            &app,
            with_token().uri("/api/code"),
            json!({"email":LOCAL_EMAIL})
        )
        .await
        .status(),
        200
    );
}

fn request(path: &str) -> Builder {
    Request::post(path)
        .extension(ConnectInfo(Peer("172.30.94.2:30000".parse().unwrap())))
        .header("host", HOST)
        .header("x-situate-source", SOURCE)
        .header("x-situate-admin", "1")
        .header("origin", "https://admin.getsituate.com")
        .header("x-situate-csrf", "1")
        .header("content-type", "application/json")
}

async fn call(app: &Router, request: Builder, body: Value) -> Response {
    app.clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}

async fn object(response: Response) -> Value {
    assert_eq!(response.status(), 200);
    assert!(
        !response
            .headers()
            .contains_key("access-control-allow-origin")
    );
    serde_json::from_slice(&to_bytes(response.into_body(), 1024).await.unwrap()).unwrap()
}

async fn challenge(app: &Router, email: &str) -> String {
    let body = object(call(app, request("/api/code"), json!({"email":email})).await).await;
    let id = body["challengeId"].as_str().unwrap();
    assert_eq!(body, json!({"challengeId": id}));
    assert_eq!(hex::decode(id).unwrap().len(), 16);
    id.to_owned()
}

async fn verify_response(app: &Router, id: &str, code: &str) -> Response {
    call(
        app,
        request("/api/verify"),
        json!({"challengeId":id,"code":code}),
    )
    .await
}

async fn using(app: &Router, path: &str, cookie: &str) -> Response {
    call(app, request(path).header(header::COOKIE, cookie), json!({})).await
}

async fn login(app: &Router, admin: &Admin, receiver: &mut mpsc::Receiver<Delivery>) -> String {
    let id = challenge(app, EMAIL).await;
    let delivery = receiver.try_recv().unwrap();
    assert_eq!(delivery.id, id);
    admin.lock().unwrap().delivered(&id);
    let code = delivery.code.expose();
    let (first, second) = tokio::join!(
        verify_response(app, &id, code),
        verify_response(app, &id, code)
    );
    let (success, denied) = if first.status() == 200 {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(denied.status(), 401);
    let cookie = success.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(object(success).await, json!({"expiresIn":1800}));
    let (pair, attributes) = cookie.split_once(';').unwrap();
    assert_eq!(
        attributes,
        " Max-Age=1800; Path=/; Secure; HttpOnly; SameSite=Strict"
    );
    assert_eq!(
        hex::decode(pair.strip_prefix("__Host-situate-admin=").unwrap())
            .unwrap()
            .len(),
        32
    );
    pair.to_owned()
}

#[tokio::test]
async fn only_the_marked_admin_host_with_verified_source_can_reach_the_portal() {
    let (app, _, mut queue) = fixture(RIGHTS);
    for (name, value, status) in [
        ("host", "sync.getsituate.com", 404),
        ("x-situate-admin", "0", 404),
        ("x-situate-source", "::", 403),
        ("origin", "https://sync.getsituate.com", 403),
        ("x-situate-csrf", "0", 403),
        ("content-type", "text/plain", 400),
    ] {
        for mode in ["missing", "wrong", "duplicate"] {
            let mut req = request("/api/code");
            if mode != "duplicate" {
                req.headers_mut().unwrap().remove(name);
            }
            if mode != "missing" {
                req = req.header(name, value);
            }
            let response = call(&app, req, json!({"email":EMAIL})).await;
            assert_eq!(response.status(), status, "{name} {mode}");
        }
    }
    let bad_peer =
        request("/api/code").extension(ConnectInfo(Peer("172.30.94.3:1234".parse().unwrap())));
    assert_eq!(
        call(&app, bad_peer, json!({"email": EMAIL})).await.status(),
        403
    );
    for path in ["/api/other", "/api/code?x=1", "/healthz"] {
        assert_eq!(call(&app, request(path), json!({})).await.status(), 404);
    }
    for body in [
        json!([EMAIL]),
        json!({"email":"missing"}),
        json!({"email":EMAIL,"rights":true}),
    ] {
        assert_eq!(call(&app, request("/api/code"), body).await.status(), 400);
    }
    assert_eq!(
        call(&app, request("/").method("GET"), json!({}))
            .await
            .status(),
        200
    );
    assert_eq!(
        call(&app, request("/api/code").method("GET"), json!({}))
            .await
            .status(),
        404
    );
    assert!(queue.try_recv().is_err());
}

#[tokio::test]
async fn bearer_is_routed_only_to_report_handlers_and_never_uses_the_staff_session() {
    let bearer = format!("Bearer sreport_{:064x}", 1);
    let (app, admin, mut queue) = fixture(RIGHTS);
    let cookie = login(&app, &admin, &mut queue).await;
    let authorized = |path| request(path).header(header::AUTHORIZATION, &bearer);
    for path in ["/api/reports", "/api/report"] {
        let response = call(&app, authorized(path), json!({})).await;
        assert_eq!(response.status(), 200);
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        for invalid in [
            request(path).header(header::AUTHORIZATION, "Bearer invalid"),
            authorized(path).header(header::AUTHORIZATION, &bearer),
            authorized(path).header(header::COOKIE, &cookie),
            request(path)
                .header(header::AUTHORIZATION, "invalid")
                .header(header::COOKIE, &cookie),
        ] {
            assert_eq!(call(&app, invalid, json!({})).await.status(), 401);
        }
    }
    for path in [
        "/api/account",
        "/api/accounts",
        "/api/session",
        "/api/logout",
        "/api/code",
        "/api/verify",
    ] {
        assert_eq!(call(&app, authorized(path), json!({})).await.status(), 401);
    }
    assert_eq!(using(&app, "/api/accounts", &cookie).await.status(), 200);
}

#[tokio::test]
async fn managing_report_tokens_requires_a_report_session_and_never_accepts_an_owner() {
    let (app, admin, mut queue) = fixture(&[Right::Accounts]);
    let cookie = login(&app, &admin, &mut queue).await;
    for action in [
        json!({"action":"listTokens"}),
        json!({"action":"createToken"}),
        json!({"action":"revokeToken","id":"id"}),
    ] {
        let session = || request("/api/session");
        assert_eq!(call(&app, session(), action.clone()).await.status(), 401);
        assert_eq!(
            call(&app, session().header(header::COOKIE, &cookie), action)
                .await
                .status(),
            403
        );
    }
    for body in [
        json!({"action":"createToken","owner": EMAIL}),
        json!({"action":"createToken","expiresAt": 99}),
        json!({"action":"revokeToken"}),
    ] {
        assert_eq!(
            call(
                &app,
                request("/api/session").header(header::COOKIE, &cookie),
                body
            )
            .await
            .status(),
            400
        );
    }
}

#[tokio::test(start_paused = true)]
async fn report_read_limit_follows_the_token_across_sources_and_resets_after_a_minute() {
    let bearer = format!("Bearer sreport_{:064x}", 1);
    let other = format!("Bearer sreport_{:064x}", 2);
    let (app, _, _) = fixture(RIGHTS);
    let read = |key: &str| request("/api/reports").header(header::AUTHORIZATION, key);
    for _ in 0..60 {
        assert_eq!(call(&app, read(&bearer), json!({})).await.status(), 200);
    }
    let mut moved = read(&bearer);
    moved
        .headers_mut()
        .unwrap()
        .insert("x-situate-source", "192.0.2.2".parse().unwrap());
    let limited = call(&app, moved, json!({})).await;
    assert_eq!(limited.status(), 429);
    assert_eq!(limited.headers()[header::RETRY_AFTER], "60");
    assert_eq!(call(&app, read(&other), json!({})).await.status(), 200);
    advance(Duration::from_secs(60)).await;
    assert_eq!(call(&app, read(&bearer), json!({})).await.status(), 200);
}

#[tokio::test(start_paused = true)]
async fn session_is_host_only_non_sliding_and_each_read_checks_its_own_right() {
    for (rights, reports, accounts) in [
        (&[Right::Reports][..], 200, 403),
        (&[Right::Accounts][..], 403, 200),
    ] {
        let (app, admin, mut queue) = fixture(rights);
        let cookie = login(&app, &admin, &mut queue).await;
        for (path, status) in [
            ("/api/reports", reports),
            ("/api/report", reports),
            ("/api/accounts", accounts),
            ("/api/account", accounts),
        ] {
            assert_eq!(using(&app, path, "").await.status(), 401);
            assert_eq!(using(&app, path, &cookie).await.status(), status);
        }
        assert_eq!(
            using(&app, "/api/session", &format!("{cookie}; {cookie}"))
                .await
                .status(),
            401
        );
        assert_eq!(
            using(&fixture(rights).0, "/api/session", &cookie)
                .await
                .status(),
            401
        );
        advance(Duration::from_secs(1799)).await;
        assert_eq!(
            object(using(&app, "/api/session", &cookie).await).await,
            json!({"expiresIn":1})
        );
        advance(Duration::from_secs(1)).await;
        for path in ["/api/session", "/api/accounts", "/api/report"] {
            assert_eq!(using(&app, path, &cookie).await.status(), 401);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_login_revokes_the_previous_session_and_logout_needs_the_current_cookie() {
    let (app, admin, mut queue) = fixture(RIGHTS);
    let old = login(&app, &admin, &mut queue).await;
    advance(Duration::from_secs(60)).await;
    let current = login(&app, &admin, &mut queue).await;
    assert_eq!(using(&app, "/api/session", &old).await.status(), 401);
    assert_eq!(using(&app, "/api/logout", &old).await.status(), 204);
    let mut cross_site = request("/api/logout").header(header::COOKIE, &current);
    cross_site.headers_mut().unwrap().remove("origin");
    assert_eq!(call(&app, cross_site, json!({})).await.status(), 403);
    assert_eq!(using(&app, "/api/session", &current).await.status(), 200);
    let response = using(&app, "/api/logout", &current).await;
    assert_eq!(response.status(), 204);
    assert!(
        response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(using(&app, "/api/report", &current).await.status(), 401);
}

#[tokio::test(start_paused = true)]
async fn unknown_addresses_follow_the_same_cooldown_without_authorizing_delivery() {
    let (app, admin, mut queue) = fixture(RIGHTS);
    for (email, allowed) in [
        ("owner@example.test", false),
        ("Other@example.test", false),
        (" Owner@EXAMPLE.test ", true),
    ] {
        let id = challenge(&app, email).await;
        let delivery = queue.try_recv().unwrap();
        assert_eq!(admin.lock().unwrap().pending(&delivery), allowed);
        assert_eq!(
            verify_response(&app, &id, delivery.code.expose())
                .await
                .status(),
            401
        );
        let response = call(&app, request("/api/code"), json!({"email":email})).await;
        assert_eq!(response.status(), 429);
        assert_eq!(response.headers()[header::RETRY_AFTER], "60");
    }
}

#[tokio::test(start_paused = true)]
async fn an_undelivered_resend_requires_the_original_handle_and_preserves_attempts() {
    for expire in [true, false] {
        let (app, admin, mut queue) = fixture(RIGHTS);
        let id = challenge(&app, EMAIL).await;
        let first = queue.try_recv().unwrap();
        admin.lock().unwrap().delivered(&id);
        let old = first.code.expose();
        let wrong = if old == "000000" { "111111" } else { "000000" };
        for _ in 0..4 {
            assert_eq!(verify_response(&app, &id, wrong).await.status(), 401);
        }
        advance(Duration::from_secs(60)).await;
        let next = challenge(&app, EMAIL).await;
        let other = challenge(&app, "other@example.test").await;
        assert_eq!(verify_response(&app, &next, old).await.status(), 401);
        let retry = |new_id: &str, code: &str| {
            call(
                &app,
                request("/api/verify"),
                json!({"challengeId": new_id, "previousChallengeId": id, "code": code}),
            )
        };
        assert_eq!(retry(&other, old).await.status(), 401);
        if expire {
            advance(Duration::from_secs(540)).await;
        } else {
            assert_eq!(retry(&next, wrong).await.status(), 401);
        }
        assert_eq!(retry(&next, old).await.status(), 401);
        assert_eq!(verify_response(&app, &id, old).await.status(), 401);
    }
}

#[tokio::test(start_paused = true)]
async fn expired_replaced_or_exhausted_challenges_cannot_be_redeemed() {
    let (app, admin, mut queue) = fixture(RIGHTS);
    let first = challenge(&app, EMAIL).await;
    let stale = queue.try_recv().unwrap();
    advance(Duration::from_secs(60)).await;
    let second = challenge(&app, EMAIL).await;
    let new = queue.try_recv().unwrap();
    admin.lock().unwrap().delivered(&first);
    admin.lock().unwrap().delivered(&second);
    assert_eq!(
        verify_response(&app, &first, stale.code.expose())
            .await
            .status(),
        401
    );
    let wrong = if new.code.expose() == "000000" {
        "111111"
    } else {
        "000000"
    };
    for _ in 0..5 {
        assert_eq!(verify_response(&app, &second, wrong).await.status(), 401);
    }
    assert_eq!(
        verify_response(&app, &second, new.code.expose())
            .await
            .status(),
        401
    );
    advance(Duration::from_secs(3600)).await;
    let third = challenge(&app, EMAIL).await;
    let expired = queue.try_recv().unwrap();
    admin.lock().unwrap().delivered(&third);
    advance(Duration::from_secs(600)).await;
    assert_eq!(
        verify_response(&app, &third, expired.code.expose())
            .await
            .status(),
        401
    );
}

#[tokio::test(start_paused = true)]
async fn switching_sources_or_resending_does_not_reset_recipient_limits() {
    let (_, admin, _) = fixture(RIGHTS);
    for n in 1..=2 {
        let source = std::net::Ipv4Addr::new(192, 0, 2, n).into();
        let job = admin.lock().unwrap().request(source, EMAIL.into()).unwrap();
        for _ in 0..(5 * n) {
            assert_eq!(
                admin
                    .lock()
                    .unwrap()
                    .verify(source, &job.id, None, "123456"),
                Err(Failure::Unauthorized)
            );
        }
        if n == 2 {
            assert!(matches!(
                admin
                    .lock()
                    .unwrap()
                    .verify(source, &job.id, None, "123456"),
                Err(Failure::Throttled(_))
            ));
        }
        advance(Duration::from_secs(60)).await;
    }
    let source = SOURCE.parse().unwrap();
    assert_eq!(
        admin.lock().unwrap().request(source, EMAIL.into()).err(),
        Some(Failure::Throttled(3480))
    );
    advance(Duration::from_secs(3480)).await;
    assert!(admin.lock().unwrap().request(source, EMAIL.into()).is_ok());
}

#[tokio::test(start_paused = true)]
async fn limits_survive_lost_replies_and_bound_distinct_addresses_and_unknown_challenges() {
    let (_, admin, _) = fixture(RIGHTS);
    let source = SOURCE.parse().unwrap();
    let mut auth = admin.lock().unwrap();
    for n in 0..MAX_REQUESTS {
        let ip = std::net::Ipv4Addr::new(192, 0, 2, n as u8).into();
        auth.request(ip, format!("{n}@example.test")).unwrap();
    }
    assert_eq!(
        auth.request(source, EMAIL.into()).err(),
        Some(Failure::Throttled(3600))
    );
    for _ in 0..30 {
        assert_eq!(
            auth.verify(source, "missing", None, "123456"),
            Err(Failure::Unauthorized)
        );
    }
    assert_eq!(
        auth.verify(source, "missing", None, "123456"),
        Err(Failure::Throttled(600))
    );
}
