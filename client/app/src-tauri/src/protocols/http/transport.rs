use super::{BLOCKED, FAILED, INVALID, LIMIT, Responses, STANDARD, TOO_LARGE};
use base64::Engine as _;
use reqwest::{
    Client, Method, Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

const MAX_REDIRECTS: usize = 5;
type Headers = BTreeMap<String, Vec<String>>;

pub(super) struct Target {
    original: String,
    url: Url,
    method: Method,
    headers: HeaderMap,
    follow: bool,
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
        })
    }

    pub(super) fn is_write(&self) -> bool {
        !matches!(
            self.method.as_str(),
            "GET" | "HEAD" | "OPTIONS" | "PROPFIND" | "REPORT"
        )
    }

    pub(super) async fn send(
        self,
        bytes: Vec<u8>,
        responses: Option<&Responses>,
    ) -> Result<Download, String> {
        if !bytes.is_empty() && matches!(self.method, Method::GET | Method::HEAD) {
            return Err(INVALID.into());
        }
        let client = if responses.is_none() {
            Some(
                Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .retry(reqwest::retry::never())
                    .timeout(Duration::from_secs(30))
                    .build()
                    .map_err(|_| FAILED)?,
            )
        } else {
            None
        };
        let mut url = self.url;
        let mut key = self.original;
        let mut body = Some(bytes);
        for hop in 0..=MAX_REDIRECTS {
            let download = if let Some(fixtures) = responses {
                Download::fixture(fixtures, &self.method, &key)?
            } else {
                let mut request = client
                    .as_ref()
                    .ok_or(FAILED)?
                    .request(self.method.clone(), url.clone())
                    .headers(self.headers.clone());
                if let Some(bytes) = body.take().filter(|bytes| !bytes.is_empty()) {
                    request = request.body(bytes);
                }
                Download::live(request.send().await.map_err(|_| FAILED)?)?
            };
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
    response: Option<reqwest::Response>,
    pending: VecDeque<u8>,
    received: usize,
}

impl Download {
    fn live(response: reqwest::Response) -> Result<Self, String> {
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
            response: Some(response),
            pending: VecDeque::new(),
            received: 0,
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
            received: pending.len(),
            pending: pending.into(),
        })
    }

    pub(super) async fn read(&mut self, limit: usize) -> Result<Option<Vec<u8>>, String> {
        // Each SDK read consumes a host call, regardless of network fragmentation.
        while self.pending.len() < LIMIT {
            let Some(response) = &mut self.response else {
                break;
            };
            let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? else {
                self.response = None;
                break;
            };
            self.received += chunk.len();
            if self.received > limit {
                return Err(TOO_LARGE.into());
            }
            self.pending.extend(chunk);
        }
        if self.received > limit {
            return Err(TOO_LARGE.into());
        }
        if self.pending.is_empty() {
            return Ok(None);
        }
        Ok(Some(
            self.pending
                .drain(..self.pending.len().min(LIMIT))
                .collect(),
        ))
    }

    pub(super) async fn collect(mut self, binary: bool) -> Result<Value, String> {
        let mut bytes = Vec::new();
        while let Some(chunk) = self.read(LIMIT).await? {
            bytes.extend(chunk);
        }
        let body = if binary {
            STANDARD.encode(bytes)
        } else {
            String::from_utf8(bytes).map_err(|_| FAILED)?
        };
        Ok(json!({"status":self.status, "headers": self.headers, "body":body}))
    }
}
