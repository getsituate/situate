use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use lettre::transport::smtp::client::{Certificate, CertificateStore};
use std::sync::Arc;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, crypto::aws_lc_rs, pki_types::PrivatePkcs8KeyDer},
};

fn input(port: u16, security: Security, auth: Auth) -> Submission {
    Submission {
        host: "127.0.0.1".into(),
        port,
        security,
        auth,
        credential: "mail".into(),
        username: "user".into(),
        envelope: Envelope {
            from: "sender@example.test".into(),
            to: vec!["recipient@example.test".into()],
        },
        raw_base64: STANDARD.encode("Subject: hello\r\n\r\n.\r\n"),
    }
}

async fn line(stream: &mut BufReader<impl AsyncRead + Unpin>) -> String {
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    line
}

async fn hello(stream: &mut BufReader<impl AsyncRead + AsyncWrite + Unpin>) {
    stream.write_all(b"220 example.test\r\n").await.unwrap();
    assert!(line(stream).await.starts_with("EHLO "));
}

#[tokio::test]
async fn missing_starttls_never_sends_plaintext_credentials() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let submission = input(
        listener.local_addr().unwrap().port(),
        Security::Starttls,
        Auth::Password,
    );
    let server = async {
        let mut stream = BufReader::new(listener.accept().await.unwrap().0);
        hello(&mut stream).await;
        stream
            .write_all(b"250-example.test\r\n250 AUTH PLAIN\r\n")
            .await
            .unwrap();
        assert_eq!(line(&mut stream).await, "");
    };
    let (result, ()) = tokio::join!(
        submission.send(None, || async { Ok("secret".into()) }),
        server
    );
    assert_eq!(result.unwrap_err(), FAILED);
}

async fn exchange(starttls: bool, final_reply: &[u8]) -> Result<(), String> {
    let key = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let cert = key.cert.der().clone();
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.clone()],
            PrivatePkcs8KeyDer::from(key.key_pair.serialize_der()).into(),
        )
        .unwrap();
    let parameters = TlsParameters::builder("127.0.0.1".into())
        .certificate_store(CertificateStore::None)
        .add_root_certificate(Certificate::from_der(cert.to_vec()).unwrap())
        .build()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let submission = if starttls {
        input(port, Security::Starttls, Auth::Xoauth2)
    } else {
        input(port, Security::Tls, Auth::Password)
    };
    let server = async {
        let mut tcp = BufReader::new(listener.accept().await.unwrap().0);
        if starttls {
            hello(&mut tcp).await;
            tcp.write_all(b"250-example.test\r\n250 STARTTLS\r\n")
                .await
                .unwrap();
            assert_eq!(line(&mut tcp).await, "STARTTLS\r\n");
            tcp.write_all(b"220 ready\r\n").await.unwrap();
        }
        let tls = TlsAcceptor::from(Arc::new(config))
            .accept(tcp.into_inner())
            .await
            .unwrap();
        let mut stream = BufReader::new(tls);
        if starttls {
            assert!(line(&mut stream).await.starts_with("EHLO "));
        } else {
            hello(&mut stream).await;
        }
        stream
            .write_all(b"250-example.test\r\n250 AUTH PLAIN XOAUTH2\r\n")
            .await
            .unwrap();
        let expected = if starttls {
            format!(
                "AUTH XOAUTH2 {}\r\n",
                STANDARD.encode(b"user=user\x01auth=Bearer secret\x01\x01")
            )
        } else {
            format!("AUTH PLAIN {}\r\n", STANDARD.encode(b"\0user\0secret"))
        };
        assert_eq!(line(&mut stream).await, expected);
        for (reply, command) in [
            ("235 ok", "MAIL FROM:<sender@example.test>"),
            ("250 ok", "RCPT TO:<recipient@example.test>"),
            ("250 ok", "DATA"),
        ] {
            stream
                .write_all(format!("{reply}\r\n").as_bytes())
                .await
                .unwrap();
            assert_eq!(line(&mut stream).await, format!("{command}\r\n"));
        }
        stream.write_all(b"354 ready\r\n").await.unwrap();
        for expected in ["Subject: hello\r\n", "\r\n", "..\r\n", ".\r\n"] {
            assert_eq!(line(&mut stream).await, expected);
        }
        stream.write_all(final_reply).await.unwrap();
        stream.flush().await.unwrap();
    };
    let client = async {
        let mut connection = submission.authenticate(parameters, "secret".into()).await?;
        submit(
            &mut connection,
            address(&submission.envelope.from)?,
            vec![address(&submission.envelope.to[0])?],
            &decode(&submission.raw_base64)?,
        )
        .await
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(server, client).1
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn authenticates_over_tls_and_distinguishes_rejection_from_lost_acceptance() {
    exchange(false, b"250 queued\r\n").await.unwrap();
    assert_eq!(
        exchange(true, b"550 private reply\r\n").await.unwrap_err(),
        FAILED
    );
    assert_eq!(exchange(true, b"").await.unwrap_err(), UNCERTAIN);
}
