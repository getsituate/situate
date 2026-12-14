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
        "searchPages" => input["query"] = json!({"mailbox":"INBOX","unseen":true}),
        "fetchMetadata" | "fetchRaw" | "streamRaw" => {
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
    let result = req
        .read(&mut Session::new(join(transcript, &mut sent)))
        .await;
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

fn id(page: &Value) -> Uuid {
    serde_json::from_value(page["id"].clone()).unwrap()
}

async fn start(state: &State, action: &str, transcript: String) -> Result<Value> {
    let request: Request = serde_json::from_value(request(action)).unwrap();
    let (_, key) = request.validate()?;
    assert_eq!(key, format!("imap.{action}"));
    let io = join(
        std::io::Cursor::new(transcript.into_bytes()),
        tokio::io::sink(),
    );
    state
        .start(
            request,
            Session::new(Box::new(io)),
            true,
            Some(state.streams.reserve()?),
        )
        .await
}

#[tokio::test]
async fn reads_fragmented_literals_on_demand_across_the_session_budget() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (client, peer) = tokio::io::duplex(8192);
    let server = async {
        let mut peer = BufReader::new(peer);
        let mut line = String::new();
        peer.read_line(&mut line).await.unwrap();
        assert_eq!(line, "E EXAMINE \"INBOX\"\r\n");
        peer.write_all(EXAMINED.as_bytes()).await.unwrap();
        for (offset, byte, len) in [
            (0, b'a', 524288),
            (524288, b'b', 524288),
            (1048576, b'c', 524288),
            (1572864, b'd', 524288),
            (2097152, b'e', 3),
        ] {
            line.clear();
            peer.read_line(&mut line).await.unwrap();
            assert_eq!(
                line,
                format!("F UID FETCH 42 (UID RFC822.SIZE BODY.PEEK[]<{offset}.524288>)\r\n")
            );
            peer.write_all(format!("* 1 FETCH (BODY[]<{offset}> {{{len}}}\r\n").as_bytes())
                .await
                .unwrap();
            for chunk in vec![byte; len].chunks(997) {
                peer.write_all(chunk).await.unwrap();
            }
            peer.write_all(b" UID 42 RFC822.SIZE 2097155)\r\nF OK done\r\n")
                .await
                .unwrap();
        }
    };
    let reader = async {
        let state = State::default();
        let request = serde_json::from_value(request("streamRaw")).unwrap();
        let mut page = state
            .start(
                request,
                Session::new(Box::new(client)),
                true,
                Some(state.streams.reserve().unwrap()),
            )
            .await
            .unwrap();
        for byte in b"abcd" {
            assert_eq!(
                STANDARD.decode(page["value"].as_str().unwrap()).unwrap(),
                vec![*byte; 524288]
            );
            let current = id(&page);
            assert!(state.streams.next(current, false).await.is_err());
            page = state.streams.next(current, true).await.unwrap();
            assert!(state.streams.next(current, true).await.is_err());
        }
        assert_eq!(page, json!({"id":null,"value":"ZWVl"}));
    };
    tokio::join!(server, reader);
}

#[tokio::test]
async fn rejects_ignored_ranges_short_literals_and_changed_identity() {
    for reply in [
        "* 1 FETCH (UID 42 RFC822.SIZE 1 BODY[] \"x\")",
        "* 1 FETCH (UID 42 RFC822.SIZE 1 BODY[]<1> \"x\")",
        "* 1 FETCH (UID 42 RFC822.SIZE 2 BODY[]<0> \"x\")",
        "* 1 FETCH (UID 42 RFC822.SIZE 1 BODY[]<0> \"xx\")",
        "* 1 FETCH (UID 43 RFC822.SIZE 1 BODY[]<0> \"x\")",
        "* 1 FETCH (UID 42 RFC822.SIZE 1 BODY[]<0> \"x\")\r\n* OK [UIDVALIDITY 8] changed",
    ] {
        assert!(
            start(
                &State::default(),
                "streamRaw",
                format!("{EXAMINED}{reply}\r\nF OK done\r\n")
            )
            .await
            .is_err(),
            "{reply}"
        );
    }
    let state = State::default();
    let transcript = format!(
        "{EXAMINED}* 1 FETCH (UID 42 RFC822.SIZE 524290 BODY[]<0> {{524288}}\r\n{})\r\nF OK done\r\n* 1 FETCH (UID 42 RFC822.SIZE 524289 BODY[]<524288> \"x\")\r\nF OK done\r\n",
        "a".repeat(524288)
    );
    let page = start(&state, "streamRaw", transcript).await.unwrap();
    assert_eq!(
        state.streams.next(id(&page), true).await.unwrap_err(),
        CHANGED
    );
    assert!(state.streams.next(id(&page), true).await.is_err());
}

#[tokio::test]
async fn searches_bounded_sequence_windows_even_with_sparse_uids_and_empty_pages() {
    use tokio::io::AsyncReadExt;
    let state = State::default();
    let transcript = format!(
        "{}* SEARCH 9000 4000000000\r\nS OK done\r\n* SEARCH\r\nS OK done\r\n* SEARCH 1\r\nS OK done\r\n",
        EXAMINED.replace("4 EXISTS", "8193 EXISTS")
    );
    let (writer, mut reader) = tokio::io::duplex(4096);
    let io = join(std::io::Cursor::new(transcript.into_bytes()), writer);
    let request = serde_json::from_value(request("searchPages")).unwrap();
    let page = state
        .start(
            request,
            Session::new(Box::new(io)),
            true,
            Some(state.streams.reserve().unwrap()),
        )
        .await
        .unwrap();
    assert_eq!(
        page["value"],
        json!({"uidValidity":7,"uids":[4000000000u32,9000]})
    );
    let page = state.streams.next(id(&page), true).await.unwrap();
    assert_eq!(page["value"]["uids"], json!([]));
    let page = state.streams.next(id(&page), true).await.unwrap();
    assert_eq!(
        page,
        json!({"id":null,"value":{"uidValidity":7,"uids":[1]}})
    );
    let mut sent = String::new();
    reader.read_to_string(&mut sent).await.unwrap();
    assert_eq!(
        sent,
        "E EXAMINE \"INBOX\"\r\nS UID SEARCH 4098:8193 UNSEEN\r\nS UID SEARCH 2:4097 UNSEEN\r\nS UID SEARCH 1:1 UNSEEN\r\n"
    );
}

#[tokio::test]
async fn stops_on_expunge_close_or_invocation_end() {
    let state = State::default();
    let replies = format!(
        "{}* SEARCH 8000\r\nS OK done\r\n* 1 EXPUNGE\r\n* SEARCH 1\r\nS OK done\r\n",
        EXAMINED.replace("4 EXISTS", "5000 EXISTS")
    );
    let page = start(&state, "searchPages", replies.clone()).await.unwrap();
    assert_eq!(
        state.streams.next(id(&page), true).await.unwrap_err(),
        CHANGED
    );
    let page = start(&state, "searchPages", replies.clone()).await.unwrap();
    assert!(state.streams.close(id(&page), false).is_err());
    state.streams.close(id(&page), true).unwrap();
    assert_eq!(
        state.streams.next(id(&page), true).await.unwrap_err(),
        FAILED
    );
    let page = start(&state, "searchPages", replies).await.unwrap();
    let other = start(
        &state,
        "searchPages",
        format!(
            "{}* SEARCH\r\nS OK done\r\n",
            EXAMINED.replace("4 EXISTS", "5000 EXISTS")
        ),
    )
    .await
    .unwrap();
    assert!(matches!(state.streams.reserve(), Err(error) if error == LIMIT));
    state.streams.close(id(&other), true).unwrap();
    assert!(state.streams.reserve().is_ok());
    state.stop();
    assert!(state.streams.reserve().is_err());
    assert_eq!(
        state.streams.next(id(&page), true).await.unwrap_err(),
        FAILED
    );
}

#[tokio::test(start_paused = true)]
async fn progressing_literal_outlives_the_idle_deadline() {
    use tokio::io::AsyncWriteExt;
    let (client, mut peer) = tokio::io::duplex(1024);
    let server = async move {
        peer.write_all(
            format!("{EXAMINED}* 1 FETCH (UID 42 RFC822.SIZE 3 BODY[]<0> {{3}}\r\n").as_bytes(),
        )
        .await
        .unwrap();
        for byte in b"abc" {
            tokio::time::sleep(IDLE / 2).await;
            peer.write_all(&[*byte]).await.unwrap();
        }
        peer.write_all(b")\r\nF OK done\r\n").await.unwrap();
    };
    let state = State::default();
    let raw = state.start(
        serde_json::from_value(request("streamRaw")).unwrap(),
        Session::new(Box::new(client)),
        true,
        Some(state.streams.reserve().unwrap()),
    );
    let (_, page) = tokio::join!(server, raw);
    assert_eq!(page.unwrap(), json!({"id":null,"value":"YWJj"}));
}

#[tokio::test(start_paused = true)]
async fn stalled_setup_and_command_writes_time_out() {
    let (client, _peer) = tokio::io::duplex(1);
    let mut session = Session::new(client);
    assert_eq!(session.examine("INBOX").await.unwrap_err(), TIMEOUT);
    let (client, _peer) = tokio::io::duplex(1024);
    let connection = serde_json::from_value(account()).unwrap();
    let mut session = Session::new(client);
    assert_eq!(
        session
            .authenticate(&connection, "token")
            .await
            .unwrap_err(),
        TIMEOUT
    );
    assert_eq!(
        bounded(std::future::pending::<Result<String>>())
            .await
            .unwrap_err(),
        TIMEOUT
    );
}

async fn open_search(state: &State) -> (Uuid, tokio::io::DuplexStream) {
    use tokio::io::AsyncWriteExt;
    let (client, mut peer) = tokio::io::duplex(1024);
    let first = format!(
        "{}* SEARCH 9000\r\nS OK done\r\n",
        EXAMINED.replace("4 EXISTS", "8193 EXISTS")
    );
    peer.write_all(first.as_bytes()).await.unwrap();
    let page = state
        .start(
            serde_json::from_value(request("searchPages")).unwrap(),
            Session::new(Box::new(client)),
            true,
            Some(state.streams.reserve().unwrap()),
        )
        .await
        .unwrap();
    (id(&page), peer)
}

#[tokio::test(start_paused = true)]
async fn parked_session_expires_without_another_request_and_cannot_be_resumed() {
    use tokio::io::AsyncReadExt;
    let state = State::default();
    let _occupied = state.streams.reserve().unwrap();
    let (cursor, mut peer) = open_search(&state).await;
    assert!(state.streams.reserve().is_err());
    let mut sent = String::new();
    tokio::time::timeout(IDLE * 2, peer.read_to_string(&mut sent))
        .await
        .unwrap()
        .unwrap();
    assert!(sent.ends_with("S UID SEARCH 4098:8193 UNSEEN\r\n"));
    assert!(state.streams.reserve().is_ok());
    assert!(state.streams.next(cursor, true).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn callers_at_the_deadline_cannot_reuse_or_be_blocked_by_expired_pages() {
    let state = State::default();
    let (first, _first_peer) = open_search(&state).await;
    let (second, _second_peer) = open_search(&state).await;
    tokio::time::advance(IDLE).await;
    assert_eq!(state.streams.next(first, true).await.unwrap_err(), FAILED);
    let _slot = state.streams.reserve().unwrap();
    assert!(state.streams.reserve().is_ok());
    assert!(state.streams.close(second, true).is_err());
}

#[tokio::test(start_paused = true)]
async fn old_expiry_cannot_evict_a_renewed_page() {
    use tokio::io::AsyncWriteExt;
    let state = State::default();
    let (cursor, mut peer) = open_search(&state).await;
    tokio::time::advance(IDLE * 3 / 4).await;
    peer.write_all(b"* SEARCH 22\r\nS OK done\r\n")
        .await
        .unwrap();
    let second = state.streams.next(cursor, true).await.unwrap();
    tokio::time::advance(IDLE / 2).await;
    peer.write_all(b"* SEARCH 1\r\nS OK done\r\n")
        .await
        .unwrap();
    let last = state.streams.next(id(&second), true).await.unwrap();
    assert_eq!(last["value"]["uids"], json!([1]));
}

#[tokio::test(start_paused = true)]
async fn stalled_and_cancelled_reads_release_the_slot_without_replay() {
    let state = State::default();
    let _occupied = state.streams.reserve().unwrap();
    let (cursor, _peer) = open_search(&state).await;
    assert_eq!(state.streams.next(cursor, true).await.unwrap_err(), TIMEOUT);
    assert!(state.streams.next(cursor, true).await.is_err());
    let (cursor, _peer) = open_search(&state).await;
    tokio::select! {
        biased;
        _ = state.streams.next(cursor, true) => panic!("read completed without a reply"),
        _ = std::future::ready(()) => (),
    }
    assert!(state.streams.reserve().is_ok());
    assert!(state.streams.next(cursor, true).await.is_err());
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
