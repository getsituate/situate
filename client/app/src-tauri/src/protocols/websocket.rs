use super::{Access, http::secrets::Secret};
mod handshake;
use crate::plugin_checks::HttpFixture;
use crate::plugin_host::network::{Metered, Progress};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
use handshake::Open;
use rustls_platform_verifier::BuilderVerifierExt;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    sync::{Mutex as AsyncMutex, Notify},
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, crypto::aws_lc_rs, pki_types::ServerName},
};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{
        Error, Message,
        protocol::{CloseFrame, WebSocketConfig, frame::Frame},
    },
};
use tokio_util::sync::CancellationToken;
use url::{Host, Url};

const INVALID: &str = "ipc_invalid_arguments";
const FAILED: &str = "native.plugins.networkFailed";
const LIMIT: &str = "native.plugins.networkLimit";
const TLS: &str = "native.plugins.tlsFailed";
const BLOCKED: &str = "native.plugins.testNetworkBlocked";
const CANCELLED: &str = "native.plugins.hostCancelled";
const DEFAULT_BYTES: usize = 65_536;
const MAX_BYTES: usize = 1_048_576;
const MAX_SOCKETS: usize = 8;
const CONTROLS: usize = 16;
const WAIT: Duration = Duration::from_secs(15);

type Responses = HashMap<String, HttpFixture>;
type Outcome<T> = Result<T, &'static str>;

fn duration(ms: Option<u64>) -> Outcome<Duration> {
    match ms {
        None => Ok(WAIT),
        Some(ms @ 1..=86_400_000) => Ok(Duration::from_millis(ms)),
        Some(_) => Err(LIMIT),
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    content = "input",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Request {
    Open(Open),
    Send {
        socket_id: u64,
        message: Payload,
    },
    Receive {
        socket_id: u64,
        #[serde(default)]
        controls: bool,
        timeout_ms: Option<u64>,
    },
    Close {
        socket_id: u64,
        code: Option<u16>,
        reason: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Close {
    code: Option<u16>,
    reason: Option<String>,
}

impl Close {
    fn message(self) -> Outcome<Message> {
        let Some(code) = self.code else {
            return if self.reason.is_none() {
                Ok(Message::Close(None))
            } else {
                Err(INVALID)
            };
        };
        if !matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999) {
            return Err(INVALID);
        }
        let reason = self.reason.unwrap_or_default();
        if reason.len() > 123 {
            return Err(LIMIT);
        }
        Ok(Message::Close(Some(CloseFrame {
            code: code.into(),
            reason: reason.into(),
        })))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Payload {
    Text(String),
    TextBase64(String),
    DataBase64(String),
    PingBase64(String),
    PongBase64(String),
}

fn bytes(data: String, limit: usize) -> Outcome<Vec<u8>> {
    if data.len() > limit.div_ceil(3) * 4 {
        return Err(LIMIT);
    }
    let bytes = STANDARD.decode(data).map_err(|_| INVALID)?;
    if bytes.len() > limit {
        return Err(LIMIT);
    }
    Ok(bytes)
}

impl Payload {
    fn decode(self, limit: usize) -> Outcome<Message> {
        Ok(match self {
            Self::Text(text) if text.len() <= limit => Message::Text(text.into()),
            Self::Text(_) => return Err(LIMIT),
            Self::TextBase64(data) => Message::Text(
                String::from_utf8(bytes(data, limit)?)
                    .map_err(|_| INVALID)?
                    .into(),
            ),
            Self::DataBase64(data) => Message::Binary(bytes(data, limit)?.into()),
            Self::PingBase64(data) => Message::Ping(bytes(data, 125)?.into()),
            Self::PongBase64(data) => Message::Pong(bytes(data, 125)?.into()),
        })
    }
}

#[derive(Default)]
pub(super) struct State {
    current: Mutex<Sockets>,
    stopped: CancellationToken,
}

#[derive(Default)]
struct Sockets {
    last_id: u64,
    open: HashMap<u64, Arc<Socket>>,
}

// The outer host may drop a future without polling it again. Never reuse
// a transport whose read, write or automatic close reply was interrupted.
struct Operation<'a> {
    state: &'a State,
    id: u64,
    keep: bool,
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        if !self.keep
            && let Some(socket) = self
                .state
                .current
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .open
                .remove(&self.id)
        {
            socket.closed.cancel();
        }
    }
}

impl State {
    pub(super) async fn execute(
        &self,
        request: Value,
        access: &Access<'_>,
    ) -> Result<Value, String> {
        self.dispatch(request, access.responses, access.cancel, Some(access))
            .await
    }

    pub(super) fn stop(&self) {
        self.stopped.cancel();
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .open
            .clear();
    }

    async fn dispatch(
        &self,
        request: Value,
        responses: Option<&Responses>,
        cancel: &CancellationToken,
        access: Option<&Access<'_>>,
    ) -> Result<Value, String> {
        if !request.get("input").is_some_and(Value::is_object) {
            return Err(INVALID.into());
        }
        let request = serde_json::from_value(request).map_err(|_| INVALID)?;
        tokio::select! {
            biased;
            _ = self.stopped.cancelled() => Err(CANCELLED.into()),
            _ = cancel.cancelled() => Err(CANCELLED.into()),
            result = self.perform(request, responses, access) => result,
        }
    }

    async fn perform(
        &self,
        request: Request,
        responses: Option<&Responses>,
        access: Option<&Access<'_>>,
    ) -> Result<Value, String> {
        match request {
            Request::Open(options) => self.open(options, responses, access).await,
            Request::Receive {
                socket_id,
                controls,
                timeout_ms,
            } => {
                let socket = self.socket(socket_id, responses)?.ok_or(FAILED)?;
                self.read(socket_id, &socket, controls, timeout_ms).await
            }
            Request::Send { socket_id, message } => {
                let socket = self.socket(socket_id, responses)?;
                let limit = socket.as_ref().map_or(DEFAULT_BYTES, |s| s.limit);
                let message = message.decode(limit)?;
                let socket = socket.ok_or(FAILED)?;
                self.send(socket_id, &socket, message).await
            }
            Request::Close {
                socket_id,
                code,
                reason,
            } => {
                let message = Close { code, reason }.message()?;
                let Some(socket) = self.socket(socket_id, responses)? else {
                    return Ok(Value::Null);
                };
                self.send(socket_id, &socket, message).await
            }
        }
    }

    async fn open(
        &self,
        options: Open,
        responses: Option<&Responses>,
        access: Option<&Access<'_>>,
    ) -> Result<Value, String> {
        let limit = options.message_limit()?;
        let id = {
            let mut sockets = self.current.lock().map_err(|_| FAILED)?;
            if sockets.open.len() >= MAX_SOCKETS || sockets.last_id == (1 << 53) - 1 {
                return Err(LIMIT.into());
            }
            sockets.last_id += 1;
            sockets.last_id
        };
        let (socket, protocol) = options.connect(responses, access, limit).await?;
        let mut sockets = self.current.lock().map_err(|_| FAILED)?;
        if self.stopped.is_cancelled() {
            return Err(CANCELLED.into());
        }
        if sockets.open.len() >= MAX_SOCKETS {
            return Err(LIMIT.into());
        }
        sockets.open.insert(id, Arc::new(socket));
        Ok(match protocol {
            Some(protocol) => json!({"socketId":id,"protocol":protocol}),
            None => json!(id),
        })
    }

    fn socket(&self, id: u64, responses: Option<&Responses>) -> Outcome<Option<Arc<Socket>>> {
        let sockets = self.current.lock().map_err(|_| FAILED)?;
        if id == 0 || id > sockets.last_id {
            return Err(INVALID);
        }
        let socket = sockets.open.get(&id);
        if socket.is_some_and(|s| matches!(s.writer, Writer::Fixture(..)) != responses.is_some()) {
            return Err(BLOCKED);
        }
        Ok(socket.cloned())
    }

    async fn read(
        &self,
        id: u64,
        socket: &Socket,
        controls: bool,
        timeout_ms: Option<u64>,
    ) -> Result<Value, String> {
        let mut reader = socket.reader.try_lock().map_err(|_| FAILED)?;
        let timeout = timeout_ms.map(|ms| duration(Some(ms))).transpose()?;
        let mut operation = Operation {
            state: self,
            id,
            keep: false,
        };
        let message = tokio::select! {
            biased;
            _ = socket.closed.cancelled() => return Err(CANCELLED.into()),
            result = socket.receive(&mut reader, controls, timeout) => result?,
        };
        let value = match message {
            Message::Text(text) if text.len() > DEFAULT_BYTES => {
                json!({"textBase64": STANDARD.encode(text.as_bytes())})
            }
            Message::Text(text) => json!({"text": text.as_str()}),
            Message::Binary(bytes) => json!({"dataBase64": STANDARD.encode(bytes)}),
            Message::Ping(bytes) => json!({"pingBase64":STANDARD.encode(bytes)}),
            Message::Pong(bytes) => json!({"pongBase64":STANDARD.encode(bytes)}),
            Message::Close(None) => return Ok(Value::Null),
            Message::Close(Some(frame)) => {
                return Ok(
                    json!({"close":{"code":u16::from(frame.code),"reason":frame.reason.as_str()}}),
                );
            }
            Message::Frame(_) => return Err(FAILED.into()),
        };
        operation.keep = true;

        Ok(value)
    }

    async fn send(&self, id: u64, socket: &Socket, message: Message) -> Result<Value, String> {
        let closing = matches!(message, Message::Close(_));
        let mut operation = Operation {
            state: self,
            id,
            keep: false,
        };
        tokio::select! {
            biased;
            _ = socket.closed.cancelled() => return Err(CANCELLED.into()),
            result = socket.write(Some(message)) => result?,
        }
        operation.keep = !closing;
        Ok(Value::Null)
    }
}

trait Transport: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Transport for T {}
type Stream = WebSocketStream<Box<dyn Transport>>;

struct Socket {
    reader: AsyncMutex<Reader>,
    writer: Writer,
    closed: CancellationToken,
    idle: Duration,
    limit: usize,
}

#[derive(Default)]
struct Reader {
    stream: Option<SplitStream<Stream>>,
    events: Vec<Secret>,
    data: Vec<Secret>,
    pending: VecDeque<Message>,
    buffered: usize,
    buffered_data: usize,
    data_prefix: usize,
    event_prefix: usize,
}

impl Reader {
    fn protect(&mut self, secrets: Vec<Secret>) {
        self.events = secrets.clone();
        self.data = secrets;
    }

    fn scan(secrets: &mut [Secret], bytes: &[u8]) -> Outcome<usize> {
        let mut prefix = 0;
        for secret in secrets {
            prefix = prefix.max(secret.scan(bytes).ok_or("native.plugins.oauthFailed")?);
        }
        Ok(prefix)
    }

    fn data_len(message: &Message) -> usize {
        match message {
            Message::Ping(_) | Message::Pong(_) => 0,
            _ => message.len(),
        }
    }

    fn enqueue(&mut self, message: Message) -> Outcome<()> {
        if self.pending.len() >= 256 || self.buffered + message.len() > 2 * MAX_BYTES {
            return Err(LIMIT);
        }
        if !self.events.is_empty() {
            let bytes = message.clone().into_data();
            self.event_prefix = Self::scan(&mut self.events, &bytes)?;
            // Control frames can interrupt an echo without being part of its payload.
            if !matches!(message, Message::Ping(_) | Message::Pong(_)) {
                self.data_prefix = Self::scan(&mut self.data, &bytes)?;
            }
            if matches!(message, Message::Close(_)) {
                self.data_prefix = 0;
                self.event_prefix = 0;
            }
        }
        self.buffered += message.len();
        self.buffered_data += Self::data_len(&message);
        self.pending.push_back(message);
        Ok(())
    }

    fn ready(&mut self) -> Option<Message> {
        // A single matching byte is common at the end of an acknowledgment request.
        // Keep scanning across messages, but only hold multi-byte prefixes.
        let first = self.pending.front()?;
        let data_len = Self::data_len(first);
        if (self.event_prefix > 1 && self.buffered - first.len() < self.event_prefix)
            || (self.data_prefix > 1
                && data_len > 0
                && self.buffered_data - data_len < self.data_prefix)
        {
            return None;
        }
        self.buffered -= first.len();
        self.buffered_data -= data_len;
        self.pending.pop_front()
    }
}

enum Writer {
    Live {
        sink: AsyncMutex<SplitSink<Stream, Message>>,
        read_progress: Progress,
        write_progress: Progress,
    },
    Fixture(Mutex<VecDeque<Step>>, Notify),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Step {
    Protocol(String),
    Send(Payload),
    AwaitSend(Payload),
    Receive(Payload),
    PeerClose(Close),
    Close(Close),
}

impl Socket {
    async fn write(&self, message: Option<Message>) -> Outcome<()> {
        match &self.writer {
            Writer::Live {
                sink,
                write_progress,
                ..
            } => write_progress
                .with_idle(self.idle, async {
                    let mut sink = sink.lock().await;
                    match message {
                        // Message::Pong would replace a concurrent automatic pong in tungstenite's queue.
                        Some(Message::Pong(data)) => {
                            sink.send(Message::Frame(Frame::pong(data))).await
                        }
                        Some(message) => sink.send(message).await,
                        None => sink.flush().await,
                    }
                })
                .await
                .ok_or(FAILED)?
                .map_err(failure),
            Writer::Fixture(script, notify) => {
                let Some(message) = message else {
                    return Ok(());
                };
                let mut script = script.lock().map_err(|_| FAILED)?;
                let expected = match script.pop_front() {
                    Some(Step::Send(payload) | Step::AwaitSend(payload)) => {
                        payload.decode(self.limit)?
                    }
                    Some(Step::Close(close)) if script.is_empty() => close.message()?,
                    None if matches!(message, Message::Close(_)) => return Ok(()),
                    _ => return Err(BLOCKED),
                };
                if expected != message {
                    return Err(BLOCKED);
                }
                notify.notify_one();
                Ok(())
            }
        }
    }

    async fn next(&self, reader: &mut Reader, wait: Duration) -> Outcome<Message> {
        match &self.writer {
            Writer::Live { read_progress, .. } => {
                let stream = reader.stream.as_mut().ok_or(FAILED)?;
                read_progress
                    .with_idle(wait, stream.next())
                    .await
                    .flatten()
                    .ok_or(FAILED)?
                    .map_err(failure)
            }
            Writer::Fixture(script, notify) => loop {
                {
                    let mut script = script.lock().map_err(|_| FAILED)?;
                    if !matches!(script.front(), Some(Step::AwaitSend(_))) {
                        return match script.pop_front() {
                            Some(Step::Receive(payload)) => payload.decode(self.limit),
                            Some(Step::PeerClose(close)) if script.is_empty() => close.message(),
                            None => Ok(Message::Close(None)),
                            _ => Err(BLOCKED),
                        };
                    }
                }
                tokio::time::timeout(wait, notify.notified())
                    .await
                    .map_err(|_| FAILED)?;
            },
        }
    }

    async fn receive(
        &self,
        reader: &mut Reader,
        controls: bool,
        timeout: Option<Duration>,
    ) -> Outcome<Message> {
        let read = async {
            for count in 0..=CONTROLS {
                let message = loop {
                    if let Some(message) = reader.ready() {
                        break message;
                    }
                    let message = self.next(reader, timeout.unwrap_or(self.idle)).await?;
                    if matches!(message, Message::Ping(_) | Message::Close(_)) {
                        self.write(None).await?;
                    }
                    if !controls && matches!(message, Message::Ping(_) | Message::Pong(_)) {
                        break message;
                    }
                    reader.enqueue(message)?;
                };
                if !controls && matches!(message, Message::Ping(_) | Message::Pong(_)) {
                    if count == CONTROLS {
                        return Err(LIMIT);
                    }
                    continue;
                }
                return Ok(message);
            }
            Err(LIMIT)
        };
        match timeout {
            Some(wait) => tokio::time::timeout(wait, read).await.map_err(|_| FAILED)?,
            None => read.await,
        }
    }
}

fn failure(error: Error) -> &'static str {
    match error {
        Error::Capacity(_) | Error::WriteBufferFull(_) => LIMIT,
        _ => FAILED,
    }
}

#[cfg(test)]
mod tests;
