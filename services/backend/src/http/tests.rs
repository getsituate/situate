use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use serde_json::{Value, json};
use situate_backend::{
    Limits,
    account::{DeliveryFailed, Secret},
};
use tower::ServiceExt as _;

use super::*;

mod events;
#[allow(dead_code)]
#[path = "../../tests/support/postgres.rs"]
mod fixture_database;
mod hosted_access;
mod reports;
mod reservations;

fn local_router<M: MailDelivery + Send + 'static>(state: AccountState<M>) -> Router {
    account_router(state, None)
}

async fn sign_in(app: &Router, state: &AccountState<Inbox>, email: &str, device: u8) -> String {
    sign_in_with_hostname(app, state, email, device, None).await
}

async fn sign_in_with_hostname(
    app: &Router,
    state: &AccountState<Inbox>,
    email: &str,
    device: u8,
    hostname: Option<&str>,
) -> String {
    let challenge = object(call(app, EMAIL_CODE, json!({"email": email})).await).await;
    let (_, code) = state.lock().await.mail.delivery.take().unwrap();
    let device = hex::encode([device; 32]);
    let verified = object(call(app, VERIFY, json!({
        "email": email, "challengeId": challenge["challengeId"], "code": code, "deviceCredential": device, "hostname": hostname
    })).await).await;
    if verified["kind"] == "signedIn" {
        return verified["bearer"].as_str().unwrap().to_owned();
    }
    let confirmed = object(
        call(
            app,
            CONFIRM,
            json!({"ticket": verified["ticket"], "deviceCredential": device, "hostname": hostname}),
        )
        .await,
    )
    .await;
    confirmed["bearer"].as_str().unwrap().to_owned()
}

async fn end_email_cooldown(state: &AccountState<Inbox>, url: &str, email: &str) {
    let (url, email) = (url.to_owned(), email.to_owned());
    blocking(state.clone(), move |_| {
        fixture_database::connect(&url)
            .execute(
                "UPDATE email_requests SET requested_at = 0 WHERE email = $1",
                &[&email],
            )
            .unwrap();
        Ok(())
    })
    .await
    .unwrap();
}

const EMAIL_CODE: &str = "/v1/account/email-code";
const VERIFY: &str = "/v1/account/verify-code";
const CONFIRM: &str = "/v1/account/confirm-creation";
const SIGN_OUT: &str = "/v1/account/sign-out-all";
const EMAIL: &str = "owner@example.test";

#[derive(Default)]
struct Inbox {
    delivery: Option<(String, String)>,
    unavailable: bool,
    allowed: Option<&'static str>,
    after_restart_delivery: Option<Box<dyn FnOnce() + Send>>,
}

impl MailDelivery for Inbox {
    fn allows_recipient(&self, email: &str) -> bool {
        self.allowed.is_none_or(|allowed| email == allowed)
    }

    fn deliver(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        if self.unavailable {
            return Err(DeliveryFailed);
        }
        self.delivery = Some((email.to_owned(), code.expose().to_owned()));
        Ok(())
    }

    fn deliver_deletion(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        self.deliver(email, code)
    }

    fn deliver_account_deletion(
        &mut self,
        email: &str,
        code: &Secret,
    ) -> Result<(), DeliveryFailed> {
        self.deliver(email, code)
    }

    fn deliver_restart(&mut self, email: &str, code: &Secret) -> Result<(), DeliveryFailed> {
        self.deliver(email, code)?;
        if let Some(after) = self.after_restart_delivery.take() {
            after();
        }
        Ok(())
    }
}

impl ServiceState<Inbox> {
    async fn lock(&self) -> tokio::sync::MutexGuard<'_, LocalAccount<Inbox>> {
        self.account.lock().await
    }
}

fn fixture(test: impl AsyncFnOnce(AccountState<Inbox>)) {
    fixture_with_limits(Limits::default(), async |state, _| test(state).await);
}

fn fixture_with_limits(limits: Limits, test: impl AsyncFnOnce(AccountState<Inbox>, &str)) {
    let db = fixture_database::TestDatabase::new();
    let state = ServiceState::open(
        LocalAccount {
            store: Store::open_with_limits(db.url(), true, limits).unwrap(),
            auth: AccountAuth::new([42; 32]),
            mail: Inbox::default(),
        },
        db.url(),
    )
    .unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test(state.clone(), db.url()));
}

fn post(path: &str) -> axum::http::request::Builder {
    Request::post(path).header(header::CONTENT_TYPE, "application/json")
}

async fn call(app: &Router, path: &str, body: Value) -> Response {
    app.clone()
        .oneshot(post(path).body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}

async fn object(response: Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn empty(response: Response, status: StatusCode) {
    assert_eq!(response.status(), status);
    assert!(
        to_bytes(response.into_body(), 4096)
            .await
            .unwrap()
            .is_empty()
    );
}

async fn sign_out(app: &Router, authorization: Option<&str>) -> Response {
    sign_out_at(app, SIGN_OUT, authorization).await
}

async fn sign_out_at(app: &Router, path: &str, authorization: Option<&str>) -> Response {
    let mut request = Request::post(path);
    if let Some(authorization) = authorization {
        request = request.header(header::AUTHORIZATION, authorization);
    }
    app.clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

#[test]
fn creates_account_and_revokes_its_bearer_only_with_an_empty_body() {
    check_sign_out("/v1/account/sign-out");
    check_sign_out(SIGN_OUT);
}

fn check_sign_out(path: &'static str) {
    fixture(async |state| {
        let app = local_router(state.clone());
        let response =
            object(call(&app, EMAIL_CODE, json!({"email": "owner@EXAMPLE.TEST"})).await).await;
        let challenge = response["challengeId"].as_str().unwrap();
        assert_eq!(response, json!({"challengeId": challenge}));
        let limited = call(&app, EMAIL_CODE, json!({"email": EMAIL})).await;
        let seconds = limited.headers()[header::RETRY_AFTER]
            .to_str()
            .unwrap()
            .parse::<u64>()
            .unwrap();
        assert!((1..=60).contains(&seconds));
        empty(limited, StatusCode::TOO_MANY_REQUESTS).await;
        let (recipient, code) = state.lock().await.mail.delivery.take().unwrap();
        assert_eq!(recipient, EMAIL);
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|byte| byte.is_ascii_digit()));
        let device = "01".repeat(32);
        let wrong_code = if code == "000000" { "000001" } else { "000000" };
        let mut verification = json!({"email": EMAIL, "challengeId": challenge, "code": wrong_code, "deviceCredential": device, "hostname": null});
        empty(
            call(&app, VERIFY, verification.clone()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        verification["code"] = json!(code);
        let response = object(call(&app, VERIFY, verification).await).await;
        let ticket = response["ticket"].as_str().unwrap();
        assert_eq!(
            response,
            json!({"kind": "creationRequired", "ticket": ticket})
        );
        empty(
            call(
                &app,
                CONFIRM,
                json!({"ticket": ticket, "deviceCredential": "02".repeat(32), "hostname": null}),
            )
            .await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let confirmation = json!({"ticket": ticket, "deviceCredential": device, "hostname": null});
        let response = object(call(&app, CONFIRM, confirmation.clone()).await).await;
        let bearer = response["bearer"].as_str().unwrap();
        assert_eq!(response, json!({"bearer": bearer}));
        empty(
            call(&app, CONFIRM, confirmation).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let unauthorized = sign_out_at(&app, path, None).await;
        assert_eq!(unauthorized.headers()[header::WWW_AUTHENTICATE], "Bearer");
        empty(unauthorized, StatusCode::UNAUTHORIZED).await;
        let authorized =
            || Request::post(path).header(header::AUTHORIZATION, format!("Bearer {bearer}"));
        let declared_body = authorized()
            .header(header::CONTENT_LENGTH, "1")
            .body(Body::empty())
            .unwrap();
        empty(
            app.clone().oneshot(declared_body).await.unwrap(),
            StatusCode::BAD_REQUEST,
        )
        .await;
        let streamed_body = authorized()
            .body(Body::from_stream(Body::from("x").into_data_stream()))
            .unwrap();
        empty(
            app.clone().oneshot(streamed_body).await.unwrap(),
            StatusCode::BAD_REQUEST,
        )
        .await;
        let chunked = authorized()
            .header(header::TRANSFER_ENCODING, "chunked")
            .body(Body::empty())
            .unwrap();
        empty(
            app.clone().oneshot(chunked).await.unwrap(),
            StatusCode::BAD_REQUEST,
        )
        .await;
        let authorization = format!("bEaReR   {bearer}");
        empty(
            sign_out_at(&app, path, Some(&authorization)).await,
            StatusCode::NO_CONTENT,
        )
        .await;
        empty(
            sign_out_at(&app, path, Some(&authorization)).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
    });
}

#[test]
fn bearer_header_requires_ascii_spaces_and_exactly_one_token() {
    let mut headers = HeaderMap::new();
    for value in [
        "Bearer",
        "Bearer   ",
        "Bearer\ttoken",
        "Bearer token second",
        "Bearer token,second",
    ] {
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static(value));
        assert!(bearer_token(&headers).is_err());
    }
    let valid = HeaderValue::from_static("bEaReR   token");
    headers.insert(header::AUTHORIZATION, valid.clone());
    assert_eq!(bearer_token(&headers).ok(), Some("token"));
    headers.append(header::AUTHORIZATION, valid);
    assert!(bearer_token(&headers).is_err());
}

#[test]
fn reports_delivery_failure_without_issuing_a_challenge_id() {
    fixture(async |state| {
        state.lock().await.mail.unavailable = true;
        let app = local_router(state);
        empty(
            call(&app, EMAIL_CODE, json!({"email": EMAIL})).await,
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await;
    });
}

#[test]
fn existing_account_verification_uses_the_signed_in_response_shape() {
    let body = serde_json::to_value(VerifyCodeResponse::SignedIn {
        bearer: "synthetic".into(),
    })
    .unwrap();
    assert_eq!(body, json!({"kind": "signedIn", "bearer": "synthetic"}));
}

#[test]
fn rejects_unsafe_input_and_bodies_without_delivery_or_echo() {
    fixture(async |state| {
        let app = local_router(state.clone());
        for email in [
            "",
            "user\r\nBcc: other@example.test",
            "contains\0nul",
            &"x".repeat(1025),
        ] {
            empty(
                call(&app, EMAIL_CODE, json!({"email": email})).await,
                StatusCode::BAD_REQUEST,
            )
            .await;
        }
        empty(
            call(&app, EMAIL_CODE, json!({"email": 123})).await,
            StatusCode::UNPROCESSABLE_ENTITY,
        )
        .await;
        let too_large = json!({"email": EMAIL, "unused": "x".repeat(4096)});
        empty(
            call(&app, EMAIL_CODE, too_large).await,
            StatusCode::PAYLOAD_TOO_LARGE,
        )
        .await;
        let request = Request::post(EMAIL_CODE)
            .body(Body::from("private input"))
            .unwrap();
        empty(
            app.oneshot(request).await.unwrap(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        )
        .await;
        assert!(state.lock().await.mail.delivery.is_none());
    });
}

#[test]
fn sends_and_verifies_a_code_for_the_approved_address_only() {
    fixture(async |state| {
        let allowed = "\"Owner..sync\"@signup.example.test";
        let submitted = " \"Owner..sync\"@SIGNUP.EXAMPLE.TEST ";
        state.lock().await.mail.allowed = Some(allowed);
        let app = local_router(state.clone());
        empty(
            call(
                &app,
                EMAIL_CODE,
                json!({"email": "other@signup.example.test"}),
            )
            .await,
            StatusCode::FORBIDDEN,
        )
        .await;
        assert!(state.lock().await.mail.delivery.is_none());
        let reply = call(&app, EMAIL_CODE, json!({"email": submitted})).await;
        assert_eq!(reply.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&to_bytes(reply.into_body(), 4096).await.unwrap()).unwrap();
        let (recipient, code) = state.lock().await.mail.delivery.take().unwrap();
        assert_eq!(recipient, allowed);
        let credential = hex::encode([1; 32]);
        let reply = call(
            &app,
            VERIFY,
            json!({
                "email": submitted,
                "challengeId": body["challengeId"],
                "code": code,
                "deviceCredential": credential,
                "hostname": null,
            }),
        )
        .await;
        assert_eq!(reply.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&to_bytes(reply.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(body["kind"], "creationRequired");
    });
}

#[test]
fn times_out_waiting_for_a_busy_store_without_sending_mail() {
    fixture(async |state| {
        tokio::time::pause();
        let app = local_router(state.clone());
        let guard = state.lock().await;
        empty(
            call(&app, EMAIL_CODE, json!({"email": EMAIL})).await,
            StatusCode::REQUEST_TIMEOUT,
        )
        .await;
        drop(guard);
        assert!(state.lock().await.mail.delivery.is_none());
    });
}
