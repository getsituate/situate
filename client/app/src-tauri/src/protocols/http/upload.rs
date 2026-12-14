use super::{FAILED, INVALID, Responses, Target, transport::idle};
use futures_util::{Stream, StreamExt, stream};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, io};
use tokio::{
    fs::File,
    io::{AsyncSeekExt, AsyncWriteExt},
    sync::{mpsc, watch},
    task::JoinHandle,
};
use tokio_util::{io::ReaderStream, sync::CancellationToken};

const BLOCK: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Destination {
    pub(super) url: String,
    pub(super) method: String,
    #[serde(default)]
    pub(super) headers: BTreeMap<String, String>,
}

impl Destination {
    pub(super) fn target(self) -> Result<Target, String> {
        let target = Target::new(self.url, self.method, self.headers, false)?;
        if !target.is_write() {
            return Err(INVALID.into());
        }
        Ok(target)
    }
}

pub(super) struct Deferred {
    target: Target,
    size: u64,
    remaining: u64,
    file: Option<File>,
}

impl Deferred {
    pub(super) async fn open(target: Target, size: u64, check: bool) -> Result<Self, String> {
        let file = if check || size == 0 {
            None
        } else {
            let file = idle(tokio::task::spawn_blocking(tempfile::tempfile))
                .await?
                .map_err(|_| super::super::spool::UNAVAILABLE)?;
            Some(File::from_std(file))
        };
        Ok(Self {
            target,
            size,
            remaining: size,
            file,
        })
    }

    pub(super) async fn write(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len() as u64)
            .ok_or(INVALID)?;
        if let Some(file) = &mut self.file {
            super::super::spool::before_write(file, bytes.len())?;
            for block in bytes.chunks(BLOCK) {
                idle(file.write_all(block)).await?;
            }
            idle(file.flush()).await?;
        }
        Ok(())
    }

    pub(super) async fn finish(self, responses: Option<&Responses>) -> Result<Value, String> {
        if self.remaining != 0 {
            return Err(INVALID.into());
        }
        let Some(mut file) = self.file else {
            return self
                .target
                .send(Vec::new(), responses)
                .await?
                .collect(true)
                .await;
        };
        idle(file.rewind()).await?;
        let blocks = ReaderStream::with_capacity(file, BLOCK)
            .map(|result| result.map(|bytes| bytes.to_vec()));
        transmit(self.target, blocks, Some(self.size)).await
    }
}

pub(super) enum Direct {
    Fixture(Box<Target>),
    Live(Pump),
}

pub(super) struct Pump {
    sender: mpsc::Sender<Option<Vec<u8>>>,
    task: JoinHandle<Result<Value, String>>,
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Direct {
    pub(super) fn open(target: Target, check: bool) -> Self {
        if check {
            return Self::Fixture(Box::new(target));
        }
        // Channel closure is interruption. Only an explicit finish may end the body cleanly.
        let (sender, receiver) = mpsc::channel::<Option<Vec<u8>>>(1);
        let blocks = stream::unfold(receiver, |mut receiver| async move {
            match receiver.recv().await {
                Some(Some(block)) => Some((Ok(block), receiver)),
                Some(None) => None,
                None => Some((Err(io::ErrorKind::Interrupted.into()), receiver)),
            }
        });
        let task = tokio::spawn(transmit(target, blocks, None));
        Self::Live(Pump { sender, task })
    }

    pub(super) async fn write(&mut self, bytes: &[u8]) -> Result<Option<Value>, String> {
        let Self::Live(pump) = self else {
            return Ok(None);
        };
        for block in bytes.chunks(BLOCK) {
            tokio::select! {
                biased;
                result = &mut pump.task => return result.map_err(|_| FAILED)?.map(Some),
                sent = pump.sender.send(Some(block.to_vec())) => {
                    if sent.is_err() { return (&mut pump.task).await.map_err(|_| FAILED)?.map(Some); }
                }
            }
        }
        Ok(None)
    }

    pub(super) async fn finish(self, responses: Option<&Responses>) -> Result<Value, String> {
        match self {
            Self::Fixture(target) => {
                target
                    .send(Vec::new(), responses)
                    .await?
                    .collect(true)
                    .await
            }
            Self::Live(mut pump) => {
                tokio::select! {
                    biased;
                    result = &mut pump.task => return result.map_err(|_| FAILED)?,
                    _ = pump.sender.send(None) => (),
                }
                (&mut pump.task).await.map_err(|_| FAILED)?
            }
        }
    }
}

async fn transmit(
    target: Target,
    blocks: impl Stream<Item = io::Result<Vec<u8>>> + Send + 'static,
    size: Option<u64>,
) -> Result<Value, String> {
    let (progress, observed) = watch::channel(false);
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    let body = stream::unfold(
        (Box::pin(blocks), progress, cancel, size),
        |(mut blocks, progress, cancel, mut left)| async move {
            let item = tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(io::ErrorKind::Interrupted.into()),
                item = blocks.next() => match item {
                    Some(Ok(bytes)) => {
                        if let Some(count) = &mut left { *count -= bytes.len() as u64; }
                        progress.send_replace(left == Some(0));
                        Ok(bytes)
                    }
                    Some(Err(error)) => Err(error),
                    None if left.is_some_and(|count| count > 0) => Err(io::ErrorKind::UnexpectedEof.into()),
                    None => {
                        progress.send_replace(true);
                        return None;
                    }
                },
            };
            Some((item, (blocks, progress, cancel, left)))
        },
    );
    let response = target
        .upload(reqwest::Body::wrap_stream(body), size)
        .await?;
    // An early rejection is useful to callers, but an incomplete upload is never a success.
    if (200..300).contains(&response.status) && !*observed.borrow() {
        return Err(FAILED.into());
    }
    response.collect(true).await
}
