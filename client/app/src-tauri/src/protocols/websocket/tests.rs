use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};
use tokio_tungstenite::{
    accept_async,
    tungstenite::protocol::frame::{
        Frame,
        coding::{Data, OpCode},
    },
};

const URL: &str = "wss://example.test/events";
fn open(url: &str) -> Value {
    json!({"action":"open","input":{"url":url}})
}
fn send(message: Value) -> Value {
    json!({"action":"send","input":{"socketId":1,"message":message}})
}
fn receive() -> Value {
    json!({"action":"receive","input":{"socketId":1}})
}
fn close() -> Value {
    json!({"action":"close","input":{"socketId":1}})
}

struct Check {
    state: State,
    responses: Responses,
}
impl Check {
    fn new(steps: Value) -> Self {
        let fixture = HttpFixture {
            status: 101,
            body: steps.to_string(),
        };
        Self {
            state: State::default(),
            responses: HashMap::from([(URL.into(), fixture)]),
        }
    }
    async fn run(&self, request: Value) -> Outcome<Value> {
        self.state
            .run(request, Some(&self.responses), &CancellationToken::new())
            .await
    }
}

#[tokio::test]
async fn checks_match_order_bytes_and_url_without_live_fallback() {
    let mut check = Check::new(json!([
        {"send":{"text":"hi"}}, {"receive":{"dataBase64":"AP8="}},
        {"send":{"dataBase64":"AA=="}}, {"receive":{"text":""}}
    ]));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    assert_eq!(
        check
            .run(open(&format!("ws://{}", listener.local_addr().unwrap())))
            .await,
        Err(BLOCKED)
    );
    assert!(futures_util::poll!(Box::pin(listener.accept())).is_pending());
    assert_eq!(check.run(open(URL)).await.unwrap(), 2);
    let run = |mut request: Value| {
        request["input"]["socketId"] = json!(2);
        check.run(request)
    };
    run(send(json!({"text":"hi"}))).await.unwrap();
    assert_eq!(run(receive()).await.unwrap(), json!({"dataBase64":"AP8="}));
    run(send(json!({"dataBase64":"AA=="}))).await.unwrap();
    assert_eq!(run(receive()).await.unwrap(), json!({"text":""}));
    assert_eq!(run(receive()).await.unwrap(), Value::Null);
    run(close()).await.unwrap();
    check.responses.get_mut(URL).unwrap().status = 302;
    assert_eq!(check.run(open(URL)).await, Err(FAILED));
}

#[tokio::test]
async fn check_mismatch_fails_and_stale_close_does_not_close_a_new_socket() {
    let check = Check::new(json!([{"send":{"text":"expected"}}]));
    check.run(open(URL)).await.unwrap();
    assert_eq!(
        check.run(send(json!({"text":"different"}))).await,
        Err(BLOCKED)
    );
    assert_eq!(check.run(open(URL)).await.unwrap(), 2);
    check.run(close()).await.unwrap();
    assert_eq!(
        check
            .run(json!({"action":"close","input":{"socketId":2}}))
            .await,
        Err(BLOCKED)
    );
}

#[tokio::test]
async fn rejects_unsafe_urls_unknown_fields_and_oversized_messages() {
    for url in [
        "ws://example.test",
        "wss://user:pass@example.test",
        "https://example.test",
        "wss://example.test/#hidden",
        "ws://127.0.0.1.example.test",
        "ws://localhost",
    ] {
        assert_eq!(Check::new(json!([])).run(open(url)).await, Err(INVALID));
    }
    let check = Check::new(json!([]));
    for request in [
        json!({"action":"open","input":{"url":URL,"headers":{}}}),
        json!({"action":"receive","input":[1]}),
        json!({"action":"close","input":{"socketId":1},"extra":true}),
        send(json!({"text":"a","dataBase64":"AA=="})),
        send(json!({"dataBase64":"not-base64"})),
    ] {
        assert_eq!(check.run(request).await, Err(INVALID));
    }
    check.run(open(URL)).await.unwrap();
    assert_eq!(
        check.run(send(json!({"text":"é".repeat(32769)}))).await,
        Err(LIMIT)
    );
    assert_eq!(
        check
            .run(send(json!({"dataBase64":STANDARD.encode(vec![0;65537])})))
            .await,
        Err(LIMIT)
    );
}

#[tokio::test]
async fn each_handle_has_its_own_script_and_no_message_quota() {
    let mut steps = vec![];
    for i in 0..150 {
        steps.push(json!({"send":{"text":i.to_string()}}));
        steps.push(json!({"receive":{"text":i.to_string()}}));
    }
    let check = Check::new(json!(steps));
    for id in 1..=2 {
        assert_eq!(check.run(open(URL)).await.unwrap(), id);
    }
    for i in 0..150 {
        let message = json!({"text": i.to_string()});
        for id in 1..=2 {
            let mut request = send(message.clone());
            request["input"]["socketId"] = json!(id);
            check.run(request).await.unwrap();
            let mut request = receive();
            request["input"]["socketId"] = json!(id);
            assert_eq!(check.run(request).await.unwrap(), message);
        }
    }
    check.run(close()).await.unwrap();
    assert_eq!(
        check
            .run(json!({"action":"receive","input":{"socketId":2}}))
            .await
            .unwrap(),
        Value::Null
    );
}

#[tokio::test]
async fn only_live_sockets_count_towards_capacity() {
    let check = Check::new(json!([]));
    for _ in 0..20 {
        assert_eq!(check.run(open("wss://missing.test")).await, Err(BLOCKED));
    }
    for _ in 0..8 {
        check.run(open(URL)).await.unwrap();
    }
    assert_eq!(check.run(open(URL)).await, Err(LIMIT));
    for id in 21..=170 {
        check
            .run(json!({"action":"close","input":{"socketId":id}}))
            .await
            .unwrap();
        assert_eq!(check.run(open(URL)).await.unwrap(), id + 8);
    }
}

fn configured(url: &str, limit: usize) -> Value {
    json!({"action":"open","input":{"url":url,"maxMessageBytes":limit}})
}

#[tokio::test]
async fn checks_enforce_each_sockets_message_size() {
    let check = Check::new(json!([{"receive":{"text":"é"}}]));
    for limit in [0, 1048577] {
        assert_eq!(check.run(configured(URL, limit)).await, Err(LIMIT));
    }
    check.run(configured(URL, 1)).await.unwrap();
    check.run(open(URL)).await.unwrap();
    assert_eq!(check.run(receive()).await, Err(LIMIT));
    assert_eq!(check.run(receive()).await, Err(FAILED));
    assert_eq!(
        check
            .run(json!({"action":"receive","input":{"socketId":2}}))
            .await
            .unwrap(),
        json!({"text":"é"})
    );
}

impl State {
    async fn live(&self, request: Value) -> Outcome<Value> {
        self.run(request, None, &CancellationToken::new()).await
    }
}

async fn pair() -> (State, WebSocketStream<TcpStream>) {
    pair_with(open).await
}

async fn pair_with(request: impl FnOnce(&str) -> Value) -> (State, WebSocketStream<TcpStream>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let state = State::default();
    let url = format!("ws://{}/events?room=1", listener.local_addr().unwrap());
    let (id, peer) = timeout(WAIT, async {
        tokio::join!(state.live(request(&url)), async {
            accept_async(listener.accept().await.unwrap().0)
                .await
                .unwrap()
        })
    })
    .await
    .unwrap();
    assert_eq!(id.unwrap(), 1);
    (state, peer)
}

#[tokio::test]
async fn loopback_supports_one_mib_in_both_directions() {
    let (state, mut peer) = pair_with(|url| configured(url, 1048576)).await;
    let bytes = vec![255; 1048576];
    let payload = json!({"dataBase64": STANDARD.encode(&bytes)});
    let (sent, received) = tokio::join!(
        state.live(send(payload.clone())),
        timeout(WAIT, peer.next())
    );
    sent.unwrap();
    assert_eq!(
        received.unwrap().unwrap().unwrap(),
        Message::binary(bytes.clone())
    );
    let (result, sent) = tokio::join!(
        state.live(receive()),
        timeout(WAIT, peer.send(Message::binary(bytes)))
    );
    sent.unwrap().unwrap();
    assert_eq!(result.unwrap(), payload);
}

#[tokio::test]
async fn large_escaped_text_remains_a_text_frame() {
    let (state, mut peer) = pair_with(|url| configured(url, MAX_BYTES)).await;
    let text = "\0".repeat(MAX_BYTES);
    let payload = json!({"textBase64":STANDARD.encode(&text)});
    let (sent, received) = tokio::join!(
        state.live(send(payload.clone())),
        timeout(WAIT, peer.next())
    );
    sent.unwrap();
    let frame = received.unwrap().unwrap().unwrap();
    assert_eq!(frame, Message::text(text));
    let (result, sent) = tokio::join!(state.live(receive()), timeout(WAIT, peer.send(frame)));
    sent.unwrap().unwrap();
    assert_eq!(result.unwrap(), payload);
}

#[tokio::test]
async fn loopback_exchanges_text_binary_ping_and_peer_close() {
    let (state, mut peer) = pair().await;
    state.live(send(json!({"text":"hello"}))).await.unwrap();
    assert_eq!(
        timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap(),
        Message::text("hello")
    );
    state
        .live(send(json!({"dataBase64":"AP8="})))
        .await
        .unwrap();
    assert_eq!(
        timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap(),
        Message::binary(vec![0, 255])
    );
    peer.send(Message::Ping(vec![42].into())).await.unwrap();
    peer.send(Message::binary(vec![255])).await.unwrap();
    assert_eq!(
        state.live(receive()).await.unwrap(),
        json!({"dataBase64":"/w=="})
    );
    assert_eq!(
        timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap(),
        Message::Pong(vec![42].into())
    );
    peer.send(Message::text("ok")).await.unwrap();
    assert_eq!(state.live(receive()).await.unwrap(), json!({"text":"ok"}));
    peer.close(None).await.unwrap();
    assert_eq!(state.live(receive()).await.unwrap(), Value::Null);
    assert_eq!(
        timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap(),
        Message::Close(None)
    );
    assert_eq!(state.live(receive()).await, Err(FAILED));
}

#[tokio::test]
async fn local_close_sends_once_without_waiting_for_a_reply() {
    let (state, mut peer) = pair().await;
    state.live(close()).await.unwrap();
    state.live(close()).await.unwrap();
    assert_eq!(
        timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap(),
        Message::Close(None)
    );
}

#[tokio::test]
async fn rejects_oversized_frames_fragmented_messages_and_control_floods() {
    for frames in [
        vec![Message::binary(vec![1; 65537])],
        vec![
            Message::Frame(Frame::message(
                vec![1; 32768],
                OpCode::Data(Data::Binary),
                false,
            )),
            Message::Frame(Frame::message(
                vec![1; 32769],
                OpCode::Data(Data::Continue),
                true,
            )),
        ],
        vec![Message::Pong(Default::default()); CONTROLS + 1],
    ] {
        let (state, mut peer) = pair().await;
        let (result, _) = timeout(WAIT, async {
            tokio::join!(state.live(receive()), async {
                for frame in frames {
                    peer.send(frame).await?;
                }
                Ok::<_, Error>(())
            })
        })
        .await
        .unwrap();
        assert_eq!(result, Err(LIMIT));
        assert_eq!(state.live(receive()).await, Err(FAILED));
    }
}

#[tokio::test]
async fn cancellation_and_stop_interrupt_pending_reads_and_release_transport() {
    for stop in [true, false] {
        let (state, mut peer) = pair().await;
        let cancel = CancellationToken::new();
        let mut pending = Box::pin(state.run(receive(), None, &cancel));
        assert!(futures_util::poll!(&mut pending).is_pending());
        if stop {
            state.stop();
        } else {
            cancel.cancel();
        }
        assert_eq!(pending.await, Err(CANCELLED));
        assert_eq!(
            timeout(WAIT, peer.get_mut().read(&mut [0]))
                .await
                .unwrap()
                .unwrap(),
            0
        );
        assert_eq!(
            state.live(receive()).await,
            Err(if stop { CANCELLED } else { FAILED })
        );
    }
}

#[tokio::test]
async fn fragments_renew_the_message_deadline() {
    let (state, mut peer) = pair().await;
    let (result, ()) = tokio::join!(state.live(receive()), async {
        for index in 0..4 {
            tokio::time::pause();
            tokio::time::advance(WAIT / 2).await;
            tokio::time::resume();
            let kind = if index == 0 {
                Data::Text
            } else {
                Data::Continue
            };
            peer.send(Message::Frame(Frame::message(
                vec![b'x'],
                OpCode::Data(kind),
                index == 3,
            )))
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    assert_eq!(result.unwrap(), json!({"text":"xxxx"}));
}

#[tokio::test]
async fn timeout_drops_socket_and_stop_releases_idle_socket() {
    let (state, mut peer) = pair().await;
    tokio::time::pause();
    let mut pending = Box::pin(state.live(receive()));
    assert!(futures_util::poll!(&mut pending).is_pending());
    tokio::time::advance(WAIT).await;
    assert_eq!(pending.await, Err(FAILED));
    tokio::time::resume();
    assert_eq!(
        timeout(WAIT, peer.get_mut().read(&mut [0]))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    let (state, mut peer) = pair().await;
    state.stop();
    assert_eq!(
        timeout(WAIT, peer.get_mut().read(&mut [0]))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn stopping_during_upgrade_interrupts_the_handshake() {
    let state = State::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let server = async {
        let (mut peer, _) = listener.accept().await.unwrap();
        let mut bytes = [0; 1024];
        assert!(peer.read(&mut bytes).await.unwrap() > 0);
        state.stop();
        while peer.read(&mut bytes).await.unwrap() != 0 {}
    };
    let (result, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(state.live(open(&url)), server)
    })
    .await
    .unwrap();
    assert_eq!(result, Err(CANCELLED));
}

#[tokio::test]
async fn upgrade_redirects_are_not_followed_and_tls_never_falls_back_to_plaintext() {
    for (scheme, error) in [("ws", FAILED), ("wss", TLS)] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let state = State::default();
        let server = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut first = [0; 4096];
            assert!(stream.read(&mut first).await.unwrap() > 0);
            assert_eq!(first[0], if scheme == "ws" { b'G' } else { 22 });
            stream.write_all(format!("HTTP/1.1 302 Found\r\nLocation: ws://{address}/other\r\nContent-Length: 0\r\n\r\n").as_bytes()).await.unwrap();
        };
        let (result, ()) = timeout(Duration::from_secs(5), async {
            tokio::join!(state.live(open(&format!("{scheme}://{address}"))), server)
        })
        .await
        .unwrap();
        assert_eq!(result, Err(error));
        assert!(futures_util::poll!(Box::pin(listener.accept())).is_pending());
    }
}
