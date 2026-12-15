use super::{
    FAILED, REJECTED, Request, Result, Value, json,
    wire::{Stream, Wire},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{
    num::NonZeroU32,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy)]
enum Cursor {
    List,
    Uidl,
    Bytes,
}

pub(super) struct Session {
    wire: Wire<Stream>,
    cursor: Option<Cursor>,
}

fn decimal(text: &str) -> Result<u64> {
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(FAILED.into());
    }
    let value = text.parse::<u64>().map_err(|_| FAILED)?;
    if value > (1 << 53) - 1 {
        return Err(FAILED.into());
    }
    Ok(value)
}

fn pair(line: &str) -> Result<(u32, &str)> {
    let mut fields = line.split_ascii_whitespace();
    let number = decimal(fields.next().ok_or(FAILED)?)?;
    Ok((
        u32::try_from(number).map_err(|_| FAILED)?,
        fields.next().ok_or(FAILED)?,
    ))
}

fn entry(kind: Cursor, line: &str, expected: Option<NonZeroU32>) -> Result<Value> {
    let (message, value) = pair(line)?;
    if message == 0 || expected.is_some_and(|n| n.get() != message) {
        return Err(FAILED.into());
    }
    match kind {
        Cursor::List => Ok(json!({"message":message,"size":decimal(value)?})),
        Cursor::Uidl if value.len() <= 70 && value.bytes().all(|b| b.is_ascii_graphic()) => {
            Ok(json!({"message":message,"uid":value}))
        }
        _ => Err(FAILED.into()),
    }
}

fn extension(name: String, args: Vec<String>) -> Result<String> {
    let mut command = name.to_ascii_uppercase();
    if !command.starts_with(|c: char| c.is_ascii_alphabetic())
        || !command
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || matches!(
            command.as_str(),
            "AUTH"
                | "APOP"
                | "USER"
                | "PASS"
                | "STLS"
                | "QUIT"
                | "STAT"
                | "LIST"
                | "UIDL"
                | "TOP"
                | "RETR"
                | "DELE"
                | "RSET"
                | "NOOP"
                | "CAPA"
        )
    {
        return Err(FAILED.into());
    }
    for arg in args {
        if arg.is_empty() || !arg.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(FAILED.into());
        }
        command.push(' ');
        command.push_str(&arg);
    }
    if command.len() > 253 {
        return Err(FAILED.into());
    }
    Ok(command)
}

impl Session {
    pub(super) fn new(wire: Wire<Stream>) -> Self {
        Self { wire, cursor: None }
    }

    pub(super) fn fixture(bytes: Vec<u8>) -> Self {
        let io = tokio::io::join(std::io::Cursor::new(bytes), tokio::io::sink());
        Self::new(Wire::new(Box::new(io)))
    }

    pub(super) async fn run(&mut self, request: Request, writing: &AtomicBool) -> Result<Value> {
        if let Some(cursor) = self.cursor.take() {
            if !matches!(request, Request::Next { .. }) {
                return Err(FAILED.into());
            }
            return self.page(cursor).await;
        }
        match request {
            Request::Capabilities { .. } => {
                let mut caps = Vec::new();
                for line in self.wire.capabilities().await? {
                    let mut fields = line.split_ascii_whitespace();
                    let name = fields.next().ok_or(FAILED)?.to_ascii_uppercase();
                    caps.push(json!({"name":name,"args":fields.collect::<Vec<_>>()}));
                }
                return Ok(Value::Array(caps));
            }
            Request::Stat { .. } => {
                let status = self.wire.command("STAT").await?;
                let (count, size) = pair(&status)?;
                return Ok(json!({"count":count,"size":decimal(size)?}));
            }
            Request::List { message, .. } => {
                return self.listing(Cursor::List, "LIST", message).await;
            }
            Request::Uidl { message, .. } => {
                return self.listing(Cursor::Uidl, "UIDL", message).await;
            }
            Request::Top { message, lines, .. } => {
                self.wire.command(&format!("TOP {message} {lines}")).await?;
                return self.page(Cursor::Bytes).await;
            }
            Request::Retr { message, .. } => {
                self.wire.command(&format!("RETR {message}")).await?;
                return self.page(Cursor::Bytes).await;
            }
            Request::Dele { message, .. } => self.wire.command(&format!("DELE {message}")).await?,
            Request::Rset { .. } => self.wire.command("RSET").await?,
            Request::Noop { .. } => self.wire.command("NOOP").await?,
            Request::Quit { .. } => {
                // Even -ERR during UPDATE can mean only some messages were removed.
                writing.store(true, Ordering::Relaxed);
                self.wire.command("QUIT").await?;
                writing.store(false, Ordering::Relaxed);
                return Ok(Value::Null);
            }
            Request::Extension {
                name,
                args,
                multiline,
                ..
            } => {
                let command = extension(name, args)?;
                writing.store(true, Ordering::Relaxed);
                let status = self.wire.command(&command).await;
                if status.as_ref().is_err_and(|e| e == REJECTED) {
                    writing.store(false, Ordering::Relaxed);
                }
                let status = status?;
                let lines = if multiline {
                    self.wire.lines().await?
                } else {
                    Vec::new()
                };
                writing.store(false, Ordering::Relaxed);
                return Ok(json!({"status":status,"lines":lines}));
            }
            _ => return Err(FAILED.into()),
        };
        Ok(Value::Null)
    }

    async fn listing(
        &mut self,
        kind: Cursor,
        command: &str,
        message: Option<NonZeroU32>,
    ) -> Result<Value> {
        if let Some(n) = message {
            let line = self.wire.command(&format!("{command} {n}")).await?;
            return Ok(json!({"value":[entry(kind, &line, message)?],"done":true}));
        }
        self.wire.command(command).await?;
        self.page(kind).await
    }

    async fn page(&mut self, kind: Cursor) -> Result<Value> {
        let (value, done) = match kind {
            Cursor::Bytes => {
                const HALF: usize = 256 * 1024;
                let mut bytes = Vec::new();
                while bytes.len() < HALF {
                    let Some(line) = self.wire.data(HALF as u64).await? else {
                        break;
                    };
                    bytes.extend(line);
                    bytes.extend(b"\r\n");
                }
                (Value::String(STANDARD.encode(&bytes)), bytes.len() < HALF)
            }
            Cursor::List | Cursor::Uidl => {
                let mut rows = Vec::new();
                while rows.len() < 512 {
                    let Some(line) = self.wire.data(4096).await? else {
                        break;
                    };
                    rows.push(entry(
                        kind,
                        std::str::from_utf8(&line).map_err(|_| FAILED)?,
                        None,
                    )?);
                }
                let done = rows.len() < 512;
                (Value::Array(rows), done)
            }
        };
        self.cursor = (!done).then_some(kind);
        Ok(json!({"value":value,"done":done}))
    }
}
