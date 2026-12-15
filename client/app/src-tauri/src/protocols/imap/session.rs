use super::{
    AUTH, Auth, CHANGED, Connection, FAILED, LIMIT, MAX_RAW, Result, STANDARD, Security,
    ServerName, TLS, bounded, quoted,
};
use base64::Engine as _;
use imap_codec::{
    GreetingCodec, ResponseCodec,
    fragmentizer::{FragmentInfo, Fragmentizer, LineEnding},
    imap_types::response::{Capability, Code, Data, GreetingKind, Response, Status, StatusKind},
};
use rustls_platform_verifier::BuilderVerifierExt;
use std::{num::NonZeroU32, sync::Arc};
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

pub(super) async fn connect(connection: &Connection, secret: &str) -> Result<Session<Stream>> {
    let name = ServerName::try_from(connection.host.clone()).map_err(|_| TLS)?;
    let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| TLS)?
        .with_platform_verifier()
        .map_err(|_| TLS)?
        .with_no_client_auth();
    let tcp = bounded(TcpStream::connect((
        connection.host.as_str(),
        connection.port.get(),
    )))
    .await?
    .map_err(|_| "native.plugins.networkFailed")?;
    let tcp = match connection.security {
        Security::StartTls => bounded(Session::new(tcp).upgrade())
            .await?
            .map_err(|_| TLS)?,
        Security::Tls => tcp,
    };
    // Never carry pre-upgrade capabilities or buffered plaintext into the TLS session.
    let stream = bounded(TlsConnector::from(Arc::new(config)).connect(name, tcp))
        .await?
        .map_err(|_| TLS)?;
    let mut session = Session::new(Box::new(stream) as Stream);
    if matches!(connection.security, Security::Tls) {
        bounded(session.greeting()).await??;
    }
    bounded(session.authenticate(connection, secret)).await??;
    Ok(session)
}

pub(super) struct Session<S> {
    pub(super) io: BufReader<S>,
    frames: Fragmentizer,
    remaining: usize,
    responses: usize,
    pub(super) validity: Option<NonZeroU32>,
    pub(super) mailbox: Option<String>,
}

#[derive(Default)]
struct Capabilities {
    starttls: bool,
    plain: bool,
    xoauth2: bool,
    login_disabled: bool,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Session<S> {
    pub(super) fn new(io: S) -> Self {
        Self {
            io: BufReader::new(io),
            frames: Fragmentizer::new((MAX_RAW + 65536) as u32),
            remaining: 2 * MAX_RAW,
            responses: 0,
            validity: None,
            mailbox: None,
        }
    }

    pub(super) async fn line(&mut self, limit: usize) -> Result<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            let bytes = bounded(self.io.fill_buf()).await?.map_err(|_| FAILED)?;
            if bytes.is_empty() {
                return Err(FAILED.into());
            }
            let n = bytes
                .iter()
                .position(|&b| b == b'\n')
                .map_or(bytes.len(), |i| i + 1);
            if line.len() + n > limit {
                return Err(LIMIT.into());
            }
            line.extend_from_slice(&bytes[..n]);
            self.io.consume(n);
            if line.ends_with(b"\n") {
                if !line.ends_with(b"\r\n") {
                    return Err(FAILED.into());
                }
                return Ok(line);
            }
        }
    }

    async fn frame(&mut self) -> Result<()> {
        self.responses += 1;
        if self.responses > 2048 {
            return Err(LIMIT.into());
        }
        let mut buf = [0; 8192];
        let mut literal = 0;
        loop {
            let fragment = self.frames.progress();
            if self.frames.is_max_message_size_exceeded() {
                return Err(LIMIT.into());
            }
            match fragment {
                None if literal == 0 => {
                    let line = self.line(self.remaining.min(MAX_RAW + 65536)).await?;
                    self.remaining -= line.len();
                    self.frames.enqueue_bytes(&line);
                }
                None => {
                    let size = usize::min(literal, buf.len());
                    let n = bounded(self.io.read(&mut buf[..size]))
                        .await?
                        .map_err(|_| FAILED)?;
                    literal -= n;
                    if n == 0 {
                        return Err(FAILED.into());
                    }
                    self.remaining = self.remaining.checked_sub(n).ok_or(LIMIT)?;
                    self.frames.enqueue_bytes(&buf[..n]);
                }
                Some(FragmentInfo::Line {
                    ending: LineEnding::Lf,
                    ..
                }) => return Err(FAILED.into()),
                Some(FragmentInfo::Line {
                    announcement: Some(info),
                    ..
                }) => {
                    literal = info.length as usize;
                    if literal > MAX_RAW {
                        return Err(LIMIT.into());
                    }
                }
                Some(_) if self.frames.is_message_complete() => return Ok(()),
                Some(_) => (),
            }
        }
    }

    async fn greeting(&mut self) -> Result<()> {
        self.frame().await?;
        let greeting = self
            .frames
            .decode_message(&GreetingCodec::new())
            .map_err(|_| FAILED)?;
        if greeting.kind != GreetingKind::Ok {
            return Err(FAILED.into());
        }
        Ok(())
    }

    pub(super) async fn send(&mut self, line: &str) -> Result<()> {
        for mut bytes in [line.as_bytes(), b"\r\n"] {
            while !bytes.is_empty() {
                let n = bounded(self.io.write(bytes)).await?.map_err(|_| FAILED)?;
                if n == 0 {
                    return Err(FAILED.into());
                }
                bytes = &bytes[n..];
            }
        }
        bounded(self.io.flush()).await?.map_err(|_| FAILED.into())
    }

    pub(super) fn reset_budget(&mut self) {
        self.remaining = 2 * MAX_RAW;
        self.responses = 0;
    }

    pub(super) async fn command(
        &mut self,
        command: &str,
        data: impl FnMut(Data<'_>) -> Result<()>,
    ) -> Result<()> {
        self.send(command).await?;
        self.finish(command.split_once(' ').ok_or(FAILED)?.0, data)
            .await
    }

    async fn finish(
        &mut self,
        tag: &str,
        mut data: impl FnMut(Data<'_>) -> Result<()>,
    ) -> Result<()> {
        loop {
            self.frame().await?;
            match self
                .frames
                .decode_message(&ResponseCodec::new())
                .map_err(|_| FAILED)?
            {
                // An interleaved FETCH or LIST can also shift a pending search window.
                Response::Data(Data::Expunge(_)) => return Err(CHANGED.into()),
                Response::Data(value) => data(value)?,
                Response::Status(status) => {
                    match status.code() {
                        Some(Code::UidNotSticky) => return Err(CHANGED.into()),
                        Some(Code::UidValidity(id)) => {
                            if self.validity.is_some_and(|old| old != *id) {
                                return Err(CHANGED.into());
                            }
                            self.validity = Some(*id);
                        }
                        _ => (),
                    }
                    match status {
                        Status::Tagged(reply)
                            if reply.tag.as_ref() == tag && reply.body.kind == StatusKind::Ok =>
                        {
                            return Ok(());
                        }
                        Status::Untagged(reply) if reply.kind == StatusKind::Ok => (),
                        _ => return Err(FAILED.into()),
                    }
                }
                _ => return Err(FAILED.into()),
            }
        }
    }

    async fn capabilities(&mut self) -> Result<Capabilities> {
        let mut caps = None;
        self.command("C CAPABILITY", |data| {
            if let Data::Capability(values) = data {
                let mut result = Capabilities::default();
                for cap in values {
                    match cap {
                        Capability::StartTls => result.starttls = true,
                        Capability::LoginDisabled => result.login_disabled = true,
                        Capability::Auth(method)
                            if method.as_ref().eq_ignore_ascii_case("PLAIN") =>
                        {
                            result.plain = true
                        }
                        Capability::Auth(method)
                            if method.as_ref().eq_ignore_ascii_case("XOAUTH2") =>
                        {
                            result.xoauth2 = true
                        }
                        _ => (),
                    }
                }
                if caps.replace(result).is_some() {
                    return Err(FAILED.into());
                }
            }
            Ok(())
        })
        .await?;
        caps.ok_or_else(|| FAILED.into())
    }

    pub(super) async fn upgrade(mut self) -> Result<S> {
        self.greeting().await?;
        if !self.capabilities().await?.starttls {
            return Err(TLS.into());
        }
        self.command("T STARTTLS", |_| Ok(())).await?;
        Ok(self.io.into_inner())
    }

    pub(super) async fn authenticate(
        &mut self,
        connection: &Connection,
        secret: &str,
    ) -> Result<()> {
        let caps = self.capabilities().await?;
        let user = &connection.username;
        if secret.is_empty() || secret.contains(char::is_control) {
            return Err(AUTH.into());
        }
        let (mechanism, payload) = match connection.auth {
            Auth::Xoauth2 | Auth::Oauth if caps.xoauth2 => (
                "XOAUTH2",
                format!("user={user}\x01auth=Bearer {secret}\x01\x01"),
            ),
            Auth::Password if caps.plain => ("PLAIN", format!("\0{user}\0{secret}")),
            Auth::Password if !caps.login_disabled => {
                let login = format!("A LOGIN {} {}", quoted(user)?, quoted(secret)?);
                return self
                    .command(&login, |_| Ok(()))
                    .await
                    .map_err(|_| AUTH.into());
            }
            _ => return Err(AUTH.into()),
        };
        self.send(&format!("A AUTHENTICATE {mechanism}")).await?;
        self.frame().await?;
        if !matches!(
            self.frames.decode_message(&ResponseCodec::new()),
            Ok(Response::CommandContinuationRequest(_))
        ) {
            return Err(AUTH.into());
        }
        self.send(&STANDARD.encode(payload)).await?;
        self.finish("A", |_| Ok(())).await.map_err(|_| AUTH.into())
    }

    pub(super) async fn examine(&mut self, mailbox: &str) -> Result<NonZeroU32> {
        if self.mailbox.as_deref() == Some(mailbox) {
            return self.validity.ok_or_else(|| CHANGED.into());
        }
        self.examine_count(mailbox)
            .await
            .map(|(validity, _)| validity)
    }

    pub(super) async fn examine_count(
        &mut self,
        mailbox: &str,
    ) -> Result<(NonZeroU32, Option<u32>)> {
        self.mailbox = None;
        self.validity = None;
        let mut count = None;
        self.command(&format!("E EXAMINE {}", quoted(mailbox)?), |data| {
            if let Data::Exists(n) = data {
                count = Some(n);
            }
            Ok(())
        })
        .await?;
        self.mailbox = Some(mailbox.to_owned());
        Ok((self.validity.ok_or(CHANGED)?, count))
    }
}
