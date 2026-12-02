use axum::http::{Method, request::Builder};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use super::*;

const COPIES: &str = "/v1/copies";
const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const XYZ_SHA256: &str = "3608bca1e44ea6c4d268eb6db02260269892c0b42b86bbf1e77a6fa16c3c9282";
const SHA256: &str = "x-situate-sha256";
const OCTET_STREAM: &str = "application/octet-stream";

pub(super) async fn sign_in(
    app: &Router,
    state: &AccountState<Inbox>,
    email: &str,
    device: u8,
) -> String {
    let challenge = object(call(app, EMAIL_CODE, json!({"email": email})).await).await;
    let (_, code) = state.lock().await.mail.delivery.take().unwrap();
    let device = hex::encode([device; 32]);
    let verified = object(call(app, VERIFY, json!({
        "email": email, "challengeId": challenge["challengeId"], "code": code, "deviceCredential": device
    })).await).await;
    if verified["kind"] == "signedIn" {
        return verified["bearer"].as_str().unwrap().to_owned();
    }
    let confirmed = object(
        call(
            app,
            CONFIRM,
            json!({"ticket": verified["ticket"], "deviceCredential": device}),
        )
        .await,
    )
    .await;
    confirmed["bearer"].as_str().unwrap().to_owned()
}

pub(super) async fn end_email_cooldown(state: &AccountState<Inbox>, url: &str, email: &str) {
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

fn authorized(method: Method, path: &str, bearer: &str) -> Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
}

fn unit(path: &str, bearer: &str, digest: &str) -> Builder {
    authorized(Method::PUT, path, bearer)
        .header(header::CONTENT_TYPE, OCTET_STREAM)
        .header(SHA256, digest)
}

async fn send(app: &Router, request: Builder, body: impl Into<Body>) -> Response {
    let response = app
        .clone()
        .oneshot(request.body(body.into()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    response
}

async fn json_request(
    app: &Router,
    method: Method,
    path: &str,
    bearer: &str,
    body: Value,
) -> Response {
    send(
        app,
        authorized(method, path, bearer).header(header::CONTENT_TYPE, "application/json"),
        body.to_string(),
    )
    .await
}

async fn create(app: &Router, bearer: &str, record: &str) -> Response {
    json_request(
        app,
        Method::POST,
        COPIES,
        bearer,
        json!({"creationId": "setup", "recoveryRecordHex": record}),
    )
    .await
}

async fn copy_id(app: &Router, bearer: &str) -> String {
    object(create(app, bearer, "0123").await).await["copyId"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn get(app: &Router, path: &str, bearer: &str) -> Response {
    send(app, authorized(Method::GET, path, bearer), Body::empty()).await
}

#[test]
fn workspace_wire_distinguishes_staged_material_from_published_revisions() {
    fixture_with_limits(
        Limits {
            account_bytes: 9,
            staging_bytes: 9,
        },
        async |state, _| {
            let app = local_router(state.clone());
            let bearer = sign_in(&app, &state, EMAIL, 1).await;
            let copy = copy_id(&app, &bearer).await;
            let scope = format!("{COPIES}/{copy}");
            let head = format!("{scope}/head");
            let manifest = format!("{scope}/units/manifest");
            let operation = format!("{scope}/publications/first");
            let missing = format!("{scope}/publications/incomplete");
            let stale = format!("{scope}/publications/stale");
            let input = json!({"expectedHead": null, "manifest": "manifest", "payloads": ["pack/z", "pack/a"]});
            let publish = |path, input| json_request(&app, Method::PUT, path, &bearer, input);
            assert_eq!(
                object(create(&app, &bearer, "0123").await).await,
                json!({"copyId": copy})
            );
            empty(create(&app, &bearer, "0124").await, StatusCode::CONFLICT).await;
            assert_eq!(
                object(get(&app, COPIES, &bearer).await).await,
                json!({"copies": []})
            );
            assert_eq!(
                object(get(&app, &head, &bearer).await).await,
                json!({"head": null})
            );
            assert_eq!(
                object(get(&app, &operation, &bearer).await).await,
                json!({"kind": "notRecorded"})
            );
            empty(
                send(
                    &app,
                    authorized(Method::HEAD, &manifest, &bearer),
                    Body::empty(),
                )
                .await,
                StatusCode::NOT_FOUND,
            )
            .await;
            empty(
                publish(&operation, json!({"manifest": "manifest", "payloads": []})).await,
                StatusCode::BAD_REQUEST,
            )
            .await;
            let missing_material = json!({"kind": "rejected", "reason": "missingMaterial"});
            assert_eq!(
                object(publish(&missing, input.clone()).await).await,
                missing_material
            );

            empty(
                send(&app, unit(&manifest, &bearer, XYZ_SHA256), "abc").await,
                StatusCode::BAD_REQUEST,
            )
            .await;
            empty(
                send(
                    &app,
                    authorized(Method::HEAD, &manifest, &bearer),
                    Body::empty(),
                )
                .await,
                StatusCode::NOT_FOUND,
            )
            .await;
            for path in [
                &manifest,
                &format!("{scope}/units/pack%2Fz"),
                &format!("{scope}/units/pack%2Fa"),
            ] {
                empty(
                    send(&app, unit(path, &bearer, ABC_SHA256), "abc").await,
                    StatusCode::NO_CONTENT,
                )
                .await;
            }
            empty(
                send(
                    &app,
                    unit(&format!("{scope}/units/extra"), &bearer, ABC_SHA256),
                    "abc",
                )
                .await,
                StatusCode::INSUFFICIENT_STORAGE,
            )
            .await;
            empty(
                send(&app, unit(&manifest, &bearer, ABC_SHA256), "abc").await,
                StatusCode::NO_CONTENT,
            )
            .await;
            empty(
                send(&app, unit(&manifest, &bearer, XYZ_SHA256), "xyz").await,
                StatusCode::CONFLICT,
            )
            .await;
            let accepted = send(
                &app,
                authorized(Method::HEAD, &manifest, &bearer),
                Body::empty(),
            )
            .await;
            assert_eq!(accepted.headers()[SHA256], ABC_SHA256);
            assert_eq!(accepted.headers()["x-situate-unit-length"], "3");
            empty(accepted, StatusCode::OK).await;
            empty(get(&app, &manifest, &bearer).await, StatusCode::NOT_FOUND).await;
            assert_eq!(
                object(publish(&missing, input.clone()).await).await,
                missing_material
            );

            let receipt = object(publish(&operation, input.clone()).await).await;
            let revision = receipt["revision"].as_str().unwrap();
            assert!(!revision.is_empty());
            assert_eq!(receipt, json!({"kind": "committed", "revision": revision}));
            assert_eq!(
                object(publish(&operation, input.clone()).await).await,
                receipt
            );
            assert_eq!(object(get(&app, &operation, &bearer).await).await, receipt);
            assert_eq!(
                object(publish(&stale, input).await).await,
                json!({"kind": "rejected", "reason": "staleHead"})
            );
            empty(
                publish(
                    &operation,
                    json!({"expectedHead": null, "manifest": "manifest", "payloads": []}),
                )
                .await,
                StatusCode::CONFLICT,
            )
            .await;
            assert_eq!(
                object(get(&app, &head, &bearer).await).await,
                json!({"head": {"revision": revision, "manifest": "manifest", "payloads": ["pack/z", "pack/a"]}})
            );
            assert_eq!(
                object(get(&app, COPIES, &bearer).await).await,
                json!({"copies": [copy]})
            );
            let download = get(&app, &manifest, &bearer).await;
            assert_eq!(download.status(), StatusCode::OK);
            assert_eq!(download.headers()[header::CONTENT_TYPE], OCTET_STREAM);
            assert_eq!(download.headers()[SHA256], ABC_SHA256);
            assert_eq!(download.headers()["x-situate-unit-length"], "3");
            assert_eq!(to_bytes(download.into_body(), 3).await.unwrap(), "abc");
        },
    );
}

#[test]
fn workspace_scope_comes_from_the_bearer_and_listing_does_not_grant_access() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let foreign = sign_in(&app, &state, "other@example.test", 2).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let same_account = sign_in(&app, &state, EMAIL, 3).await;
        let copy = copy_id(&app, &owner).await;
        let scope = format!("{COPIES}/{copy}");
        let head = format!("{scope}/head");
        let manifest = format!("{scope}/units/manifest");
        let operation = format!("{scope}/publications/first");
        empty(
            send(&app, unit(&manifest, &owner, ABC_SHA256), "abc").await,
            StatusCode::NO_CONTENT,
        )
        .await;
        object(
            json_request(
                &app,
                Method::PUT,
                &operation,
                &owner,
                json!({"expectedHead": null, "manifest": "manifest", "payloads": []}),
            )
            .await,
        )
        .await;
        assert_eq!(
            object(get(&app, COPIES, &same_account).await).await,
            json!({"copies": [copy]})
        );
        assert_eq!(
            object(get(&app, COPIES, &foreign).await).await,
            json!({"copies": []})
        );
        for unauthorized in [&foreign, &same_account] {
            for path in [&head, &manifest, &operation] {
                empty(get(&app, path, unauthorized).await, StatusCode::FORBIDDEN).await;
            }
            empty(
                send(&app, unit(&manifest, unauthorized, ABC_SHA256), "abc").await,
                StatusCode::FORBIDDEN,
            )
            .await;
            empty(
                send(
                    &app,
                    authorized(Method::HEAD, &manifest, unauthorized),
                    Body::empty(),
                )
                .await,
                StatusCode::FORBIDDEN,
            )
            .await;
            empty(
                json_request(
                    &app,
                    Method::PUT,
                    &operation,
                    unauthorized,
                    json!({"expectedHead": null, "manifest": "manifest", "payloads": []}),
                )
                .await,
                StatusCode::FORBIDDEN,
            )
            .await;
        }
        for request in [
            Request::get(COPIES),
            authorized(Method::GET, COPIES, &"0".repeat(64)),
            authorized(Method::GET, COPIES, &owner)
                .header(header::AUTHORIZATION, format!("Bearer {owner}")),
        ] {
            let response = send(&app, request, Body::empty()).await;
            assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Bearer");
            empty(response, StatusCode::UNAUTHORIZED).await;
        }
        empty(
            json_request(
                &app,
                Method::POST,
                COPIES,
                &foreign,
                json!({"creationId": "setup", "recoveryRecordHex": "0123", "accountId": copy}),
            )
            .await,
            StatusCode::BAD_REQUEST,
        )
        .await;
        empty(
            get(&app, &format!("{scope}/recovery"), &same_account).await,
            StatusCode::NOT_FOUND,
        )
        .await;
        let second = object(
            json_request(
                &app,
                Method::POST,
                COPIES,
                &owner,
                json!({"creationId": "second", "recoveryRecordHex": "0123"}),
            )
            .await,
        )
        .await;
        let second_head = format!("{COPIES}/{}/head", second["copyId"].as_str().unwrap());
        let devices = format!("{scope}/devices");
        let owner_devices = object(get(&app, &devices, &owner).await).await;
        let owner_id = owner_devices["currentDeviceId"].as_str().unwrap();
        assert_eq!(owner_devices["devices"], json!([owner_id]));
        let manage = object(get(&app, &devices, &same_account).await).await;
        assert_eq!(manage["devices"], json!([owner_id]));
        assert_ne!(manage["currentDeviceId"], owner_id);
        empty(get(&app, &devices, &foreign).await, StatusCode::FORBIDDEN).await;

        let revoke = format!("{devices}/{owner_id}");
        empty(
            send(
                &app,
                authorized(Method::DELETE, &revoke, &foreign),
                Body::empty(),
            )
            .await,
            StatusCode::FORBIDDEN,
        )
        .await;
        empty(
            send(
                &app,
                authorized(Method::DELETE, &revoke, &same_account),
                "not empty",
            )
            .await,
            StatusCode::BAD_REQUEST,
        )
        .await;
        assert_eq!(
            object(get(&app, &devices, &owner).await).await,
            owner_devices
        );
        for _ in 0..2 {
            empty(
                send(
                    &app,
                    authorized(Method::DELETE, &revoke, &same_account),
                    Body::empty(),
                )
                .await,
                StatusCode::NO_CONTENT,
            )
            .await;
        }
        assert_eq!(
            object(get(&app, &devices, &same_account).await).await["devices"],
            json!([])
        );
        assert_eq!(
            object(get(&app, &second_head, &owner).await).await,
            json!({"head": null})
        );
        assert_eq!(
            object(create(&app, &owner, "0123").await).await,
            json!({"copyId": copy})
        );
        empty(get(&app, &head, &owner).await, StatusCode::FORBIDDEN).await;
        empty(get(&app, &manifest, &owner).await, StatusCode::FORBIDDEN).await;
        empty(
            send(&app, unit(&manifest, &owner, ABC_SHA256), "abc").await,
            StatusCode::FORBIDDEN,
        )
        .await;
    });
}

async fn response_head(stream: &mut TcpStream) -> String {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") && bytes.len() < 4096 {
            bytes.push(stream.read_u8().await.unwrap());
        }
        String::from_utf8(bytes).unwrap()
    })
    .await
    .unwrap()
}

#[test]
fn workspace_writes_check_the_grant_before_reading_and_recheck_session_after_sign_out() {
    fixture(async |state| {
        let app = local_router(state.clone());
        let bearer = sign_in(&app, &state, EMAIL, 1).await;
        let foreign = sign_in(&app, &state, "other@example.test", 2).await;
        let copy = copy_id(&app, &bearer).await;
        let unit_path = format!("{COPIES}/{copy}/units/manifest");
        let publication_path = format!("{COPIES}/{copy}/publications/first");
        let publication_body = r#"{"expectedHead":null,"manifest":"manifest","payloads":[]}"#;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_app = app.clone();
        let server = tokio::spawn(async move { axum::serve(listener, server_app).await.unwrap() });
        let request_head = |bearer| {
            format!(
                "PUT {unit_path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {bearer}\r\nContent-Type: {OCTET_STREAM}\r\nX-Situate-Sha256: {ABC_SHA256}\r\nContent-Length: 3\r\nExpect: 100-continue\r\n\r\n"
            )
        };
        let mut refused = TcpStream::connect(addr).await.unwrap();
        refused
            .write_all(request_head(&foreign).as_bytes())
            .await
            .unwrap();
        assert!(
            response_head(&mut refused)
                .await
                .starts_with("HTTP/1.1 403 ")
        );
        let publication_head = |bearer| {
            format!(
                "PUT {publication_path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nExpect: 100-continue\r\n\r\n",
                publication_body.len()
            )
        };
        let mut refused_publication = TcpStream::connect(addr).await.unwrap();
        refused_publication
            .write_all(publication_head(&foreign).as_bytes())
            .await
            .unwrap();
        let response = response_head(&mut refused_publication).await;
        assert!(
            response.starts_with("HTTP/1.1 403 "),
            "unexpected publication response: {response}"
        );
        let mut duplicate = TcpStream::connect(addr).await.unwrap();
        let malformed = request_head(&bearer).replace(
            "Content-Length:",
            &format!("X-Situate-Sha256: {ABC_SHA256}\r\nContent-Length:"),
        );
        duplicate.write_all(malformed.as_bytes()).await.unwrap();
        assert!(
            response_head(&mut duplicate)
                .await
                .starts_with("HTTP/1.1 400 ")
        );
        let mut upload = TcpStream::connect(addr).await.unwrap();
        upload
            .write_all(request_head(&bearer).as_bytes())
            .await
            .unwrap();
        assert!(
            response_head(&mut upload)
                .await
                .starts_with("HTTP/1.1 100 ")
        );
        let mut publication = TcpStream::connect(addr).await.unwrap();
        publication
            .write_all(publication_head(&bearer).as_bytes())
            .await
            .unwrap();
        assert!(
            response_head(&mut publication)
                .await
                .starts_with("HTTP/1.1 100 ")
        );
        empty(
            sign_out(&app, Some(&format!("Bearer {bearer}"))).await,
            StatusCode::NO_CONTENT,
        )
        .await;
        upload.write_all(b"abc").await.unwrap();
        publication
            .write_all(publication_body.as_bytes())
            .await
            .unwrap();
        for stream in [&mut upload, &mut publication] {
            let denied = response_head(stream).await.to_ascii_lowercase();
            assert!(denied.starts_with("http/1.1 401 "));
            assert!(denied.contains("\r\ncache-control: no-store\r\n"));
            assert!(denied.contains("\r\nwww-authenticate: bearer\r\n"));
        }
        empty(get(&app, COPIES, &bearer).await, StatusCode::UNAUTHORIZED).await;
        server.abort();
        let _ = server.await;
    });
}

#[test]
fn workspace_download_slots_follow_response_bytes_without_blocking_uploads() {
    fixture(async |state| {
        let app = local_router(state.clone());
        let bearer = sign_in(&app, &state, EMAIL, 1).await;
        let copy = copy_id(&app, &bearer).await;
        let manifest = format!("{COPIES}/{copy}/units/manifest");
        let operation = format!("{COPIES}/{copy}/publications/first");
        empty(
            send(&app, unit(&manifest, &bearer, ABC_SHA256), "abc").await,
            StatusCode::NO_CONTENT,
        )
        .await;
        let outcome = object(
            json_request(
                &app,
                Method::PUT,
                &operation,
                &bearer,
                json!({"expectedHead": null, "manifest": "manifest", "payloads": []}),
            )
            .await,
        )
        .await;
        assert_eq!(outcome["kind"], "committed");

        let mut responses = Vec::new();
        for _ in 0..4 {
            let response = get(&app, &manifest, &bearer).await;
            assert_eq!(response.status(), StatusCode::OK);
            responses.push(response);
        }
        empty(
            get(&app, &manifest, &bearer).await,
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await;
        let bytes = to_bytes(responses.pop().unwrap().into_body(), 3)
            .await
            .unwrap();
        assert_eq!(bytes, "abc");
        let retained = bytes.slice(1..);
        drop(bytes);
        empty(
            get(&app, &manifest, &bearer).await,
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await;

        let staged = format!("{COPIES}/{copy}/units/staged");
        empty(
            send(&app, unit(&staged, &bearer, ABC_SHA256), "abc").await,
            StatusCode::NO_CONTENT,
        )
        .await;
        drop(retained);
        empty(get(&app, &staged, &bearer).await, StatusCode::NOT_FOUND).await;
        let last = get(&app, &manifest, &bearer).await;
        assert_eq!(last.status(), StatusCode::OK);
        drop(last);
        assert_eq!(get(&app, &manifest, &bearer).await.status(), StatusCode::OK);
        drop(responses);
    });
}

#[test]
fn workspace_upload_rejects_malformed_headers_and_oversize_streams() {
    fixture(async |state| {
        let app = local_router(state.clone());
        let bearer = sign_in(&app, &state, EMAIL, 1).await;
        let copy = copy_id(&app, &bearer).await;
        let path = format!("{COPIES}/{copy}/units/manifest");
        let upload = || unit(&path, &bearer, ABC_SHA256);
        let put = || authorized(Method::PUT, &path, &bearer);
        for request in [
            put().header(header::CONTENT_TYPE, OCTET_STREAM),
            put().header(SHA256, ABC_SHA256),
            put().header(SHA256, ABC_SHA256).header(
                header::CONTENT_TYPE,
                "application/octet-stream; charset=utf-8",
            ),
            unit(&path, &bearer, "bad-hash"),
            upload().header(SHA256, ABC_SHA256),
            upload().header(header::CONTENT_TYPE, OCTET_STREAM),
            upload()
                .header(header::CONTENT_LENGTH, "3")
                .header(header::CONTENT_LENGTH, "3"),
            upload().header(header::CONTENT_LENGTH, "+3"),
            upload().header(header::CONTENT_LENGTH, "2"),
        ] {
            empty(send(&app, request, "abc").await, StatusCode::BAD_REQUEST).await;
        }
        empty(
            send(&app, upload(), Body::empty()).await,
            StatusCode::BAD_REQUEST,
        )
        .await;
        const OVER_LIMIT: usize = 8 * 1024 * 1024 + 1;
        empty(
            send(
                &app,
                upload().header(header::CONTENT_LENGTH, OVER_LIMIT),
                Body::empty(),
            )
            .await,
            StatusCode::PAYLOAD_TOO_LARGE,
        )
        .await;
        let stream = Body::from_stream(Body::from(vec![0; OVER_LIMIT]).into_data_stream());
        empty(
            send(&app, upload(), stream).await,
            StatusCode::PAYLOAD_TOO_LARGE,
        )
        .await;
        empty(
            send(
                &app,
                authorized(Method::HEAD, &path, &bearer),
                Body::empty(),
            )
            .await,
            StatusCode::NOT_FOUND,
        )
        .await;
    });
}
