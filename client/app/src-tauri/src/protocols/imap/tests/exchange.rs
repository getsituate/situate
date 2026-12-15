use super::*;
use base64::Engine as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn command(state: &State, key: Uuid, command: Value) -> Result<Value> {
    let input = json!({"action":"command", "input":{"id":key, "command":command}});
    state
        .streams
        .execute(serde_json::from_value(input).unwrap(), true)
        .await
}

async fn finish(state: &State, mut page: Value) -> Result<Value> {
    while !page["id"].is_null() {
        page = send(state, id(&page), "next").await?;
    }
    Ok(page["value"].clone())
}

#[tokio::test]
async fn extended_search_combines_filters_without_interpolating_quoted_text() {
    let filters: Filters = serde_json::from_value(json!({"mailbox":"INBOX","unseen":true,"body":"say \"yes\"","before":"1-Feb-2026","larger":32,"deleted":false})).unwrap();
    let mut sent = Vec::new();
    let mut session = Session::new(join(&b"* SEARCH 42\r\nS OK done\r\n"[..], &mut sent));
    assert_eq!(
        filters.search(&mut session, 1, 7).await.unwrap()[0].get(),
        42
    );
    assert_eq!(sent,b"S UID SEARCH 1:7 UNSEEN BODY \"say \\\"yes\\\"\" BEFORE \"1-Feb-2026\" LARGER 32 UNDELETED\r\n");
}

#[tokio::test]
async fn append_waits_for_continuation_and_sends_exact_bytes_once() {
    let state = State::default();
    let (writer, mut peer) = tokio::io::duplex(1024);
    let replies = b"* 1 EXISTS\r\n+ ready\r\nX OK [APPENDUID 7 42] done\r\n";
    let key = open(&state, join(&replies[..], writer));
    for (start, data) in [(true, "YQ=="), (true, "/w0="), (false, "Cg==")] {
        let input =
            json!({"action":"stage", "input":{"id":key,"index":0,"start":start,"data":data}});
        state
            .streams
            .execute(serde_json::from_value(input).unwrap(), true)
            .await
            .unwrap();
    }
    let page = command(
        &state,
        key,
        json!({"lines":["APPEND \"Drafts\" (\\Draft) ",""],"write":true}),
    )
    .await
    .unwrap();
    assert_eq!(page["value"]["line"], "* 1 EXISTS");
    assert_eq!(
        finish(&state, page).await.unwrap()["line"],
        "X OK [APPENDUID 7 42] done"
    );
    assert!(!state.stop());
    let mut sent = Vec::new();
    peer.read_to_end(&mut sent).await.unwrap();
    assert_eq!(sent, b"X APPEND \"Drafts\" (\\Draft) {3}\r\n\xff\r\n\r\n");
}

#[tokio::test]
async fn stale_epoch_prevents_uid_mutation_before_dispatch() {
    let state = State::default();
    let (writer, mut peer) = tokio::io::duplex(1024);
    let key = open(
        &state,
        join(
            &b"* OK [UIDVALIDITY 8] valid\r\n* 2 EXISTS\r\nX OK [READ-WRITE] done\r\n"[..],
            writer,
        ),
    );
    let page = command(
        &state,
        key,
        json!({"lines":["SELECT \"INBOX\""],"select":"INBOX","write":false}),
    )
    .await
    .unwrap();
    finish(&state, page).await.unwrap();
    let result = command(&state,key,json!({"lines":["UID EXPUNGE 42"],"target":{"mailbox":"INBOX","uidValidity":7},"write":true})).await;
    assert_eq!(result.unwrap_err(), CHANGED);
    let mut sent = String::new();
    peer.read_to_string(&mut sent).await.unwrap();
    assert_eq!(sent, "X SELECT \"INBOX\"\r\n");
    assert!(!state.stop());
}

#[tokio::test]
async fn a_negative_move_completion_does_not_rule_out_partial_changes() {
    for line in ["UID MOVE 1,2 Archive", "move 1:2 Archive"] {
        let state = State::default();
        let reply = b"* 1 EXPUNGE\r\nX NO destination full\r\n";
        let key = open(&state, join(&reply[..], tokio::io::sink()));
        let page = command(&state, key, json!({"lines":[line],"write":true}))
            .await
            .unwrap();
        assert_eq!(page["value"]["line"], "* 1 EXPUNGE");
        assert_eq!(
            finish(&state, page).await.unwrap_err(),
            "native.plugins.imapUncertain"
        );
        assert!(state.stop());
    }
}

#[tokio::test]
async fn only_unconfirmed_writes_report_uncertainty() {
    for (reply, write, expected) in [
        ("X NO denied\r\n", true, FAILED),
        ("", true, "native.plugins.imapUncertain"),
        ("", false, FAILED),
        ("Y OK wrong tag\r\n", true, "native.plugins.imapUncertain"),
    ] {
        let state = State::default();
        let key = open(&state, join(reply.as_bytes(), tokio::io::sink()));
        let line = if write { "CREATE \"New\"" } else { "NOOP" };
        let result = command(&state, key, json!({"lines":[line],"write":write})).await;
        assert_eq!(result.unwrap_err(), expected);
        assert_eq!(state.stop(), expected == "native.plugins.imapUncertain");
    }
}

#[tokio::test]
async fn dropping_a_pending_write_records_an_interruption_but_idle_does_not() {
    for write in [false, true] {
        let state = State::default();
        let (client, mut peer) = tokio::io::duplex(128);
        let key = open(&state, client);
        let input = if write {
            json!({"lines":["EXPUNGE"],"write":true})
        } else {
            json!({"lines":["IDLE"],"write":false,"idleMs":1740000})
        };
        if !write {
            peer.write_all(b"+ ready\r\n").await.unwrap();
        }
        let mut sent = vec![0; if write { 11 } else { 8 }];
        tokio::select! {
            result = command(&state,key,input) => panic!("premature completion: {result:?}"),
            read = peer.read_exact(&mut sent) => { read.unwrap(); }
        }
        assert_eq!(
            sent,
            if write {
                &b"X EXPUNGE\r\n"[..]
            } else {
                &b"X IDLE\r\n"[..]
            }
        );
        assert_eq!(state.write_pending(), write);
        assert_eq!(state.stop(), write);
        assert_eq!(peer.read(&mut sent).await.unwrap(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn idle_timeout_sends_done_and_waits_for_the_tag() {
    let state = State::default();
    let (client, mut peer) = tokio::io::duplex(128);
    let key = open(&state, client);
    let server = async {
        let mut buf = [0; 8];
        peer.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"X IDLE\r\n");
        peer.write_all(b"+ ready\r\n").await.unwrap();
        let start = tokio::time::Instant::now();
        peer.read_exact(&mut buf[..6]).await.unwrap();
        assert_eq!(&buf[..6], b"DONE\r\n");
        assert!(start.elapsed() >= std::time::Duration::from_secs(1740));
        peer.write_all(b"* 7 EXISTS\r\nX OK done\r\n")
            .await
            .unwrap();
    };
    let (_, page) = tokio::join!(
        server,
        command(
            &state,
            key,
            json!({"lines":["IDLE"],"idleMs":1740000,"write":false})
        )
    );
    let page = page.unwrap();
    assert_eq!(page["value"]["line"], "* 7 EXISTS");
    assert_eq!(finish(&state, page).await.unwrap()["line"], "X OK done");
}

#[tokio::test(start_paused = true)]
async fn long_lease_renews_after_use_and_expires_at_its_own_deadline() {
    let state = State::default();
    let lease = std::time::Duration::from_secs(1800);
    let key = id(&state
        .streams
        .open(
            Session::new(Box::new(join(&b"X OK done\r\n"[..], tokio::io::sink()))),
            true,
            state.streams.reserve().unwrap(),
            lease,
        )
        .unwrap());
    tokio::time::advance(lease - IDLE).await;
    let noop = json!({"lines":["NOOP"],"write":false});
    command(&state, key, noop.clone()).await.unwrap();
    tokio::time::advance(lease).await;
    assert_eq!(command(&state, key, noop).await.unwrap_err(), FAILED);
}

#[tokio::test]
async fn large_binary_literal_is_paged_and_never_treated_as_a_response_tag() {
    let state = State::default();
    let mut payload = vec![0xff; MAX_RAW + 1];
    payload[..11].copy_from_slice(b"X OK fake\r\n");
    let mut transcript = format!("* 1 FETCH (BINARY[1] ~{{{}}}\r\n", payload.len()).into_bytes();
    transcript.extend_from_slice(&payload);
    transcript.extend_from_slice(b" UID 42)\r\nX OK done\r\n");
    let key = open(
        &state,
        join(std::io::Cursor::new(transcript), tokio::io::sink()),
    );
    let mut page = command(
        &state,
        key,
        json!({"lines":["UID FETCH 42 BINARY.PEEK[1]"],"write":false}),
    )
    .await
    .unwrap();
    let mut received = Vec::new();
    loop {
        page = send(&state, id(&page), "next").await.unwrap();
        let Some(data) = page["value"]["data"].as_str() else {
            break;
        };
        let chunk = STANDARD.decode(data).unwrap();
        assert!(chunk.len() <= 512 * 1024);
        received.extend(chunk);
    }
    assert_eq!(received, payload);
    assert_eq!(page["value"]["continuation"], true);
    assert_eq!(finish(&state, page).await.unwrap()["line"], "X OK done");
}
