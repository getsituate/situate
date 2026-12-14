use super::{
    Auth, BLOCKED, Dispatch, FAILED, Grants, HttpGrant, INVALID, LIMIT, Responses, STANDARD,
    TOO_LARGE, secrets::Secret, upload::SourceWait,
};
use base64::Engine as _;
use reqwest::{
    Method, Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

pub(super) const IDLE: Duration = Duration::from_secs(30);

pub(super) async fn idle<T, E>(operation: impl Future<Output = Result<T, E>>) -> Result<T, String> {
    tokio::time::timeout(IDLE, operation)
        .await
        .map_err(|_| FAILED)?
        .map_err(|_| FAILED.into())
}

// Drive exactly one HTTP/1.1 request per connection. The socket meter sees
// partial TLS records and header bytes that a body iterator cannot observe.
struct Driver(tokio::task::JoinHandle<Result<(), hyper::Error>>);
impl Drop for Driver {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn exchange(
    method: &Method,
    url: &Url,
    headers: &HeaderMap,
    dispatch: Option<&Dispatch>,
    body: reqwest::Body,
    size: Option<u64>,
    input: Option<SourceWait>,
) -> Result<Download, String> {
    use url::Position;
    let mut request = hyper::Request::builder()
        .method(method)
        .uri(&url[Position::BeforePath..])
        .header(
            reqwest::header::HOST,
            &url[Position::BeforeHost..Position::AfterPort],
        );
    if let Some(size) = size {
        request = request.header(reqwest::header::CONTENT_LENGTH, size);
    }
    let mut request = request.body(body).map_err(|_| INVALID)?;
    request.headers_mut().extend(headers.clone());
    let (stream, progress) = crate::plugin_host::network::connect_http(url)
        .await
        .map_err(|_| FAILED)?;
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(stream))
            .await
            .map_err(|_| FAILED)?;
    let driver = Driver(tokio::spawn(connection));
    if let Some(dispatch) = dispatch {
        dispatch.start()?;
    }
    // Keep polling the same request; a busy source cannot excuse a stalled peer.
    let mut sending = std::pin::pin!(sender.send_request(request));
    let response = loop {
        if let Some(result) = progress.with_idle(IDLE, &mut sending).await {
            break result.map_err(|_| FAILED)?;
        }
        if !input.as_ref().is_some_and(SourceWait::active) {
            return Err(FAILED.into());
        }
    };
    Download::live(response.map(reqwest::Body::wrap).into(), driver, progress)
}

const MAX_REDIRECTS: usize = 5;
type Headers = BTreeMap<String, Vec<String>>;

pub(super) struct Target {
    original: String,
    url: Url,
    method: Method,
    headers: HeaderMap,
    follow: bool,
    grant: Option<HttpGrant>,
    dispatch: Dispatch,
}

fn validate_url(url: &Url) -> Result<(), String> {
    if url.as_str().len() > 8192
        || !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(INVALID.into());
    }
    Ok(())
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

impl Target {
    pub(super) fn new(
        original: String,
        method: String,
        headers: BTreeMap<String, String>,
        follow: bool,
        dispatch: Dispatch,
    ) -> Result<Self, String> {
        if original.len() > 8192
            || !matches!(
                method.as_str(),
                "GET"
                    | "HEAD"
                    | "OPTIONS"
                    | "PROPFIND"
                    | "REPORT"
                    | "POST"
                    | "PUT"
                    | "PATCH"
                    | "DELETE"
                    | "PROPPATCH"
                    | "MKCOL"
                    | "MKCALENDAR"
                    | "COPY"
                    | "MOVE"
                    | "LOCK"
                    | "UNLOCK"
            )
            || (follow && !matches!(method.as_str(), "GET" | "HEAD"))
        {
            return Err(INVALID.into());
        }
        let url = Url::parse(&original).map_err(|_| INVALID)?;
        validate_url(&url)?;
        let method = Method::from_bytes(method.as_bytes()).map_err(|_| INVALID)?;
        if headers.len() > 32
            || headers
                .iter()
                .map(|(k, v)| k.len() + v.len())
                .sum::<usize>()
                > 16384
        {
            return Err(TOO_LARGE.into());
        }
        let mut map = HeaderMap::new();
        for (key, value) in headers {
            let name = HeaderName::from_bytes(key.as_bytes()).map_err(|_| INVALID)?;
            if forbidden(name.as_str()) || map.contains_key(&name) {
                return Err(INVALID.into());
            }
            map.insert(name, HeaderValue::from_str(&value).map_err(|_| INVALID)?);
        }
        Ok(Self {
            original,
            url,
            method,
            headers: map,
            follow,
            grant: None,
            dispatch,
        })
    }

    pub(super) fn forbids_body(&self) -> bool {
        matches!(self.method, Method::GET | Method::HEAD)
    }

    fn validate_auth(&self, connection: &str) -> Result<(), String> {
        if self.url.scheme() != "https"
            || self.follow
            || connection.trim().is_empty()
            || self.headers.contains_key("accept-encoding")
            || self.headers.contains_key("authorization")
            || self.headers.contains_key("cookie")
        {
            return Err(INVALID.into());
        }
        Ok(())
    }

    pub(super) async fn binding(
        &self,
        auth: &Auth,
        grants: &impl Grants,
    ) -> Result<Option<String>, String> {
        let Auth::Oauth { connection } = auth else {
            return Ok(None);
        };
        self.validate_auth(connection)?;
        grants.binding(connection, &self.url).await.map(Some)
    }

    pub(super) async fn authorize(
        mut self,
        auth: Auth,
        grants: &impl Grants,
        expected: Option<&str>,
    ) -> Result<Self, String> {
        let Auth::Oauth { connection } = auth else {
            return Ok(self);
        };
        self.validate_auth(&connection)?;
        let grant = grants.grant(&connection, &self.url, expected).await?;
        if grant.access.is_empty() || grant.refresh.as_deref() == Some("") {
            return Err(INVALID.into());
        }
        let mut bearer =
            HeaderValue::from_str(&format!("Bearer {}", grant.access)).map_err(|_| INVALID)?;
        bearer.set_sensitive(true);
        self.headers.insert(
            reqwest::header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
        self.headers.insert(reqwest::header::AUTHORIZATION, bearer);
        self.grant = Some(grant);
        Ok(self)
    }

    pub(super) fn is_write(&self) -> bool {
        !matches!(
            self.method.as_str(),
            "GET" | "HEAD" | "OPTIONS" | "PROPFIND" | "REPORT"
        )
    }

    pub(super) async fn upload(
        self,
        body: reqwest::Body,
        size: Option<u64>,
        input: Option<SourceWait>,
    ) -> Result<Download, String> {
        exchange(
            &self.method,
            &self.url,
            &self.headers,
            Some(&self.dispatch),
            body,
            size,
            input,
        )
        .await?
        .protect(self.grant)
    }

    pub(super) async fn send(
        self,
        bytes: Vec<u8>,
        responses: Option<&Responses>,
    ) -> Result<Download, String> {
        let dispatch = self.is_write().then_some(&self.dispatch);
        let mut url = self.url;
        let mut key = self.original;
        let mut body = Some(bytes);
        for hop in 0..=MAX_REDIRECTS {
            let download = if let Some(fixtures) = responses {
                Download::fixture(fixtures, &self.method, &key)?
            } else {
                let bytes = body.take().unwrap_or_default();
                exchange(
                    &self.method,
                    &url,
                    &self.headers,
                    dispatch,
                    bytes.into(),
                    None,
                    None,
                )
                .await?
            };
            if self.grant.is_some() {
                return download.protect(self.grant);
            }
            if !self.follow || !matches!(download.status, 301 | 302 | 303 | 307 | 308) {
                return Ok(download);
            }
            let Some(locations) = download.headers.get("location") else {
                return Ok(download);
            };
            let [location] = locations.as_slice() else {
                return Err(FAILED.into());
            };
            let next = url.join(location).map_err(|_| FAILED)?;
            validate_url(&next)?;
            if next.origin() != url.origin() || hop == MAX_REDIRECTS {
                return Err(FAILED.into());
            }
            url = next;
            key = url.to_string();
        }
        Err(FAILED.into())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Fixture {
    #[serde(default)]
    headers: Headers,
    body_base64: String,
}

pub(super) struct Download {
    pub(super) status: u16,
    pub(super) headers: Headers,
    response: Option<(
        reqwest::Response,
        Driver,
        crate::plugin_host::network::Progress,
    )>,
    pending: VecDeque<u8>,
    secrets: Vec<Secret>,
    withheld: usize,
}

impl Download {
    fn live(
        response: reqwest::Response,
        driver: Driver,
        progress: crate::plugin_host::network::Progress,
    ) -> Result<Self, String> {
        let mut headers = Headers::new();
        let mut size = 0;
        for (name, value) in response.headers() {
            size += name.as_str().len() + value.as_bytes().len();
            if size > 65536 {
                return Err(TOO_LARGE.into());
            }
            let value = std::str::from_utf8(value.as_bytes()).map_err(|_| FAILED)?;
            headers
                .entry(name.to_string())
                .or_default()
                .push(value.to_owned());
        }
        Ok(Self {
            status: response.status().as_u16(),
            headers,
            response: Some((response, driver, progress)),
            pending: VecDeque::new(),
            withheld: 0,
            secrets: vec![],
        })
    }

    fn fixture(responses: &Responses, method: &Method, url: &str) -> Result<Self, String> {
        let fixture = responses
            .get(&format!("HTTP {method} {url}"))
            .ok_or(BLOCKED)?;
        let data: Fixture = serde_json::from_str(&fixture.body).map_err(|_| BLOCKED)?;
        let mut headers = Headers::new();
        let mut size = 0;
        for (name, values) in data.headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| BLOCKED)?;
            if values.is_empty() {
                return Err(BLOCKED.into());
            }
            for value in values {
                size += name.as_str().len() + value.len();
                if size > 65536 {
                    return Err(TOO_LARGE.into());
                }
                HeaderValue::from_str(&value).map_err(|_| BLOCKED)?;
                headers.entry(name.to_string()).or_default().push(value);
            }
        }
        let pending = STANDARD.decode(data.body_base64).map_err(|_| BLOCKED)?;
        Ok(Self {
            status: fixture.status,
            headers,
            response: None,
            pending: pending.into(),
            withheld: 0,
            secrets: vec![],
        })
    }

    pub(super) fn protect(mut self, grant: Option<HttpGrant>) -> Result<Self, String> {
        let Some(grant) = grant else {
            return Ok(self);
        };
        // Hyper removes chunk framing but not additional transfer codings.
        if self.headers.get("transfer-encoding").is_some_and(|values| {
            values.len() != 1 || !values[0].trim_ascii().eq_ignore_ascii_case("chunked")
        }) || self.headers.get("content-encoding").is_some_and(|values| {
            values
                .iter()
                .flat_map(|value| value.split(','))
                .any(|encoding| !encoding.trim_ascii().eq_ignore_ascii_case("identity"))
        }) {
            return Err("native.plugins.oauthFailed".into());
        }
        for token in std::iter::once(grant.access).chain(grant.refresh) {
            let lower = token.to_ascii_lowercase();
            if self.headers.iter().any(|(name, values)| {
                name.contains(&lower) || values.iter().any(|value| value.contains(&token))
            }) {
                return Err("native.plugins.oauthFailed".into());
            }
            let mut secret = Secret::new(token);
            secret
                .scan(self.pending.make_contiguous())
                .ok_or("native.plugins.oauthFailed")?;
            self.secrets.push(secret);
        }
        Ok(self)
    }

    pub(super) async fn read(&mut self) -> Result<Option<Vec<u8>>, String> {
        loop {
            let ready = self.pending.len() - self.withheld;
            if ready > 0 {
                return Ok(Some(self.pending.drain(..ready.min(LIMIT)).collect()));
            }
            let Some((response, _, progress)) = &mut self.response else {
                return Ok(None);
            };
            let chunk = progress
                .until_idle(
                    async {
                        loop {
                            match response.chunk().await? {
                                Some(chunk) if chunk.is_empty() => continue,
                                chunk => return Ok::<_, reqwest::Error>(chunk),
                            }
                        }
                    },
                    FAILED,
                )
                .await?;
            self.withheld = 0;
            if let Some(chunk) = chunk {
                for secret in &mut self.secrets {
                    self.withheld = self
                        .withheld
                        .max(secret.scan(&chunk).ok_or("native.plugins.oauthFailed")?);
                }
                self.pending.extend(chunk);
            } else {
                self.response = None;
            }
        }
    }
}
