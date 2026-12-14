use super::{
    BTreeMap, CANCELLED, CancellationToken, Deserialize, HashMap, LIMIT, Mutex, STANDARD, Value,
    http_bytes, json, validate_http,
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
    sync::Mutex as AsyncMutex,
    time::{Instant, timeout, timeout_at},
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, crypto::aws_lc_rs, pki_types::ServerName},
};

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
    HttpBytes {
        url: String,
        method: Option<String>,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        body_base64: Option<String>,
    },
    SocketConnect {
        host: String,
        port: u16,
        tls: bool,
    },
    SocketRead {
        socket_id: String,
        max_bytes: usize,
    },
    SocketWrite {
        socket_id: String,
        data_base64: String,
    },
    SocketClose {
        socket_id: String,
    },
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

    pub(crate) async fn execute(
        &self,
        request: Request,
        responses: Option<&Responses>,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        let writing = match &request {
            Request::SocketWrite { socket_id, .. } => Some(socket_id.clone()),
            _ => None,
        };
        let result = tokio::select! { biased;
            _ = cancel.cancelled() => Err(CANCELLED.into()),
            _ = self.stopped.cancelled() => Err(CANCELLED.into()),
            result = self.dispatch(request,responses) => result,
        };
        // A failed write can leave a partial frame on the wire.
        if result.is_err()
            && let Some(id) = writing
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

    async fn dispatch(
        &self,
        request: Request,
        responses: Option<&Responses>,
    ) -> Result<Value, String> {
        match request {
            Request::HttpBytes {
                url,
                method,
                headers,
                body_base64,
            } => {
                let body = body_base64.as_deref().map(decode).transpose()?;
                if let Some(responses) = responses {
                    let (_, method) =
                        validate_http(&url, method.as_deref(), &headers).map_err(|_| ERROR)?;
                    let response = responses
                        .get(&format!("BYTES {method} {url}"))
                        .ok_or(BLOCKED)?;
                    decode(&response.body)?;
                    return Ok(json!({"status":response.status,"bodyBase64":response.body}));
                }
                let (status, bytes) =
                    http_bytes(url, method, headers, body).await.map_err(|e| {
                        if e == "native.plugins.tooLarge" {
                            TOO_LARGE
                        } else {
                            ERROR
                        }
                    })?;
                Ok(json!({"status":status,"bodyBase64":STANDARD.encode(bytes)}))
            }
            Request::SocketConnect { host, port, tls } => {
                if port == 0 || host.len() > 253 {
                    return Err(ERROR.into());
                }
                if self.sockets.lock().map_err(|_| ERROR)?.len() >= MAX_SOCKETS {
                    return Err(TOO_LARGE.into());
                }
                let name = ServerName::try_from(host.clone()).map_err(|_| ERROR)?;
                let io = match responses {
                    Some(responses) => {
                        let protocol = if tls { "TLS" } else { "TCP" };
                        let response = responses
                            .get(&format!("{protocol} {host}:{port}"))
                            .filter(|r| r.status == 200)
                            .ok_or(BLOCKED)?;
                        Io::Fixture(Mutex::new(Script::parse(&response.body)?))
                    }
                    None => {
                        let (stream, progress) =
                            connect(&host, port, name, tls.then(tls_connector).transpose()?)
                                .await?;
                        Io::Live(AsyncMutex::new(stream), progress)
                    }
                };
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
                    Arc::new(Socket {
                        io,
                        closed: CancellationToken::new(),
                    }),
                );
                Ok(json!({"socketId":id}))
            }
            Request::SocketClose { socket_id } => {
                self.close(&socket_id)?;
                Ok(Value::Null)
            }
            Request::SocketRead {
                socket_id,
                max_bytes,
            } => {
                if max_bytes == 0 {
                    return Err(ERROR.into());
                }
                if max_bytes > LIMIT {
                    return Err(TOO_LARGE.into());
                }
                let socket = self.socket(&socket_id)?;
                let bytes = tokio::select! {biased;
                    _ = socket.closed.cancelled() => return Err(CANCELLED.into()),
                    result = socket.io.read(max_bytes, responses.is_some()) => result?,
                };
                Ok(json!({"dataBase64":bytes.map(|bytes|STANDARD.encode(bytes))}))
            }
            Request::SocketWrite {
                socket_id,
                data_base64,
            } => {
                let socket = self.socket(&socket_id)?;
                let bytes = decode(&data_base64)?;
                tokio::select! {biased;
                    _ = socket.closed.cancelled() => return Err(CANCELLED.into()),
                    result = socket.io.write(&bytes, responses.is_some()) => result?,
                }
                Ok(Value::Null)
            }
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
    io: Io,
    closed: CancellationToken,
}
pub(crate) trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}
type Transport = Box<dyn Stream>;
enum Io {
    Live(AsyncMutex<Transport>, Progress),
    Fixture(Mutex<Script>),
}

// TLS may transfer part of a record without completing a plaintext read or flush.
#[derive(Clone)]
pub(crate) struct Progress(Arc<Mutex<Instant>>);

impl Progress {
    fn mark(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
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
        let mut operation = std::pin::pin!(operation);
        let mut deadline = Instant::now() + wait;
        loop {
            if let Ok(result) = timeout_at(deadline, &mut operation).await {
                return Some(result);
            }
            deadline = *self.0.lock().ok()? + wait;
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
            progress: Progress(Arc::new(Mutex::new(Instant::now()))),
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
            self.progress.mark();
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
            self.progress.mark();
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

fn tls_connector() -> Result<TlsConnector, String> {
    let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| TLS_ERROR)?
        .with_platform_verifier()
        .map_err(|_| TLS_ERROR)?
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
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
    async fn read(&self, max: usize, fixture: bool) -> Result<Option<Vec<u8>>, String> {
        match self {
            Self::Live(reader, progress) if !fixture => {
                let mut reader = reader.lock().await;
                let mut bytes = vec![0; max];
                let len = progress.until_idle(reader.read(&mut bytes), ERROR).await?;
                bytes.truncate(len);
                Ok((len > 0).then_some(bytes))
            }
            Self::Fixture(script) if fixture => script.lock().map_err(|_| ERROR)?.read(max),
            _ => Err(BLOCKED.into()),
        }
    }
    async fn write(&self, bytes: &[u8], fixture: bool) -> Result<(), String> {
        match self {
            Self::Live(writer, progress) if !fixture => {
                let mut writer = writer.lock().await;
                progress
                    .until_idle(
                        async {
                            writer.write_all(bytes).await?;
                            writer.flush().await
                        },
                        ERROR,
                    )
                    .await?;
            }
            Self::Fixture(script) if fixture => {
                let mut script = script.lock().map_err(|_| ERROR)?;
                if !matches!(script.steps.front(),Some(Step::Write(expected)) if expected == bytes)
                {
                    return Err(BLOCKED.into());
                }
                script.steps.pop_front();
            }
            _ => return Err(BLOCKED.into()),
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Step<T> {
    Read(T),
    Write(T),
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
            });
        }
        Ok(Self { steps, offset: 0 })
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
