use super::*;
use crate::plugin_checks::HttpFixture;
use serde_json::json;
use std::collections::HashMap;

fn compose(input: Value) -> Result<Vec<u8>, String> {
    let draft = serde_json::from_value(input).map_err(|_| INVALID)?;
    decode(mime::compose(draft)?.as_str().unwrap())
}

fn draft() -> Value {
    json!({
        "from":{"name":"Zoë", "address":"zoe@example.test"},
        "to":[{"address":"a@example.test"}], "cc":[{"address":"b@example.test"}],
        "replyTo":{"address":"desk@example.test"}, "subject":"Résumé ☀",
        "text":"Café", "html":"<b>Café</b>",
        "attachments":[{"filename":"notes.bin","contentType":"application/octet-stream","dataBase64":"AP8="}]
    })
}

#[test]
fn mixed_alternatives_preserve_encoded_headers_and_binary_content() {
    let raw = compose(draft()).unwrap();
    let eml = std::str::from_utf8(&raw).unwrap();
    assert!(eml.contains("multipart/mixed"));
    assert!(eml.contains("multipart/alternative"));
    let parsed = mime::parse(&raw).unwrap();
    let expected = draft();
    for key in ["subject", "to", "cc", "attachments"] {
        assert_eq!(parsed[key], expected[key], "{key}");
    }
    assert_eq!(parsed["from"][0], expected["from"]);
    assert_eq!(parsed["replyTo"][0], expected["replyTo"]);
    assert_eq!(parsed["text"].as_str().unwrap().trim_end(), "Café");
    assert_eq!(parsed["html"].as_str().unwrap().trim_end(), "<b>Café</b>");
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
    for path in [
        "/from/name",
        "/to/0/address",
        "/subject",
        "/attachments/0/filename",
        "/attachments/0/contentType",
    ] {
        let mut input = draft();
        *input.pointer_mut(path).unwrap() = "a@example.test\r\nBcc: other@example.test".into();
        assert_eq!(compose(input).unwrap_err(), INVALID);
    }
    assert!(mime::parse(b"not a message").is_err());
    assert!(mime::parse(b"Content-Transfer-Encoding: base64\r\n\r\n@@@").is_err());
    assert_eq!(
        decode(&STANDARD.encode(vec![0; MAX_BYTES + 1])).unwrap_err(),
        LIMIT
    );
    let mut input = draft();
    input["text"] = "x".repeat(MAX_BYTES).into();
    assert_eq!(compose(input).unwrap_err(), LIMIT);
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
        "envelope":{"from":"sender@example.test", "to":["target@example.test"]},
        "rawBase64":STANDARD.encode("Subject: hello\r\n\r\n.\r\n")})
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
        assert!(serde_json::from_value::<Request>(json!({"action":"send","input":input})).is_err());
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
    let input: smtp::Submission = serde_json::from_value(submission()).unwrap();
    let secret = || async { panic!("checks must not read secrets") };
    assert_eq!(
        input.send(Some(&HashMap::new()), secret).await.unwrap_err(),
        "native.plugins.testNetworkBlocked"
    );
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
        assert_eq!(
            input.send(Some(&responses), secret).await.err().as_deref(),
            error
        );
    }
    let mut invalid = submission();
    invalid["envelope"]["to"][0] = "target@example.test\r\nDATA".into();
    let input: smtp::Submission = serde_json::from_value(invalid).unwrap();
    assert_eq!(
        input.send(Some(&HashMap::new()), secret).await.unwrap_err(),
        INVALID
    );
}

fn settings() -> smtp::Settings {
    let mut input = submission();
    input.as_object_mut().unwrap().remove("rawBase64");
    serde_json::from_value(input).unwrap()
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
    oauth.as_object_mut().unwrap().remove("rawBase64");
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
