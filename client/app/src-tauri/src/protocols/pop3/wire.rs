use super::{
    AUTH, Connection, FAILED, LIMIT, MailAuth, REJECTED, Result, Security, ServerName, Session, TLS,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rustls_platform_verifier::BuilderVerifierExt;
use std::sync::Arc;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, crypto::aws_lc_rs},
};

pub(super) trait Transport: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Transport for T {}
pub(super) type Stream = Box<dyn Transport>;

pub(super) async fn connect(
    connection: &Connection,
    name: ServerName<'static>,
    secret: &str,
) -> Result<Session> {
    let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| TLS)?
        .with_platform_verifier()
        .map_err(|_| TLS)?
        .with_no_client_auth();
    let tcp = TcpStream::connect((connection.host.as_str(), connection.port.get()))
        .await
        .map_err(|_| "native.plugins.networkFailed")?;
    let tcp = match connection.security {
        Security::StartTls => Wire::new(tcp).upgrade().await.map_err(|_| TLS)?,
        Security::Tls => tcp,
    };
    let tls = TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .map_err(|_| TLS)?;
    let mut wire = Wire::new(Box::new(tls) as Stream);
    if matches!(connection.security, Security::Tls) {
        wire.status().await?;
    }
    wire.authenticate(connection, secret).await?;
    Ok(Session::new(wire))
}

pub(super) struct Wire<S>(BufReader<S>);

impl<S: Transport> Wire<S> {
    pub(super) fn new(stream: S) -> Self {
        Self(BufReader::new(stream))
    }

    async fn line(&mut self, limit: u64) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let n = (&mut self.0)
            .take(limit)
            .read_until(b'\n', &mut bytes)
            .await
            .map_err(|_| FAILED)?;
        if !bytes.ends_with(b"\r\n") {
            return Err(if n as u64 == limit { LIMIT } else { FAILED }.into());
        }
        bytes.truncate(n - 2);
        Ok(bytes)
    }

    pub(super) async fn data(&mut self, limit: u64) -> Result<Option<Vec<u8>>> {
        let mut line = self.line(limit).await?;
        if line == b"." {
            return Ok(None);
        }
        if line.first() == Some(&b'.') {
            line.remove(0);
        }
        Ok(Some(line))
    }

    async fn status(&mut self) -> Result<String> {
        let line = String::from_utf8(self.line(4096).await?).map_err(|_| FAILED)?;
        if line.contains(char::is_control) {
            return Err(FAILED.into());
        }
        match line.split_once(' ').unwrap_or((&line, "")) {
            ("+OK", text) => Ok(text.into()),
            ("-ERR", _) => Err(REJECTED.into()),
            _ => Err(FAILED.into()),
        }
    }

    async fn send(&mut self, command: &str) -> Result<()> {
        if command.len() > 16384 || command.contains(char::is_control) {
            return Err(FAILED.into());
        }
        self.0
            .write_all(format!("{command}\r\n").as_bytes())
            .await
            .map_err(|_| FAILED)?;
        self.0.flush().await.map_err(|_| FAILED.into())
    }

    pub(super) async fn command(&mut self, command: &str) -> Result<String> {
        self.send(command).await?;
        self.status().await
    }

    pub(super) async fn lines(&mut self) -> Result<Vec<String>> {
        let mut lines = Vec::new();
        let mut size = 0;
        while let Some(bytes) = self.data(4096).await? {
            size += bytes.len();
            if lines.len() >= 2048 || size > 128 * 1024 {
                return Err(LIMIT.into());
            }
            lines.push(String::from_utf8(bytes).map_err(|_| FAILED)?);
        }
        Ok(lines)
    }

    pub(super) async fn capabilities(&mut self) -> Result<Vec<String>> {
        self.command("CAPA").await?;
        self.lines().await
    }

    pub(super) async fn upgrade(mut self) -> Result<S> {
        self.status().await?;
        self.command("STLS").await?;
        // Never feed buffered plaintext to the authenticated session.
        if !self.0.buffer().is_empty() {
            return Err(TLS.into());
        }
        Ok(self.0.into_inner())
    }

    pub(super) async fn authenticate(
        &mut self,
        connection: &Connection,
        secret: &str,
    ) -> Result<()> {
        if secret.is_empty() || secret.contains(char::is_control) {
            return Err(AUTH.into());
        }
        let caps = match self.capabilities().await {
            Ok(caps) => caps,
            Err(e) if e == REJECTED => Vec::new(),
            Err(e) => return Err(e),
        };
        let sasl = |method: &str| {
            caps.iter().any(|line| {
                let mut fields = line.split_ascii_whitespace();
                fields
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case("SASL"))
                    && fields.any(|s| s.eq_ignore_ascii_case(method))
            })
        };
        let user = &connection.username;
        let (method, payload) = match connection.auth {
            MailAuth::Password if sasl("PLAIN") => ("PLAIN", format!("\0{user}\0{secret}")),
            MailAuth::Password => {
                self.command(&format!("USER {user}"))
                    .await
                    .map_err(|_| AUTH)?;
                self.command(&format!("PASS {secret}"))
                    .await
                    .map_err(|_| AUTH)?;
                return Ok(());
            }
            MailAuth::Oauth | MailAuth::Xoauth2 if sasl("XOAUTH2") => (
                "XOAUTH2",
                format!("user={user}\x01auth=Bearer {secret}\x01\x01"),
            ),
            _ => return Err(AUTH.into()),
        };
        self.send(&format!("AUTH {method}")).await?;
        let challenge = self.line(4096).await?;
        if challenge != b"+ " && challenge != b"+" {
            return Err(AUTH.into());
        }
        self.command(&STANDARD.encode(payload))
            .await
            .map_err(|_| AUTH)?;
        Ok(())
    }
}
