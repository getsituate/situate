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
    async fn run(&self, request: Value) -> Result<Value, String> {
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
        Err(BLOCKED.into())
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
    assert_eq!(check.run(open(URL)).await, Err(FAILED.into()));
}

#[tokio::test]
async fn check_mismatch_fails_and_stale_close_does_not_close_a_new_socket() {
    let check = Check::new(json!([{"send":{"text":"expected"}}]));
    check.run(open(URL)).await.unwrap();
    assert_eq!(
        check.run(send(json!({"text":"different"}))).await,
        Err(BLOCKED.into())
    );
    assert_eq!(check.run(open(URL)).await.unwrap(), 2);
    check.run(close()).await.unwrap();
    assert_eq!(
        check
            .run(json!({"action":"close","input":{"socketId":2}}))
            .await,
        Err(BLOCKED.into())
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
        assert_eq!(
            Check::new(json!([])).run(open(url)).await,
            Err(INVALID.into())
        );
    }
    let check = Check::new(json!([]));
    for request in [
        json!({"action":"open","input":{"url":URL,"unsupported":{}}}),
        json!({"action":"receive","input":[1]}),
        json!({"action":"close","input":{"socketId":1},"extra":true}),
        send(json!({"text":"a","dataBase64":"AA=="})),
        send(json!({"dataBase64":"not-base64"})),
    ] {
        assert_eq!(check.run(request).await, Err(INVALID.into()));
    }
    check.run(open(URL)).await.unwrap();
    assert_eq!(
        check.run(send(json!({"text":"é".repeat(32769)}))).await,
        Err(LIMIT.into())
    );
    assert_eq!(
        check
            .run(send(json!({"dataBase64":STANDARD.encode(vec![0;65537])})))
            .await,
        Err(LIMIT.into())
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
        assert_eq!(
            check.run(open("wss://missing.test")).await,
            Err(BLOCKED.into())
        );
    }
    for _ in 0..8 {
        check.run(open(URL)).await.unwrap();
    }
    assert_eq!(check.run(open(URL)).await, Err(LIMIT.into()));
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
        assert_eq!(check.run(configured(URL, limit)).await, Err(LIMIT.into()));
    }
    check.run(configured(URL, 1)).await.unwrap();
    check.run(open(URL)).await.unwrap();
    assert_eq!(check.run(receive()).await, Err(LIMIT.into()));
    assert_eq!(check.run(receive()).await, Err(FAILED.into()));
    assert_eq!(
        check
            .run(json!({"action":"receive","input":{"socketId":2}}))
            .await
            .unwrap(),
        json!({"text":"é"})
    );
}

impl State {
    async fn run(
        &self,
        request: Value,
        responses: Option<&Responses>,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        self.dispatch(request, responses, cancel, None).await
    }

    async fn live(&self, request: Value) -> Result<Value, String> {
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
    assert_eq!(state.live(receive()).await, Err(FAILED.into()));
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
        assert_eq!(result, Err(LIMIT.into()));
        assert_eq!(state.live(receive()).await, Err(FAILED.into()));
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
        assert_eq!(pending.await, Err(CANCELLED.into()));
        assert_eq!(
            timeout(WAIT, peer.get_mut().read(&mut [0]))
                .await
                .unwrap()
                .unwrap(),
            0
        );
        assert_eq!(
            state.live(receive()).await,
            Err(if stop { CANCELLED } else { FAILED }.into())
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
    assert_eq!(pending.await, Err(FAILED.into()));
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
    assert_eq!(result, Err(CANCELLED.into()));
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
        assert_eq!(result, Err(error.into()));
        assert!(futures_util::poll!(Box::pin(listener.accept())).is_pending());
    }
}

fn event() -> Value {
    json!({"action":"receive","input":{"socketId":1,"controls":true}})
}

#[tokio::test]
async fn rejects_unsafe_handshakes_before_network_or_credentials() {
    let check = Check::new(json!([]));
    for headers in [
        json!({"Host":"other.test"}),
        json!({"SEC-WebSocket-Protocol":"override"}),
        json!({"Sec-WebSocket-Extensions":"permessage-deflate"}),
        json!({"Connection":"close"}),
        json!({"proxy-authorization":"value"}),
        json!({"Transfer-Encoding":"chunked"}),
        json!({"X-Name":"first\r\nInjected: value"}),
        json!({"X-Key":"a","x-key":"b"}),
    ] {
        let request = json!({"action":"open","input":{"url":URL,"headers":headers}});
        assert_eq!(check.run(request).await, Err(INVALID.into()));
    }
    for protocols in [
        json!([""]),
        json!(["one,two"]),
        json!(["a", "a"]),
        json!(["with space"]),
    ] {
        let request = json!({"action":"open","input":{"url":URL,"protocols":protocols}});
        assert_eq!(check.run(request).await, Err(INVALID.into()));
    }
    for (url, headers) in [
        ("ws://127.0.0.1", json!({})),
        (URL, json!({"AUTHORIZATION":"manual"})),
        (URL, json!({"cookie":"value"})),
    ] {
        let request = json!({"action":"open","input":{"url":url,"headers":headers,"auth":{"type":"oauth","connection":"chat"}}});
        assert_eq!(check.run(request).await, Err(INVALID.into()));
    }
}

#[tokio::test]
async fn authenticated_reads_withhold_split_echoes_without_combining_safe_messages() {
    for controls in [false, true] {
        for suffix in ["ken", "ast"] {
            let check = Check::new(json!([
                {"receive":{"text":"prefix:to"}},
                {"receive":{"pingBase64":"YQ=="}},
                {"receive":{"text":suffix}}
            ]));
            check.run(open(URL)).await.unwrap();
            let socket = check.state.current.lock().unwrap().open[&1].clone();
            socket
                .reader
                .lock()
                .await
                .protect(vec![Secret::new("token".into())]);
            let call = if controls { event } else { receive };
            let first = check.run(call()).await;
            if suffix == "ken" {
                assert_eq!(first, Err("native.plugins.oauthFailed".into()));
            } else {
                assert_eq!(first.unwrap(), json!({"text":"prefix:to"}));
                if controls {
                    assert_eq!(
                        check.run(event()).await.unwrap(),
                        json!({"pingBase64":"YQ=="})
                    );
                }
                assert_eq!(check.run(call()).await.unwrap(), json!({"text":"ast"}));
            }
        }
    }
}

#[tokio::test]
async fn a_new_token_prefix_does_not_hold_a_previous_safe_message() {
    let check = Check::new(json!([
        {"receive":{"text":"first:to"}},
        {"receive":{"text":"second:to"}},
        {"awaitSend":{"text":"ack"}},
        {"receive":{"text":"ken"}}
    ]));
    check.run(open(URL)).await.unwrap();
    let socket = check.state.current.lock().unwrap().open[&1].clone();
    socket
        .reader
        .lock()
        .await
        .protect(vec![Secret::new("token".into())]);
    assert_eq!(
        check.run(event()).await.unwrap(),
        json!({"text":"first:to"})
    );
    check.run(send(json!({"text":"ack"}))).await.unwrap();
    assert_eq!(
        check.run(receive()).await,
        Err("native.plugins.oauthFailed".into())
    );
}

#[tokio::test]
async fn authenticated_socket_can_acknowledge_before_the_next_message() {
    let check = Check::new(json!([
        {"receive":{"text":"request"}},
        {"awaitSend":{"text":"ack"}},
        {"receive":{"text":"done"}}
    ]));
    check.run(open(URL)).await.unwrap();
    let socket = check.state.current.lock().unwrap().open[&1].clone();
    socket
        .reader
        .lock()
        .await
        .protect(vec![Secret::new("token".into())]);
    assert_eq!(check.run(event()).await.unwrap(), json!({"text":"request"}));
    check.run(send(json!({"text":"ack"}))).await.unwrap();
    assert_eq!(check.run(receive()).await.unwrap(), json!({"text":"done"}));
}

#[tokio::test]
async fn authenticated_socket_uses_https_origin_and_blocks_token_echoes() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let url = Url::parse("wss://chat.example.test:8443/path?q=1").unwrap();
    let resource = handshake::resource_url(&url, "chat").unwrap();
    assert_eq!(resource.as_str(), "https://chat.example.test:8443/path?q=1");
    let mut request = url.as_str().into_client_request().unwrap();
    for token in ["access-token", "refresh-token"] {
        let secrets = handshake::authorize(
            &mut request,
            super::super::oauth::HttpGrant {
                access: "access-token".into(),
                refresh: Some("refresh-token".into()),
            },
        )
        .unwrap();
        assert_eq!(request.headers()["authorization"], "Bearer access-token");
        assert!(request.headers()["authorization"].is_sensitive());
        let check = Check::new(
            json!([{"receive":{"text":"prefix:"}},{"peerClose":{"code":1000,"reason":token}}]),
        );
        check.run(open(URL)).await.unwrap();
        let socket = check.state.current.lock().unwrap().open[&1].clone();
        socket.reader.lock().await.protect(secrets);
        assert_eq!(
            check.run(receive()).await.unwrap(),
            json!({"text":"prefix:"})
        );
        assert_eq!(
            check.run(event()).await,
            Err("native.plugins.oauthFailed".into())
        );
        assert_eq!(check.run(event()).await, Err(FAILED.into()));
    }
}

#[tokio::test]
async fn negotiates_one_offered_protocol_and_sends_custom_headers() {
    use tokio_tungstenite::{
        accept_hdr_async,
        tungstenite::handshake::server::{Callback, ErrorResponse, Request, Response},
    };

    struct SelectProtocol(&'static str);

    impl Callback for SelectProtocol {
        fn on_request(
            self,
            req: &Request,
            mut response: Response,
        ) -> Result<Response, ErrorResponse> {
            assert_eq!(req.headers()["x-room"], "green");
            assert_eq!(req.headers()["sec-websocket-protocol"], "chat-v1, chat-v2");
            response
                .headers_mut()
                .insert("sec-websocket-protocol", self.0.parse().unwrap());
            Ok(response)
        }
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/chat", listener.local_addr().unwrap());
    for protocol in ["chat-v2", "not-offered"] {
        let state = State::default();
        let request = json!({"action":"open","input":{"url":url,"headers":{"X-Room":"green"},"protocols":["chat-v1","chat-v2"]}});
        let peer = async {
            let (tcp, _) = listener.accept().await.unwrap();
            accept_hdr_async(tcp, SelectProtocol(protocol))
                .await
                .unwrap()
        };
        let (opened, _peer) = timeout(WAIT, async { tokio::join!(state.live(request), peer) })
            .await
            .unwrap();
        if protocol == "chat-v2" {
            assert_eq!(opened.unwrap(), json!({"socketId":1,"protocol":"chat-v2"}));
        } else {
            assert_eq!(opened, Err(FAILED.into()));
        }
    }
}

#[tokio::test]
async fn fixture_negotiates_and_waits_for_a_write_without_reordering_steps() {
    let check = Check::new(json!([
        {"protocol":"chat"},
        {"awaitSend":{"pingBase64":"Kg=="}},
        {"receive":{"pongBase64":"Kg=="}},
        {"send":{"pongBase64":""}},
        {"close":{"code":4000,"reason":"done"}}
    ]));
    assert_eq!(
        check
            .run(json!({"action":"open","input":{"url":URL,"protocols":["chat"]}}))
            .await
            .unwrap(),
        json!({"socketId":1,"protocol":"chat"})
    );
    let mut pending = Box::pin(check.run(event()));
    assert!(futures_util::poll!(&mut pending).is_pending());
    check.run(send(json!({"pingBase64":"Kg=="}))).await.unwrap();
    assert_eq!(pending.await.unwrap(), json!({"pongBase64":"Kg=="}));
    check.run(send(json!({"pongBase64":""}))).await.unwrap();
    check
        .run(json!({"action":"close","input":{"socketId":1,"code":4000,"reason":"done"}}))
        .await
        .unwrap();
}

#[tokio::test]
async fn pending_read_allows_send_and_control_frames_but_rejects_another_reader() {
    let (state, mut peer) = pair().await;
    let mut pending = Box::pin(state.live(event()));
    assert!(futures_util::poll!(&mut pending).is_pending());
    assert_eq!(state.live(receive()).await, Err(FAILED.into()));
    state.live(send(json!({"text":"hello"}))).await.unwrap();
    state
        .live(send(json!({"pingBase64":"Kg=="})))
        .await
        .unwrap();
    assert_eq!(
        timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap(),
        Message::text("hello")
    );
    assert_eq!(
        timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap(),
        Message::Ping(vec![42].into())
    );
    peer.flush().await.unwrap();
    assert_eq!(
        timeout(WAIT, pending).await.unwrap().unwrap(),
        json!({"pongBase64":"Kg=="})
    );
    peer.send(Message::Ping(vec![1].into())).await.unwrap();
    assert_eq!(
        state.live(event()).await.unwrap(),
        json!({"pingBase64":"AQ=="})
    );
    assert_eq!(
        timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap(),
        Message::Pong(vec![1].into())
    );
    state
        .live(send(json!({"pongBase64":"Ag=="})))
        .await
        .unwrap();
    assert_eq!(
        timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap(),
        Message::Pong(vec![2].into())
    );
    peer.close(Some(CloseFrame {
        code: 4001.into(),
        reason: "bye".into(),
    }))
    .await
    .unwrap();
    assert_eq!(
        state.live(receive()).await.unwrap(),
        json!({"close":{"code":4001,"reason":"bye"}})
    );
}

#[tokio::test]
async fn outbound_traffic_does_not_extend_the_read_idle_deadline() {
    let (state, mut peer) = pair().await;
    tokio::time::pause();
    let mut pending = Box::pin(state.live(receive()));
    assert!(futures_util::poll!(&mut pending).is_pending());
    tokio::time::advance(WAIT / 2).await;
    state
        .live(send(json!({"text":"still here"})))
        .await
        .unwrap();
    tokio::time::advance(WAIT / 2).await;
    assert_eq!(
        timeout(WAIT / 4, pending).await.unwrap(),
        Err(FAILED.into())
    );
    tokio::time::resume();
    assert_eq!(
        timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap(),
        Message::text("still here")
    );
    assert_eq!(
        state.live(send(json!({"text":"again"}))).await,
        Err(FAILED.into())
    );
}

#[tokio::test]
async fn validated_close_interrupts_a_long_read_and_sends_the_reason_once() {
    let (state, mut peer) = pair().await;
    let mut pending =
        Box::pin(state.live(json!({"action":"receive","input":{"socketId":1,"timeoutMs":120000}})));
    assert!(futures_util::poll!(&mut pending).is_pending());
    tokio::time::pause();
    tokio::time::advance(WAIT * 2).await;
    assert!(futures_util::poll!(&mut pending).is_pending());
    tokio::time::resume();
    for code in [0, 1004, 1005, 1006, 1015, 2000, 5000] {
        assert_eq!(
            state
                .live(json!({"action":"close","input":{"socketId":1,"code":code}}))
                .await,
            Err(INVALID.into())
        );
    }
    assert_eq!(
        state
            .live(
                json!({"action":"close","input":{"socketId":1,"code":1000,"reason":"é".repeat(62)}})
            )
            .await,
        Err(LIMIT.into())
    );
    assert_eq!(
        state
            .live(send(json!({"pingBase64":STANDARD.encode([0;126])})))
            .await,
        Err(LIMIT.into())
    );
    state
        .live(json!({"action":"close","input":{"socketId":1,"code":1000,"reason":"end"}}))
        .await
        .unwrap();
    assert_eq!(pending.await, Err(CANCELLED.into()));
    assert_eq!(
        timeout(WAIT, peer.next()).await.unwrap().unwrap().unwrap(),
        Message::Close(Some(CloseFrame {
            code: 1000.into(),
            reason: "end".into()
        }))
    );
    state.live(close()).await.unwrap();
}

#[tokio::test]
async fn enforces_configured_waits_and_drops_abandoned_reads() {
    let check = Check::new(json!([{"awaitSend":{"text":"send"}}]));
    for options in [
        json!({"url":URL,"idleTimeoutMs":0}),
        json!({"url":URL,"connectTimeoutMs":86400001}),
    ] {
        assert_eq!(
            check.run(json!({"action":"open","input":options})).await,
            Err(LIMIT.into())
        );
    }
    let check = Check::new(json!([{"awaitSend":{"text":"send"}}]));
    check
        .run(json!({"action":"open","input":{"url":URL,"idleTimeoutMs":250}}))
        .await
        .unwrap();
    tokio::time::pause();
    let mut read = Box::pin(check.run(receive()));
    assert!(futures_util::poll!(&mut read).is_pending());
    tokio::time::advance(Duration::from_millis(250)).await;
    assert_eq!(read.await, Err(FAILED.into()));
    assert_eq!(
        check.run(send(json!({"text":"send"}))).await,
        Err(FAILED.into())
    );
    let check = Check::new(json!([{"awaitSend":{"text":"send"}}]));
    check.run(open(URL)).await.unwrap();
    let mut read = Box::pin(check.run(receive()));
    assert!(futures_util::poll!(&mut read).is_pending());
    drop(read);
    assert_eq!(
        check.run(send(json!({"text":"send"}))).await,
        Err(FAILED.into())
    );
}
