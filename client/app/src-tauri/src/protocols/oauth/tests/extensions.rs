use super::*;

const STATUS: &str = "https://login.example/status";
fn confidential() -> Value {
    let mut config = client();
    config["clientAuth"] = json!({"method":"client_secret_basic", "credential":"app-key"});
    config["additionalResourceOrigins"] = json!(["https://events.example:8443"]);
    config["mailServers"] =
        json!([{"protocol":"pop3", "host":"mail.example", "port":995, "security":"tls"}]);
    config["introspectionUrl"] = json!(STATUS);
    config["authorizationParams"] = json!({"prompt":"consent"});
    config["tokenParams"] = json!({"tenant":"sample"});
    config
}

fn keyed() -> Store {
    Store {
        password: Some("fixture:secret +"),
        ..Store::default()
    }
}

#[tokio::test]
async fn discovery_checks_issuer_and_https_endpoints_without_live_fallback() {
    let store = Store::default();
    let issuer = "https://login.example/realm";
    for (format, url) in [
        (
            "oauth",
            "https://login.example/.well-known/oauth-authorization-server/realm",
        ),
        (
            "openid",
            "https://login.example/realm/.well-known/openid-configuration",
        ),
    ] {
        let request = json!({"action":"discover","input":{"issuer":issuer,"format":format}});
        let mut map = HashMap::new();
        assert_eq!(
            session("discovery", &store, &map)
                .run(request.clone())
                .await
                .unwrap_err(),
            "native.plugins.checkInvalid"
        );
        let reply = json!({"issuer":issuer,"token_endpoint":TOKEN,"device_authorization_endpoint":DEVICE,"grant_types_supported":["client_credentials"],"client_secret":"ignored"});
        map.insert(
            url.to_owned(),
            HttpFixture {
                status: 200,
                body: reply.to_string(),
            },
        );
        assert_eq!(
            session("discovery", &store, &map)
                .run(request.clone())
                .await
                .unwrap(),
            json!({"issuer":issuer,"tokenUrl":TOKEN,"deviceUrl":DEVICE,"grantTypesSupported":["client_credentials"]})
        );
        for (key, value) in [
            ("issuer", "https://login.example/realm/"),
            ("authorization_endpoint", "http://login.example"),
            ("token_endpoint", "https://login.example/token?secret"),
        ] {
            let mut bad = reply.clone();
            bad[key] = json!(value);
            map.get_mut(url).unwrap().body = bad.to_string();
            assert_eq!(
                session("discovery", &store, &map)
                    .run(request.clone())
                    .await
                    .unwrap_err(),
                FAILED
            );
        }
    }
}

#[tokio::test]
async fn confidential_requests_use_exactly_one_auth_method_and_form_encode_before_basic() {
    let map = fixtures();
    let store = keyed();
    let s = session("forms", &store, &map);
    for method in ["client_secret_basic", "client_secret_post"] {
        let mut config = confidential();
        config["clientAuth"]["method"] = json!(method);
        config["clientId"] = json!("client:id");
        let client: Client = serde_json::from_value(config).unwrap();
        let auth = Auth::load(&client, &store).await.unwrap();
        let request = s
            .http
            .form_request(&auth, TOKEN, &[("grant_type", "client_credentials")])
            .unwrap();
        let body = request.body().unwrap().as_bytes().unwrap();
        if method == "client_secret_basic" {
            let expected = base64::engine::general_purpose::STANDARD
                .encode("client%3Aid:fixture%3Asecret+%2B");
            assert_eq!(
                request.headers()["authorization"].to_str().unwrap(),
                format!("Basic {expected}")
            );
            assert_eq!(body, b"grant_type=client_credentials");
        } else {
            assert!(!request.headers().contains_key("authorization"));
            assert_eq!(body, b"grant_type=client_credentials&client_id=client%3Aid&client_secret=fixture%3Asecret+%2B");
        }
    }
}

#[cfg(desktop)]
#[tokio::test]
async fn synthetic_browser_checks_include_encoded_authorization_parameters_in_url_limit() {
    let store = keyed();
    let map = fixtures();
    let s = session("browser-params", &store, &map);
    let mut config = confidential();
    config["authorizationParams"] =
        json!({"prompt": "+".repeat(1500), "login_hint": "&".repeat(1500)});
    assert_eq!(
        s.run(json!({"action":"authorize","input":config}))
            .await
            .unwrap_err(),
        INVALID
    );
    assert_eq!(store.read(NAME).await.unwrap_err(), MISSING);
    assert_eq!(
        s.run(json!({"action":"authorize","input":confidential()}))
            .await
            .unwrap(),
        true
    );
}

#[tokio::test]
async fn protected_fields_cannot_be_overridden_by_extensions() {
    let store = keyed();
    let map = fixtures();
    let s = session("protected", &store, &map);
    for key in [
        "state",
        "code_challenge",
        "REQUEST_URI",
        "client_secret",
        "grant_type",
        "scope",
        "redirect_uri",
        "subject_token",
        "code_verifier",
        "a&b",
    ] {
        for field in ["authorizationParams", "tokenParams"] {
            let mut config = confidential();
            config[field][key] = json!("user-input");
            assert_eq!(
                s.run(json!({"action":"clientCredentials","input":config}))
                    .await
                    .unwrap_err(),
                INVALID
            );
        }
    }
    assert_eq!(
        s.run(json!({"action":"clientCredentials","input":client()}))
            .await
            .unwrap_err(),
        INVALID
    );
    assert_eq!(store.read(NAME).await.unwrap_err(), MISSING);
}

#[tokio::test]
async fn confidential_grants_reopen_and_refresh_only_at_bound_websocket_and_mail_targets() {
    let store = keyed();
    let map = fixtures();
    let request = json!({"action":"clientCredentials","input":confidential()});
    let s = session("confidential", &store, &map);
    assert_eq!(s.run(request.clone()).await.unwrap(), true);
    assert_eq!(s.run(request).await.unwrap_err(), BUSY);
    expire(&store).await;
    let original = store.read(NAME).await.unwrap();
    assert!(!original.contains("fixture:secret"));
    for url in [
        "ws://events.example:8443",
        "https://events.example:8443",
        "wss://user@events.example:8443",
        "wss://events.example:8443/#fragment",
    ] {
        assert_eq!(
            websocket_target(&Url::parse(url).unwrap()).unwrap_err(),
            INVALID
        );
    }
    for url in ["wss://events.example", "wss://events.example.evil:8443"] {
        let target = websocket_target(&Url::parse(url).unwrap()).unwrap();
        assert_eq!(
            s.http_grant("account", &target, None).await.err().unwrap(),
            INVALID
        );
    }
    assert_eq!(
        s.mail_token("account", "pop3", "mail.example", 995, "starttls")
            .await
            .unwrap_err(),
        INVALID
    );
    let no_key = Store::default();
    no_key.write(NAME, &original).await.unwrap();
    assert_eq!(
        grant(&session("no-key", &no_key, &map))
            .await
            .err()
            .unwrap(),
        MISSING
    );
    assert_eq!(no_key.read(NAME).await.unwrap(), original);
    assert_eq!(store.read(NAME).await.unwrap(), original);
    let target =
        websocket_target(&Url::parse("wss://events.example:8443/stream").unwrap()).unwrap();
    assert_eq!(
        s.http_grant("account", &target, None).await.unwrap().access,
        "private-access"
    );
    let empty = HashMap::new();
    let reopened = session("confidential", &store, &empty);
    assert_eq!(
        reopened
            .mail_token("account", "pop3", "mail.example", 995, "tls")
            .await
            .unwrap(),
        "private-access"
    );
    for key in [
        "clientAuth",
        "additionalResourceOrigins",
        "authorizationParams",
        "tokenParams",
        "introspectionUrl",
    ] {
        let mut changed = confidential();
        changed.as_object_mut().unwrap().remove(key);
        assert_eq!(
            reopened
                .run(json!({"action":"remove","input":changed}))
                .await
                .unwrap_err(),
            INVALID
        );
    }
    assert_eq!(
        s.run(json!({"action":"revoke","input":confidential()}))
            .await
            .unwrap(),
        true
    );
}

#[tokio::test]
async fn device_prompt_rejects_reflected_client_authentication() {
    let store = keyed();
    let mut map = fixtures();
    for echo in [
        "fixture%3Asecret+%2B".to_owned(),
        base64::engine::general_purpose::STANDARD.encode("public:fixture%3Asecret+%2B"),
    ] {
        map.get_mut(DEVICE).unwrap().body = json!({
            "device_code":"private-device","user_code":"AB-CD",
            "verification_uri":format!("https://login.example/verify?echo={echo}"),"expires_in":90
        })
        .to_string();
        let s = session("reflected", &store, &map);
        assert_eq!(
            s.run(json!({"action":"beginDevice","input":confidential()}))
                .await
                .unwrap_err(),
            FAILED
        );
    }
}

#[tokio::test]
async fn introspection_never_returns_echoes_or_refreshes_the_subject() {
    let store = keyed();
    let mut map = fixtures();
    let s = session("status", &store, &map);
    let prompt = s
        .run(json!({"action":"beginDevice","input":confidential()}))
        .await
        .unwrap();
    s.run(json!({"action":"finishDevice","input":{"attempt":prompt["attempt"]}}))
        .await
        .unwrap();
    expire(&store).await;
    let original = store.read(NAME).await.unwrap();
    map.remove(TOKEN);
    for active in [true, false] {
        map.insert(STATUS.into(),HttpFixture {status:200, body:json!({"active":active,"exp":123,"sub":"private-access","token":"private-refresh","username":"fixture:secret +"}).to_string()});
        for hint in ["access_token", "refresh_token"] {
            let result = session("status", &store, &map)
                .run(json!({"action":"introspect","input":{"client":confidential(),"token":hint}}))
                .await
                .unwrap();
            assert_eq!(
                result,
                if active {
                    json!({"active":true,"expiresAt":123})
                } else {
                    json!({"active":false})
                }
            );
        }
    }
    assert_eq!(store.read(NAME).await.unwrap(), original);
}

#[tokio::test]
async fn exchange_uses_bound_provider_and_saves_only_a_distinct_access_token() {
    let store = Store::default();
    let mut map = fixtures();
    connect(&session("exchange", &store, &map)).await;
    let original = store.read(NAME).await.unwrap();
    let mut target = client();
    target["connection"] = json!("other");
    target["resourceOrigin"] = json!("https://other.example");
    let request = json!({"action":"exchange","input":{"source":"account","client":target,"audience":"other"}});
    let mut wrong = request.clone();
    wrong["input"]["client"]["tokenUrl"] = json!("https://other.example/token");
    assert_eq!(
        session("exchange", &store, &map)
            .run(wrong)
            .await
            .unwrap_err(),
        INVALID
    );
    let mut reply = json!({"issued_token_type":"urn:ietf:params:oauth:token-type:access_token","access_token":"private-access","token_type":"Bearer","expires_in":120});
    map.get_mut(TOKEN).unwrap().body = reply.to_string();
    assert_eq!(
        session("exchange", &store, &map)
            .run(request.clone())
            .await
            .unwrap_err(),
        FAILED
    );
    reply["access_token"] = json!("other-access");
    map.get_mut(TOKEN).unwrap().body = reply.to_string();
    let s = session("exchange", &store, &map);
    assert_eq!(s.run(request.clone()).await.unwrap(), true);
    assert_eq!(s.run(request).await.unwrap_err(), BUSY);
    assert_eq!(store.read(NAME).await.unwrap(), original);
    assert_eq!(
        s.http_grant("other", &Url::parse(RESOURCE).unwrap(), None)
            .await
            .err()
            .unwrap(),
        INVALID
    );
    assert_eq!(
        s.http_grant("other", &Url::parse("https://other.example").unwrap(), None)
            .await
            .unwrap()
            .access,
        "other-access"
    );
}

#[tokio::test]
async fn exchange_does_not_repeat_an_uncertain_source_refresh() {
    let store = Store::default();
    let mut map = fixtures();
    connect(&session("exchange-refresh", &store, &map)).await;
    expire(&store).await;
    let mut target = client();
    target["connection"] = json!("other");
    let request = json!({"action":"exchange","input":{"source":"account","client":target}});
    map.get_mut(TOKEN).unwrap().status = 503;
    let s = session("exchange-refresh", &store, &map);
    assert_eq!(s.run(request.clone()).await.unwrap_err(), FAILED);
    assert!(store.refreshing.load(std::sync::atomic::Ordering::Relaxed));
    let marked = store.read(NAME).await.unwrap();
    assert_eq!(
        session("exchange-refresh", &store, &fixtures())
            .run(request)
            .await
            .unwrap_err(),
        EXPIRED
    );
    assert_eq!(store.read(NAME).await.unwrap(), marked);
    assert_eq!(store.read("oauth.v1.other").await.unwrap_err(), MISSING);
}

#[tokio::test]
async fn cancellation_during_grant_storage_releases_reservation_without_replay() {
    let store = Store {
        pending_write: true,
        ..keyed()
    };
    let map = fixtures();
    let s = session("cancel-new", &store, &map);
    tokio::select! { biased;
        result = s.run(json!({"action":"clientCredentials","input":confidential()})) => panic!("expected pending storage, got {result:?}"),
        _ = std::future::ready(()) => (),
    }
    assert_eq!(store.read(NAME).await.unwrap_err(), MISSING);
    assert!(s.reserve("account").is_ok());
}
