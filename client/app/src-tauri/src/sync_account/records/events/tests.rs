use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinHandle,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, crypto::aws_lc_rs, pki_types::PrivatePkcs8KeyDer},
    server::TlsStream,
};

use super::*;
use crate::sync_account::{
    Reason,
    client::{Client, Vault},
    local_http::LocalHttp,
};

pub(in crate::sync_account) struct TestVault;

impl Vault for TestVault {
    fn read(&self, _: &str) -> Result<Option<[u8; 32]>, Reason> {
        Ok(Some([0xab; 32]))
    }

    fn write(&self, _: &str, _: &[u8; 32]) -> Result<(), Reason> {
        panic!("a listener cannot replace a session")
    }

    fn remove(&self, _: &str) -> Result<(), Reason> {
        panic!("a listener cannot retire a session")
    }
}

pub(in crate::sync_account) const OK: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";

struct Stream {
    peer: TlsStream<TcpStream>,
    hints: mpsc::UnboundedReceiver<()>,
    end: JoinHandle<End>,
}

pub(in crate::sync_account) async fn server() -> (Arc<Client>, TcpListener, TlsAcceptor) {
    let key = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let server = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![key.cert.der().clone()],
            PrivatePkcs8KeyDer::from(key.key_pair.serialize_der()).into(),
        )
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http = LocalHttp::from_handoff(
        Some(&format!("https://{}", listener.local_addr().unwrap())),
        Some(&STANDARD.encode(key.cert.der())),
        Some("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"),
    )
    .unwrap();
    (
        Arc::new(Client::new(http, b"events")),
        listener,
        TlsAcceptor::from(Arc::new(server)),
    )
}

pub(in crate::sync_account) async fn accept(
    listener: &TcpListener,
    acceptor: &TlsAcceptor,
) -> TlsStream<TcpStream> {
    request(listener, acceptor, None).await
}

pub(in crate::sync_account) async fn request(
    listener: &TcpListener,
    acceptor: &TlsAcceptor,
    records: Option<&[u8]>,
) -> TlsStream<TcpStream> {
    timeout(Duration::from_secs(8), async {
        let (socket, _) = listener.accept().await.unwrap();
        let tls = acceptor.accept(socket).await.unwrap();
        let mut reader = BufReader::new(tls);
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            lines.push(line.trim_end().to_owned());
        }

        let bearer = format!("authorization: Bearer {}", "ab".repeat(32));
        assert!(lines.contains(&bearer));
        if let Some(expected) = records {
            assert_eq!(lines[0], "POST /v1/sync/records HTTP/1.1");
            let mut body = vec![0; expected.len()];
            reader.read_exact(&mut body).await.unwrap();
            assert_eq!(body, expected);
        } else {
            assert_eq!(lines[0], "GET /v1/sync/events HTTP/1.1");
            assert!(lines.iter().any(|line| line == "accept: text/event-stream"));
        }
        reader.into_inner()
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn two_workspaces_share_one_authenticated_listener_across_reconnects() {
    let (client, listener, acceptor) = server().await;
    let data = tempfile::tempdir().unwrap();
    let mut first = None;
    let mut second = None;
    for current in [&mut first, &mut second] {
        client.subscribe(data.path(), [1; 32], Arc::new(TestVault), current);
    }
    let (mut first, mut second) = (first.unwrap(), second.unwrap());
    assert!(first.live.same_channel(&second.live));
    let mut peer = accept(&listener, &acceptor).await;
    for connected in [true, false, true] {
        if connected {
            peer.write_all(OK).await.unwrap();
            peer.write_all(b"event: ready\ndata: 1\n\n").await.unwrap();
        } else {
            peer.write_all(b"event: reconnect\ndata: 2\n\n")
                .await
                .unwrap();
        }
        for sub in [&mut first, &mut second] {
            timeout(Duration::from_secs(3), sub.live.changed())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(sub.connected(), connected);
        }
        if !connected {
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(3)).await;
            tokio::time::resume();
            peer = accept(&listener, &acceptor).await;
        }
    }
    drop(first);
    peer.write_all(b"event: changed\ndata: 1\n\n")
        .await
        .unwrap();
    timeout(Duration::from_secs(3), second.live.changed())
        .await
        .unwrap()
        .unwrap();
    drop(second);
    let result = timeout(Duration::from_secs(3), peer.read(&mut [0]))
        .await
        .unwrap();
    assert!(matches!(result, Ok(0) | Err(_)));
}

async fn open() -> Stream {
    let (client, listener, acceptor) = server().await;
    let data = Arc::new(tempfile::tempdir().unwrap());
    let (send, hints) = mpsc::unbounded_channel();
    let end = tokio::spawn({
        let client = client.clone();
        let data = data.clone();
        async move {
            let records = client
                .records_by_locator(data.path(), Arc::new(TestVault), [1; 32])
                .unwrap();
            records.listen(|| send.send(()).unwrap()).await
        }
    });
    let peer = accept(&listener, &acceptor).await;
    let other = client
        .records_by_locator(data.path(), Arc::new(TestVault), [1; 32])
        .unwrap();
    drop(
        timeout(Duration::from_secs(2), other.session.admit())
            .await
            .unwrap()
            .unwrap(),
    );
    Stream { peer, hints, end }
}

async fn ready() -> Stream {
    let mut stream = open().await;
    stream.peer.write_all(OK).await.unwrap();
    stream
        .peer
        .write_all(b": hello\r\nevent: ready\r\ndata: 1\r\n\r\n")
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(3), stream.hints.recv())
            .await
            .unwrap(),
        Some(())
    );
    stream
}

#[tokio::test]
async fn authenticated_stream_outlives_requests_and_delivers_only_complete_hints() {
    let mut stream = ready().await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(30)).await;
    tokio::time::resume();
    stream
        .peer
        .write_all(b": heartbeat\n\nevent: changed\ndata: 1\n\nevent: reconnect\ndata: 17\n\n")
        .await
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(3), stream.end)
            .await
            .unwrap()
            .unwrap(),
        End::Retry(Duration::from_secs(17))
    );
    assert_eq!(stream.hints.recv().await, Some(()));
    assert_eq!(stream.hints.recv().await, None);
}

#[tokio::test]
async fn headers_and_silent_streams_have_separate_deadlines() {
    let stream = open().await;
    tokio::time::pause();
    assert_eq!(
        timeout(Duration::from_secs(13), stream.end)
            .await
            .unwrap()
            .unwrap(),
        End::Disconnected
    );
    tokio::time::resume();
    drop(stream.peer);
    let stream = ready().await;
    tokio::time::pause();
    let start = Instant::now();
    assert_eq!(
        timeout(Duration::from_secs(61), stream.end)
            .await
            .unwrap()
            .unwrap(),
        End::Disconnected
    );
    assert!(start.elapsed() > Duration::from_secs(30));
}

#[tokio::test]
async fn cancelling_the_listener_closes_the_socket() {
    let mut stream = ready().await;
    stream.end.abort();
    assert!(stream.end.await.unwrap_err().is_cancelled());
    let result = timeout(Duration::from_secs(3), stream.peer.read(&mut [0]))
        .await
        .unwrap();
    assert!(matches!(result, Ok(0) | Err(_)));
}

#[tokio::test]
async fn refusal_and_invalid_responses_never_deliver_hints() {
    for (headers, expected) in [
        (
            "200 OK\r\nContent-Type: text/event-stream\r\nContent-Type: text/plain",
            End::Disconnected,
        ),
        ("401 Unauthorized", End::Unauthorized),
        (
            "429 Too Many Requests\r\nRetry-After: 42",
            End::Retry(Duration::from_secs(42)),
        ),
        (
            "429 Too Many Requests\r\nRetry-After: +1",
            End::Disconnected,
        ),
        ("200 OK\r\nContent-Type: text/plain", End::Disconnected),
        (
            "200 OK\r\nContent-Type: text/event-stream\r\nContent-Encoding: gzip",
            End::Disconnected,
        ),
    ] {
        let mut stream = open().await;
        let reply =
            format!("HTTP/1.1 {headers}\r\nConnection: close\r\n\r\nevent: ready\ndata: 1\n\n");
        stream.peer.write_all(reply.as_bytes()).await.unwrap();
        assert_eq!(
            timeout(Duration::from_secs(3), stream.end)
                .await
                .unwrap()
                .unwrap(),
            expected
        );
        assert_eq!(stream.hints.recv().await, None);
    }
}

#[tokio::test]
async fn eof_does_not_dispatch_an_unfinished_hint() {
    let mut stream = open().await;
    stream.peer.write_all(OK).await.unwrap();
    stream
        .peer
        .write_all(b"event: changed\ndata: 1\n")
        .await
        .unwrap();
    stream.peer.shutdown().await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(3), stream.end)
            .await
            .unwrap()
            .unwrap(),
        End::Disconnected
    );
    assert_eq!(stream.hints.recv().await, None);
}

#[test]
fn split_frames_require_a_blank_line_and_reject_unbounded_or_ambiguous_input() {
    let mut decoder = Decoder::default();
    for byte in b"data:1\r\nevent:changed\r\n" {
        assert!(matches!(decoder.push(*byte), Ok(None)));
    }
    assert!(matches!(decoder.push(b'\r'), Ok(Some(Message::Hint))));
    assert!(matches!(decoder.push(b'\n'), Ok(None)));
    for input in [
        &b"id: 42\n"[..],
        b"event: ready\ndata: 2\n\n",
        b"event: other\ndata: 1\n\n",
        b"event: ready\ndata: 1\ndata: 1\n\n",
        b"event: reconnect\ndata: 18446744073709551616\n\n",
        b"event: \xff\n",
        &[b'a'; MAX_LINE + 1],
    ] {
        let mut decoder = Decoder::default();
        assert!(input.iter().any(|byte| decoder.push(*byte).is_err()));
    }
}
