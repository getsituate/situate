use std::time::Duration;

use reqwest::{StatusCode, header};
use tokio::time::{Instant, sleep, timeout};

use super::{RecordError, Records};

const MEDIA_TYPE: &str = "text/event-stream";
const HEADERS_TIMEOUT: Duration = Duration::from_secs(12);
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_LINE: usize = 512;

#[derive(Debug, PartialEq, Eq)]
pub(in crate::sync_account) enum End {
    Retry(Duration),
    Unauthorized,
    Disconnected,
}

impl Records<'_> {
    pub(in crate::sync_account) async fn listen(&self, mut hint: impl FnMut() + Send) -> End {
        if !self.http.is_https() || self.selected.is_some() || self.binding_lease.is_some() {
            return End::Disconnected;
        }
        let admission = match self.admit(self.http.service_namespace()).await {
            Ok(admission) => admission,
            Err(RecordError::SessionExpired) => return End::Unauthorized,
            Err(_) => return End::Disconnected,
        };
        if self.dispatch_allowed.is_some_and(|check| !check()) {
            return End::Disconnected;
        }
        let request = self
            .http
            .events()
            .bearer_auth(&admission.bearer)
            .header(header::ACCEPT, MEDIA_TYPE)
            .header(header::ACCEPT_ENCODING, "identity");
        drop(admission);
        let Ok(Ok(mut response)) = timeout(HEADERS_TIMEOUT, request.send()).await else {
            return End::Disconnected;
        };
        let headers = response.headers();
        match response.status() {
            StatusCode::UNAUTHORIZED => return End::Unauthorized,
            StatusCode::TOO_MANY_REQUESTS => {
                return single_header(headers, header::RETRY_AFTER)
                    .and_then(delay)
                    .map_or(End::Disconnected, End::Retry);
            }
            StatusCode::OK
                if !headers.contains_key(header::CONTENT_ENCODING)
                    && single_header(headers, header::CONTENT_TYPE).is_some_and(event_stream) => {}
            _ => return End::Disconnected,
        }
        let mut decoder = Decoder::default();
        let idle = sleep(IDLE_TIMEOUT);
        tokio::pin!(idle);
        loop {
            let result = tokio::select! { biased;
                _ = &mut idle => return End::Disconnected,
                result = response.chunk() => result,
            };
            let Ok(Some(chunk)) = result else {
                return End::Disconnected;
            };
            for byte in chunk {
                match decoder.push(byte) {
                    Ok(None) => continue,
                    Ok(Some(Message::Heartbeat)) => (),
                    Ok(Some(Message::Hint)) => hint(),
                    Ok(Some(Message::Reconnect(delay))) => return End::Retry(delay),
                    Err(()) => return End::Disconnected,
                }
                idle.as_mut().reset(Instant::now() + IDLE_TIMEOUT);
            }
        }
    }
}

fn single_header(headers: &header::HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn event_stream(value: &str) -> bool {
    let mut parts = value.splitn(2, ';');
    parts
        .next()
        .is_some_and(|media| media.trim().eq_ignore_ascii_case(MEDIA_TYPE))
        && parts
            .next()
            .is_none_or(|param| param.trim().eq_ignore_ascii_case("charset=utf-8"))
}

fn delay(value: &str) -> Option<Duration> {
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let duration = Duration::from_secs(value.parse().ok()?);
    Instant::now().checked_add(duration)?;
    Some(duration)
}

enum Message {
    Heartbeat,
    Hint,
    Reconnect(Duration),
}

#[derive(Default)]
struct Decoder {
    line: Vec<u8>,
    after_cr: bool,
    event: Option<String>,
    data: Option<String>,
}

impl Decoder {
    fn push(&mut self, byte: u8) -> Result<Option<Message>, ()> {
        if std::mem::replace(&mut self.after_cr, byte == b'\r') && byte == b'\n' {
            return Ok(None);
        }
        if !matches!(byte, b'\r' | b'\n') {
            if self.line.len() == MAX_LINE {
                return Err(());
            }
            self.line.push(byte);
            return Ok(None);
        }
        let line = std::str::from_utf8(&self.line).map_err(|_| ())?;
        let message = if line.is_empty() {
            match (self.event.take().as_deref(), self.data.take().as_deref()) {
                (None, None) => None,
                (Some("ready" | "changed"), Some("1")) => Some(Message::Hint),
                (Some("reconnect"), Some(seconds)) => {
                    Some(Message::Reconnect(delay(seconds).ok_or(())?))
                }
                _ => return Err(()),
            }
        } else if line.starts_with(':') {
            Some(Message::Heartbeat)
        } else {
            let (field, value) = line.split_once(':').ok_or(())?;
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" if self.event.is_none() => self.event = Some(value.to_owned()),
                "data" if self.data.is_none() => self.data = Some(value.to_owned()),
                _ => return Err(()),
            }
            None
        };
        self.line.clear();
        Ok(message)
    }
}

#[cfg(test)]
pub(in crate::sync_account) mod tests;
