use situate_sync_protocol::ReservationRequest;

use super::*;

fn open(url: &str, emails: &[&str]) -> AccountState<Inbox> {
    let store = Store::open(url, false)
        .unwrap()
        .with_allowed_emails(emails.iter().map(|email| email.to_string()).collect());
    ServiceState::open(
        LocalAccount {
            store,
            auth: AccountAuth::new([42; 32]),
            mail: Inbox::default(),
        },
        url,
    )
    .unwrap()
}

async fn check_access(app: &Router, token: &str, service: [u8; 32], expected: StatusCode) {
    let identify = ReservationRequest::Identify { service };
    for request in [
        Request::post("/v1/account/sessions").body(Body::empty()),
        Request::post("/v1/sync/records")
            .header(header::CONTENT_TYPE, "application/vnd.situate.sync+cbor")
            .body(Body::from(identify.encode())),
        Request::get("/v1/sync/events").body(Body::empty()),
    ] {
        let mut request = request.unwrap();
        request.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), expected);
    }
}

#[test]
fn reopening_blocks_removed_bearers_codes_and_tickets_but_keeps_other_accounts() {
    const KEEP: &str = "Owner@example.test";
    const PENDING: &str = "pending@example.test";
    let db = fixture_database::TestDatabase::new();
    let service = Store::open(db.url(), true).unwrap().v1_service_namespace();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let state = open(db.url(), &[EMAIL, KEEP, PENDING]);
    let (removed, kept, verification, confirmation) = runtime.block_on(async {
        let app = local_router(state.clone());
        let removed = sign_in(&app, &state, EMAIL, 1).await;
        let kept = sign_in(&app, &state, "Owner@EXAMPLE.TEST", 2).await;
        end_email_cooldown(&state, db.url(), EMAIL).await;
        let challenge = object(call(&app, EMAIL_CODE, json!({"email": EMAIL})).await).await;
        let (_, code) = state.lock().await.mail.delivery.take().unwrap();
        let verification = json!({"email": EMAIL, "challengeId": challenge["challengeId"], "code": code, "deviceCredential": "03".repeat(32), "hostname": null});
        let challenge = object(call(&app, EMAIL_CODE, json!({"email": PENDING})).await).await;
        let (_, code) = state.lock().await.mail.delivery.take().unwrap();
        let device = "04".repeat(32);
        let verified = object(call(&app, VERIFY, json!({"email": PENDING, "challengeId": challenge["challengeId"], "code": code, "deviceCredential": device, "hostname": null})).await).await;
        let confirmation = json!({"ticket": verified["ticket"], "deviceCredential": device, "hostname": null});
        (removed, kept, verification, confirmation)
    });
    drop(state);
    let state = open(db.url(), &[KEEP]);
    runtime.block_on(async {
        let app = local_router(state.clone());
        check_access(&app, &removed, service, StatusCode::UNAUTHORIZED).await;
        check_access(&app, &kept, service, StatusCode::OK).await;
        empty(
            call(&app, VERIFY, verification).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        empty(
            call(&app, CONFIRM, confirmation).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        empty(
            call(&app, EMAIL_CODE, json!({"email": EMAIL})).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        assert!(state.lock().await.mail.delivery.is_none());
    });
}
