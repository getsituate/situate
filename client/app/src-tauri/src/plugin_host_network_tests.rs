use super::*;
use crate::plugin_checks::HttpFixture;
use tokio::net::TcpListener;
use tokio_rustls::{
    TlsAcceptor,
    rustls::{RootCertStore, ServerConfig, pki_types::PrivatePkcs8KeyDer},
};

async fn call(
    network: &Network,
    fixtures: Option<&Responses>,
    request: Value,
) -> Result<Value, String> {
    network
        .execute(
            serde_json::from_value(request).unwrap(),
            fixtures,
            &CancellationToken::new(),
        )
        .await
}
fn connect_request(port: u16, tls: bool) -> Value {
    json!({"operation":"socketConnect","host":"127.0.0.1","port":port,"tls":tls})
}
fn read(id: &Value, max: usize) -> Value {
    json!({"operation":"socketRead","socketId":id,"maxBytes":max})
}
fn write(id: &Value, data: &str) -> Value {
    json!({"operation":"socketWrite","socketId":id,"dataBase64":data})
}
fn close(id: &Value) -> Value {
    json!({"operation":"socketClose","socketId":id})
}

#[tokio::test]
async fn tcp_exchanges_binary_bytes_and_isolates_handles() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let network = Network::default();
    let id = &call(
        &network,
        None,
        connect_request(listener.local_addr().unwrap().port(), false),
    )
    .await
    .unwrap()["socketId"];
    let (mut peer, _) = listener.accept().await.unwrap();
    assert!(
        call(&Network::default(), None, write(id, "AA=="))
            .await
            .is_err()
    );
    assert_eq!(
        call(&network, None, write(id, "AP8=")).await.unwrap(),
        Value::Null
    );
    let mut buffer = [0; 2];
    peer.read_exact(&mut buffer).await.unwrap();
    assert_eq!(buffer, [0, 255]);
    peer.write_all(&[0x80, 1]).await.unwrap();
    peer.shutdown().await.unwrap();
    for expected in [json!("gA=="), json!("AQ=="), Value::Null] {
        assert_eq!(
            call(&network, None, read(id, 1)).await.unwrap(),
            json!({"dataBase64":expected})
        );
    }
    for _ in 0..2 {
        assert_eq!(call(&network, None, close(id)).await.unwrap(), Value::Null);
    }
    assert!(call(&network, None, read(id, 1)).await.is_err());
    assert_eq!(peer.read(&mut buffer).await.unwrap(), 0);
}

#[tokio::test]
async fn pending_read_ends_on_close_cancellation_or_terminal_result() {
    for cause in ["close", "cancel", "stop"] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let network = Network::default();
        let id = &call(
            &network,
            None,
            connect_request(listener.local_addr().unwrap().port(), false),
        )
        .await
        .unwrap()["socketId"];
        let (mut peer, _) = listener.accept().await.unwrap();
        let cancel = CancellationToken::new();
        let mut pending =
            Box::pin(network.execute(serde_json::from_value(read(id, 1)).unwrap(), None, &cancel));
        assert!(futures_util::poll!(&mut pending).is_pending());
        match cause {
            "close" => {
                call(&network, None, close(id)).await.unwrap();
            }
            "cancel" => cancel.cancel(),
            _ => network.stop(),
        }
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), pending)
                .await
                .unwrap()
                .unwrap_err(),
            CANCELLED
        );
        if cause == "cancel" {
            network.stop();
        }
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), peer.read_u8())
                .await
                .unwrap()
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::UnexpectedEof
        );
    }
}

fn buffered_pair() -> (Network, tokio::io::DuplexStream) {
    let (stream, peer) = tokio::io::duplex(1);
    let stream = Metered::new(stream);
    let progress = stream.progress.clone();
    let network = Network::default();
    network.sockets.lock().unwrap().insert(
        "test".into(),
        Arc::new(Socket {
            io: Io::Live(AsyncMutex::new(Box::new(stream)), progress),
            closed: CancellationToken::new(),
        }),
    );
    (network, peer)
}

#[tokio::test(start_paused = true)]
async fn partial_writes_extend_the_idle_deadline_without_replaying_bytes() {
    let (network, mut peer) = buffered_pair();
    let (result, bytes) = tokio::join!(
        call(&network, None, write(&json!("test"), "AAECAw==")),
        async {
            let mut bytes = vec![];
            for _ in 0..4 {
                tokio::time::sleep(Duration::from_secs(20)).await;
                bytes.push(peer.read_u8().await.unwrap());
            }
            bytes
        }
    );
    assert_eq!(result.unwrap(), Value::Null);
    assert_eq!(bytes, [0, 1, 2, 3]);
    assert!(network.socket("test").is_ok());
}

#[tokio::test(start_paused = true)]
async fn stalled_or_cancelled_partial_writes_discard_only_the_affected_stream() {
    for cancel in [true, false] {
        let (network, mut peer) = buffered_pair();
        let token = CancellationToken::new();
        let request = serde_json::from_value(write(&json!("test"), "AP8=")).unwrap();
        let mut pending = Box::pin(network.execute(request, None, &token));
        assert!(futures_util::poll!(&mut pending).is_pending());
        if cancel {
            token.cancel();
        }
        assert_eq!(
            pending.await.unwrap_err(),
            if cancel { CANCELLED } else { ERROR }
        );
        assert!(network.socket("test").is_err());
        let mut bytes = Vec::new();
        peer.read_to_end(&mut bytes).await.unwrap();
        assert_eq!(bytes, [0]);
    }
}

#[tokio::test(start_paused = true)]
async fn idle_read_times_out_but_check_mode_cannot_use_a_live_handle() {
    let (network, mut peer) = buffered_pair();
    let request = read(&json!("test"), 1);
    assert_eq!(
        call(&network, None, request.clone()).await.unwrap_err(),
        ERROR
    );
    peer.write_u8(42).await.unwrap();
    assert_eq!(
        call(&network, Some(&Responses::new()), request.clone())
            .await
            .unwrap_err(),
        BLOCKED
    );
    assert_eq!(
        call(&network, None, request).await.unwrap(),
        json!({"dataBase64":"Kg=="})
    );
}

#[tokio::test]
async fn tls_rejects_untrusted_certificates_and_wrong_names_and_accepts_a_trusted_peer() {
    let key =
        rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let cert = key.cert.der().clone();
    let provider = Arc::new(aws_lc_rs::default_provider());
    let server = ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.clone()],
            PrivatePkcs8KeyDer::from(key.key_pair.serialize_der()).into(),
        )
        .unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(cert).unwrap();
    let trusted = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(trusted));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let acceptor = TlsAcceptor::from(Arc::new(server));
        for _ in 0..3 {
            let (tcp, _) = listener.accept().await.unwrap();
            if let Ok(mut stream) = acceptor.accept(tcp).await {
                stream.write_all(&[255]).await.unwrap();
                stream.flush().await.unwrap();
            }
        }
    });
    assert_eq!(
        call(&Network::default(), None, connect_request(port, true))
            .await
            .unwrap_err(),
        TLS_ERROR
    );
    let wrong = ServerName::try_from("wrong.invalid").unwrap();
    assert_eq!(
        connect("127.0.0.1", port, wrong, Some(connector.clone()))
            .await
            .err()
            .unwrap(),
        TLS_ERROR
    );
    let (stream, progress) = connect(
        "127.0.0.1",
        port,
        ServerName::try_from("localhost").unwrap(),
        Some(connector),
    )
    .await
    .unwrap();
    let io = Io::Live(AsyncMutex::new(stream), progress);
    assert_eq!(io.read(1, false).await.unwrap(), Some(vec![255]));
    server.await.unwrap();
}

#[tokio::test]
async fn http_bytes_posts_non_utf8_and_returns_binary_response() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/bytes", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut peer, _) = listener.accept().await.unwrap();
        let mut headers = Vec::new();
        while !headers.ends_with(b"\r\n\r\n") {
            headers.push(peer.read_u8().await.unwrap());
        }
        assert!(headers.starts_with(b"POST /bytes HTTP/1.1"));
        assert!(
            String::from_utf8(headers)
                .unwrap()
                .to_lowercase()
                .contains("x-test: yes")
        );
        let mut body = [0; 2];
        peer.read_exact(&mut body).await.unwrap();
        assert_eq!(body, [0, 255]);
        peer.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\n\xff\x00")
            .await
            .unwrap();
    });
    let response=call(&Network::default(),None,json!({"operation":"httpBytes","url":url,"method":"POST","headers":{"X-Test":"yes"},"bodyBase64":"AP8="})).await.unwrap();
    assert_eq!(response, json!({"status":201,"bodyBase64":"/wA="}));
    server.await.unwrap();
}

#[tokio::test]
async fn oversized_http_bytes_response_reports_the_network_limit() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut peer, _) = listener.accept().await.unwrap();
        let mut headers = Vec::new();
        while !headers.ends_with(b"\r\n\r\n") {
            headers.push(peer.read_u8().await.unwrap());
        }
        peer.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        peer.write_all(&vec![0; LIMIT + 1]).await.unwrap();
    });
    let result = call(
        &Network::default(),
        None,
        json!({"operation":"httpBytes","url":url}),
    )
    .await;
    assert_eq!(result.unwrap_err(), "native.plugins.networkLimit");
    server.await.unwrap();
}

#[tokio::test]
async fn synthetic_checks_never_fall_back_to_loopback_or_text_responses() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let url = format!("http://127.0.0.1:{port}/");
    let network = Network::default();
    let mut fixtures = Responses::from([(
        format!("GET {url}"),
        HttpFixture {
            status: 200,
            body: "plain".into(),
        },
    )]);
    for request in [
        connect_request(port, true),
        connect_request(port, false),
        json!({"operation":"httpBytes","url":url}),
    ] {
        assert_eq!(
            call(&network, Some(&fixtures), request).await.unwrap_err(),
            BLOCKED
        );
    }
    assert!(futures_util::poll!(Box::pin(listener.accept())).is_pending());
    fixtures.insert(
        format!("BYTES PUT {url}"),
        HttpFixture {
            status: 202,
            body: "/w==".into(),
        },
    );
    assert_eq!(
        call(
            &network,
            Some(&fixtures),
            json!({"operation":"httpBytes","url":url,"method":"PUT","bodyBase64":"AA=="})
        )
        .await
        .unwrap(),
        json!({"status":202,"bodyBase64":"/w=="})
    );
}

#[tokio::test]
async fn scripts_require_ordered_exact_bytes_and_split_reads() {
    let network = Network::default();
    for (tls, protocol) in [(true, "TLS"), (false, "TCP")] {
        let fixtures = Responses::from([(
            format!("{protocol} 127.0.0.1:443"),
            HttpFixture {
                status: 200,
                body: r#"[{"write":"/w=="},{"read":"AP8B"}]"#.into(),
            },
        )]);
        let id = &call(&network, Some(&fixtures), connect_request(443, tls))
            .await
            .unwrap()["socketId"];
        assert_eq!(
            call(&network, Some(&fixtures), read(id, 1))
                .await
                .unwrap_err(),
            BLOCKED
        );
        call(&network, Some(&fixtures), write(id, "/w=="))
            .await
            .unwrap();
        for expected in [json!("AP8="), json!("AQ=="), Value::Null] {
            assert_eq!(
                call(&network, Some(&fixtures), read(id, 2)).await.unwrap(),
                json!({"dataBase64":expected})
            );
        }
        let second = &call(&network, Some(&fixtures), connect_request(443, tls))
            .await
            .unwrap()["socketId"];
        assert_eq!(
            call(&network, Some(&fixtures), write(second, "AA=="))
                .await
                .unwrap_err(),
            BLOCKED
        );
    }
}

#[tokio::test]
async fn ipc_rejects_forged_fields_bad_base64_and_excess_capacity() {
    for request in [
        json!({"operation":"socketConnect","host":"localhost","port":1,"tls":true,"insecure":true}),
        json!({"operation":"socketRead","socketId":"id","maxBytes":-1}),
        json!({"operation":"httpBytes","body":[1],"url":"http://localhost/"}),
    ] {
        assert!(serde_json::from_value::<Request>(request).is_err());
    }
    for data in ["Zg", "Zg=", "Zh==", "__8=", "AA==\n"] {
        assert!(decode(data).is_err());
    }
    assert_eq!(
        decode(&STANDARD.encode(vec![0; LIMIT])).unwrap().len(),
        LIMIT
    );
    assert_eq!(
        decode(&STANDARD.encode(vec![0; LIMIT + 1])).unwrap_err(),
        TOO_LARGE
    );
    let fixtures = Responses::from([(
        "TCP 127.0.0.1:1".into(),
        HttpFixture {
            status: 200,
            body: "[]".into(),
        },
    )]);
    let network = Network::default();
    let mut id = Value::Null;
    for _ in 0..MAX_SOCKETS {
        id = call(&network, Some(&fixtures), connect_request(1, false))
            .await
            .unwrap()["socketId"]
            .clone();
    }
    assert_eq!(
        call(&network, Some(&fixtures), connect_request(1, false))
            .await
            .unwrap_err(),
        TOO_LARGE
    );
    assert_eq!(
        call(&network, Some(&fixtures), read(&id, LIMIT + 1))
            .await
            .unwrap_err(),
        TOO_LARGE
    );
    assert!(call(&network, Some(&fixtures), read(&id, 0)).await.is_err());
    call(&network, Some(&fixtures), close(&id)).await.unwrap();
    for _ in 0..150 {
        let opened = call(&network, Some(&fixtures), connect_request(1, false))
            .await
            .unwrap();
        call(&network, Some(&fixtures), close(&opened["socketId"]))
            .await
            .unwrap();
    }
}
