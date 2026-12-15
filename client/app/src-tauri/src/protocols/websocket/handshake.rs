use super::super::oauth::{self, HttpGrant};
use super::*;
use std::collections::HashSet;
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest,
    handshake::client::Request as Upgrade,
    http::{
        HeaderName, HeaderValue,
        header::{AUTHORIZATION, SEC_WEBSOCKET_EXTENSIONS, SEC_WEBSOCKET_PROTOCOL},
    },
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Open {
    url: String,
    max_message_bytes: Option<usize>,
    connect_timeout_ms: Option<u64>,
    idle_timeout_ms: Option<u64>,
    #[serde(default)]
    headers: HashMap<String, String>,
    #[serde(default)]
    protocols: Vec<String>,
    auth: Option<Auth>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum Auth {
    Oauth { connection: String },
}

fn endpoint(raw: &str) -> Outcome<Url> {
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
    Ok(url)
}

fn forbidden(name: &str) -> bool {
    matches!(
        name,
        "host"
            | "connection"
            | "keep-alive"
            | "content-length"
            | "transfer-encoding"
            | "upgrade"
            | "te"
            | "trailer"
            | "expect"
            | "http2-settings"
            | "x-http-method"
            | "x-method-override"
            | "x-http-method-override"
    ) || name.starts_with("proxy-")
        || name.starts_with("sec-websocket-")
}

impl Open {
    fn request(&self, url: &Url) -> Outcome<Upgrade> {
        if self.headers.len() > 64
            || self.protocols.len() > 64
            || self
                .headers
                .iter()
                .map(|(k, v)| k.len() + v.len())
                .sum::<usize>()
                + self.protocols.iter().map(String::len).sum::<usize>()
                > 32768
        {
            return Err(LIMIT);
        }
        let mut request = url.as_str().into_client_request().map_err(|_| INVALID)?;
        for (key, value) in &self.headers {
            let name = HeaderName::from_bytes(key.as_bytes()).map_err(|_| INVALID)?;
            if forbidden(name.as_str())
                || request.headers().contains_key(&name)
                || self.auth.is_some()
                    && matches!(
                        name.as_str(),
                        "authorization" | "cookie" | "accept-encoding"
                    )
            {
                return Err(INVALID);
            }
            let mut value = HeaderValue::from_str(value).map_err(|_| INVALID)?;
            value.set_sensitive(true);
            request.headers_mut().insert(name, value);
        }
        if !self.protocols.is_empty() {
            let mut offered = HashSet::new();
            for protocol in &self.protocols {
                if HeaderName::from_bytes(protocol.as_bytes()).is_err() || !offered.insert(protocol)
                {
                    return Err(INVALID);
                }
            }
            let value = HeaderValue::from_str(&self.protocols.join(", ")).map_err(|_| INVALID)?;
            request.headers_mut().insert(SEC_WEBSOCKET_PROTOCOL, value);
        }
        Ok(request)
    }

    pub(super) fn message_limit(&self) -> Outcome<usize> {
        let limit = self.max_message_bytes.unwrap_or(DEFAULT_BYTES);
        (1..=MAX_BYTES)
            .contains(&limit)
            .then_some(limit)
            .ok_or(LIMIT)
    }

    pub(super) async fn connect(
        &self,
        responses: Option<&Responses>,
        access: Option<&Access<'_>>,
        limit: usize,
    ) -> Result<(Socket, Option<String>), String> {
        tokio::time::timeout(
            duration(self.connect_timeout_ms)?,
            self.upgrade(responses, access, limit),
        )
        .await
        .map_err(|_| FAILED)?
    }

    async fn upgrade(
        &self,
        responses: Option<&Responses>,
        access: Option<&Access<'_>>,
        limit: usize,
    ) -> Result<(Socket, Option<String>), String> {
        let idle = duration(self.idle_timeout_ms)?;
        let url = endpoint(&self.url)?;
        let mut request = self.request(&url)?;
        let mut secrets = Vec::new();
        if let Some(Auth::Oauth { connection }) = &self.auth {
            let resource = resource_url(&url, connection)?;
            let grant =
                oauth::http_grant(access.ok_or(BLOCKED)?, connection, &resource, None).await?;
            secrets = authorize(&mut request, grant)?;
        }

        let (stream, writer, protocol) = if let Some(map) = responses {
            let fixture = map.get(&self.url).ok_or(BLOCKED)?;
            if fixture.status != 101 {
                return Err(FAILED.into());
            }
            if fixture.body.len() > 262144 {
                return Err(LIMIT.into());
            }
            let mut script: VecDeque<Step> =
                serde_json::from_str(&fixture.body).map_err(|_| BLOCKED)?;
            let protocol = if matches!(script.front(), Some(Step::Protocol(_))) {
                let Some(Step::Protocol(name)) = script.pop_front() else {
                    unreachable!()
                };
                Some(name)
            } else {
                None
            };
            (
                None,
                Writer::Fixture(Mutex::new(script), Notify::new()),
                protocol,
            )
        } else {
            live(&url, request, limit).await?
        };
        if !protocol
            .as_ref()
            .map_or_else(|| self.protocols.is_empty(), |p| self.protocols.contains(p))
        {
            return Err(FAILED.into());
        }
        let mut reader = Reader {
            stream,
            ..Reader::default()
        };
        reader.protect(secrets);
        let reader = AsyncMutex::new(reader);
        Ok((
            Socket {
                reader,
                writer,
                closed: CancellationToken::new(),
                limit,
                idle,
            },
            protocol,
        ))
    }
}

pub(super) fn resource_url(url: &Url, connection: &str) -> Outcome<Url> {
    if url.scheme() != "wss" || connection.trim().is_empty() {
        return Err(INVALID);
    }
    oauth::websocket_target(url).map_err(|_| INVALID)
}

pub(super) fn authorize(request: &mut Upgrade, grant: HttpGrant) -> Outcome<Vec<Secret>> {
    if grant.access.is_empty() || grant.refresh.as_deref() == Some("") {
        return Err(INVALID);
    }
    let mut bearer =
        HeaderValue::from_str(&format!("Bearer {}", grant.access)).map_err(|_| INVALID)?;
    bearer.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, bearer);
    let mut secrets = vec![Secret::new(grant.access)];
    if let Some(refresh) = grant.refresh {
        secrets.push(Secret::new(refresh));
    }
    Ok(secrets)
}

async fn live(
    url: &Url,
    request: Upgrade,
    limit: usize,
) -> Outcome<(Option<SplitStream<Stream>>, Writer, Option<String>)> {
    let name = url.host_str().ok_or(INVALID)?.trim_matches(['[', ']']);
    let port = url.port_or_known_default().ok_or(INVALID)?;
    // Outbound traffic must not extend a stalled receive, or vice versa.
    let (read, write) = TcpStream::connect((name, port))
        .await
        .map_err(|_| FAILED)?
        .into_split();
    let read = Metered::new(read);
    let write = Metered::new(write);
    let read_progress = read.progress.clone();
    let write_progress = write.progress.clone();
    let tcp = tokio::io::join(read, write);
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
        .max_write_buffer_size(limit + 1024)
        .max_message_size(Some(limit))
        .max_frame_size(Some(limit.max(125)));
    let (stream, response) = client_async_with_config(request, transport, Some(config))
        .await
        .map_err(failure)?;
    let headers = response.headers();
    if headers.contains_key(SEC_WEBSOCKET_EXTENSIONS)
        || headers.get_all(SEC_WEBSOCKET_PROTOCOL).iter().count() > 1
    {
        return Err(FAILED);
    }
    let protocol = headers
        .get(SEC_WEBSOCKET_PROTOCOL)
        .map(|p| p.to_str().map(String::from))
        .transpose()
        .map_err(|_| FAILED)?;
    let (sink, stream) = stream.split();
    let writer = Writer::Live {
        sink: AsyncMutex::new(sink),
        read_progress,
        write_progress,
    };
    Ok((Some(stream), writer, protocol))
}
