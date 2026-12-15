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
        Arc::new(Socket::new(
            Io::live(Box::new(stream), progress),
            Some(ServerName::try_from("localhost").unwrap()),
        )),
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
    let io = Io::live(stream, progress);
    assert_eq!(io.read(1, false, None).await.unwrap(), Some(vec![255]));
    server.await.unwrap();
}

fn upgrade(id: &Value) -> Value {
    json!({"operation":"socketStartTls","socketId":id})
}

#[tokio::test(start_paused = true)]
async fn long_read_allows_writes_but_excludes_another_reader() {
    let (network, mut peer) = buffered_pair();
    let id = json!("test");
    let mut request = read(&id, 1);
    request["timeoutMs"] = json!(3_600_000);
    let mut pending = Box::pin(call(&network, None, request));
    assert!(futures_util::poll!(&mut pending).is_pending());
    assert_eq!(call(&network, None, read(&id, 1)).await.unwrap_err(), ERROR);
    tokio::time::advance(Duration::from_secs(300)).await;
    call(&network, None, write(&id, "AQ==")).await.unwrap();
    assert_eq!(peer.read_u8().await.unwrap(), 1);
    peer.write_u8(2).await.unwrap();
    assert_eq!(pending.await.unwrap(), json!({"dataBase64":"Ag=="}));
}

#[tokio::test(start_paused = true)]
async fn unrelated_writes_do_not_reset_the_read_idle_deadline() {
    let (network, _peer) = buffered_pair();
    let id = json!("test");
    let mut pending = Box::pin(call(&network, None, read(&id, 1)));
    assert!(futures_util::poll!(&mut pending).is_pending());
    tokio::time::advance(Duration::from_secs(20)).await;
    call(&network, None, write(&id, "AQ==")).await.unwrap();
    tokio::time::advance(Duration::from_secs(11)).await;
    assert_eq!(
        futures_util::poll!(&mut pending),
        Poll::Ready(Err(ERROR.into()))
    );
}

#[tokio::test(start_paused = true)]
async fn explicit_deadlines_bound_even_partial_writes_and_never_resend() {
    let (network, mut peer) = buffered_pair();
    let id = json!("test");
    for ms in [0, 86_400_001] {
        let mut request = read(&id, 1);
        request["timeoutMs"] = json!(ms);
        assert_eq!(call(&network, None, request).await.unwrap_err(), INVALID);
    }
    let mut request = write(&id, "AAECAw==");
    request["timeoutMs"] = json!(1000);
    let mut pending = Box::pin(call(&network, None, request));
    assert!(futures_util::poll!(&mut pending).is_pending());
    tokio::time::advance(Duration::from_millis(750)).await;
    assert_eq!(peer.read_u8().await.unwrap(), 0);
    assert!(futures_util::poll!(&mut pending).is_pending());
    tokio::time::advance(Duration::from_millis(251)).await;
    assert_eq!(
        futures_util::poll!(&mut pending),
        Poll::Ready(Err("native.plugins.protocolTimeout".into()))
    );
    assert!(network.socket("test").is_err());
    let mut bytes = Vec::new();
    peer.read_to_end(&mut bytes).await.unwrap();
    assert_eq!(bytes, [1]);
}

#[tokio::test(start_paused = true)]
async fn starttls_deadline_expires_while_the_peer_is_silent() {
    let (network, _peer) = buffered_pair();
    let mut request = upgrade(&json!("test"));
    request["timeoutMs"] = json!(250);
    let start = Instant::now();
    assert_eq!(
        call(&network, None, request).await.unwrap_err(),
        "native.plugins.protocolTimeout"
    );
    assert_eq!(start.elapsed(), Duration::from_millis(250));
    assert!(network.socket("test").is_err());
}

#[tokio::test]
async fn malformed_alpn_and_plaintext_identity_are_rejected_before_credentials_or_connect() {
    for protocols in [
        json!([""]),
        json!(["é".repeat(128)]),
        json!(vec!["p".repeat(255); 256]),
    ] {
        let mut request = connect_request(1, true);
        request["clientIdentity"] = identity();
        request["alpnProtocols"] = protocols;
        assert_eq!(
            call(&Network::default(), None, request).await.unwrap_err(),
            INVALID
        );
    }
    let mut plain = connect_request(1, false);
    plain["clientIdentity"] = identity();
    assert_eq!(
        call(&Network::default(), None, plain).await.unwrap_err(),
        INVALID
    );
}

#[tokio::test]
async fn upgrade_requires_exclusive_access_and_cancellation_drops_the_plain_stream() {
    let id = json!("test");
    let (network, _peer) = buffered_pair();
    let mut pending = Box::pin(call(&network, None, read(&id, 1)));
    assert!(futures_util::poll!(&mut pending).is_pending());
    assert_eq!(call(&network, None, upgrade(&id)).await.unwrap_err(), ERROR);
    assert_eq!(pending.await.unwrap_err(), CANCELLED);

    for cancel in [true, false] {
        let (network, _peer) = buffered_pair();
        let token = CancellationToken::new();
        let mut pending =
            Box::pin(network.execute(serde_json::from_value(upgrade(&id)).unwrap(), None, &token));
        assert!(futures_util::poll!(&mut pending).is_pending());
        assert_eq!(call(&network, None, read(&id, 1)).await.unwrap_err(), ERROR);
        if cancel {
            token.cancel();
        } else {
            assert_eq!(call(&network, None, upgrade(&id)).await.unwrap_err(), ERROR);
        }
        assert_eq!(pending.await.unwrap_err(), CANCELLED);
        assert!(network.socket("test").is_err());
    }
}

fn identity() -> Value {
    json!({"certificateCredential":"chain","privateKeyCredential":"key"})
}

#[tokio::test]
async fn fixtures_match_client_identity_and_offered_protocols_without_device_or_network_access() {
    let network = Network::default();
    let step = json!({"tls":{"alpnProtocols":["h2","http/1.1"],"alpnProtocol":"h2","clientIdentity":identity()}});
    for tls in [false, true] {
        let scheme = if tls { "TLS" } else { "TCP" };
        let body = if tls {
            json!([step,{"read":"AQ=="}])
        } else {
            json!([{"write":"AQ=="},{"read":"Ag=="},step,{"read":"AQ=="}])
        };
        let responses = Responses::from([(
            format!("{scheme} 127.0.0.1:443"),
            HttpFixture {
                status: 200,
                body: body.to_string(),
            },
        )]);
        let mut request = connect_request(443, tls);
        let mut id = Value::Null;
        if !tls {
            id = call(&network, Some(&responses), request).await.unwrap()["socketId"].clone();
            call(&network, Some(&responses), write(&id, "AQ=="))
                .await
                .unwrap();
            assert_eq!(
                call(&network, Some(&responses), read(&id, 1))
                    .await
                    .unwrap(),
                json!({"dataBase64":"Ag=="})
            );
            request = upgrade(&id);
        }
        request["alpnProtocols"] = json!(["h2", "http/1.1"]);
        request["clientIdentity"] = identity();
        let result = call(&network, Some(&responses), request).await.unwrap();
        assert_eq!(result["alpnProtocol"], "h2");
        if tls {
            id = result["socketId"].clone();
        }
        assert_eq!(
            call(&network, Some(&responses), read(&id, 1))
                .await
                .unwrap(),
            json!({"dataBase64":"AQ=="})
        );
        assert_eq!(
            call(&network, Some(&responses), upgrade(&id))
                .await
                .unwrap_err(),
            TLS_ERROR
        );
    }
}

#[tokio::test(start_paused = true)]
async fn scripted_read_can_wait_for_a_concurrent_write_or_time_out() {
    let network = Network::default();
    let responses = Responses::from([(
        "TCP 127.0.0.1:443".into(),
        HttpFixture {
            status: 200,
            body: r#"[{"waitForWrite":"AQ=="},{"read":"Ag=="}]"#.into(),
        },
    )]);
    let id = &call(&network, Some(&responses), connect_request(443, false))
        .await
        .unwrap()["socketId"];
    let mut request = read(id, 1);
    request["timeoutMs"] = json!(1000);
    assert_eq!(
        call(&network, Some(&responses), request).await.unwrap_err(),
        "native.plugins.protocolTimeout"
    );
    let mut pending = Box::pin(call(&network, Some(&responses), read(id, 1)));
    assert!(futures_util::poll!(&mut pending).is_pending());
    call(&network, Some(&responses), write(id, "AQ=="))
        .await
        .unwrap();
    assert_eq!(pending.await.unwrap(), json!({"dataBase64":"Ag=="}));
}

#[tokio::test]
async fn mismatched_starttls_fixture_never_falls_back_to_plaintext() {
    let network = Network::default();
    for step in [
        json!({"read":"AQ=="}),
        json!({"tls":{"alpnProtocol":"unoffered"}}),
        json!({"tls":{"clientIdentity":identity()}}),
    ] {
        let fixtures = Responses::from([(
            "TCP 127.0.0.1:443".into(),
            HttpFixture {
                status: 200,
                body: json!([step]).to_string(),
            },
        )]);
        let id = &call(&network, Some(&fixtures), connect_request(443, false))
            .await
            .unwrap()["socketId"];
        assert_eq!(
            call(&network, Some(&fixtures), upgrade(id))
                .await
                .unwrap_err(),
            BLOCKED
        );
        assert!(
            call(&network, Some(&fixtures), write(id, "AQ=="))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn missing_or_malformed_credentials_abort_before_handshake_without_exposing_material() {
    for missing in [true, false] {
        let (network, mut peer) = buffered_pair();
        let mut request = upgrade(&json!("test"));
        request["clientIdentity"] = identity();
        let result = network
            .execute_with_credentials(
                serde_json::from_value(request).unwrap(),
                None,
                &CancellationToken::new(),
                |name| async move {
                    match name.as_str() {
                        "chain" => Ok(json!("invalid certificate")),
                        "key" if missing => Err("native.plugins.credentialMissing".into()),
                        "key" => Ok(json!("invalid private key")),
                        _ => panic!(),
                    }
                },
            )
            .await;
        assert_eq!(
            result.unwrap_err(),
            if missing {
                "native.plugins.credentialMissing"
            } else {
                TLS_ERROR
            }
        );
        assert!(network.socket("test").is_err());
        let mut bytes = vec![];
        peer.read_to_end(&mut bytes).await.unwrap();
        assert!(bytes.is_empty());
    }
}

#[tokio::test]
async fn starttls_rejects_an_untrusted_peer_and_discards_the_socket() {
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
    let network = Network::default();
    let id = &call(
        &network,
        None,
        connect_request(listener.local_addr().unwrap().port(), false),
    )
    .await
    .unwrap()["socketId"];
    let (peer, _) = listener.accept().await.unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(server));
    let (result, accepted) = tokio::join!(call(&network, None, upgrade(id)), acceptor.accept(peer));
    assert!(accepted.is_err());
    assert_eq!(result.unwrap_err(), TLS_ERROR);
    assert!(call(&network, None, write(id, "AQ==")).await.is_err());
}

#[tokio::test]
async fn mutual_tls_on_the_same_stream_negotiates_alpn_and_remains_duplex() {
    use tokio_rustls::rustls::server::WebPkiClientVerifier;
    fn pem(label: &str, der: &[u8]) -> Value {
        json!(format!(
            "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
            STANDARD.encode(der)
        ))
    }
    let peer = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let client = rcgen::generate_simple_self_signed(vec!["client.invalid".into()]).unwrap();
    let provider = Arc::new(aws_lc_rs::default_provider());
    let mut clients = RootCertStore::empty();
    clients.add(client.cert.der().clone()).unwrap();
    let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(clients), provider.clone())
        .build()
        .unwrap();
    let mut server = ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![peer.cert.der().clone()],
            PrivatePkcs8KeyDer::from(peer.key_pair.serialize_der()).into(),
        )
        .unwrap();
    server.alpn_protocols = vec![b"sample".to_vec()];
    let mut roots = RootCertStore::empty();
    roots.add(peer.cert.der().clone()).unwrap();
    let trusted = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots);
    let options = TlsOptions::new(
        vec!["other".into(), "sample".into()],
        Some(serde_json::from_value(identity()).unwrap()),
    )
    .unwrap();
    let connector = options
        .configure(
            trusted,
            Some((
                pem("CERTIFICATE", client.cert.der()),
                pem("PRIVATE KEY", &client.key_pair.serialize_der()),
            )),
        )
        .unwrap();
    let (stream, mut remote) = tokio::io::duplex(16384);
    let stream = Metered::new(stream);
    let progress = stream.progress.clone();
    let io = Io::live(Box::new(stream), progress);
    io.write(b"start", false, None).await.unwrap();
    let mut command = [0; 5];
    remote.read_exact(&mut command).await.unwrap();
    assert_eq!(&command, b"start");
    let acceptor = TlsAcceptor::from(Arc::new(server));
    let (result, accepted) = tokio::join!(
        io.secure(
            ServerName::try_from("localhost").unwrap(),
            Some(connector),
            &options,
            None,
            true
        ),
        acceptor.accept(remote)
    );
    let (io, protocol) = result.unwrap();
    assert_eq!(protocol.as_deref(), Some("sample"));
    let mut remote = accepted.unwrap();
    assert_eq!(
        remote.get_ref().1.peer_certificates().unwrap(),
        &[client.cert.der().clone()]
    );
    let mut pending = Box::pin(io.read(1, false, None));
    assert!(futures_util::poll!(&mut pending).is_pending());
    io.write(&[42], false, None).await.unwrap();
    assert_eq!(remote.read_u8().await.unwrap(), 42);
    remote.write_u8(43).await.unwrap();
    remote.flush().await.unwrap();
    assert_eq!(pending.await.unwrap(), Some(vec![43]));
}

#[tokio::test]
async fn synthetic_checks_never_fall_back_to_loopback_or_text_responses() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let url = format!("http://127.0.0.1:{port}/");
    let network = Network::default();
    let fixtures = Responses::from([(
        format!("GET {url}"),
        HttpFixture {
            status: 200,
            body: "plain".into(),
        },
    )]);
    for request in [connect_request(port, true), connect_request(port, false)] {
        assert_eq!(
            call(&network, Some(&fixtures), request).await.unwrap_err(),
            BLOCKED
        );
    }
    assert!(futures_util::poll!(Box::pin(listener.accept())).is_pending());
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
        json!({"operation":"socketStartTls","socketId":"id","host":"other.invalid"}),
        json!({"operation":"socketStartTls","socketId":"id","clientIdentity":{"certificateCredential":"chain","privateKeyCredential":"key","privateKey":"raw"}}),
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
