use super::*;
use crate::plugin_checks::HttpFixture;
use serde_json::json;
use std::collections::HashMap;

fn headers(input: Value) -> Result<String, String> {
    let draft = serde_json::from_value(input).map_err(|_| INVALID)?;
    Ok(mime::compose_headers(draft)?.as_str().unwrap().to_owned())
}

fn draft() -> Value {
    json!({
        "from":{"name":"Zoë", "address":"zoe@example.test"},
        "to":[{"address":"a@example.test"}], "cc":[{"address":"b@example.test"}],
        "replyTo":{"address":"desk@example.test"}, "subject":"Résumé ☀"
    })
}

#[test]
fn encoded_headers_round_trip_with_mixed_alternatives_and_binary_content() {
    let mut expected = draft();
    expected["subject"] = "Résumé ☀".repeat(20).into();
    let mut raw = headers(expected.clone()).unwrap();
    assert!(raw.contains("\r\nDate: "));
    assert!(raw.contains("\r\nMessage-ID: <"));
    assert!(raw.contains("\r\nMIME-Version: 1.0\r\n"));
    assert!(raw.contains("\r\n "));
    assert!(!raw.contains("\r\nContent-"));
    raw.push_str(concat!(
        "Content-Type: multipart/mixed; boundary=m\r\n\r\n",
        "--m\r\nContent-Type: multipart/alternative; boundary=a\r\n\r\n",
        "--a\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\nQ2Fmw6k=\r\n",
        "--a\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\nPGI+Q2Fmw6k8L2I+\r\n",
        "--a--\r\n--m\r\nContent-Type: application/octet-stream\r\n",
        "Content-Disposition: attachment; filename=\"notes.bin\"\r\nContent-Transfer-Encoding: base64\r\n\r\nAP8=\r\n--m--\r\n"
    ));
    let parsed = mime::parse(raw.as_bytes()).unwrap();
    for key in ["subject", "to", "cc"] {
        assert_eq!(parsed[key], expected[key], "{key}");
    }
    assert_eq!(parsed["from"][0], expected["from"]);
    assert_eq!(parsed["replyTo"][0], expected["replyTo"]);
    assert_eq!(parsed["text"], "Café");
    assert_eq!(parsed["html"], "<b>Café</b>");
    assert_eq!(
        parsed["attachments"],
        json!([{"filename":"notes.bin","contentType":"application/octet-stream","dataBase64":"AP8="}])
    );
}

#[test]
fn decodes_external_eml_without_generating_a_second_body() {
    let parsed = mime::parse(b"Subject: =?utf-8?B?SGk=?=\r\nContent-Type: text/html; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n<p>Caf=E9</p>").unwrap();
    assert_eq!(parsed["subject"], "Hi");
    assert_eq!(parsed["text"], Value::Null);
    assert_eq!(parsed["html"], "<p>Café</p>");
}

#[test]
fn rejects_injection_malformed_transfer_and_excessive_inputs() {
    for path in ["/from/name", "/to/0/address", "/subject"] {
        let mut input = draft();
        *input.pointer_mut(path).unwrap() = "a@example.test\r\nBcc: other@example.test".into();
        assert_eq!(headers(input).unwrap_err(), INVALID);
    }
    assert!(mime::parse(b"not a message").is_err());
    assert!(mime::parse(b"Content-Transfer-Encoding: base64\r\n\r\n@@@").is_err());
    assert_eq!(
        decode(&STANDARD.encode(vec![0; MAX_BYTES + 1])).unwrap_err(),
        LIMIT
    );
    let mut input = draft();
    input["subject"] = "é".repeat(257).into();
    assert_eq!(headers(input).unwrap_err(), INVALID);
    for raw in [
        "Subject: x\n\n.\n",
        "Subject: x\r\n\r\n.\rMAIL",
        "Bcc: x@example.test\r\n\r\nx",
    ] {
        assert_eq!(mime::validate(raw.as_bytes(), true).unwrap_err(), MALFORMED);
    }
}

fn submission() -> Value {
    json!({"host":"127.0.0.1", "port":465, "security":"tls", "credential":"mail", "username":"test",
        "envelope":{"from":"sender@example.test", "to":["target@example.test"]}})
}

#[test]
fn rejects_unknown_fields_and_unencrypted_modes() {
    for (path, key, value) in [
        ("", "password", "unsafe"),
        ("/envelope", "extra", "unsafe"),
        ("", "security", "plain"),
        ("", "auth", "none"),
    ] {
        let mut input = submission();
        input.pointer_mut(path).unwrap()[key] = value.into();
        assert!(
            serde_json::from_value::<Request>(json!({"action":"openSendStream","input":input}))
                .is_err()
        );
    }
    assert!(
        serde_json::from_value::<Request>(
            json!({"action":"parse","input":{"rawBase64":"", "extra":true}})
        )
        .is_err()
    );
}

#[tokio::test]
async fn checks_validate_envelopes_and_never_request_credentials_or_connect() {
    let state = State::default();
    for (status, error) in [
        (250, None),
        (550, Some("native.plugins.smtpFailed")),
        (354, Some("native.plugins.smtpUncertain")),
    ] {
        let responses = HashMap::from([(
            "smtps://127.0.0.1:465".into(),
            HttpFixture {
                status,
                body: "private reply".into(),
            },
        )]);
        let id = open(&state);
        state
            .write(id, true, &STANDARD.encode("Subject: hello\r\n\r\n.\r\n"))
            .unwrap();
        let result = state
            .take(id, true)
            .unwrap()
            .finish(Some(&responses), async |_| {
                panic!("unexpected credential lookup")
            })
            .await;
        assert_eq!(result.err().as_deref(), error);
        assert!(state.take(id, true).is_err());
    }
    let mut invalid = submission();
    invalid["envelope"]["to"][0] = "target@example.test\r\nDATA".into();
    assert_eq!(
        state
            .open(serde_json::from_value(invalid).unwrap(), true)
            .unwrap_err(),
        INVALID
    );
}

fn settings() -> smtp::Settings {
    serde_json::from_value(submission()).unwrap()
}

fn open(state: &State) -> Uuid {
    serde_json::from_value(state.open(settings(), true).unwrap()).unwrap()
}

#[tokio::test]
async fn streamed_checks_use_only_their_fixture_and_consume_the_handle_once() {
    let state = State::default();
    let responses = HashMap::from([(
        "smtps://127.0.0.1:465".into(),
        HttpFixture {
            status: 250,
            body: "ignored".into(),
        },
    )]);
    for fixtures in [&responses, &HashMap::new()] {
        let id = open(&state);
        assert!(state.write(id, false, "QQ==").is_err());
        let raw = format!("Subject: hello\r\n\r\n{}", ".abc\r\n".repeat(180000));
        for chunk in raw.as_bytes().chunks(MAX_BYTES) {
            state.write(id, true, &STANDARD.encode(chunk)).unwrap();
        }
        let result = state
            .take(id, true)
            .unwrap()
            .finish(Some(fixtures), async |_| {
                panic!("unexpected credential lookup")
            })
            .await;
        assert_eq!(
            result.err().as_deref(),
            fixtures
                .is_empty()
                .then_some("native.plugins.testNetworkBlocked")
        );
        assert!(state.take(id, true).is_err());
    }
    let id = open(&state);
    assert!(state.take(id, false).is_err());

    let mut oauth = submission();
    oauth["auth"] = "oauth".into();
    let id = serde_json::from_value(
        state
            .open(serde_json::from_value(oauth).unwrap(), true)
            .unwrap(),
    )
    .unwrap();
    state
        .write(id, true, &STANDARD.encode("Subject: hi\r\n\r\n"))
        .unwrap();
    let error = state
        .take(id, true)
        .unwrap()
        .finish(Some(&responses), async |_| {
            Err("native.plugins.credentialMissing".into())
        })
        .await
        .unwrap_err();
    assert_eq!(error, "native.plugins.credentialMissing");
}

#[tokio::test]
async fn invalid_chunks_discard_the_spool_before_credentials_or_smtp() {
    let state = State::default();
    for (first, last, expected) in [
        ("Subject: hi\r\nB".to_owned(), "cC:x\r\n\r\n", MALFORMED),
        ("ReSent-B".into(), "cC:x\r\n\r\n", MALFORMED),
        ("Subject: x\r".into(), ".\r\n", MALFORMED),
        ("Subject: x\r\n\r".into(), "\n\0", MALFORMED),
        ("Subject: x\r\n\r\n".into(), "\n", MALFORMED),
        (
            format!("Subject: x\r\n\r\n{}", "x".repeat(998)),
            "x",
            MALFORMED,
        ),
        ("X: value\r\n".repeat(6553), "X: long\r\n\r\n", LIMIT),
    ] {
        let id = open(&state);
        state.write(id, true, &STANDARD.encode(first)).unwrap();
        assert_eq!(
            state.write(id, true, &STANDARD.encode(last)).unwrap_err(),
            expected
        );
        assert!(state.take(id, true).is_err());
    }
    for raw in ["", "Subject: x\r\n", "Subject: x\r\n\r\nx\r"] {
        let id = open(&state);
        state.write(id, true, &STANDARD.encode(raw)).unwrap();
        assert_eq!(
            state
                .take(id, true)
                .unwrap()
                .finish(None, async |_| panic!("unexpected credential lookup"))
                .await
                .unwrap_err(),
            MALFORMED
        );
    }
}

#[tokio::test(start_paused = true)]
async fn staging_survives_an_upstream_read_that_owns_the_invocation_gate() {
    let state = State::default();
    let id = open(&state);
    let read = state.source.begin();
    tokio::task::yield_now().await;
    tokio::time::advance(smtp::IDLE * 2).await;
    tokio::task::yield_now().await;
    drop(read);
    state.write(id, true, "YQ==").unwrap();
    assert!(state.take(id, true).is_ok());
}

#[tokio::test(start_paused = true)]
async fn staging_expires_only_after_nonempty_writes_stop() {
    let state = State::default();
    let id = open(&state);
    for byte in b"Subject: hi\r\n\r\n" {
        tokio::task::yield_now().await;
        tokio::time::advance(smtp::IDLE / 2).await;
        state.write(id, true, &STANDARD.encode([*byte])).unwrap();
    }
    tokio::task::yield_now().await;
    tokio::time::advance(smtp::IDLE / 2).await;
    state.write(id, true, "").unwrap();
    tokio::time::advance(smtp::IDLE / 2 + std::time::Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    assert!(state.take(id, true).is_err());
}

#[tokio::test(start_paused = true)]
async fn stream_slots_expire_on_inactivity_and_release_on_abort_stop_or_drop() {
    let state = State::default();
    let active = open(&state);
    let expired = open(&state);
    let aborted = open(&state);
    let other = open(&state);
    assert_eq!(state.open(settings(), true).unwrap_err(), LIMIT);
    drop(state.take(aborted, true).unwrap());
    assert!(state.take(aborted, true).is_err());
    let _replacement = open(&state);
    tokio::task::yield_now().await;
    tokio::time::advance(smtp::IDLE / 2).await;
    state
        .write(active, true, &STANDARD.encode("Subject: x\r"))
        .unwrap();
    tokio::task::yield_now().await;
    tokio::time::advance(smtp::IDLE / 2 + std::time::Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    assert!(state.take(expired, true).is_err());
    assert!(state.take(other, true).is_err());
    state
        .write(active, true, &STANDARD.encode("\n\r\n"))
        .unwrap();
    state.stop();
    assert!(state.take(active, true).is_err());
    assert!(state.open(settings(), true).is_err());
    let state = State::default();
    let slots = state.slots.clone();
    open(&state);
    drop(state);
    assert_eq!(slots.available_permits(), 4);
}

#[test]
fn drafts_preserve_bcc_thread_headers_dates_and_inline_content_without_making_bcc_sendable() {
    let mut input = draft();
    input["to"] = json!([]);
    input["cc"] = json!([]);
    let recipientless = headers(input.clone()).unwrap();
    assert!(!recipientless.contains("\r\nTo:"));
    input["bcc"] = json!([{"address":"private@example.test"}]);
    input["messageId"] = json!("draft@example.test");
    input["inReplyTo"] = json!(["parent@example.test"]);
    input["references"] = json!(["root@example.test", "parent@example.test"]);
    input["dateUnixSeconds"] = json!(1700000000);
    input["headers"] = json!([{"name":"X-Label","value":"one"},{"name":"X-Label","value":"two"}]);
    let mut raw = headers(input.clone()).unwrap();
    raw.push_str(concat!(
        "Content-Type: multipart/related; boundary=m\r\n\r\n",
        "--m\r\nContent-Type: text/html\r\n\r\n<img src=cid:logo@example.test>\r\n",
        "--m\r\nContent-Type: image/png\r\nContent-Disposition: inline; filename=logo.png\r\n",
        "Content-ID: <logo@example.test>\r\nContent-Transfer-Encoding: base64\r\n\r\nAP8=\r\n--m--\r\n"
    ));
    let parsed = mime::parse(raw.as_bytes()).unwrap();
    for key in [
        "bcc",
        "messageId",
        "inReplyTo",
        "references",
        "dateUnixSeconds",
    ] {
        assert_eq!(parsed[key], input[key], "{key}");
    }
    assert_eq!(parsed["attachments"][0]["contentId"], "logo@example.test");
    assert_eq!(parsed["attachments"][0]["disposition"], "inline");
    let values: Vec<_> = parsed["headers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|h| h["name"] == "x-label")
        .map(|h| h["value"].as_str().unwrap())
        .collect();
    assert_eq!(values, ["one", "two"]);
    assert_eq!(mime::validate(raw.as_bytes(), true).unwrap_err(), MALFORMED);
}

#[test]
fn draft_metadata_cannot_inject_or_shadow_structural_headers() {
    for name in [
        "Bcc",
        "Resent-BCC",
        "From",
        "X-Key:",
        "Content-Type",
        "Message-Id",
        "Subject",
        "Date",
    ] {
        let mut input = draft();
        input["headers"] = json!([{"name":name,"value":"example"}]);
        assert_eq!(headers(input).unwrap_err(), INVALID);
    }
    for (name, value) in [
        ("messageId", json!("a@b>\r\nBcc: other")),
        ("references", json!(["id with spaces@example.test"])),
        ("dateUnixSeconds", json!(253402300800_u64)),
        (
            "headers",
            json!([{"name":"X-Tag","value":"x\r\nBcc: hidden"}]),
        ),
    ] {
        let mut input = draft();
        input[name] = value;
        assert_eq!(headers(input).unwrap_err(), INVALID);
    }
}

fn session(state: &State, status: u16) -> Uuid {
    let session = Session::fixture(
        status,
        r#"{"capabilities":["DSN","SIZE 4096"],"recipientCodes":[250,550],"commandLines":["ok"]}"#,
    )
    .unwrap();
    let permit = state.connections.clone().try_acquire_owned().unwrap();
    let reply = state.register(session, permit).unwrap();
    assert_eq!(reply["capabilities"], json!(["DSN", "SIZE 4096"]));
    serde_json::from_value(reply["id"].clone()).unwrap()
}

async fn send_fixture(state: &State, id: Uuid, allow_partial: bool) -> Result<Value, String> {
    let envelope=serde_json::from_value(json!({"from":null,"to":["a@example.test","b@example.test"],"allowPartial":allow_partial,"returnContent":"HDRS"})).unwrap();
    let stream =
        serde_json::from_value(state.stage(smtp::Target::Session(id, envelope), true)?).unwrap();
    state.write(stream, true, &STANDARD.encode("Subject: demo\r\n\r\nbody"))?;
    let spool = state.take(stream, true)?;
    let result = state
        .run(id, true, async move |peer| spool.send(peer).await)
        .await;
    assert!(state.take(stream, true).is_err());
    result
}

#[tokio::test]
async fn smtp_checks_distinguish_partial_acceptance_and_consume_uncertain_transactions_once() {
    let state = State::default();
    let id = session(&state, 250);
    assert!(state.touch(id, false).is_err());
    let refused = send_fixture(&state, id, false).await.unwrap();
    assert_eq!(
        refused,
        json!({"accepted":false,"recipients":[{"address":"a@example.test","code":250},{"address":"b@example.test","code":550}]})
    );
    let accepted = send_fixture(&state, id, true).await.unwrap();
    assert_eq!(accepted["accepted"], true);
    let id = session(&state, 354);
    assert_eq!(
        send_fixture(&state, id, true).await.unwrap_err(),
        "native.plugins.smtpUncertain"
    );
    assert!(state.touch(id, true).is_err());
    assert_eq!(state.close(id, true).await.unwrap(), Value::Null);
    assert_eq!(state.close(id, true).await.unwrap(), Value::Null);
    state.stop();
    assert_eq!(state.connections.available_permits(), SLOTS);
}

#[tokio::test(start_paused = true)]
async fn managed_smtp_uses_the_lease_idle_period_between_submissions() {
    let protocols = super::super::Protocols::managed(smtp::IDLE * 2);
    let state = &protocols.outbox;
    let id = session(state, 250);
    tokio::task::yield_now().await;
    tokio::time::advance(smtp::IDLE).await;
    tokio::task::yield_now().await;
    assert_eq!(
        send_fixture(state, id, true).await.unwrap()["accepted"],
        true
    );
    tokio::task::yield_now().await;
    tokio::time::advance(smtp::IDLE * 2).await;
    tokio::task::yield_now().await;
    assert!(state.touch(id, true).is_err());
}

#[tokio::test(start_paused = true)]
async fn cancelled_commands_and_idle_sessions_drop_the_authenticated_connection() {
    let state = State::default();
    let active = session(&state, 250);
    let idle = session(&state, 250);
    let pending = state.run(active, true, async |_| std::future::pending().await);
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(1), pending)
            .await
            .is_err()
    );
    assert!(state.touch(active, true).is_err());
    state.touch(idle, true).unwrap();
    tokio::task::yield_now().await;
    tokio::time::advance(smtp::IDLE * 2).await;
    tokio::task::yield_now().await;
    assert!(state.touch(idle, true).is_err());
    assert_eq!(state.connections.available_permits(), SLOTS);
}
