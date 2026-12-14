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
