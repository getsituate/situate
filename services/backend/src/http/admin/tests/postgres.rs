use std::sync::mpsc as gate;

use situate_backend::{
    Store,
    account::{AccountAuth, CodeRequest, DeliveryFailed, Secret, VerifiedCode},
};
use tokio::{runtime::Builder, sync::oneshot, time::timeout};

use super::*;
use crate::http::{Routes, ServiceState, account_router};

#[derive(Default)]
struct Inbox(String);

impl MailDelivery for Inbox {
    fn deliver(&mut self, _: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        self.0 = code.expose().to_owned();
        Ok(())
    }
}

struct Relay {
    started: Option<oneshot::Sender<String>>,
    finish: gate::Receiver<bool>,
}

impl MailDelivery for Relay {
    fn deliver(&mut self, _: &str, _: &Secret) -> Result<(), DeliveryFailed> {
        panic!("admin login must not send a customer code")
    }

    fn deliver_admin(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        assert_eq!(email, EMAIL);
        self.started
            .take()
            .unwrap()
            .send(code.expose().into())
            .unwrap();
        if self.finish.recv_timeout(Duration::from_secs(5)).unwrap() {
            Ok(())
        } else {
            Err(DeliveryFailed)
        }
    }
}

fn account(db: &database::TestDatabase) -> AccountState<Inbox> {
    ServiceState::open(
        LocalAccount {
            store: Store::open(db.url(), true).unwrap(),
            auth: AccountAuth::new([42; 32]).with_admin_mailbox(Some(EMAIL)),
            mail: Inbox::default(),
        },
        db.url(),
    )
    .unwrap()
}

#[test]
fn overlap_shares_staff_limits_and_report_tokens_but_not_browser_sessions() {
    let db = database::TestDatabase::new();
    drop(Store::open(db.url(), true).unwrap());
    let portal = || {
        let state = ServiceState::open(
            LocalAccount {
                store: Store::open_for_overlap(db.url(), [42; 32]).unwrap(),
                auth: AccountAuth::new([42; 32]).with_admin_mailbox(Some(EMAIL)),
                mail: Inbox::default(),
            },
            db.url(),
        )
        .unwrap();
        let (_, admin, queue) = fixture(RIGHTS);
        let portal = data(&state.account.blocking_lock().store, db.url()).unwrap();
        let app = ingress().protect(super::super::secure(
            admin.clone(),
            portal.router,
            None,
            Some(state),
        ));
        (app, admin, queue)
    };
    let (blue, admin, mut queue) = portal();
    let (green, _, _other_queue) = portal();
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let cookie = login(&blue, &admin, &mut queue).await;
            assert_eq!(using(&green, "/api/session", &cookie).await.status(), 401);
            assert_eq!(using(&blue, "/api/session", &cookie).await.status(), 200);
            let resend = call(&green, request("/api/code"), json!({"email": EMAIL})).await;
            assert_eq!(resend.status(), 429);
            assert!(resend.headers().contains_key(header::RETRY_AFTER));
            check_shared_report_tokens(&blue, &green, &cookie).await;
        });
}

async fn check_shared_report_tokens(blue: &Router, green: &Router, cookie: &str) {
    let manage = |action| {
        call(
            blue,
            request("/api/session").header(header::COOKIE, cookie),
            action,
        )
    };
    let create = || manage(json!({"action": "createToken"}));
    let read = |token: &Value| {
        let header = format!("Bearer {}", token["created"]["secret"].as_str().unwrap());
        request("/api/reports").header(header::AUTHORIZATION, header)
    };
    let token = object(create().await).await;
    assert_eq!(call(green, read(&token), json!({})).await.status(), 200);
    object(manage(json!({"action": "revokeToken", "id": token["created"]["id"]})).await).await;
    assert_eq!(call(green, read(&token), json!({})).await.status(), 401);

    let active = object(create().await).await;
    for app in [blue, green].into_iter().cycle().take(60) {
        assert_eq!(call(app, read(&active), json!({})).await.status(), 200);
    }
    let limited = call(blue, read(&active), json!({})).await;
    assert_eq!(limited.status(), 429);
    assert!(limited.headers().contains_key(header::RETRY_AFTER));
}

#[test]
fn readiness_detects_loss_of_only_the_enabled_portal_connection() {
    let db = database::TestDatabase::new();
    let state = account(&db);
    let portal = data(
        &state.account.blocking_lock().store,
        &format!("{}&application_name=test_portal", db.url()),
    )
    .unwrap();
    let reader = portal.reader.clone();
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let enabled = runtime.block_on(async {
        account_router(
            state.clone(),
            Some(Routes::LocalAdmin {
                token: "test".into(),
                key: [42; 32],
                portal,
            }),
        )
    });
    let disabled = account_router(state.clone(), None);
    let readiness = |app: &Router| {
        let request = Request::get("/readyz").body(Body::empty()).unwrap();
        runtime
            .block_on(app.clone().oneshot(request))
            .unwrap()
            .status()
    };
    assert_eq!(readiness(&enabled), StatusCode::OK);
    {
        let _busy = reader.blocking_lock();
        assert_eq!(readiness(&enabled), StatusCode::SERVICE_UNAVAILABLE);
    }
    assert_eq!(readiness(&enabled), StatusCode::OK);
    let terminated: bool = database::connect(db.url())
        .query_one(
            "SELECT pg_terminate_backend(pid, 5000) FROM pg_stat_activity
             WHERE datname = current_database() AND application_name = 'test_portal'",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(terminated);
    assert_eq!(readiness(&disabled), StatusCode::OK);
    assert_eq!(readiness(&enabled), StatusCode::SERVICE_UNAVAILABLE);
}

async fn send(state: &AccountState<Inbox>, success: bool) -> (Admin, String, String) {
    let (app, admin, queue) = fixture(RIGHTS);
    let (started, delivery) = oneshot::channel();
    let (release, finish) = gate::channel();
    let relay = Relay {
        started: Some(started),
        finish,
    };
    let worker = tokio::spawn(dispatch(state.clone(), relay, admin.auth.clone(), queue));
    challenge(&app, "Other@example.test").await;
    let id = challenge(&app, "Owner@EXAMPLE.test").await;
    let code = timeout(Duration::from_secs(5), delivery)
        .await
        .unwrap()
        .unwrap();
    // While SMTP is blocked, neither account access nor other requests should wait on it.
    assert!(state.account.try_lock().is_ok());
    challenge(&app, "Another@example.test").await;
    assert_eq!(verify_response(&app, &id, &code).await.status(), 401);
    release.send(success).unwrap();
    drop(app);
    let auth = admin.auth.clone();
    drop(admin);
    worker.await.unwrap();
    (
        Admin {
            auth,
            queue: mpsc::channel(1).0,
        },
        id,
        code,
    )
}

#[test]
fn delivery_failure_is_generic_and_spends_only_the_configured_mail_budget() {
    let db = database::TestDatabase::new();
    let state = account(&db);
    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let disabled = account_router(
                state.clone(),
                Some(Routes::Hosted {
                    ingress: ingress(),
                    admin: None,
                }),
            );
            assert_eq!(
                call(&disabled, request("/api/code"), json!({"email": EMAIL}))
                    .await
                    .status(),
                404
            );
            let (admin, id, code) = send(&state, false).await;
            let app = ingress().protect(secure(admin, Router::new(), None));
            assert_eq!(verify_response(&app, &id, &code).await.status(), 401);
        });
    let mut conn = database::connect(db.url());
    let rows = conn.query("SELECT email FROM email_requests", &[]).unwrap();
    assert_eq!(rows.len(), 1);
    assert_ne!(rows[0].get::<_, String>(0), EMAIL);
    for table in [
        "accounts",
        "devices",
        "sessions",
        "creation_tickets",
        "email_challenges",
    ] {
        assert!(
            conn.query(&format!("SELECT 1 FROM {table}"), &[])
                .unwrap()
                .is_empty()
        );
    }
    let mut account = state.account.blocking_lock();
    let LocalAccount { auth, store, .. } = &mut *account;
    assert!(matches!(
        auth.reserve_admin_email(store, EMAIL).unwrap(),
        AdminReservation::Cooldown(_)
    ));
    conn.execute(
        "UPDATE email_requests SET requested_at = requested_at - 61",
        &[],
    )
    .unwrap();
    assert_eq!(
        auth.reserve_admin_email(store, EMAIL).unwrap(),
        AdminReservation::Reserved
    );
    conn.execute(
        "UPDATE email_requests SET requested_at = requested_at - 61",
        &[],
    )
    .unwrap();
    assert_eq!(
        auth.reserve_admin_email(store, EMAIL).unwrap(),
        AdminReservation::Exhausted
    );
}

#[test]
fn the_worker_waits_out_a_remaining_delivery_cooldown_after_restart() {
    let db = database::TestDatabase::new();
    let state = account(&db);
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(send(&state, true));
    database::connect(db.url())
        .execute(
            "UPDATE email_requests SET requested_at = requested_at - 58",
            &[],
        )
        .unwrap();
    // A fresh in-memory challenge can arrive before the persistent cooldown expires.
    let (mut admin, id, code) = runtime.block_on(send(&state, true));

    // The restarted process still admits a resend, but both hourly slots are spent.
    let (sender, queue) = mpsc::channel(1);
    admin.queue = sender;
    let auth = admin.auth.clone();
    let app = ingress().protect(secure(admin, Router::new(), None));
    database::connect(db.url())
        .execute(
            "UPDATE email_requests SET requested_at = requested_at - 61",
            &[],
        )
        .unwrap();
    runtime.block_on(async {
        tokio::time::pause();
        advance(Duration::from_secs(61)).await;
        tokio::time::resume();
        let retry = challenge(&app, EMAIL).await;
        drop(app);
        let relay = Relay {
            started: None,
            finish: gate::channel().1,
        };
        dispatch(state.clone(), relay, auth.clone(), queue).await;
        let admin = Admin {
            auth,
            queue: mpsc::channel(1).0,
        };
        let app = ingress().protect(secure(admin, Router::new(), None));
        let body = json!({"challengeId":retry, "previousChallengeId":id, "code":code});
        assert_eq!(
            call(&app, request("/api/verify"), body.clone())
                .await
                .status(),
            200
        );
        assert_eq!(call(&app, request("/api/verify"), body).await.status(), 401);
        assert_eq!(verify_response(&app, &id, &code).await.status(), 401);
    });
}

#[test]
fn a_customer_code_between_staff_requests_does_not_silently_drop_the_resend() {
    struct Mailbox(mpsc::UnboundedSender<String>);
    impl MailDelivery for Mailbox {
        fn deliver(&mut self, _: &str, _: &Secret) -> Result<(), DeliveryFailed> {
            panic!("wrong mail purpose")
        }
        fn deliver_admin(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
            assert_eq!(email, EMAIL);
            self.0.send(code.expose().to_owned()).unwrap();
            Ok(())
        }
    }

    let db = database::TestDatabase::new();
    let state = account(&db);
    let mut conn = database::connect(db.url());
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let (app, admin, queue) = fixture(RIGHTS);
    let (relay, mut received) = mpsc::unbounded_channel();
    let worker = runtime.spawn(dispatch(
        state.clone(),
        Mailbox(relay),
        admin.auth.clone(),
        queue,
    ));
    let first = runtime.block_on(async {
        let id = challenge(&app, EMAIL).await;
        let code = timeout(Duration::from_secs(5), received.recv())
            .await
            .unwrap()
            .unwrap();
        (id, code)
    });
    {
        let mut account = state.account.blocking_lock();
        let LocalAccount { auth, store, mail } = &mut *account;
        assert!(matches!(
            auth.request_code(store, mail, EMAIL).unwrap(),
            CodeRequest::Sent(_)
        ));
    }
    // At resend, the staff code is 61 seconds old but the customer code is only 31.
    conn.execute(
        "UPDATE email_requests SET requested_at = requested_at - CASE WHEN email = $1 THEN 31 ELSE 61 END",
        &[&EMAIL],
    ).unwrap();
    runtime.block_on(async {
        tokio::time::pause();
        advance(Duration::from_secs(61)).await;
        tokio::time::resume();
        let id = challenge(&app, EMAIL).await;
        let code = timeout(Duration::from_secs(5), received.recv())
            .await
            .unwrap()
            .unwrap();
        drop(app);
        let auth = admin.auth.clone();
        drop(admin);
        worker.await.unwrap();
        let admin = Admin {
            auth,
            queue: mpsc::channel(1).0,
        };
        let app = ingress().protect(secure(admin, Router::new(), None));
        assert_eq!(
            verify_response(&app, &first.0, &first.1).await.status(),
            401
        );
        assert_eq!(verify_response(&app, &id, &code).await.status(), 200);
    });
}

#[test]
fn sync_throttling_does_not_identify_the_staff_mailbox() {
    let db = database::TestDatabase::new();
    let state = account(&db);
    let mut conn = database::connect(db.url());
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    // The dispatcher handles both addresses, but sends only to EMAIL.
    runtime.block_on(send(&state, true));
    let sync = account_router(state, None);
    let addresses = [EMAIL, "Other@example.test"];
    for email in addresses {
        conn.execute(
            "INSERT INTO email_requests SELECT $1, auth_floor - 120 FROM service_state CROSS JOIN generate_series(1,2)",
            &[&email],
        ).unwrap();
    }
    for expected in [200, 429] {
        let mut retries = Vec::new();
        for email in addresses {
            let response = runtime.block_on(call(
                &sync,
                Request::post("/v1/account/email-code").header("content-type", "application/json"),
                json!({"email": email}),
            ));
            assert_eq!(response.status(), expected);
            if expected == 429 {
                retries.push(
                    response.headers()[header::RETRY_AFTER]
                        .to_str()
                        .unwrap()
                        .parse::<i64>()
                        .unwrap(),
                );
            }
        }
        if expected == 429 {
            assert!(retries[0] > 60 && (retries[0] - retries[1]).abs() <= 1);
        }
    }
}

#[test]
fn admin_login_does_not_consume_customer_challenges_or_replace_their_sessions() {
    let db = database::TestDatabase::new();
    let state = account(&db);
    let device = hex::encode([7; 32]);
    let bearer = {
        let mut account = state.account.blocking_lock();
        let LocalAccount { auth, store, mail } = &mut *account;
        let CodeRequest::Sent(id) = auth.request_code(store, mail, EMAIL).unwrap() else {
            panic!()
        };
        let VerifiedCode::CreationRequired(ticket) = auth
            .verify_code(store, EMAIL, &id, &mail.0, &device, None)
            .unwrap()
        else {
            panic!()
        };
        auth.confirm_creation(store, ticket.expose(), &device, None)
            .unwrap()
    };
    database::connect(db.url())
        .execute(
            "UPDATE email_requests SET requested_at = requested_at - 61",
            &[],
        )
        .unwrap();
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let (admin, id, code) = runtime.block_on(send(&state, true));
    let mut account = state.account.blocking_lock();
    let LocalAccount { auth, store, mail } = &mut *account;
    let CodeRequest::Sent(customer) = auth.request_code(store, mail, EMAIL).unwrap() else {
        panic!()
    };
    assert!(matches!(
        auth.verify_code(store, EMAIL, &id, &code, &device, None),
        Err(situate_backend::Error::Denied)
    ));
    let app = ingress().protect(secure(admin, Router::new(), None));
    let cookie = runtime.block_on(async {
        assert_eq!(
            verify_response(&app, &customer, &mail.0).await.status(),
            401
        );
        let sync = format!("__Host-situate-admin={}", bearer.expose());
        assert_eq!(using(&app, "/api/session", &sync).await.status(), 401);
        let response = verify_response(&app, &id, &code).await;
        assert_eq!(response.status(), 200);
        response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    });
    assert!(
        store
            .authenticate(cookie.split_once('=').unwrap().1)
            .is_err()
    );
    assert!(store.authenticate(bearer.expose()).is_ok());
    assert!(matches!(
        auth.verify_code(store, EMAIL, &customer, &mail.0, &device, None)
            .unwrap(),
        VerifiedCode::SignedIn(_)
    ));
}
