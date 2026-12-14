use super::Access;
use crate::plugin_checks::HttpFixture;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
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
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, crypto::aws_lc_rs, pki_types::ServerName},
};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{Error, Message, protocol::WebSocketConfig},
};
use tokio_util::sync::CancellationToken;
use url::{Host, Url};

const INVALID: &str = "ipc_invalid_arguments";
const FAILED: &str = "native.plugins.networkFailed";
const LIMIT: &str = "native.plugins.networkLimit";
const TLS: &str = "native.plugins.tlsFailed";
const BLOCKED: &str = "native.plugins.testNetworkBlocked";
const CANCELLED: &str = "native.plugins.hostCancelled";
const SIZE: usize = 65536;
const MESSAGES: usize = 128;
const OPENS: u32 = 8;
const CONTROLS: usize = 16;
const WAIT: Duration = Duration::from_secs(15);

type Responses = HashMap<String, HttpFixture>;
type Outcome<T> = Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(
    tag = "action",
    content = "input",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Request {
    Open { url: String },
    Send { socket_id: u32, message: Payload },
    Receive { socket_id: u32 },
    Close { socket_id: u32 },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Payload {
    Text(String),
    DataBase64(String),
}

impl Payload {
    fn decode(self) -> Outcome<Message> {
        match self {
            Self::Text(text) if text.len() <= SIZE => Ok(Message::Text(text.into())),
            Self::DataBase64(data) if data.len() <= SIZE.div_ceil(3) * 4 => {
                let bytes = STANDARD.decode(data).map_err(|_| INVALID)?;
                if bytes.len() > SIZE {
                    return Err(LIMIT);
                }
                Ok(Message::Binary(bytes.into()))
            }
            _ => Err(LIMIT),
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    current: Mutex<Slot>,
    stopped: CancellationToken,
}

#[derive(Default)]
struct Slot {
    id: u32,
    socket: Option<Socket>,
}

struct Socket {
    io: Connection,
    remaining: usize,
}

impl State {
    pub(super) async fn execute(
        &self,
        request: Value,
        access: &Access<'_>,
    ) -> Result<Value, String> {
        self.run(request, access.responses, access.cancel)
            .await
            .map_err(String::from)
    }

    pub(super) fn stop(&self) {
        self.stopped.cancel();
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .socket
            .take();
    }

    async fn run(
        &self,
        request: Value,
        responses: Option<&Responses>,
        cancel: &CancellationToken,
    ) -> Outcome<Value> {
        if !request.get("input").is_some_and(Value::is_object) {
            return Err(INVALID);
        }
        let request = serde_json::from_value(request).map_err(|_| INVALID)?;
        tokio::select! {
            biased;
            _ = self.stopped.cancelled() => Err(CANCELLED),
            _ = cancel.cancelled() => Err(CANCELLED),
            result = tokio::time::timeout(WAIT, self.perform(request, responses)) => result.map_err(|_| FAILED)?,
        }
    }

    // The invocation gate serializes operations. Dropping a pending operation drops its socket.
    async fn perform(&self, request: Request, responses: Option<&Responses>) -> Outcome<Value> {
        let (socket, result) = match request {
            Request::Open { url } => {
                let id = {
                    let mut slot = self.current.lock().map_err(|_| FAILED)?;
                    if slot.socket.is_some() || slot.id >= OPENS {
                        return Err(LIMIT);
                    }
                    slot.id += 1;
                    slot.id
                };
                let io = connect(&url, responses).await?;
                (
                    Socket {
                        io,
                        remaining: MESSAGES,
                    },
                    json!(id),
                )
            }
            Request::Close { socket_id } => {
                if let Some(mut socket) = self.take(socket_id, responses)? {
                    socket.io.close().await?;
                }
                return Ok(Value::Null);
            }
            Request::Send { socket_id, message } => {
                let message = message.decode()?;
                let mut socket = self.take(socket_id, responses)?.ok_or(FAILED)?;
                socket.remaining = socket.remaining.checked_sub(1).ok_or(LIMIT)?;
                socket.io.send(message).await?;
                (socket, Value::Null)
            }
            Request::Receive { socket_id } => {
                let mut socket = self.take(socket_id, responses)?.ok_or(FAILED)?;
                socket.remaining = socket.remaining.checked_sub(1).ok_or(LIMIT)?;
                let value = match socket.io.receive().await? {
                    Message::Text(text) => json!({"text": text.as_str()}),
                    Message::Binary(bytes) => json!({"dataBase64": STANDARD.encode(bytes)}),
                    Message::Close(_) => return Ok(Value::Null),
                    _ => return Err(FAILED),
                };
                (socket, value)
            }
        };
        let mut slot = self.current.lock().map_err(|_| FAILED)?;
        if self.stopped.is_cancelled() {
            return Err(CANCELLED);
        }
        slot.socket = Some(socket);
        Ok(result)
    }

    fn take(&self, id: u32, responses: Option<&Responses>) -> Outcome<Option<Socket>> {
        let mut slot = self.current.lock().map_err(|_| FAILED)?;
        if id == 0 || id > slot.id {
            return Err(INVALID);
        }
        if id != slot.id {
            return Ok(None);
        }
        let socket = slot.socket.take();
        if socket
            .as_ref()
            .is_some_and(|s| matches!(s.io, Connection::Fixture(_)) != responses.is_some())
        {
            return Err(BLOCKED);
        }
        Ok(socket)
    }
}

trait Transport: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Transport for T {}
type Stream = WebSocketStream<Box<dyn Transport>>;

enum Connection {
    Live(Box<Stream>),
    Fixture(VecDeque<Step>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Step {
    Send(Payload),
    Receive(Payload),
}

async fn connect(raw: &str, responses: Option<&Responses>) -> Outcome<Connection> {
    if raw.len() > 2048
        || raw
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err(INVALID);
    }
    let url = Url::parse(raw).map_err(|_| INVALID)?;
    let (scheme, rest) = raw.split_once("://").ok_or(INVALID)?;
    if !scheme.eq_ignore_ascii_case(url.scheme()) || url.fragment().is_some() {
        return Err(INVALID);
    }
    let authority = rest.split(['/', '?', '#']).next().ok_or(INVALID)?;
    if authority.is_empty() || authority.contains('@') {
        return Err(INVALID);
    }
    let host = url.host().ok_or(INVALID)?;
    let loopback = match host {
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
        Host::Domain(_) => false,
    };
    if url.scheme() != "wss" && !(url.scheme() == "ws" && loopback) {
        return Err(INVALID);
    }
    if let Some(map) = responses {
        let fixture = map.get(raw).ok_or(BLOCKED)?;
        if fixture.status != 101 {
            return Err(FAILED);
        }
        if fixture.body.len() > 262144 {
            return Err(LIMIT);
        }
        let steps: VecDeque<Step> = serde_json::from_str(&fixture.body).map_err(|_| BLOCKED)?;
        if steps.len() > MESSAGES {
            return Err(LIMIT);
        }
        return Ok(Connection::Fixture(steps));
    }
    let name = url.host_str().ok_or(INVALID)?.trim_matches(['[', ']']);
    let port = url.port_or_known_default().ok_or(INVALID)?;
    let tcp = TcpStream::connect((name, port)).await.map_err(|_| FAILED)?;
    let transport: Box<dyn Transport> = if url.scheme() == "wss" {
        let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| TLS)?
            .with_platform_verifier()
            .map_err(|_| TLS)?
            .with_no_client_auth();
        let server = ServerName::try_from(name.to_owned()).map_err(|_| TLS)?;
        Box::new(
            TlsConnector::from(Arc::new(config))
                .connect(server, tcp)
                .await
                .map_err(|_| TLS)?,
        )
    } else {
        Box::new(tcp)
    };
    let config = WebSocketConfig::default()
        .read_buffer_size(8192)
        .write_buffer_size(0)
        .max_write_buffer_size(SIZE + 1024)
        .max_message_size(Some(SIZE))
        .max_frame_size(Some(SIZE));
    let (stream, _) = client_async_with_config(url.as_str(), transport, Some(config))
        .await
        .map_err(failure)?;
    Ok(Connection::Live(Box::new(stream)))
}

fn failure(error: Error) -> &'static str {
    match error {
        Error::Capacity(_) | Error::WriteBufferFull(_) => LIMIT,
        _ => FAILED,
    }
}

impl Connection {
    async fn send(&mut self, message: Message) -> Outcome<()> {
        match self {
            Self::Live(stream) => stream.send(message).await.map_err(failure),
            Self::Fixture(script) => {
                let Some(Step::Send(expected)) = script.pop_front() else {
                    return Err(BLOCKED);
                };
                if expected.decode()? != message {
                    return Err(BLOCKED);
                }
                Ok(())
            }
        }
    }

    async fn receive(&mut self) -> Outcome<Message> {
        let stream = match self {
            Self::Live(stream) => stream,
            Self::Fixture(script) => {
                return match script.pop_front() {
                    Some(Step::Receive(payload)) => payload.decode(),
                    None => Ok(Message::Close(None)),
                    _ => Err(BLOCKED),
                };
            }
        };
        for count in 0..=CONTROLS {
            let message = stream.next().await.ok_or(FAILED)?.map_err(failure)?;
            match message {
                Message::Ping(_) | Message::Pong(_) if count == CONTROLS => return Err(LIMIT),
                Message::Ping(_) => stream.flush().await.map_err(failure)?,
                Message::Pong(_) => (),
                Message::Close(_) => {
                    stream.flush().await.map_err(failure)?;
                    return Ok(message);
                }
                _ => return Ok(message),
            }
        }
        Err(LIMIT)
    }

    async fn close(&mut self) -> Outcome<()> {
        match self {
            Self::Live(stream) => stream.send(Message::Close(None)).await.map_err(failure),
            Self::Fixture(script) if !script.is_empty() => Err(BLOCKED),
            Self::Fixture(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
