use super::*;
use uuid::Uuid;

const EMAIL: &str = "owner@example.test";
const HERE: Uuid = uuid::uuid!("bcb93945-1195-4efa-a1f0-38cb0a5fad93");
const OTHER: Uuid = uuid::uuid!("5f9e854a-7050-43a2-bc83-b20a5c1dee1c");

fn list() -> Action {
    Action::ListSessions {
        email: EMAIL.into(),
    }
}

fn end() -> Action {
    Action::SignOutSession {
        email: EMAIL.into(),
        caller_session_id: HERE,
        session_id: OTHER,
    }
}

fn sessions() -> Value {
    json!({"sessions":[
        {"sessionId":HERE,"current":true,"hostname":"Studio"},
        {"sessionId":OTHER,"current":false,"hostname":"Studio"}
    ]})
}

#[tokio::test]
async fn remote_sign_out_checks_both_sessions_and_never_targets_a_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let vault = TestVault(data.to_owned());
    let (client, listener) = setup(b"profile").await;
    let key = format!("{}:bearer", client.account_scope(EMAIL));
    vault.write(&key, &[3; 32]).unwrap();
    let (listed, _) = exchange(client.execute(data, &vault, list()), async {
        let request = Call::receive(&listener, "sessions").await;
        assert_eq!(request.body, Value::Null);
        assert_eq!(
            request.authorization,
            Some(format!("Bearer {}", "03".repeat(32)))
        );
        request.json(sessions()).await;
    })
    .await;
    let mut expected = sessions();
    expected["kind"] = json!("sessions");
    assert_eq!(serde_json::to_value(listed.unwrap()).unwrap(), expected);

    let mut changed = sessions();
    changed["sessions"][0]["sessionId"] = json!(Uuid::new_v4());
    let (result, _) = exchange(client.execute(data, &vault, end()), async {
        Call::receive(&listener, "sessions")
            .await
            .json(changed)
            .await;
    })
    .await;
    assert_eq!(result, Err(Reason::Conflict.into()));
    let mut absent = sessions();
    absent["sessions"].as_array_mut().unwrap().pop();
    let (result, _) = exchange(client.execute(data, &vault, end()), async {
        Call::receive(&listener, "sessions")
            .await
            .json(absent)
            .await;
    })
    .await;
    assert_eq!(result, Ok(Reply::SessionChanged));
    for (status, expected) in [
        ("409 Conflict", Reply::SessionChanged),
        ("204 No Content", Reply::SessionEnded),
    ] {
        let (result, _) = exchange(client.execute(data, &vault, end()), async {
            Call::receive(&listener, "sessions")
                .await
                .json(sessions())
                .await;
            let request = Call::receive(&listener, "sign-out-session").await;
            assert_eq!(
                request.authorization,
                Some(format!("Bearer {}", "03".repeat(32)))
            );
            assert_eq!(request.body, json!({"sessionId":OTHER}));
            request
                .send(&format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n"))
                .await;
        })
        .await;
        assert_eq!(result, Ok(expected));
        assert_eq!(vault.read(&key).unwrap(), Some([3; 32]));
    }
}

#[test]
fn the_service_must_explicitly_report_an_unknown_hostname() {
    let mut row = sessions()["sessions"][0].take();
    row["hostname"] = Value::Null;
    assert!(serde_json::from_value::<crate::sync_account::AccountSession>(row.clone()).is_ok());
    row.as_object_mut().unwrap().remove("hostname");
    assert!(serde_json::from_value::<crate::sync_account::AccountSession>(row).is_err());
}

#[tokio::test]
async fn invalid_session_lists_and_denials_do_not_retire_other_sign_ins() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let vault = TestVault(data.to_owned());
    let (client, listener) = setup(b"profile").await;
    let key = format!("{}:bearer", client.account_scope(EMAIL));
    let other = format!("{}:bearer", client.account_scope("other@example.test"));
    vault.write(&key, &[3; 32]).unwrap();
    vault.write(&other, &[6; 32]).unwrap();
    for (field, value) in [
        ("current", json!(true)),
        ("sessionId", json!(HERE)),
        ("sessionId", json!(OTHER.simple().to_string())),
        ("sessionId", json!(OTHER.to_string().to_uppercase())),
        ("sessionId", json!(Uuid::nil())),
        ("hostname", json!("bad\nname")),
    ] {
        let mut rows = sessions();
        rows["sessions"][1][field] = value;
        let (result, _) = exchange(client.execute(data, &vault, end()), async {
            Call::receive(&listener, "sessions").await.json(rows).await;
        })
        .await;
        assert_eq!(result, Err(Reason::InvalidResponse.into()));
    }
    for (status, reason, saved) in [
        ("404 Not Found", Reason::InvalidResponse, true),
        ("403 Forbidden", Reason::Rejected, true),
        ("401 Unauthorized", Reason::SessionExpired, false),
    ] {
        let (result, _) = exchange(client.execute(data, &vault, list()), async {
            Call::receive(&listener, "sessions")
                .await
                .send(&format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n"))
                .await;
        })
        .await;
        assert_eq!(result, Err(reason.into()));
        assert_eq!(vault.read(&key).unwrap().is_some(), saved);
        assert_eq!(vault.read(&other).unwrap(), Some([6; 32]));
    }
}
