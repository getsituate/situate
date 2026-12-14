use super::*;

#[derive(Default)]
struct Store(
    Mutex<HashMap<String, String>>,
    std::sync::atomic::AtomicBool,
);
impl Credentials for Store {
    fn set_refreshing(&self, pending: bool) {
        self.1.store(pending, std::sync::atomic::Ordering::Relaxed);
    }
    async fn read(&self, name: &str) -> Result<String, String> {
        self.0
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .ok_or(MISSING.into())
    }
    async fn write(&self, name: &str, value: &str) -> Result<(), String> {
        self.0.lock().unwrap().insert(name.into(), value.into());
        Ok(())
    }
    async fn remove(&self, name: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(name);
        Ok(())
    }
}

const DEVICE: &str = "https://login.example/device";
const TOKEN: &str = "https://login.example/token";
const RESOURCE: &str = "https://api.example/items";
const REVOKE: &str = "https://login.example/revoke";
const NAME: &str = "oauth.v1.account";
fn client() -> Value {
    json!({"clientId":"public","connection":"account","resourceOrigin":"https://api.example","scopes":["read"],"deviceUrl":DEVICE,"tokenUrl":TOKEN,"authorizationUrl":"https://login.example/auth","revocationUrl":REVOKE})
}
fn request() -> Value {
    json!({"action":"request","input":{"client":client(),"method":"POST","url":RESOURCE,"bodyBase64":"AP8="}})
}
fn fixtures() -> HashMap<String, HttpFixture> {
    [(DEVICE,json!({"device_code":"private-device","user_code":"AB-CD","verification_uri":"https://login.example/verify","expires_in":90}).to_string()),
     (TOKEN,json!({"access_token":"private-access","token_type":"Bearer","refresh_token":"private-refresh","expires_in":3600,"scope":"read"}).to_string()),
     (RESOURCE,"hello".into()),(REVOKE,String::new())].into_iter().map(|(url,body)|(url.to_owned(),HttpFixture{status:200,body})).collect()
}
fn session<'a>(
    scope: &'a str,
    store: &'a Store,
    map: &'a HashMap<String, HttpFixture>,
) -> Session<'a, Store> {
    Session {
        store,
        scope,
        authorization: 1,
        plugin: "sample",
        installation: "first",
        check: Some("trial"),
        interactive: false,
        http: Http::new(Some(map)).unwrap(),
    }
}
async fn begin(s: &Session<'_, Store>) -> Value {
    let prompt = s
        .run(json!({"action":"beginDevice","input":client()}))
        .await
        .unwrap();
    assert_eq!(prompt["userCode"], "AB-CD");
    assert_eq!(prompt["verificationUrl"], "https://login.example/verify");
    assert!(!prompt.to_string().contains("private"));
    json!({"action":"finishDevice","input":{"attempt":prompt["attempt"]}})
}
async fn connect(s: &Session<'_, Store>) {
    let finish = begin(s).await;
    assert_eq!(s.run(finish).await.unwrap(), true);
}

#[tokio::test]
async fn device_handoff_is_single_use_across_invocations_and_bound_to_installation() {
    let store = Store::default();
    let map = fixtures();
    let finish = begin(&session("handoff", &store, &map)).await;
    let mut s = session("other", &store, &map);
    assert_eq!(s.run(finish.clone()).await.unwrap_err(), INVALID);
    s.scope = "handoff";
    s.authorization = 2;
    assert_eq!(s.run(finish.clone()).await.unwrap_err(), INVALID);
    s.authorization = 1;
    s.installation = "second";
    assert_eq!(s.run(finish.clone()).await.unwrap_err(), INVALID);
    s.installation = "first";
    s.plugin = "other";
    assert_eq!(s.run(finish.clone()).await.unwrap_err(), INVALID);
    s.plugin = "sample";
    assert_eq!(
        s.run(json!({"action":"beginDevice","input":client()}))
            .await
            .unwrap_err(),
        BUSY
    );
    assert_eq!(s.run(finish.clone()).await.unwrap(), true);
    assert_eq!(s.run(finish).await.unwrap_err(), EXPIRED);
    assert_eq!(
        s.run(request()).await.unwrap(),
        json!({"status":200,"bodyBase64":"aGVsbG8="})
    );
    assert_eq!(
        s.run(json!({"action":"remove","input":client()}))
            .await
            .unwrap(),
        true
    );
    assert_eq!(s.run(request()).await.unwrap_err(), MISSING);
}

#[tokio::test]
async fn closing_a_workspace_discards_only_its_pending_devices() {
    let store = Store::default();
    let other = Store::default();
    let map = fixtures();
    let s = session("closing", &store, &map);
    let unaffected = session("unrelated", &other, &map);
    let finish = begin(&s).await;
    let keep = begin(&unaffected).await;
    invalidate_scope("closing");
    assert_eq!(s.run(finish).await.unwrap_err(), EXPIRED);
    assert_eq!(unaffected.run(keep).await.unwrap(), true);
    connect(&s).await;
}

#[tokio::test(start_paused = true)]
async fn cancelled_or_expired_attempts_release_the_account() {
    let store = Store::default();
    let map = fixtures();
    let s = session("cancel", &store, &map);
    let mut cancel = begin(&s).await;
    cancel["action"] = json!("cancelDevice");
    assert_eq!(s.run(cancel).await.unwrap(), true);
    let finish = begin(&s).await;
    tokio::time::sleep(Duration::from_secs(91)).await;
    connect(&s).await;
    assert_eq!(s.run(finish).await.unwrap_err(), EXPIRED);
}

#[tokio::test]
async fn no_live_fallback_and_no_background_interaction() {
    let store = Store::default();
    let map = HashMap::new();
    let mut s = session("missing", &store, &map);
    let input = json!({"action":"beginDevice","input":client()});
    assert_eq!(
        s.run(input.clone()).await.unwrap_err(),
        "native.plugins.checkInvalid"
    );
    s.http.responses = None;
    assert_eq!(s.run(input).await.unwrap_err(), INTERACTIVE);
    assert_eq!(
        s.run(json!({"action":"authorize","input":client()}))
            .await
            .unwrap_err(),
        INTERACTIVE
    );
}

#[tokio::test]
async fn late_device_approval_cannot_replace_another_credential() {
    let store = Store::default();
    let map = fixtures();
    let s = session("late", &store, &map);
    let finish = begin(&s).await;
    store.write(NAME, "replacement").await.unwrap();
    assert_eq!(s.run(finish).await.unwrap_err(), BUSY);
    assert_eq!(store.read(NAME).await.unwrap(), "replacement");
}

#[tokio::test]
async fn unexpected_scopes_and_denied_grants_do_not_create_credentials() {
    let store = Store::default();
    let mut map = fixtures();
    for (status, body) in [
        (
            200,
            json!({"access_token":"unexpected","token_type":"Bearer","scope":"read write","expires_in":120}),
        ),
        (
            400,
            json!({"error":"access_denied","error_description":"sensitive"}),
        ),
    ] {
        map.insert(
            TOKEN.into(),
            HttpFixture {
                status,
                body: body.to_string(),
            },
        );
        let s = session("denied", &store, &map);
        let finish = begin(&s).await;
        assert_eq!(s.run(finish).await.unwrap_err(), FAILED);
        assert_eq!(store.read(NAME).await.unwrap_err(), MISSING);
    }
}

#[tokio::test]
async fn rejects_changed_bindings_origin_confusion_and_untrusted_fields() {
    let store = Store::default();
    let map = fixtures();
    let s = session("binding", &store, &map);
    connect(&s).await;
    for key in [
        "resourceOrigin",
        "authorizationUrl",
        "tokenUrl",
        "deviceUrl",
        "revocationUrl",
        "clientId",
    ] {
        let mut r = request();
        r["input"]["client"][key] = json!("https://other.example");
        assert_eq!(s.run(r).await.unwrap_err(), INVALID);
    }
    for url in [
        "https://api.example.evil/",
        "https://api.example:444/",
        "https://evil@api.example/",
        "http://api.example/",
        "https://api.example/#secret",
    ] {
        let mut r = request();
        r["input"]["url"] = json!(url);
        assert_eq!(s.run(r).await.unwrap_err(), INVALID);
    }
    let mut r = request();
    r["input"]["headers"] = json!({"Host":"evil"});
    assert_eq!(s.run(r).await.unwrap_err(), INVALID);
    let mut r = request();
    r["input"]["bodyBase64"] = json!(STANDARD.encode(vec![0; MAX_BYTES + 1]));
    assert_eq!(s.run(r).await.unwrap_err(), LIMIT);
}

async fn expire(store: &Store) {
    let mut stored: Value = serde_json::from_str(&store.read(NAME).await.unwrap()).unwrap();
    stored["expires_at"] = json!(0);
    store.write(NAME, &stored.to_string()).await.unwrap();
}

#[tokio::test]
async fn rotation_precedes_request_and_failed_revocation_keeps_local_access() {
    let store = Store::default();
    let mut map = fixtures();
    connect(&session("rotate", &store, &map)).await;
    expire(&store).await;
    map.get_mut(TOKEN).unwrap().body = json!({
        "access_token":"new-access", "refresh_token":"rotated-refresh",
        "token_type":"bearer", "expires_in":600
    })
    .to_string();
    map.get_mut(RESOURCE).unwrap().status = 307;
    map.get_mut(REVOKE).unwrap().status = 500;
    let s = session("rotate", &store, &map);
    assert_eq!(s.run(request()).await.unwrap()["status"], 307);
    let stored = store.read(NAME).await.unwrap();
    assert!(stored.contains("rotated-refresh"));
    assert!(!store.1.load(std::sync::atomic::Ordering::Relaxed));
    assert!(!stored.contains("private-refresh"));
    let revoke = json!({"action":"revoke","input":client()});
    assert_eq!(s.run(revoke.clone()).await.unwrap_err(), FAILED);
    assert_eq!(store.read(NAME).await.unwrap(), stored);
    map.get_mut(REVOKE).unwrap().status = 200;
    assert_eq!(
        session("rotate", &store, &map).run(revoke).await.unwrap(),
        true
    );
    assert_eq!(store.read(NAME).await.unwrap_err(), MISSING);
}

#[tokio::test]
async fn uncertain_refresh_is_not_replayed_and_echoed_secrets_are_not_returned() {
    let store = Store::default();
    let mut map = fixtures();
    connect(&session("uncertain", &store, &map)).await;
    map.get_mut(RESOURCE).unwrap().body = "Bearer private-access".into();
    assert_eq!(
        session("uncertain", &store, &map)
            .run(request())
            .await
            .unwrap_err(),
        FAILED
    );
    expire(&store).await;
    map.get_mut(TOKEN).unwrap().status = 503;
    assert_eq!(
        session("uncertain", &store, &map)
            .run(request())
            .await
            .unwrap_err(),
        FAILED
    );
    assert!(store.1.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(
        session("uncertain", &store, &fixtures())
            .run(request())
            .await
            .unwrap_err(),
        EXPIRED
    );
}

const GOLDEN_V1: &str = r#"{
    "binding":"v1:nf5vww8qlngDDTkY9nPQhB_TV7HFCucWcfB4ZQhu4lA",
    "client":{
        "connection":"account","clientId":"public","scopes":["read"],
        "resourceOrigin":"https://api.example","tokenUrl":"https://login.example/token",
        "authorizationUrl":"https://login.example/auth","deviceUrl":"https://login.example/device",
        "revocationUrl":"https://login.example/revoke",
        "mailServers":[
            {"protocol":"imap","host":"mail.example","port":993,"security":"tls"},
            {"protocol":"smtp","host":"mail.example","port":587,"security":"starttls"}
        ]
    },
    "access":"fixture-access","refresh":"fixture-refresh","expires_at":0,"refresh_pending":false
}"#;

#[tokio::test]
async fn stored_v1_grant_refreshes_only_for_exact_mail_destinations() {
    let store = Store::default();
    store.write(NAME, GOLDEN_V1).await.unwrap();
    let map = fixtures();
    let s = session("mail", &store, &map);
    for (protocol, host, port, security) in [
        ("smtp", "mail.example", 993, "tls"),
        ("imap", "mail.example.evil", 993, "tls"),
        ("imap", "mail.example", 143, "tls"),
        ("imap", "mail.example", 993, "starttls"),
    ] {
        assert_eq!(
            s.mail_token("account", protocol, host, port, security)
                .await
                .unwrap_err(),
            INVALID
        );
    }
    assert_eq!(store.read(NAME).await.unwrap(), GOLDEN_V1);
    let reservation = s.reserve("account").unwrap();
    assert_eq!(
        s.mail_token("account", "imap", "mail.example", 993, "tls")
            .await
            .unwrap_err(),
        BUSY
    );
    drop(reservation);
    assert_eq!(
        s.mail_token("account", "imap", "mail.example", 993, "tls")
            .await
            .unwrap(),
        "private-access"
    );
    let empty = HashMap::new();
    let reopened = session("mail", &store, &empty);
    assert_eq!(
        reopened
            .mail_token("account", "smtp", "mail.example", 587, "starttls")
            .await
            .unwrap(),
        "private-access"
    );
    let mut r = request();
    assert_eq!(s.run(r.clone()).await.unwrap_err(), INVALID);
    r["input"]["client"] = serde_json::from_str::<Value>(GOLDEN_V1).unwrap()["client"].clone();
    assert_eq!(s.run(r).await.unwrap()["status"], 200);
}

#[tokio::test]
async fn mail_requires_sign_in_binding_and_never_uses_live_refresh_in_checks() {
    let store = Store::default();
    let map = fixtures();
    let s = session("grant", &store, &map);
    connect(&s).await;
    assert_eq!(
        s.mail_token("account", "imap", "mail.example", 993, "tls")
            .await
            .unwrap_err(),
        INVALID
    );
    store
        .write(NAME, &GOLDEN_V1.replace("mail.example", "other.example"))
        .await
        .unwrap();
    assert_eq!(
        s.mail_token("account", "imap", "other.example", 993, "tls")
            .await
            .unwrap_err(),
        INVALID
    );
    store.write(NAME, GOLDEN_V1).await.unwrap();
    let empty = HashMap::new();
    let missing = session("grant", &store, &empty);
    assert_eq!(
        missing
            .mail_token("account", "imap", "mail.example", 993, "tls")
            .await
            .unwrap_err(),
        "native.plugins.checkInvalid"
    );
    assert_eq!(
        s.mail_token("account", "imap", "mail.example", 993, "tls")
            .await
            .unwrap_err(),
        EXPIRED
    );
}

#[tokio::test]
async fn credential_limit_includes_client_metadata_and_both_tokens() {
    let store = Store::default();
    let mut map = fixtures();
    map.get_mut(TOKEN).unwrap().body = json!({
        "access_token":"a".repeat(7168),"refresh_token":"b".repeat(7168),
        "token_type":"Bearer","expires_in":3600
    })
    .to_string();
    let s = session("size", &store, &map);
    let mut config = client();
    config["authorizationUrl"] = json!(format!("https://login.example/{}", "a".repeat(2048)));
    let prompt = s
        .run(json!({"action":"beginDevice","input":config}))
        .await
        .unwrap();
    let finish = json!({"action":"finishDevice","input":{"attempt":prompt["attempt"]}});
    assert_eq!(s.run(finish).await.unwrap_err(), "native.plugins.tooLarge");
    assert_eq!(store.read(NAME).await.unwrap_err(), MISSING);
}

#[cfg(desktop)]
#[tokio::test]
async fn browser_checks_exchange_only_synthetic_codes() {
    let store = Store::default();
    let map = fixtures();
    let s = session("browser", &store, &map);
    assert_eq!(
        s.run(json!({"action":"authorize","input":client()}))
            .await
            .unwrap(),
        true
    );
    assert_eq!(s.run(request()).await.unwrap()["status"], 200);
}
