use super::*;

#[derive(Default)]
enum Removal {
    #[default]
    Success,
    Failed,
    Pending,
}

#[derive(Default)]
struct Store {
    entries: Mutex<HashMap<String, String>>,
    refreshing: std::sync::atomic::AtomicBool,
    revoking: std::sync::atomic::AtomicBool,
    removal: Removal,
    password: Option<&'static str>,
    pending_write: bool,
    replace_during_refresh: Option<&'static str>,
}
impl Credentials for Store {
    async fn password(&self, name: &str) -> Result<String, String> {
        self.password
            .filter(|_| name == "app-key")
            .map(String::from)
            .ok_or(MISSING.into())
    }
    fn set_revoking(&self, pending: bool) {
        self.revoking
            .store(pending, std::sync::atomic::Ordering::Relaxed);
    }
    fn set_refreshing(&self, pending: bool) {
        self.refreshing
            .store(pending, std::sync::atomic::Ordering::Relaxed);
        if pending && let Some(replacement) = self.replace_during_refresh {
            self.entries
                .lock()
                .unwrap()
                .insert(NAME.into(), replacement.into());
        }
    }
    async fn read(&self, name: &str) -> Result<String, String> {
        self.entries
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .ok_or(MISSING.into())
    }
    async fn write(&self, name: &str, value: &str) -> Result<(), String> {
        if self.pending_write {
            std::future::pending::<()>().await;
        }
        self.entries
            .lock()
            .unwrap()
            .insert(name.into(), value.into());
        Ok(())
    }
    async fn remove(&self, name: &str) -> Result<(), String> {
        match self.removal {
            Removal::Pending => std::future::pending::<()>().await,
            Removal::Failed => return Err("storage-error".into()),
            Removal::Success => (),
        }
        self.entries.lock().unwrap().remove(name);
        Ok(())
    }
}

mod extensions;

const DEVICE: &str = "https://login.example/device";
const TOKEN: &str = "https://login.example/token";
const RESOURCE: &str = "https://api.example/items";
const REVOKE: &str = "https://login.example/revoke";
const NAME: &str = "oauth.v1.account";
fn client() -> Value {
    json!({"clientId":"public","connection":"account","resourceOrigin":"https://api.example","scopes":["read"],"deviceUrl":DEVICE,"tokenUrl":TOKEN,"authorizationUrl":"https://login.example/auth","revocationUrl":REVOKE})
}
async fn grant(s: &Session<'_, Store>) -> Result<HttpGrant, String> {
    s.http_grant("account", &Url::parse(RESOURCE).unwrap(), None)
        .await
}
fn fixtures() -> HashMap<String, HttpFixture> {
    [(DEVICE,json!({"device_code":"private-device","user_code":"AB-CD","verification_uri":"https://login.example/verify","expires_in":90}).to_string()),
     (TOKEN,json!({"access_token":"private-access","token_type":"Bearer","refresh_token":"private-refresh","expires_in":3600,"scope":"read"}).to_string()),
     (REVOKE,String::new())].into_iter().map(|(url,body)|(url.to_owned(),HttpFixture{status:200,body})).collect()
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
    assert_eq!(grant(&s).await.unwrap().access, "private-access");
    assert_eq!(
        s.run(json!({"action":"remove","input":client()}))
            .await
            .unwrap(),
        true
    );
    assert_eq!(grant(&s).await.err().unwrap(), MISSING);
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
async fn rejects_changed_bindings_and_misfiled_grants_before_refresh() {
    let store = Store::default();
    let map = fixtures();
    let s = session("binding", &store, &map);
    for key in [
        "resourceOrigin",
        "authorizationUrl",
        "tokenUrl",
        "deviceUrl",
        "revocationUrl",
        "clientId",
    ] {
        let mut stored: Value = serde_json::from_str(GOLDEN_V1).unwrap();
        stored["client"][key] = json!("https://other.example");
        let changed = stored.to_string();
        store.write(NAME, &changed).await.unwrap();
        let url = Url::parse(RESOURCE).unwrap();
        assert_eq!(s.http_binding("account", &url).await.unwrap_err(), INVALID);
        assert_eq!(grant(&s).await.err().unwrap(), INVALID);
        assert_eq!(store.read(NAME).await.unwrap(), changed);
    }
    store.write("oauth.v1.other", GOLDEN_V1).await.unwrap();
    assert_eq!(
        s.http_grant("other", &Url::parse(RESOURCE).unwrap(), None)
            .await
            .err()
            .unwrap(),
        INVALID
    );
    assert_eq!(store.read("oauth.v1.other").await.unwrap(), GOLDEN_V1);
}

#[tokio::test]
async fn only_the_bound_https_origin_can_trigger_refresh() {
    let store = Store::default();
    store.write(NAME, GOLDEN_V1).await.unwrap();
    let map = fixtures();
    let s = session("origin", &store, &map);
    for url in [
        "https://api.example.evil/",
        "https://api.example:444/",
        "https://evil@api.example/",
        "http://api.example/",
        "https://api.example/#secret",
    ] {
        let url = Url::parse(url).unwrap();
        assert_eq!(s.http_binding("account", &url).await.unwrap_err(), INVALID);
        assert_eq!(
            s.http_grant("account", &url, None).await.err().unwrap(),
            INVALID
        );
    }
    assert_eq!(store.read(NAME).await.unwrap(), GOLDEN_V1);
    let url = Url::parse("https://API.example:443/items?page=1").unwrap();
    let binding = s.http_binding("account", &url).await.unwrap();
    assert!(!binding.contains("fixture"));
    assert_eq!(store.read(NAME).await.unwrap(), GOLDEN_V1);
    let grant = s.http_grant("account", &url, Some(&binding)).await.unwrap();
    assert_eq!(grant.access, "private-access");
    assert_eq!(grant.refresh.as_deref(), Some("private-refresh"));
}

#[tokio::test]
async fn staged_upload_rejects_replaced_or_removed_credentials_before_refresh() {
    let store = Store::default();
    store.write(NAME, GOLDEN_V1).await.unwrap();
    let map = fixtures();
    let s = session("staged", &store, &map);
    let url = Url::parse(RESOURCE).unwrap();
    let binding = s.http_binding("account", &url).await.unwrap();
    for token in ["fixture-access", "fixture-refresh"] {
        let replacement = GOLDEN_V1.replace(token, "replacement");
        store.write(NAME, &replacement).await.unwrap();
        assert_eq!(
            s.http_grant("account", &url, Some(&binding))
                .await
                .err()
                .unwrap(),
            BUSY
        );
        assert_eq!(store.read(NAME).await.unwrap(), replacement);
    }
    store.remove(NAME).await.unwrap();
    assert_eq!(
        s.http_grant("account", &url, Some(&binding))
            .await
            .err()
            .unwrap(),
        MISSING
    );
}

#[tokio::test]
async fn concurrent_grant_cannot_refresh_an_occupied_connection() {
    let store = Store::default();
    store.write(NAME, GOLDEN_V1).await.unwrap();
    let map = fixtures();
    let s = session("occupied", &store, &map);
    let reservation = s.reserve("account").unwrap();
    assert_eq!(
        grant(&session("occupied", &store, &map))
            .await
            .err()
            .unwrap(),
        BUSY
    );
    assert_eq!(store.read(NAME).await.unwrap(), GOLDEN_V1);
    drop(reservation);
    assert!(grant(&s).await.is_ok());
}

async fn expire(store: &Store) {
    let mut stored: Value = serde_json::from_str(&store.read(NAME).await.unwrap()).unwrap();
    stored["expires_at"] = json!(0);
    store.write(NAME, &stored.to_string()).await.unwrap();
}

#[tokio::test]
async fn rotation_precedes_http_grant_and_failed_revocation_keeps_local_access() {
    let store = Store::default();
    let mut map = fixtures();
    connect(&session("rotate", &store, &map)).await;
    expire(&store).await;
    map.get_mut(TOKEN).unwrap().body = json!({
        "access_token":"new-access", "refresh_token":"rotated-refresh",
        "token_type":"bearer", "expires_in":600
    })
    .to_string();
    map.get_mut(REVOKE).unwrap().body = "x".repeat(65537);
    map.get_mut(REVOKE).unwrap().status = 400;
    let s = session("rotate", &store, &map);
    let rotated = grant(&s).await.unwrap();
    assert_eq!(rotated.access, "new-access");
    assert_eq!(rotated.refresh.as_deref(), Some("rotated-refresh"));
    let stored = store.read(NAME).await.unwrap();
    assert!(stored.contains("rotated-refresh"));
    assert!(!store.refreshing.load(std::sync::atomic::Ordering::Relaxed));
    assert!(!stored.contains("private-refresh"));
    let revoke = json!({"action":"revoke","input":client()});
    assert_eq!(s.run(revoke.clone()).await.unwrap_err(), FAILED);
    assert!(!store.revoking.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(store.read(NAME).await.unwrap(), stored);
    map.get_mut(REVOKE).unwrap().status = 200;
    assert_eq!(
        session("rotate", &store, &map).run(revoke).await.unwrap(),
        true
    );
    assert_eq!(store.read(NAME).await.unwrap_err(), MISSING);
    assert!(!store.revoking.load(std::sync::atomic::Ordering::Relaxed));
}

#[tokio::test]
async fn server_failure_after_revocation_does_not_confirm_rejection() {
    let store = Store::default();
    let mut map = fixtures();
    map.get_mut(REVOKE).unwrap().status = 500;
    let s = session("revoke-lost", &store, &map);
    connect(&s).await;
    let stored = store.read(NAME).await.unwrap();
    assert_eq!(
        s.run(json!({"action":"revoke","input":client()}))
            .await
            .unwrap_err(),
        REVOKE_UNCERTAIN
    );
    assert!(store.revoking.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(store.read(NAME).await.unwrap(), stored);
}

#[tokio::test]
async fn missing_revoke_fixture_fails_before_dispatch() {
    let store = Store::default();
    let mut map = fixtures();
    map.remove(REVOKE);
    let s = session("missing-revoke", &store, &map);
    connect(&s).await;
    assert_eq!(
        s.run(json!({"action":"revoke","input":client()}))
            .await
            .unwrap_err(),
        "native.plugins.checkInvalid"
    );
    assert!(!store.revoking.load(std::sync::atomic::Ordering::Relaxed));
    assert!(store.read(NAME).await.is_ok());
}

#[tokio::test]
async fn failed_removal_after_revocation_keeps_the_outcome_uncertain() {
    let store = Store {
        removal: Removal::Failed,
        ..Store::default()
    };
    let map = fixtures();
    let s = session("failed-removal", &store, &map);
    connect(&s).await;
    assert_eq!(
        s.run(json!({"action":"remove","input":client()}))
            .await
            .unwrap_err(),
        "storage-error"
    );
    assert!(!store.revoking.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(
        s.run(json!({"action":"revoke","input":client()}))
            .await
            .unwrap_err(),
        REVOKE_UNCERTAIN
    );
    assert!(store.revoking.load(std::sync::atomic::Ordering::Relaxed));
    assert!(store.read(NAME).await.is_ok());
}

#[tokio::test]
async fn cancellation_during_local_removal_preserves_revocation_uncertainty() {
    let store = Store {
        removal: Removal::Pending,
        ..Store::default()
    };
    let map = fixtures();
    let s = session("cancel-removal", &store, &map);
    connect(&s).await;
    tokio::select! { biased;
        _ = s.run(json!({"action":"revoke","input":client()})) => panic!("removal should still be pending"),
        _ = std::future::ready(()) => (),
    }
    assert!(store.revoking.load(std::sync::atomic::Ordering::Relaxed));
    assert!(store.read(NAME).await.is_ok());
}

#[tokio::test]
async fn late_http_refresh_cannot_overwrite_a_replacement() {
    let store = Store {
        replace_during_refresh: Some("replacement"),
        ..Store::default()
    };
    store.write(NAME, GOLDEN_V1).await.unwrap();
    let map = fixtures();
    let s = session("replaced", &store, &map);
    assert_eq!(grant(&s).await.err().unwrap(), BUSY);
    assert_eq!(store.read(NAME).await.unwrap(), "replacement");
}

#[tokio::test]
async fn uncertain_http_refresh_is_not_replayed() {
    let store = Store::default();
    let mut map = fixtures();
    connect(&session("uncertain", &store, &map)).await;
    expire(&store).await;
    map.get_mut(TOKEN).unwrap().status = 503;
    assert_eq!(
        grant(&session("uncertain", &store, &map))
            .await
            .err()
            .unwrap(),
        FAILED
    );
    assert!(store.refreshing.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(
        grant(&session("uncertain", &store, &fixtures()))
            .await
            .err()
            .unwrap(),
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
    assert_eq!(grant(&reopened).await.unwrap().access, "private-access");
    assert_eq!(
        s.run(json!({"action":"remove","input":client()}))
            .await
            .unwrap_err(),
        INVALID
    );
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
    assert_eq!(grant(&s).await.unwrap().access, "private-access");
}
