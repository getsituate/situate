use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use tokio::io::{AsyncReadExt, DuplexStream, duplex, join};
use wire::Wire;

fn open(state: &State, io: impl wire::Transport + 'static) -> Uuid {
    let id = Uuid::new_v4();
    state
        .park(Active {
            id,
            check: true,
            session: Session::new(Wire::new(Box::new(io))),
            _permit: state.slots.clone().try_acquire_owned().unwrap(),
        })
        .unwrap();
    id
}

fn transcript(state: &State, replies: &[u8]) -> (Uuid, DuplexStream) {
    let (writer, reader) = duplex(4096);
    (
        open(state, join(std::io::Cursor::new(replies.to_vec()), writer)),
        reader,
    )
}

async fn sent(mut reader: DuplexStream) -> String {
    let mut commands = String::new();
    tokio::time::timeout(IDLE, reader.read_to_string(&mut commands))
        .await
        .unwrap()
        .unwrap();
    commands
}

async fn call(state: &State, id: Uuid, action: &str, mut input: Value) -> Result<Value> {
    input["id"] = json!(id);
    let request =
        serde_json::from_value(json!({"action":action,"input":input})).map_err(|_| FAILED)?;
    state.command(request, true, &AtomicBool::new(false)).await
}

#[tokio::test(start_paused = true)]
async fn managed_maildrop_survives_the_default_idle_period_and_expires_without_quit() {
    let protocols = super::super::Protocols::managed(IDLE * 2);
    let state = &protocols.pop3;
    let (id, reader) = transcript(state, b"+OK marked\r\n+OK waiting\r\n");
    call(state, id, "dele", json!({"message": 1}))
        .await
        .unwrap();
    tokio::time::advance(IDLE).await;
    call(state, id, "noop", json!({})).await.unwrap();
    tokio::time::advance(IDLE * 2).await;
    assert!(call(state, id, "quit", json!({})).await.is_err());
    assert_eq!(sent(reader).await, "DELE 1\r\nNOOP\r\n");
}

#[tokio::test]
async fn synthetic_post_authentication_replies_end_without_a_live_fallback() {
    let mut session = Session::fixture(b"+OK 1 5\r\n+OK\r\nabc\r\n.\r\n".to_vec());
    let id = Uuid::new_v4();
    let writing = AtomicBool::new(false);
    assert_eq!(
        session.run(Request::Stat { id }, &writing).await.unwrap(),
        json!({"count":1,"size":5})
    );
    assert_eq!(
        session
            .run(
                Request::Retr {
                    id,
                    message: NonZeroU32::MIN
                },
                &writing
            )
            .await
            .unwrap(),
        json!({"done":true,"value":"YWJjDQo="})
    );
    assert_eq!(
        session
            .run(Request::Noop { id }, &writing)
            .await
            .unwrap_err(),
        FAILED
    );
}

#[tokio::test(start_paused = true)]
async fn stalled_read_times_out_without_commit_but_stalled_quit_is_uncertain() {
    for (action, error) in [
        ("noop", "native.plugins.protocolTimeout"),
        ("quit", UNCERTAIN),
    ] {
        let state = State::default();
        let (io, _reader) = duplex(128);
        let id = open(&state, io);
        assert_eq!(
            call(&state, id, action, json!({})).await.unwrap_err(),
            error
        );
        assert!(state.take(id, true).unwrap().is_none());
    }
}

#[tokio::test]
async fn transaction_reads_single_and_multiline_results_and_commits_only_on_quit() {
    let state = State::default();
    let (id, reader) = transcript(&state, b"+OK\r\nuidl\r\nEXPIRE 30 USER\r\n.\r\n+OK 2 43 extra\r\n+OK\r\n1 20\r\n2 23\r\n.\r\n+OK 2 ab-c\r\n+OK\r\nSubject: sample\r\n\r\n.\r\n+OK\r\n+OK\r\n+OK\r\n+OK\r\n+OK\r\n");
    assert_eq!(
        call(&state, id, "capabilities", json!({})).await.unwrap(),
        json!([{"name":"UIDL","args":[]},{"name":"EXPIRE","args":["30","USER"]}])
    );
    assert_eq!(
        call(&state, id, "stat", json!({})).await.unwrap(),
        json!({"count":2,"size":43})
    );
    assert_eq!(
        call(&state, id, "list", json!({})).await.unwrap(),
        json!({"done":true,"value":[{"message":1,"size":20},{"message":2,"size":23}]})
    );
    assert_eq!(
        call(&state, id, "uidl", json!({"message":2}))
            .await
            .unwrap(),
        json!({"done":true,"value":[{"message":2,"uid":"ab-c"}]})
    );
    assert_eq!(
        call(&state, id, "top", json!({"message":1,"lines":0}))
            .await
            .unwrap()["value"],
        STANDARD.encode(b"Subject: sample\r\n\r\n")
    );
    for (action, input) in [
        ("dele", json!({"message":1})),
        ("rset", json!({})),
        ("noop", json!({})),
        ("dele", json!({"message":2})),
        ("quit", json!({})),
        ("disconnect", json!({})),
    ] {
        call(&state, id, action, input).await.unwrap();
    }
    assert!(call(&state, id, "quit", json!({})).await.is_err());
    assert_eq!(
        sent(reader).await,
        "CAPA\r\nSTAT\r\nLIST\r\nUIDL 2\r\nTOP 1 0\r\nDELE 1\r\nRSET\r\nNOOP\r\nDELE 2\r\nQUIT\r\n"
    );
}

#[tokio::test]
async fn retr_preserves_octets_and_crlf_across_pages_without_a_second_retr() {
    let state = State::default();
    let mut replies = b"+OK\r\n".to_vec();
    let first = b"0123456789abcd\r\n".repeat(16384);
    replies.extend(&first);
    replies.extend(b"..\r\n...abc\xff\r\n\r\n.\r\n+OK\r\n");
    let (id, reader) = transcript(&state, &replies);
    let page = call(&state, id, "retr", json!({"message":2}))
        .await
        .unwrap();
    assert_eq!(page["done"], false);
    assert_eq!(page["value"], STANDARD.encode(first));
    let last = call(&state, id, "next", json!({})).await.unwrap();
    assert_eq!(last["done"], true);
    assert_eq!(last["value"], STANDARD.encode(b".\r\n..abc\xff\r\n\r\n"));
    call(&state, id, "noop", json!({})).await.unwrap();
    state.stop();
    assert_eq!(sent(reader).await, "RETR 2\r\nNOOP\r\n");
}

#[tokio::test]
async fn rejection_keeps_the_session_but_malformed_data_discards_it() {
    for (action, input, reply) in [
        ("retr", json!({"message":1}), "+OK\r\npartial\r\n"),
        ("list", json!({"message":1}), "+OK 2 123\r\n"),
        ("stat", json!({}), "+OK 1 9007199254740992\r\n"),
        ("stat", json!({}), "+OK 0 0\n"),
    ] {
        let state = State::default();
        let (id, _reader) = transcript(&state, format!("-ERR unsupported\r\n{reply}").as_bytes());
        assert_eq!(
            call(&state, id, "capabilities", json!({}))
                .await
                .unwrap_err(),
            REJECTED
        );
        assert_eq!(call(&state, id, action, input).await.unwrap_err(), FAILED);
        assert!(state.take(id, true).unwrap().is_none());
    }
}

#[tokio::test]
async fn extension_preserves_status_and_unstuffs_lines_without_allowing_command_injection() {
    let state = State::default();
    let (id, reader) = transcript(&state, b"+OK result\r\n..first\r\n.\r\n");
    assert_eq!(
        call(
            &state,
            id,
            "extension",
            json!({"name":"x-info","args":["1","header"],"multiline":true})
        )
        .await
        .unwrap(),
        json!({"status":"result","lines":[".first"]})
    );
    state.stop();
    assert_eq!(sent(reader).await, "X-INFO 1 header\r\n");
    for (name, arg) in [
        ("qUiT", "1"),
        ("X", "a\r\nQUIT"),
        ("X Y", "abc"),
        ("DELE", "2"),
        ("X", "a b"),
    ] {
        let state = State::default();
        let (id, reader) = transcript(&state, b"+OK\r\n");
        assert_eq!(
            call(
                &state,
                id,
                "extension",
                json!({"name":name,"args":[arg],"multiline":false})
            )
            .await
            .unwrap_err(),
            FAILED
        );
        assert_eq!(sent(reader).await, "");
    }
}

#[tokio::test]
async fn quit_may_partially_commit_on_error_and_extensions_are_never_replayed() {
    for (action, input, reply) in [
        ("quit", json!({}), "-ERR some messages remain\r\n"),
        ("quit", json!({}), ""),
        (
            "extension",
            json!({"name":"XSET","args":[],"multiline":true}),
            "+OK\r\npartial\r\n",
        ),
    ] {
        let state = State::default();
        let (id, reader) = transcript(&state, format!("+OK\r\n{reply}").as_bytes());
        call(&state, id, "dele", json!({"message":1}))
            .await
            .unwrap();
        assert_eq!(
            call(&state, id, action, input).await.unwrap_err(),
            UNCERTAIN
        );
        call(&state, id, "disconnect", json!({})).await.unwrap();
        assert_eq!(
            sent(reader).await,
            if action == "quit" {
                "DELE 1\r\nQUIT\r\n"
            } else {
                "DELE 1\r\nXSET\r\n"
            }
        );
    }
}

#[tokio::test(start_paused = true)]
async fn expiry_disconnect_and_stop_never_commit_or_cross_check_mode() {
    for action in ["expire", "disconnect", "stop"] {
        let state = State::default();
        let (id, reader) = transcript(&state, b"+OK\r\n");
        assert!(state.take(id, false).unwrap().is_none());
        call(&state, id, "dele", json!({"message":3}))
            .await
            .unwrap();
        match action {
            "expire" => tokio::time::advance(IDLE).await,
            "disconnect" => {
                call(&state, id, "disconnect", json!({})).await.unwrap();
            }
            _ => state.stop(),
        }
        assert_eq!(sent(reader).await, "DELE 3\r\n");
        assert!(state.take(id, true).unwrap().is_none());
    }
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_pending_operation_drops_the_socket_and_distinguishes_update() {
    for quit in [false, true] {
        let state = State::default();
        let (io, reader) = duplex(128);
        let id = open(&state, io);
        let writing = AtomicBool::new(false);
        let request = if quit {
            Request::Quit { id }
        } else {
            Request::Retr {
                id,
                message: NonZeroU32::MIN,
            }
        };
        tokio::select! {
            biased;
            _ = state.command(request,true,&writing) => panic!("completed without a reply"),
            _ = std::future::ready(()) => (),
        }
        assert_eq!(writing.into_inner(), quit);
        assert_eq!(
            sent(reader).await,
            if quit { "QUIT\r\n" } else { "RETR 1\r\n" }
        );
        assert_eq!(state.slots.available_permits(), 2);
    }
}

#[tokio::test]
async fn stls_requires_a_positive_reply_and_no_buffered_plaintext() {
    for (reply, ok) in [
        ("+OK ready\r\n", true),
        ("-ERR unavailable\r\n", false),
        ("+OK ready\r\n+OK plaintext\r\n", false),
    ] {
        let mut bytes = Vec::new();
        let input = format!("+OK greeting\r\n{reply}");
        let wire = Wire::new(join(input.as_bytes(), &mut bytes));
        assert_eq!(wire.upgrade().await.is_ok(), ok);
        assert_eq!(bytes, b"STLS\r\n");
    }
}

#[tokio::test]
async fn legacy_password_and_sasl_authentication_do_not_downgrade_tokens() {
    for (auth, reply, expected, success) in [
        (
            "password",
            "-ERR no CAPA\r\n+OK\r\n+OK\r\n",
            "USER test\r\nPASS sample\r\n".to_string(),
            true,
        ),
        (
            "password",
            "+OK\r\nSASL PLAIN\r\n.\r\n+ \r\n+OK\r\n",
            format!("AUTH PLAIN\r\n{}\r\n", STANDARD.encode(b"\0test\0sample")),
            true,
        ),
        (
            "oauth",
            "+OK\r\nSASL XOAUTH2\r\n.\r\n+ \r\n+OK\r\n",
            format!(
                "AUTH XOAUTH2\r\n{}\r\n",
                STANDARD.encode(b"user=test\x01auth=Bearer sample\x01\x01")
            ),
            true,
        ),
        (
            "xoauth2",
            "+OK\r\nSASL PLAIN\r\n.\r\n",
            String::new(),
            false,
        ),
    ] {
        let connection: Connection = serde_json::from_value(json!({"host":"mail.example.test","port":995,"security":"tls","username":"test","credential":"mail","auth":auth})).unwrap();
        let mut bytes = Vec::new();
        let mut wire = Wire::new(join(reply.as_bytes(), &mut bytes));
        assert_eq!(
            wire.authenticate(&connection, "sample").await.is_ok(),
            success
        );
        assert_eq!(bytes, format!("CAPA\r\n{expected}").as_bytes());
    }
}
