use super::super::super::spool;
use super::super::{LIMIT, MALFORMED};
use super::{
    FAILED, Message, Settings, mime,
    session::{Envelope, Session},
};
use crate::plugin_checks::HttpFixture;
use std::collections::HashMap;
use std::{
    fs::File,
    io::{Read, Seek, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{OwnedSemaphorePermit, watch};
use uuid::Uuid;

pub(in super::super) enum Target {
    Once(Settings),
    Session(Uuid, Envelope),
}

pub(in super::super) struct Spool {
    target: Target,
    pub(in super::super) check: bool,
    file: File,
    length: u64,
    validation: Validation,
    progress: watch::Sender<()>,
    _slot: OwnedSemaphorePermit,
}

impl Spool {
    pub(in super::super) fn new(
        target: Target,
        check: bool,
        slot: OwnedSemaphorePermit,
        progress: watch::Sender<()>,
    ) -> Result<Self, String> {
        if let Target::Once(settings) = &target {
            settings.validate()?;
        }
        Ok(Self {
            target,
            check,
            file: tempfile::tempfile().map_err(|_| spool::UNAVAILABLE)?,
            length: 0,
            validation: Validation::default(),
            progress,
            _slot: slot,
        })
    }

    pub(in super::super) fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.validation.push(bytes)?;
        spool::before_write(&self.file, bytes.len())?;
        self.file.write_all(bytes).map_err(|_| spool::UNAVAILABLE)?;
        self.length = self.length.checked_add(bytes.len() as u64).ok_or(FAILED)?;
        if !bytes.is_empty() {
            self.progress.send_replace(());
        }
        Ok(())
    }

    pub(in super::super) fn session_id(&self) -> Option<Uuid> {
        match &self.target {
            Target::Session(id, _) => Some(*id),
            _ => None,
        }
    }

    pub(in super::super) async fn send(
        self,
        session: &mut Session,
    ) -> Result<serde_json::Value, String> {
        let Target::Session(_, envelope) = self.target else {
            return Err(FAILED.into());
        };
        let size = self.length + if self.validation.line_len > 0 { 2 } else { 0 };
        let message = self
            .validation
            .read(self.file, self.length, session.failed.clone())?;
        session.submit(envelope, message, size).await
    }

    pub(in super::super) async fn finish(
        self,
        responses: Option<&HashMap<String, HttpFixture>>,
        credential: impl AsyncFnOnce(&Settings) -> Result<String, String> + Send,
    ) -> Result<(), String> {
        let Target::Once(settings) = self.target else {
            return Err(FAILED.into());
        };
        let envelope = settings.validate()?;
        let message = self.validation.message(self.file, self.length)?;
        settings
            .send(responses, || credential(&settings), envelope, message)
            .await
    }
}

#[derive(Default)]
pub(super) struct Validation {
    headers: Vec<u8>,
    in_body: bool,
    line_len: usize,
    cr: bool,
    eight_bit: bool,
    utf8_headers: bool,
}

impl Validation {
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.eight_bit |= !bytes.is_ascii();
        for &byte in bytes {
            if !self.in_body {
                self.headers.push(byte);
                if self.headers.len() > 65536 + 2 {
                    return Err(LIMIT.into());
                }
            }
            match byte {
                b'\n' if self.cr => {
                    if !self.in_body && self.line_len == 0 {
                        mime::validate(&self.headers, true)?;
                        self.utf8_headers = !self.headers.is_ascii();
                        self.headers = Vec::new();
                        self.in_body = true;
                    }
                    self.line_len = 0;
                    self.cr = false;
                }
                0 | b'\n' => return Err(MALFORMED.into()),
                _ if self.cr => return Err(MALFORMED.into()),
                b'\r' => self.cr = true,
                _ if self.line_len == 998 => return Err(MALFORMED.into()),
                _ => self.line_len += 1,
            }
        }
        Ok(())
    }

    pub(super) fn message(
        self,
        file: File,
        length: u64,
    ) -> Result<Message<impl Iterator<Item = Vec<u8>>>, String> {
        self.read(file, length, Arc::default())
    }
    fn read(
        self,
        mut file: File,
        mut remaining: u64,
        failed: Arc<AtomicBool>,
    ) -> Result<Message<impl Iterator<Item = Vec<u8>>>, String> {
        if !self.in_body || self.cr {
            return Err(MALFORMED.into());
        }
        file.rewind().map_err(|_| FAILED)?;

        let read_failed = failed.clone();
        let chunks = std::iter::from_fn(move || {
            if remaining == 0 {
                return None;
            }
            let mut chunk = vec![0; remaining.min(32 * 1024) as usize];
            if file.read_exact(&mut chunk).is_err() {
                read_failed.store(true, Ordering::Relaxed);
                return None;
            }
            remaining -= chunk.len() as u64;
            Some(chunk)
        });
        Ok(Message {
            chunks,
            failed,
            eight_bit: self.eight_bit,
            utf8_headers: self.utf8_headers,
        })
    }
}
