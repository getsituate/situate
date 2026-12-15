use super::*;
use crate::plugin_checks::HttpFixture;

fn owner(generation: &Generation) -> Invocation {
    Invocation {
        connections: generation.connections.clone(),
        ..invocation()
    }
}

fn open(owner: &Invocation) -> String {
    owner
        .connection_control(json!({"action":"open","account":"one","idleTimeoutMs":1000}))
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

fn park(owner: &Invocation, id: &str) {
    owner
        .connection_control(json!({"action":"ready","id":id}))
        .unwrap();
    let mut state = owner.state.lock().unwrap();
    state.complete(Terminal::Result(Value::Null)).unwrap();
    owner.stop_transports(&mut state);
}

fn resume(owner: &Invocation, id: &str) -> Result<Value, String> {
    owner.connection_control(json!({"action":"resume","id":id,"account":"one"}))
}

#[tokio::test]
async fn only_the_opted_in_socket_keeps_its_position_across_invocations() {
    let generation = generation();
    let first = owner(&generation);
    let id = open(&first);
    let transport = first.connection(&id).unwrap();
    let responses = HashMap::from([(
        "TCP test.invalid:1234".into(),
        HttpFixture {
            status: 200,
            body: r#"[{"read":"YWI="}]"#.into(),
        },
    )]);
    let connect = || {
        serde_json::from_value(json!({
            "operation":"socketConnect","host":"test.invalid","port":1234,"tls":false
        }))
        .unwrap()
    };
    let read = |result: &Value| {
        serde_json::from_value(json!({
            "operation":"socketRead","socketId":result["socketId"],"maxBytes":1
        }))
        .unwrap()
    };
    let ordinary = first
        .network
        .execute(connect(), Some(&responses), &first.cancel)
        .await
        .unwrap();
    let managed = transport
        .network
        .execute(connect(), Some(&responses), &first.cancel)
        .await
        .unwrap();
    assert_eq!(
        transport
            .network
            .execute(read(&managed), Some(&responses), &first.cancel)
            .await
            .unwrap()["dataBase64"],
        "YQ=="
    );
    first.connection_done(&id, true);
    park(&first, &id);
    assert!(
        first
            .network
            .execute(read(&ordinary), Some(&responses), &first.cancel)
            .await
            .is_err()
    );
    assert!(first.connection(&id).is_err());
    let second = owner(&generation);
    resume(&second, &id).unwrap();
    let resumed = second.connection(&id).unwrap();
    assert_eq!(
        resumed
            .network
            .execute(read(&managed), Some(&responses), &second.cancel)
            .await
            .unwrap()["dataBase64"],
        "Yg=="
    );
    second.connection_done(&id, true);
    second
        .connection_control(json!({"action":"release","id":id,"account":"one"}))
        .unwrap();
    assert!(
        resumed
            .network
            .execute(connect(), Some(&responses), &second.cancel)
            .await
            .is_err()
    );
    assert!(resume(&owner(&generation), &id).is_err());
}

#[tokio::test]
async fn checkout_requires_the_same_generation_account_caller_and_mode_and_excludes_overlap() {
    let live = generation();
    let first = owner(&live);
    let id = open(&first);
    let second = owner(&live);
    assert!(resume(&second, &id).is_err());
    assert!(second.connection(&id).is_err());
    assert!(
        second
            .connection_control(json!({"action":"release","account":"one","id":id}))
            .is_err()
    );
    park(&first, &id);
    let mut check = generation();
    check.test_id = Some("check".into());
    assert!(resume(&owner(&check), &id).is_err());
    assert!(resume(&owner(&generation()), &id).is_err());
    let mut foreign = owner(&live);
    foreign.origin = InvocationOrigin::Scheduled;
    assert!(resume(&foreign, &id).is_err());
    foreign.origin = InvocationOrigin::Background;
    foreign.caller = Some(("other".into(), "install".into()));
    assert!(resume(&foreign, &id).is_err());
    assert!(
        second
            .connection_control(json!({"action":"resume","id":id,"account":"two"}))
            .is_err()
    );
    resume(&second, &id).unwrap();
    assert!(resume(&owner(&live), &id).is_err());
}

#[tokio::test(start_paused = true)]
async fn setup_and_idle_expire_without_a_new_request_but_not_during_active_reads() {
    let generation = generation();
    let first = owner(&generation);
    let id = open(&first);
    let setup = first.connection(&id).unwrap();
    tokio::time::advance(Duration::from_secs(61)).await;
    tokio::task::yield_now().await;
    assert!(setup.expired());
    assert!(first.connection(&id).is_err());
    let id = open(&first);
    park(&first, &id);
    let next = owner(&generation);
    resume(&next, &id).unwrap();
    let active = next.connection(&id).unwrap();
    tokio::time::advance(Duration::from_secs(2)).await;
    next.connection_done(&id, true);
    assert!(next.connection(&id).is_ok());
    next.connection_done(&id, true);
    tokio::time::advance(Duration::from_secs(2)).await;
    tokio::task::yield_now().await;
    assert!(next.connection(&id).is_err());
    assert_eq!(
        active
            .network
            .execute(
                network::Request::Close {
                    socket_id: "missing".into()
                },
                Some(&HashMap::new()),
                &next.cancel
            )
            .await
            .unwrap_err(),
        CANCELLED
    );
}

#[tokio::test]
async fn rejected_pop3_read_preserves_the_lease_but_transport_failure_retires_it() {
    let owner = owner(&generation());
    let id = open(&owner);
    owner.connection(&id).unwrap();
    owner.connection_done(
        &id,
        connections::reusable(&Err("native.plugins.pop3Rejected".into())),
    );
    assert!(owner.connection(&id).is_ok());
    owner.connection_done(
        &id,
        connections::reusable(&Err("native.plugins.pop3Failed".into())),
    );
    let error = owner.connection(&id).err().unwrap();
    for (protocol, action, safe) in [
        ("outbox", "close", true),
        ("imap", "close", true),
        ("pop3", "disconnect", true),
        ("pop3", "quit", false),
        ("outbox", "finishSendStream", false),
        ("imap", "command", false),
    ] {
        let request =
            json!({"operation":"protocol","protocol":protocol,"request":{"action":action}});
        assert_eq!(connections::already_closed(&request, &error), safe);
    }
}

#[tokio::test]
async fn release_can_stop_an_owned_read_before_the_gate_without_crossing_accounts() {
    let generation = generation();
    let first = owner(&generation);
    let id = open(&first);
    park(&first, &id);
    let next = owner(&generation);
    resume(&next, &id).unwrap();
    let request = |account: &str| json!({"operation":"connection","request":{"action":"release","id":id,"account":account}});
    next.admit_host("1", &request("other")).unwrap();
    let _read = next.connection(&id).unwrap();
    next.admit_host("2", &request("one")).unwrap();
    assert!(next.connection(&id).is_err());
    next.connection_control(request("one")["request"].clone())
        .unwrap();
}

#[tokio::test]
async fn cancellation_failure_pending_work_and_revocation_discard_leases() {
    for cause in [
        "cancel",
        "failure",
        "pending",
        "revoke",
        "unknown",
        "toolError",
    ] {
        let generation = generation();
        let first = owner(&generation);
        let id = open(&first);
        park(&first, &id);
        if cause == "revoke" {
            generation.revoke();
        } else {
            let next = owner(&generation);
            resume(&next, &id).unwrap();
            if cause == "failure" {
                next.connection(&id).unwrap();
                next.connection_done(&id, false);
            }
            let mut state = next.state.lock().unwrap();
            if cause == "cancel" {
                next.cancel.cancel();
            }
            if cause == "pending" {
                state.pending = 1;
            }
            if cause == "unknown" {
                state.observe(observation(
                    "1",
                    &json!({"operation":"socketWrite","connectionId":id}),
                    &Err(CANCELLED.into()),
                ));
                assert_eq!(state.observations[0]["uncertain"], true);
            }
            state
                .complete(Terminal::Result(json!({"isError": cause == "toolError"})))
                .unwrap();
            next.stop_transports(&mut state);
        }
        assert!(resume(&owner(&generation), &id).is_err(), "{cause}");
    }
}
