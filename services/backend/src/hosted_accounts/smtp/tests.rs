use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::Arc,
    thread::{self, JoinHandle},
};

use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use rustls_pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::{ServerConfig, ServerConnection, StreamOwned, crypto::ring};

use super::*;

const LOOPBACK: &str = "127.0.0.1";
const SENDER: &str = "sender@example.test";
const RECIPIENT: &str = "recipient@example.test";
const PURPOSE: CodeEmail = CodeEmail::SignIn;
const CODE: &str = "012345";

fn config(port: u16, ca_der: &[u8]) -> HostedSmtpConfig<'_> {
    HostedSmtpConfig {
        host: LOOPBACK,
        port,
        ca_der,
        sender: SENDER,
        username: "synthetic-user",
        password: "synthetic-value",
    }
}

fn relay_cert(ip: &str) -> (CertificateDer<'static>, Arc<ServerConfig>) {
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_key = KeyPair::generate().unwrap();
    let ca = ca_params.self_signed(&ca_key).unwrap();
    let key = KeyPair::generate().unwrap();
    let cert = CertificateParams::new(vec![ip.to_owned()])
        .unwrap()
        .signed_by(&key, &ca, &ca_key)
        .unwrap();
    let server = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
        .unwrap();
    (ca.der().clone(), Arc::new(server))
}

fn listen() -> TcpListener {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    listener
}

fn serve_once(
    listener: &TcpListener,
    serve: impl FnOnce(TcpStream) + Send + 'static,
) -> JoinHandle<()> {
    let listener = listener.try_clone().unwrap();
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let socket = runtime.block_on(async {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            let (socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .expect("SMTP client did not connect")
                .unwrap();
            socket.into_std().unwrap()
        });
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        serve(socket);
    })
}

fn line(stream: &mut impl BufRead) -> String {
    let mut line = String::new();
    assert_ne!(
        stream.read_line(&mut line).unwrap(),
        0,
        "unexpected SMTP EOF"
    );
    line
}

fn verify_delivery(socket: TcpStream, server: Arc<ServerConfig>, subject: &str, code: &str) {
    let tls = ServerConnection::new(server).unwrap();
    let mut smtp = BufReader::new(StreamOwned::new(tls, socket));
    smtp.get_mut()
        .write_all(b"220 relay.example.test\r\n")
        .unwrap();
    assert!(line(&mut smtp).starts_with("EHLO "));
    smtp.get_mut()
        .write_all(b"250-relay.example.test\r\n250 AUTH PLAIN\r\n")
        .unwrap();
    assert!(line(&mut smtp).starts_with("AUTH PLAIN "));
    smtp.get_mut().write_all(b"235 authenticated\r\n").unwrap();
    assert_eq!(line(&mut smtp), format!("MAIL FROM:<{SENDER}>\r\n"));
    smtp.get_mut().write_all(b"250 accepted\r\n").unwrap();
    assert_eq!(line(&mut smtp), format!("RCPT TO:<{RECIPIENT}>\r\n"));
    smtp.get_mut().write_all(b"250 accepted\r\n").unwrap();
    assert_eq!(line(&mut smtp), "DATA\r\n");
    smtp.get_mut().write_all(b"354 end with dot\r\n").unwrap();
    let mut message = String::new();
    loop {
        let line = line(&mut smtp);
        if line == ".\r\n" {
            break;
        }
        message.push_str(&line);
    }
    let (headers, body) = message.split_once("\r\n\r\n").unwrap();
    assert!(headers.lines().any(|line| line == subject));
    assert!(headers.contains("Content-Type: multipart/alternative;"));
    assert!(body.contains("Content-Type: text/plain; charset=utf-8"));
    assert!(body.contains(&format!("\r\n{code}\r\n")));
    assert!(body.contains("Content-Type: text/html; charset=utf-8"));
    assert!(body.contains("Content-ID: <header@situate>"));
    smtp.get_mut().write_all(b"250 queued\r\n").unwrap();
    assert_eq!(line(&mut smtp), "QUIT\r\n");
    smtp.get_mut().write_all(b"221 closing\r\n").unwrap();
}

#[test]
fn authenticates_and_delivers_sign_in_codes_over_verified_tls() {
    let (_, secret) = crate::account::AdminCode::issue(&[42; 32], RECIPIENT).unwrap();
    for (deliver, subject) in [
        (
            HostedSmtp::deliver as fn(&mut HostedSmtp, &str, &Secret) -> _,
            "Subject: Your Situate sign-in code",
        ),
        (
            HostedSmtp::deliver_admin,
            "Subject: Your Situate admin sign-in code",
        ),
    ] {
        let code = secret.expose().to_owned();
        let listener = listen();
        let (ca, server) = relay_cert(LOOPBACK);
        let relay = serve_once(&listener, move |socket| {
            verify_delivery(socket, server, subject, &code)
        });
        let mut transport = config(listener.local_addr().unwrap().port(), &ca)
            .build()
            .unwrap();
        let delivered = deliver(&mut transport, RECIPIENT, &secret);
        relay.join().unwrap();
        assert!(delivered.is_ok());
    }
}

#[test]
fn rejects_a_different_certificate_authority_or_name_before_smtp() {
    for (cert_ip, trust_relay_ca) in [(LOOPBACK, false), ("127.0.0.2", true)] {
        let listener = listen();
        let (relay_ca, server) = relay_cert(cert_ip);
        let ca = if trust_relay_ca {
            relay_ca
        } else {
            relay_cert(LOOPBACK).0
        };
        let relay = serve_once(&listener, move |mut socket| {
            let mut tls = ServerConnection::new(server).unwrap();
            assert!(tls.complete_io(&mut socket).is_err());
        });
        let transport = config(listener.local_addr().unwrap().port(), &ca)
            .build()
            .unwrap();
        let delivered = transport.send(RECIPIENT, CODE, PURPOSE);
        relay.join().unwrap();
        assert!(delivered.is_err());
        assert!(
            matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
        );
    }
}

#[test]
fn never_sends_plaintext_smtp_to_a_plaintext_relay() {
    let listener = listen();
    let relay = serve_once(&listener, |mut socket| {
        let mut first_byte = [0];
        socket.read_exact(&mut first_byte).unwrap();
        assert_eq!(first_byte, [0x16]); // TLS handshake record
        socket.write_all(b"220 relay.example.test\r\n").unwrap();
    });
    let (ca, _) = relay_cert(LOOPBACK);
    let transport = config(listener.local_addr().unwrap().port(), &ca)
        .build()
        .unwrap();
    let delivered = transport.send(RECIPIENT, CODE, PURPOSE);
    relay.join().unwrap();
    assert!(delivered.is_err());
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[test]
fn recipient_check_rejects_malformed_addresses_before_delivery() {
    let (ca, _) = relay_cert(LOOPBACK);
    let smtp = config(465, &ca).build().unwrap();
    assert!(smtp.allows_recipient(RECIPIENT));
    for invalid in [
        "invalid",
        "user@",
        " user@example.test",
        "user@exam\nple.test",
    ] {
        assert!(!smtp.allows_recipient(invalid), "{invalid:?}");
    }
}

#[test]
fn rejects_incomplete_and_malformed_relay_configuration() {
    use SmtpConfigError::*;
    let (ca, _) = relay_cert(LOOPBACK);
    let valid = || config(465, &ca);
    for (config, expected) in [
        (
            HostedSmtpConfig {
                host: "smtp://example.test",
                ..valid()
            },
            Endpoint,
        ),
        (HostedSmtpConfig { port: 0, ..valid() }, Endpoint),
        (
            HostedSmtpConfig {
                ca_der: &[],
                ..valid()
            },
            TrustAnchor,
        ),
        (
            HostedSmtpConfig {
                ca_der: b"not a certificate",
                ..valid()
            },
            TrustAnchor,
        ),
        (
            HostedSmtpConfig {
                sender: "Name <sender@example.test>",
                ..valid()
            },
            Sender,
        ),
        (
            HostedSmtpConfig {
                username: "",
                ..valid()
            },
            Credentials,
        ),
        (
            HostedSmtpConfig {
                password: "\n",
                ..valid()
            },
            Credentials,
        ),
    ] {
        assert_eq!(config.build().err(), Some(expected));
    }
}
