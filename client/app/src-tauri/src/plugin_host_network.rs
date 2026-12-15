use super::{
    CANCELLED, CancellationToken, Deserialize, HashMap, LIMIT, Mutex, STANDARD, Value, json,
};
use base64::Engine as _;
use rustls_platform_verifier::BuilderVerifierExt;
use std::{
    collections::VecDeque,
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    net::TcpStream,
    sync::{Mutex as AsyncMutex, RwLock},
    time::{Instant, timeout, timeout_at},
};
use tokio_rustls::{
    TlsConnector,
    rustls::{
        ClientConfig, ConfigBuilder,
        client::WantsClientCert,
        crypto::aws_lc_rs,
        pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject},
    },
};

type ClientBuilder = ConfigBuilder<ClientConfig, WantsClientCert>;
const INVALID: &str = "ipc_invalid_arguments";
const ERROR: &str = "native.plugins.networkFailed";
const TLS_ERROR: &str = "native.plugins.tlsFailed";
const TOO_LARGE: &str = "native.plugins.networkLimit";
const BLOCKED: &str = "native.plugins.testNetworkBlocked";
const MAX_SOCKETS: usize = 8;
const TIMEOUT: Duration = Duration::from_secs(30);
type Responses = HashMap<String, crate::plugin_checks::HttpFixture>;

pub(crate) struct Admission {
    pub(crate) responses: Option<Responses>,
    _lease: Option<crate::plugin_actions::RequestLease>,
}

pub(crate) fn admit(
    context: &crate::ai_executor::Context,
    plugin: &str,
    test_id: Option<&str>,
    revisions: &crate::plugin_actions::Revisions,
    incarnations: &crate::plugin_actions::Incarnations,
) -> Result<Admission, String> {
    let crate::ai_executor::Context {
        app,
        window,
        scope,
        authorization,
    } = context;
    if let Some(id) = test_id {
        let responses = crate::plugin_changes::responses(app, window, scope, id, plugin)?;
        return Ok(Admission {
            responses: Some(responses),
            _lease: None,
        });
    }
    crate::workspaces::with_retained_session(app, window, authorization, |location| {
        let root = crate::files::local_root(app, location)?.ok_or(super::ERROR)?;
        super::authorize_plugin(
            &root,
            plugin,
            crate::plugin_recovery::blocked(app, scope, plugin),
        )?;
        let lease = crate::plugin_actions::lease_request(
            app,
            scope,
            &root,
            plugin,
            revisions,
            incarnations,
        )?;
        Ok(Admission {
            responses: None,
            _lease: Some(lease),
        })
    })
}

#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    #[serde(rename = "socketConnect")]
    Connect {
        host: String,
        port: u16,
        tls: bool,
        timeout_ms: Option<u64>,
        #[serde(default)]
        alpn_protocols: Vec<String>,
        client_identity: Option<ClientIdentity>,
    },
    #[serde(rename = "socketStartTls")]
    StartTls {
        socket_id: String,
        timeout_ms: Option<u64>,
        #[serde(default)]
        alpn_protocols: Vec<String>,
        client_identity: Option<ClientIdentity>,
    },
    #[serde(rename = "socketRead")]
    Read {
        socket_id: String,
        max_bytes: usize,
        timeout_ms: Option<u64>,
    },
    #[serde(rename = "socketWrite")]
    Write {
        socket_id: String,
        data_base64: String,
        timeout_ms: Option<u64>,
    },
    #[serde(rename = "socketClose")]
    Close { socket_id: String },
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClientIdentity {
    certificate_credential: String,
    private_key_credential: String,
}

struct TlsOptions {
    protocols: Vec<String>,
    identity: Option<ClientIdentity>,
}

impl TlsOptions {
    fn new(protocols: Vec<String>, identity: Option<ClientIdentity>) -> Result<Self, String> {
        // ALPN uses a u16 vector of non-empty u8-length-prefixed byte strings.
        if protocols.iter().any(|p| p.is_empty() || p.len() > 255)
            || protocols.iter().map(|p| p.len() + 1).sum::<usize>() > 65533
        {
            return Err(INVALID.into());
        }
        if let Some(names) = &identity {
            super::identifier(&names.certificate_credential)?;
            super::identifier(&names.private_key_credential)?;
        }
        Ok(Self {
            protocols,
            identity,
        })
    }

    async fn connector<F: Future<Output = Result<Value, String>>>(
        &self,
        credential: impl Fn(String) -> F,
    ) -> Result<TlsConnector, String> {
        let pem = if let Some(names) = &self.identity {
            let chain = credential(names.certificate_credential.clone()).await?;
            let key = credential(names.private_key_credential.clone()).await?;
            Some((chain, key))
        } else {
            None
        };
        self.configure(tls_builder()?, pem)
    }

    fn configure(
        &self,
        builder: ClientBuilder,
        pem: Option<(Value, Value)>,
    ) -> Result<TlsConnector, String> {
        let mut config = match pem {
            Some((chain, key)) => {
                let certificates =
                    CertificateDer::pem_slice_iter(chain.as_str().ok_or(TLS_ERROR)?.as_bytes())
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|_| TLS_ERROR)?;
                let key = PrivateKeyDer::from_pem_slice(key.as_str().ok_or(TLS_ERROR)?.as_bytes())
                    .map_err(|_| TLS_ERROR)?;
                builder
                    .with_client_auth_cert(certificates, key)
                    .map_err(|_| TLS_ERROR)?
            }
            None => builder.with_no_client_auth(),
        };
        config.alpn_protocols = self
            .protocols
            .iter()
            .map(|p| p.as_bytes().to_vec())
            .collect();
        Ok(TlsConnector::from(Arc::new(config)))
    }
}

async fn bounded<T>(
    timeout_ms: Option<u64>,
    work: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    match timeout_ms {
        None => work.await,
        Some(ms @ 1..=86_400_000) => timeout(Duration::from_millis(ms), work)
            .await
            .map_err(|_| "native.plugins.protocolTimeout")?,
        _ => Err(INVALID.into()),
    }
}

#[derive(Default)]
pub(crate) struct Network {
    stopped: CancellationToken,
    sockets: Mutex<HashMap<String, Arc<Socket>>>,
}

impl Network {
    pub(crate) fn interrupt(&self, id: &str) {
        if let Ok(socket) = self.socket(id) {
            socket.closed.cancel();
        }
    }

    pub(crate) fn stop(&self) {
        self.stopped.cancel();
        if let Ok(mut sockets) = self.sockets.lock() {
            sockets.clear();
        }
    }

    #[cfg(test)]
    pub(crate) async fn execute(
        &self,
        request: Request,
        responses: Option<&Responses>,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        self.execute_with_credentials(request, responses, cancel, |_| async {
            panic!("unexpected device credential lookup")
        })
        .await
    }

    pub(crate) async fn execute_with_credentials<F: Future<Output = Result<Value, String>>>(
        &self,
        request: Request,
        responses: Option<&Responses>,
        cancel: &CancellationToken,
        credential: impl Fn(String) -> F,
    ) -> Result<Value, String> {
        let discard_on_error = match &request {
            Request::Write { socket_id, .. } | Request::StartTls { socket_id, .. } => {
                Some(socket_id.clone())
            }
            _ => None,
        };
        let result = self.dispatch(request, responses, cancel, credential).await;
        // A partial frame or failed TLS handshake must never be followed by plaintext.
        if result.is_err()
            && let Some(id) = discard_on_error
        {
            self.close(&id)?;
        }
        result
    }

    fn close(&self, id: &str) -> Result<(), String> {
        if let Some(socket) = self.sockets.lock().map_err(|_| ERROR)?.remove(id) {
            socket.closed.cancel();
        }
        Ok(())
    }

    async fn dispatch<F: Future<Output = Result<Value, String>>>(
        &self,
        request: Request,
        responses: Option<&Responses>,
        cancel: &CancellationToken,
        credential: impl Fn(String) -> F,
    ) -> Result<Value, String> {
        if cancel.is_cancelled() || self.stopped.is_cancelled() {
            return Err(CANCELLED.into());
        }
        let fixture = responses.is_some();
        match request {
            Request::Connect {
                host,
                port,
                tls,
                alpn_protocols,
                client_identity,
                timeout_ms,
            } => {
                if port == 0 || host.len() > 253 {
                    return Err(ERROR.into());
                }
                let name = ServerName::try_from(host.clone()).map_err(|_| ERROR)?;
                if self.sockets.lock().map_err(|_| ERROR)?.len() >= MAX_SOCKETS {
                    return Err(TOO_LARGE.into());
                }
                let options = TlsOptions::new(alpn_protocols, client_identity)?;
                if !tls && (!options.protocols.is_empty() || options.identity.is_some()) {
                    return Err(INVALID.into());
                }
                // Do not drop a pending device storage request when network I/O is cancelled.
                let connector = if tls && !fixture {
                    Some(options.connector(credential).await?)
                } else {
                    None
                };
                let open = async {
                    let io = Io::open(&host, port, tls, responses, timeout_ms).await?;
                    if tls {
                        io.secure(name.clone(), connector, &options, timeout_ms, false)
                            .await
                    } else {
                        Ok((io, None))
                    }
                };
                let (io, alpn) = self
                    .run(cancel, &self.stopped, bounded(timeout_ms, open))
                    .await?;
                let id = uuid::Uuid::new_v4().to_string();
                let mut sockets = self.sockets.lock().map_err(|_| ERROR)?;
                if self.stopped.is_cancelled() {
                    return Err(CANCELLED.into());
                }
                if sockets.len() >= MAX_SOCKETS {
                    return Err(TOO_LARGE.into());
                }
                sockets.insert(
                    id.clone(),
                    Arc::new(Socket::new(io, (!tls).then_some(name))),
                );
                Ok(json!({"socketId":id,"alpnProtocol":alpn}))
            }
            Request::StartTls {
                socket_id,
                timeout_ms,
                alpn_protocols,
                client_identity,
            } => {
                let socket = self.socket(&socket_id)?;
                let mut guard = socket.io.try_write().map_err(|_| ERROR)?;
                let connection = guard.take().ok_or(TLS_ERROR)?;
                let name = connection.upgrade_name.ok_or(TLS_ERROR)?;
                if matches!(connection.io, Io::Fixture(_)) != fixture {
                    return Err(BLOCKED.into());
                }
                if socket.closed.is_cancelled() {
                    return Err(CANCELLED.into());
                }
                let options = TlsOptions::new(alpn_protocols, client_identity)?;
                let connector = if fixture {
                    None
                } else {
                    Some(options.connector(credential).await?)
                };
                let upgrade = connection
                    .io
                    .secure(name, connector, &options, timeout_ms, true);
                let (io, alpn) = self
                    .run(cancel, &socket.closed, bounded(timeout_ms, upgrade))
                    .await?;
                *guard = Some(Connection {
                    io,
                    upgrade_name: None,
                });
                Ok(json!({"alpnProtocol":alpn}))
            }
            Request::Close { socket_id } => {
                self.close(&socket_id)?;
                Ok(Value::Null)
            }
            Request::Read {
                socket_id,
                max_bytes,
                timeout_ms,
            } => {
                if max_bytes == 0 {
                    return Err(ERROR.into());
                }
                if max_bytes > LIMIT {
                    return Err(TOO_LARGE.into());
                }
                let socket = self.socket(&socket_id)?;
                let guard = socket.io.try_read().map_err(|_| ERROR)?;
                let io = &guard.as_ref().ok_or(ERROR)?.io;
                let bytes = self
                    .run(
                        cancel,
                        &socket.closed,
                        io.read(max_bytes, fixture, timeout_ms),
                    )
                    .await?;
                Ok(json!({"dataBase64":bytes.map(|bytes|STANDARD.encode(bytes))}))
            }
            Request::Write {
                socket_id,
                data_base64,
                timeout_ms,
            } => {
                let socket = self.socket(&socket_id)?;
                let bytes = decode(&data_base64)?;
                let guard = socket.io.try_read().map_err(|_| ERROR)?;
                let io = &guard.as_ref().ok_or(ERROR)?.io;
                self.run(
                    cancel,
                    &socket.closed,
                    io.write(&bytes, fixture, timeout_ms),
                )
                .await?;
                Ok(Value::Null)
            }
        }
    }

    async fn run<T>(
        &self,
        cancel: &CancellationToken,
        closed: &CancellationToken,
        work: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        tokio::select! { biased;
            _ = cancel.cancelled() => Err(CANCELLED.into()),
            _ = self.stopped.cancelled() => Err(CANCELLED.into()),
            _ = closed.cancelled() => Err(CANCELLED.into()),
            result = work => result,
        }
    }

    fn socket(&self, id: &str) -> Result<Arc<Socket>, String> {
        self.sockets
            .lock()
            .map_err(|_| ERROR)?
            .get(id)
            .cloned()
            .ok_or_else(|| ERROR.into())
    }
}

fn decode(value: &str) -> Result<Vec<u8>, String> {
    if value.len() > LIMIT.div_ceil(3) * 4 {
        return Err(TOO_LARGE.into());
    }
    let bytes = STANDARD.decode(value).map_err(|_| ERROR)?;
    if bytes.len() > LIMIT {
        return Err(TOO_LARGE.into());
    }
    Ok(bytes)
}

struct Socket {
    io: RwLock<Option<Connection>>,
    closed: CancellationToken,
}
struct Connection {
    io: Io,
    upgrade_name: Option<ServerName<'static>>,
}
impl Socket {
    fn new(io: Io, upgrade_name: Option<ServerName<'static>>) -> Self {
        Self {
            io: RwLock::new(Some(Connection { io, upgrade_name })),
            closed: CancellationToken::new(),
        }
    }
}
pub(crate) trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}
type Transport = Box<dyn Stream>;
enum Io {
    Live {
        reader: AsyncMutex<tokio::io::ReadHalf<Transport>>,
        writer: AsyncMutex<tokio::io::WriteHalf<Transport>>,
        progress: Progress,
    },
    Fixture(Fixture),
}

struct Fixture {
    script: Mutex<Script>,
    reader: AsyncMutex<()>,
    written: tokio::sync::Notify,
}

impl Fixture {
    async fn read(&self, max: usize) -> Result<Option<Vec<u8>>, String> {
        let _reader = self.reader.try_lock().map_err(|_| ERROR)?;
        loop {
            {
                let mut script = self.script.lock().map_err(|_| ERROR)?;
                if !matches!(script.steps.front(), Some(Step::WaitForWrite(_))) {
                    return script.read(max);
                }
            }
            self.written.notified().await;
        }
    }

    fn write(&self, bytes: &[u8]) -> Result<(), String> {
        let mut script = self.script.lock().map_err(|_| ERROR)?;
        match script.steps.front() {
            Some(Step::WaitForWrite(expected)) if expected == bytes => self.written.notify_one(),
            Some(Step::Write(expected)) if expected == bytes => {}
            _ => return Err(BLOCKED.into()),
        }
        script.steps.pop_front();
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Read,
    Write,
}

// TLS may transfer part of a record without completing a plaintext read or flush.
#[derive(Clone)]
pub(crate) struct Progress(Arc<Mutex<[Instant; 2]>>);

impl Progress {
    fn mark(&self, direction: Direction) {
        self.0.lock().unwrap_or_else(|e| e.into_inner())[direction as usize] = Instant::now();
    }

    async fn transfer<T>(
        &self,
        timeout_ms: Option<u64>,
        direction: Direction,
        operation: impl Future<Output = io::Result<T>>,
    ) -> Result<T, String> {
        if timeout_ms.is_some() {
            bounded(timeout_ms, async {
                operation.await.map_err(|_| ERROR.into())
            })
            .await
        } else {
            self.idle(TIMEOUT, Some(direction), operation)
                .await
                .ok_or(ERROR)?
                .map_err(|_| ERROR.into())
        }
    }

    pub(crate) async fn until_idle<T, E>(
        &self,
        operation: impl Future<Output = Result<T, E>>,
        failure: &'static str,
    ) -> Result<T, String> {
        self.with_idle(TIMEOUT, operation)
            .await
            .ok_or(ERROR)?
            .map_err(|_| failure.into())
    }

    pub(crate) async fn with_idle<T>(
        &self,
        wait: Duration,
        operation: impl Future<Output = T>,
    ) -> Option<T> {
        self.idle(wait, None, operation).await
    }

    async fn idle<T>(
        &self,
        wait: Duration,
        direction: Option<Direction>,
        operation: impl Future<Output = T>,
    ) -> Option<T> {
        let mut operation = std::pin::pin!(operation);
        let mut deadline = Instant::now() + wait;
        loop {
            if let Ok(result) = timeout_at(deadline, &mut operation).await {
                return Some(result);
            }
            let times = *self.0.lock().ok()?;
            deadline =
                direction.map_or_else(|| times[0].max(times[1]), |d| times[d as usize]) + wait;
            if deadline <= Instant::now() {
                return None;
            }
        }
    }
}

pub(crate) struct Metered<T> {
    stream: T,
    pub(crate) progress: Progress,
}

impl<T> Metered<T> {
    pub(crate) fn new(stream: T) -> Self {
        Self {
            stream,
            progress: Progress(Arc::new(Mutex::new([Instant::now(); 2]))),
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Metered<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut self.stream).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.progress.mark(Direction::Read);
        }
        result
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Metered<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.stream).poll_write(cx, buf);
        if matches!(result, Poll::Ready(Ok(n)) if n > 0) {
            self.progress.mark(Direction::Write);
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

fn tls_builder() -> Result<ClientBuilder, String> {
    ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| TLS_ERROR)?
        .with_platform_verifier()
        .map_err(|_| TLS_ERROR.into())
}

fn tls_connector() -> Result<TlsConnector, String> {
    Ok(TlsConnector::from(Arc::new(
        tls_builder()?.with_no_client_auth(),
    )))
}

pub(crate) async fn connect_http(url: &url::Url) -> Result<(Transport, Progress), String> {
    let host = url
        .host_str()
        .ok_or(ERROR)?
        .trim_start_matches('[')
        .trim_end_matches(']');
    let port = url.port_or_known_default().ok_or(ERROR)?;
    let name = ServerName::try_from(host.to_owned()).map_err(|_| ERROR)?;
    let tls = (url.scheme() == "https").then(tls_connector).transpose()?;
    connect(host, port, name, tls).await
}

async fn connect(
    host: &str,
    port: u16,
    name: ServerName<'static>,
    tls: Option<TlsConnector>,
) -> Result<(Transport, Progress), String> {
    let tcp = Metered::new(
        timeout(TIMEOUT, TcpStream::connect((host, port)))
            .await
            .map_err(|_| ERROR)?
            .map_err(|_| ERROR)?,
    );
    let progress = tcp.progress.clone();
    let stream: Transport = if let Some(connector) = tls {
        Box::new(
            progress
                .until_idle(connector.connect(name, tcp), TLS_ERROR)
                .await?,
        )
    } else {
        Box::new(tcp)
    };
    Ok((stream, progress))
}

impl Io {
    async fn open(
        host: &str,
        port: u16,
        tls: bool,
        responses: Option<&Responses>,
        timeout_ms: Option<u64>,
    ) -> Result<Self, String> {
        if let Some(responses) = responses {
            let protocol = if tls { "TLS" } else { "TCP" };
            let response = responses
                .get(&format!("{protocol} {host}:{port}"))
                .filter(|r| r.status == 200)
                .ok_or(BLOCKED)?;
            return Ok(Self::Fixture(Fixture {
                script: Mutex::new(Script::parse(&response.body)?),
                reader: AsyncMutex::new(()),
                written: tokio::sync::Notify::new(),
            }));
        }
        let tcp = TcpStream::connect((host, port));
        let tcp = if timeout_ms.is_some() {
            tcp.await
        } else {
            timeout(TIMEOUT, tcp).await.map_err(|_| ERROR)?
        }
        .map_err(|_| ERROR)?;
        let stream = Metered::new(tcp);
        let progress = stream.progress.clone();
        Ok(Self::live(Box::new(stream), progress))
    }

    async fn secure(
        self,
        name: ServerName<'static>,
        connector: Option<TlsConnector>,
        options: &TlsOptions,
        timeout_ms: Option<u64>,
        upgrade: bool,
    ) -> Result<(Self, Option<String>), String> {
        match (self, connector) {
            (Self::Fixture(fixture), None) => {
                let alpn = fixture
                    .script
                    .lock()
                    .map_err(|_| ERROR)?
                    .negotiate(options, upgrade)?;
                Ok((Self::Fixture(fixture), alpn))
            }
            (io @ Self::Live { .. }, Some(connector)) => {
                io.handshake(name, connector, timeout_ms).await
            }
            _ => Err(BLOCKED.into()),
        }
    }

    fn live(stream: Transport, progress: Progress) -> Self {
        let (reader, writer) = tokio::io::split(stream);
        Self::Live {
            reader: AsyncMutex::new(reader),
            writer: AsyncMutex::new(writer),
            progress,
        }
    }

    async fn handshake(
        self,
        name: ServerName<'static>,
        connector: TlsConnector,
        timeout_ms: Option<u64>,
    ) -> Result<(Self, Option<String>), String> {
        let Self::Live {
            reader,
            writer,
            progress,
        } = self
        else {
            return Err(BLOCKED.into());
        };
        let stream = reader.into_inner().unsplit(writer.into_inner());
        let handshake = connector.connect(name, stream);
        let tls = if timeout_ms.is_some() {
            handshake.await.map_err(|_| TLS_ERROR)?
        } else {
            progress.until_idle(handshake, TLS_ERROR).await?
        };
        let protocol = tls
            .get_ref()
            .1
            .alpn_protocol()
            .map(|p| String::from_utf8(p.to_vec()))
            .transpose()
            .map_err(|_| TLS_ERROR)?;
        Ok((Self::live(Box::new(tls), progress), protocol))
    }

    async fn read(
        &self,
        max: usize,
        fixture: bool,
        timeout_ms: Option<u64>,
    ) -> Result<Option<Vec<u8>>, String> {
        match self {
            Self::Live {
                reader, progress, ..
            } if !fixture => {
                let mut reader = reader.try_lock().map_err(|_| ERROR)?;
                let mut bytes = vec![0; max];
                let len = progress
                    .transfer(timeout_ms, Direction::Read, reader.read(&mut bytes))
                    .await?;
                bytes.truncate(len);
                Ok((len > 0).then_some(bytes))
            }
            Self::Fixture(script) if fixture => {
                bounded(timeout_ms.or(Some(30_000)), script.read(max)).await
            }
            _ => Err(BLOCKED.into()),
        }
    }

    async fn write(
        &self,
        bytes: &[u8],
        fixture: bool,
        timeout_ms: Option<u64>,
    ) -> Result<(), String> {
        match self {
            Self::Live {
                writer, progress, ..
            } if !fixture => {
                let mut writer = writer.try_lock().map_err(|_| ERROR)?;
                progress
                    .transfer(timeout_ms, Direction::Write, async {
                        writer.write_all(bytes).await?;
                        writer.flush().await
                    })
                    .await
            }
            Self::Fixture(script) if fixture => {
                bounded(timeout_ms, async { script.write(bytes) }).await
            }
            _ => Err(BLOCKED.into()),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FixtureHandshake {
    #[serde(default)]
    alpn_protocols: Vec<String>,
    client_identity: Option<ClientIdentity>,
    alpn_protocol: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Step<T> {
    Read(T),
    Write(T),
    WaitForWrite(T),
    Tls(FixtureHandshake),
}
struct Script {
    steps: VecDeque<Step<Vec<u8>>>,
    offset: usize,
}
impl Script {
    fn parse(body: &str) -> Result<Self, String> {
        let encoded: Vec<Step<String>> = serde_json::from_str(body).map_err(|_| BLOCKED)?;
        let mut steps = VecDeque::new();
        for step in encoded {
            steps.push_back(match step {
                Step::Read(data) => Step::Read(decode(&data)?),
                Step::Write(data) => Step::Write(decode(&data)?),
                Step::WaitForWrite(data) => Step::WaitForWrite(decode(&data)?),
                Step::Tls(tls) => Step::Tls(tls),
            });
        }
        Ok(Self { steps, offset: 0 })
    }
    fn negotiate(&mut self, options: &TlsOptions, upgrade: bool) -> Result<Option<String>, String> {
        if !upgrade
            && options.protocols.is_empty()
            && options.identity.is_none()
            && !matches!(self.steps.front(), Some(Step::Tls(_)))
        {
            return Ok(None);
        }
        let Some(Step::Tls(tls)) = self.steps.pop_front() else {
            return Err(BLOCKED.into());
        };
        if tls.alpn_protocols != options.protocols
            || tls.client_identity != options.identity
            || tls
                .alpn_protocol
                .as_ref()
                .is_some_and(|p| !options.protocols.contains(p))
        {
            return Err(BLOCKED.into());
        }
        Ok(tls.alpn_protocol)
    }
    fn read(&mut self, max: usize) -> Result<Option<Vec<u8>>, String> {
        while let Some(step) = self.steps.front() {
            let Step::Read(data) = step else {
                return Err(BLOCKED.into());
            };
            let end = (self.offset + max).min(data.len());
            let chunk = data[self.offset..end].to_vec();
            self.offset = end;
            if end == data.len() {
                self.steps.pop_front();
                self.offset = 0;
            }
            if !chunk.is_empty() {
                return Ok(Some(chunk));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
#[path = "plugin_host_network_tests.rs"]
mod tests;
