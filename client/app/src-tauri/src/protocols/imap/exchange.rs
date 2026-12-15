use super::{CHANGED, FAILED, LIMIT, MAX_RAW, Result, STANDARD, Session, bounded, session::Stream};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::{
    fs::File,
    io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
};

const UNCERTAIN: &str = "native.plugins.imapUncertain";
const LINE: usize = 256 * 1024;

#[derive(Default)]
pub(super) struct Writes {
    stopped: bool,
    pending: usize,
}

impl Writes {
    pub(super) fn pending(&self) -> bool {
        self.pending != 0
    }

    pub(super) fn stop(&mut self) -> bool {
        self.stopped = true;
        self.pending()
    }
}

#[derive(Default)]
pub(super) struct Staging(Vec<(File, u64)>);

impl Staging {
    pub(super) async fn push(&mut self, index: usize, start: bool, data: String) -> Result<()> {
        if index >= 64 || data.len() > MAX_RAW.div_ceil(3) * 4 {
            return Err(LIMIT.into());
        }
        // Never concatenate bytes from an interrupted producer with a resumed upload.
        if start && index == 0 {
            self.0.clear();
        }
        if (start && index != self.0.len()) || (!start && index + 1 != self.0.len()) {
            return Err(FAILED.into());
        }
        if start {
            let file = tempfile::tempfile().map_err(|_| "native.plugins.spoolUnavailable")?;
            self.0.push((File::from_std(file), 0));
        }
        let (file, size) = self.0.get_mut(index).ok_or(FAILED)?;
        let bytes = STANDARD.decode(data).map_err(|_| FAILED)?;
        *size += bytes.len() as u64;
        if *size > i64::MAX as u64 || bytes.len() > MAX_RAW {
            return Err(LIMIT.into());
        }
        super::super::spool::before_write(file, bytes.len())?;
        bounded(file.write_all(&bytes))
            .await?
            .map_err(|_| "native.plugins.spoolUnavailable")?;
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Command {
    lines: Vec<String>,
    write: bool,
    idle_ms: Option<u64>,
    select: Option<String>,
    target: Option<Target>,
    #[serde(default)]
    invalidate: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Target {
    mailbox: String,
    uid_validity: std::num::NonZeroU32,
}

pub(super) struct Exchange {
    pending: Option<Arc<Mutex<Writes>>>,
    literal: u64,
    continuation: bool,
    logout: bool,
    partial_on_no: bool,
    select: Option<String>,
    awaiting: bool,
    early: std::collections::VecDeque<Value>,
    budget: usize,
}

impl Command {
    pub(super) async fn start(
        self,
        session: &mut Session<Stream>,
        staging: Staging,
        writes: &Arc<Mutex<Writes>>,
    ) -> Result<Exchange> {
        if self.lines.len() != staging.0.len() + 1
            || self.lines.iter().any(|line| {
                line.len() > LINE || line.contains(char::is_control) || line.ends_with('}')
            })
        {
            return Err(FAILED.into());
        }
        let first = &self.lines[0];
        if first.is_empty()
            || self
                .idle_ms
                .is_some_and(|ms| first != "IDLE" || !(1..=1_740_000).contains(&ms))
        {
            return Err(FAILED.into());
        }
        if let Some(target) = self.target
            && (session.mailbox.as_ref() != Some(&target.mailbox)
                || session.validity != Some(target.uid_validity))
        {
            return Err(CHANGED.into());
        }
        if self.select.is_some() || self.invalidate {
            session.mailbox = None;
            session.validity = None;
        }
        let mut tokens = first.split_ascii_whitespace();
        let verb = match tokens.next() {
            Some(uid) if uid.eq_ignore_ascii_case("UID") => tokens.next(),
            verb => verb,
        };
        let mut exchange = Exchange {
            partial_on_no: self.write
                && verb.is_some_and(|verb| {
                    ["MOVE", "STORE", "EXPUNGE", "CLOSE"]
                        .iter()
                        .any(|op| verb.eq_ignore_ascii_case(op))
                }),
            pending: None,
            literal: 0,
            continuation: false,
            logout: first.eq_ignore_ascii_case("LOGOUT"),
            select: self.select,
            awaiting: false,
            early: Default::default(),
            budget: 2 * MAX_RAW,
        };
        let mut prefix = "X ";
        for (line, (mut file, size)) in self.lines.iter().zip(staging.0) {
            bounded(file.flush())
                .await?
                .map_err(|_| "native.plugins.spoolUnavailable")?;
            bounded(file.rewind()).await?.map_err(|_| FAILED)?;
            session.send(&format!("{prefix}{line}{{{size}}}")).await?;
            exchange.wait(session).await?;
            let mut buf = vec![0; 65536];
            let mut left = size;
            while left > 0 {
                let n = bounded(file.read(&mut buf)).await?.map_err(|_| FAILED)?;
                if n == 0 {
                    return Err(FAILED.into());
                }
                bounded(session.io.write_all(&buf[..n]))
                    .await?
                    .map_err(|_| FAILED)?;
                left -= n as u64;
            }
            prefix = "";
        }
        // A synchronizing literal cannot commit until the final command CRLF.
        if self.write {
            let mut state = writes.lock().map_err(|_| FAILED)?;
            if state.stopped {
                return Err(super::super::CANCELLED.into());
            }
            state.pending += 1;
            exchange.pending = Some(writes.clone());
        }
        let tail = self.lines.last().ok_or(FAILED)?;
        session
            .send(&format!("{prefix}{tail}"))
            .await
            .map_err(|e| exchange.error(e))?;
        if let Some(ms) = self.idle_ms {
            exchange.wait(session).await?;
            // Wait for input without consuming a partial update when the timer wins.
            if exchange.early.is_empty()
                && let Ok(result) = tokio::time::timeout(
                    std::time::Duration::from_millis(ms),
                    session.io.fill_buf(),
                )
                .await
                && result.map_err(|_| FAILED)?.is_empty()
            {
                return Err(FAILED.into());
            }
            session.send("DONE").await?;
        }
        Ok(exchange)
    }
}

impl Exchange {
    fn error(&self, error: String) -> String {
        if self.pending.is_some() {
            UNCERTAIN.into()
        } else {
            error
        }
    }

    async fn wait(&mut self, session: &mut Session<Stream>) -> Result<()> {
        self.awaiting = true;
        while self.early.len() < 2048 {
            let (page, done) = self.read(session).await?;
            if done {
                return Err(FAILED.into());
            }
            if !self.awaiting {
                return Ok(());
            }
            self.budget = self
                .budget
                .checked_sub(page.to_string().len())
                .ok_or(LIMIT)?;
            self.early.push_back(page);
        }
        Err(LIMIT.into())
    }

    pub(super) async fn page(&mut self, session: &mut Session<Stream>) -> Result<(Value, bool)> {
        if let Some(page) = self.early.pop_front() {
            return Ok((page, false));
        }
        self.read(session).await.map_err(|e| self.error(e))
    }

    async fn read(&mut self, session: &mut Session<Stream>) -> Result<(Value, bool)> {
        if self.literal != 0 {
            let mut block = vec![0; self.literal.min(512 * 1024) as usize];
            let n = bounded(session.io.read(&mut block))
                .await?
                .map_err(|_| FAILED)?;
            if n == 0 {
                return Err(FAILED.into());
            }
            self.literal -= n as u64;
            return Ok((json!({"data":STANDARD.encode(&block[..n])}), false));
        }
        let bytes = session.line(LINE).await?;
        let line = std::str::from_utf8(&bytes[..bytes.len() - 2]).map_err(|_| FAILED)?;
        let mut words = line.split(' ');
        let tag = words.next().ok_or(FAILED)?;
        let kind = words.next().unwrap_or_default().to_ascii_uppercase();
        let status = matches!(kind.as_str(), "OK" | "NO" | "BAD" | "BYE" | "PREAUTH");
        let mut done = false;
        if !self.continuation {
            match tag {
                "+" if self.awaiting => self.awaiting = false,
                "*" if kind == "BYE" && !self.logout => return Err(FAILED.into()),
                "*" => (),
                "X" if matches!(kind.as_str(), "OK" | "NO" | "BAD") => {
                    // A tagged NO can follow successful changes to part of the message set.
                    if kind == "NO" && self.partial_on_no && self.pending.is_some() {
                        return Err(UNCERTAIN.into());
                    }
                    if let Some(writes) = self.pending.take() {
                        writes.lock().map_err(|_| FAILED)?.pending -= 1;
                    }
                    if kind != "OK" || self.awaiting {
                        return Err(FAILED.into());
                    }
                    done = true;
                }
                _ => return Err(FAILED.into()),
            }
            if status
                && let Some(code) = line
                    .splitn(3, ' ')
                    .nth(2)
                    .and_then(|s| s.strip_prefix('['))
                    .and_then(|s| s.split_once(']'))
                    .map(|(code, _)| code.to_ascii_uppercase())
            {
                if code == "UIDNOTSTICKY" {
                    return Err(CHANGED.into());
                }
                if let Some(value) = code.strip_prefix("UIDVALIDITY ") {
                    let value = value.parse().map_err(|_| CHANGED)?;
                    if session.validity.is_some_and(|old| old != value) {
                        return Err(CHANGED.into());
                    }
                    session.validity = Some(value);
                }
            }
            if done && let Some(name) = self.select.take() {
                session.validity.ok_or(CHANGED)?;
                session.mailbox = Some(name);
            }
        }
        let continuation = self.continuation;
        let can_have_literal = continuation || (tag == "*" && !status);
        self.continuation = false;
        if can_have_literal
            && let Some((_, size)) = line.strip_suffix('}').and_then(|s| s.rsplit_once('{'))
        {
            self.literal = size.parse::<u64>().map_err(|_| FAILED)?;
            self.continuation = true;
        }
        Ok((json!({"line":line,"continuation":continuation}), done))
    }
}
