use super::*;
use tokio::io::join;

fn account() -> Value {
    json!({"host":"mail.example.test","port":993,"security":"tls","username":"reader","credential":"mail"})
}

fn request(action: &str) -> Value {
    let mut input = json!({"connection":account()});
    match action {
        "search" => {
            input["query"] = json!({"mailbox":"INBOX","limit":2,"unseen":true,"subject":"a\"b"})
        }
        "fetchMetadata" | "fetchRaw" => {
            input["message"] = json!({"mailbox":"INBOX","uidValidity":7,"uid":42})
        }
        _ => (),
    }
    json!({"action":action,"input":input})
}

async fn run(action: &str, transcript: &[u8]) -> (Result<Value>, String) {
    let mut sent = Vec::new();
    let req: Request = serde_json::from_value(request(action)).unwrap();
    req.validate().unwrap();
    let result = req.read(Session::new(join(transcript, &mut sent))).await;
    (result, String::from_utf8(sent).unwrap())
}

const EXAMINED: &str = "* 4 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\nE OK [READ-ONLY] done\r\n";

#[tokio::test]
async fn lists_mailboxes_and_returns_highest_matching_uids() {
    let (result, sent) = run(
        "listMailboxes",
        b"* LIST (\\Noselect) \"/\" \"My Folder\"\r\nL OK done\r\n",
    )
    .await;
    assert_eq!(sent, "L LIST \"\" \"*\"\r\n");
    assert_eq!(
        result.unwrap(),
        json!([{"name":"My Folder","attributes":["\\Noselect"]}])
    );
    let (result, sent) = run(
        "search",
        format!("{EXAMINED}* SEARCH 1 42 21\r\nS OK done\r\n").as_bytes(),
    )
    .await;
    assert_eq!(
        sent,
        "E EXAMINE \"INBOX\"\r\nS UID SEARCH ALL UNSEEN SUBJECT \"a\\\"b\"\r\n"
    );
    assert_eq!(
        result.unwrap(),
        json!({"uidValidity":7,"uids":[42,21],"truncated":true})
    );
}

#[tokio::test]
async fn reads_metadata_and_exact_literal_without_setting_seen() {
    let (result,sent) = run("fetchMetadata",format!("{EXAMINED}* 2 FETCH (FLAGS (\\Seen) INTERNALDATE \"17-Jul-2025 15:10:22 +0200\" UID 42 RFC822.SIZE 12)\r\nF OK done\r\n").as_bytes()).await;
    assert!(sent.ends_with("F UID FETCH 42 (UID FLAGS RFC822.SIZE INTERNALDATE)\r\n"));
    assert_eq!(
        result.unwrap(),
        json!({"flags":["\\Seen"],"size":12,"internalDate":"2025-07-17T15:10:22+02:00"})
    );
    let mut transcript = EXAMINED.as_bytes().to_vec();
    transcript.extend_from_slice(
        b"* 1 FETCH (FLAGS ())\r\n* 2 FETCH (BODY[] {4}\r\n\xff\r\nx UID 42)\r\nF OK done\r\n",
    );
    let (result, sent) = run("fetchRaw", &transcript).await;
    assert_eq!(
        sent,
        "E EXAMINE \"INBOX\"\r\nF UID FETCH 42 (UID BODY.PEEK[])\r\n"
    );
    assert_eq!(result.unwrap(), json!({"dataBase64":"/w0KeA=="}));
}

#[tokio::test]
async fn rejects_changed_missing_or_nonpersistent_identity() {
    for reply in [
        "* OK [UIDVALIDITY 8] changed\r\n",
        "",
        "* OK [UIDVALIDITY 7] valid\r\n* OK [UIDNOTSTICKY] volatile\r\n",
    ] {
        let (result, sent) = run("fetchRaw", format!("{reply}E OK done\r\n").as_bytes()).await;
        assert_eq!(result.unwrap_err(), CHANGED);
        assert_eq!(sent, "E EXAMINE \"INBOX\"\r\n");
    }
    for reply in [
        "* 1 FETCH (UID 43 BODY[] \"x\")",
        "* 1 FETCH (BODY[] \"x\")",
        "* OK [UIDVALIDITY 8] changed",
    ] {
        assert_eq!(
            run(
                "fetchRaw",
                format!("{EXAMINED}{reply}\r\nF OK done\r\n").as_bytes()
            )
            .await
            .0
            .unwrap_err(),
            CHANGED
        );
    }
}

#[tokio::test]
async fn rejects_over_limit_literals_incomplete_results_and_tag_mismatches() {
    let (result, _) = run(
        "fetchRaw",
        format!("{EXAMINED}* 2 FETCH (UID 42 BODY[] {{1048577}}\r\n").as_bytes(),
    )
    .await;
    assert_eq!(result.unwrap_err(), LIMIT);
    for reply in [
        "S OK missing\r\n",
        "* SEARCH 42\r\n",
        "* SEARCH 42\r\nS NO denied\r\n",
        "* SEARCH 42\r\nX OK done\r\n",
    ] {
        assert_eq!(
            run("search", format!("{EXAMINED}{reply}").as_bytes())
                .await
                .0
                .unwrap_err(),
            FAILED
        );
    }
}

#[test]
fn rejects_invalid_wire_inputs_before_io() {
    for (field, value) in [
        ("security", json!("none")),
        ("auth", json!("unknown")),
        ("password", json!("inline")),
        ("port", json!(0)),
    ] {
        let mut req = request("search");
        req["input"]["connection"][field] = value;
        assert!(serde_json::from_value::<Request>(req).is_err());
    }
    for (field, value) in [
        ("limit", json!(0)),
        ("limit", json!(101)),
        ("from", json!("x\r\nA STORE")),
        ("mailbox", json!("x\n")),
    ] {
        let mut req = request("search");
        req["input"]["query"][field] = value;
        assert!(
            serde_json::from_value::<Request>(req)
                .unwrap()
                .validate()
                .is_err()
        );
    }
    let mut req = request("fetchRaw");
    req["input"]["message"]["uid"] = json!(0);
    assert!(serde_json::from_value::<Request>(req).is_err());
}

#[tokio::test]
async fn requires_starttls_advertisement_and_tagged_success() {
    for (caps, reply, success) in [
        ("", "T OK done", false),
        (" STARTTLS", "T NO denied", false),
        (" STARTTLS", "T OK ready", true),
    ] {
        let transcript =
            format!("* OK ready\r\n* CAPABILITY IMAP4rev1{caps}\r\nC OK done\r\n{reply}\r\n");
        let mut sent = Vec::new();
        let session = Session::new(join(transcript.as_bytes(), &mut sent));
        assert_eq!(session.upgrade().await.is_ok(), success);
        let expected = if caps.is_empty() {
            "C CAPABILITY\r\n"
        } else {
            "C CAPABILITY\r\nT STARTTLS\r\n"
        };
        assert_eq!(sent, expected.as_bytes());
    }
}

#[tokio::test]
async fn authenticates_only_with_requested_method_and_never_replays() {
    let mut connection: Connection = serde_json::from_value(account()).unwrap();
    connection.auth = Auth::Xoauth2;
    let mut sent = Vec::new();
    let mut session = Session::new(join(
        &b"* CAPABILITY IMAP4rev1 AUTH=PLAIN\r\nC OK done\r\n"[..],
        &mut sent,
    ));
    assert_eq!(
        session
            .authenticate(&connection, "token")
            .await
            .unwrap_err(),
        AUTH
    );
    assert_eq!(sent, b"C CAPABILITY\r\n");
    let mut sent = Vec::new();
    let mut session = Session::new(join(
        &b"* CAPABILITY IMAP4rev1 AUTH=XOAUTH2\r\nC OK done\r\n+ \r\nA NO rejected\r\n"[..],
        &mut sent,
    ));
    assert_eq!(
        session
            .authenticate(&connection, "token")
            .await
            .unwrap_err(),
        AUTH
    );
    assert_eq!(
        String::from_utf8(sent).unwrap(),
        format!(
            "C CAPABILITY\r\nA AUTHENTICATE XOAUTH2\r\n{}\r\n",
            STANDARD.encode("user=reader\x01auth=Bearer token\x01\x01")
        )
    );
}
