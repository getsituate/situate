use super::super::SourceActivity;
use super::{
    Auth, Dispatch, Download, FAILED, Grants, INVALID, Responses, Target, transport::idle,
};
use futures_util::{Stream, StreamExt, stream};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::{
    fs::File,
    io::{AsyncSeekExt, AsyncWriteExt},
    sync::{mpsc, watch},
    task::JoinHandle,
};
use tokio_util::{io::ReaderStream, sync::CancellationToken};

const BLOCK: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Destination {
    url: String,
    method: String,
    #[serde(default = "super::default_idle_ms")]
    idle_timeout_ms: u64,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    auth: Auth,
}

impl Destination {
    pub(super) fn target(self, dispatch: Dispatch) -> Result<(Target, Auth), String> {
        let target = Target::new(
            self.url,
            self.method,
            self.headers,
            false,
            self.idle_timeout_ms,
            dispatch,
        )?;
        if target.forbids_body() {
            return Err(INVALID.into());
        }
        Ok((target, self.auth))
    }
}

pub(super) struct Deferred {
    target: Target,
    auth: Auth,
    binding: Option<String>,
    size: u64,
    file: Option<File>,
}

impl Deferred {
    pub(super) async fn open(
        target: Target,
        auth: Auth,
        grants: &impl Grants,
        check: bool,
    ) -> Result<Self, String> {
        let binding = target.binding(&auth, grants).await?;
        let file = if check {
            None
        } else {
            let file = idle(tokio::task::spawn_blocking(tempfile::tempfile))
                .await?
                .map_err(|_| super::super::spool::UNAVAILABLE)?;
            Some(File::from_std(file))
        };
        Ok(Self {
            target,
            auth,
            binding,
            size: 0,
            file,
        })
    }

    pub(super) async fn write(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        self.size = self.size.checked_add(bytes.len() as u64).ok_or(INVALID)?;
        if let Some(file) = &mut self.file {
            super::super::spool::before_write(file, bytes.len())?;
            for block in bytes.chunks(BLOCK) {
                idle(file.write_all(block)).await?;
            }
            idle(file.flush()).await?;
        }
        Ok(())
    }

    pub(super) async fn finish(
        self,
        responses: Option<&Responses>,
        grants: &impl Grants,
    ) -> Result<Download, String> {
        let target = self
            .target
            .authorize(self.auth, grants, self.binding.as_deref())
            .await?;
        let Some(mut file) = self.file else {
            return target.send(Vec::new(), responses).await;
        };
        if self.size == 0 {
            return target.upload(Vec::new().into(), Some(0), None).await;
        }
        idle(file.rewind()).await?;
        let blocks = ReaderStream::with_capacity(file, BLOCK)
            .map(|result| result.map(|bytes| bytes.to_vec()));
        transmit(target, blocks, Some(self.size), None).await
    }
}

pub(super) enum Direct {
    Fixture(Box<Target>),
    Live(Pump),
}

pub(super) struct Pump {
    sender: mpsc::Sender<Option<Vec<u8>>>,
    task: JoinHandle<Result<Download, String>>,
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) struct SourceWait {
    waiting: Arc<AtomicBool>,
    channel: mpsc::WeakSender<Option<Vec<u8>>>,
    source: SourceActivity,
}

impl SourceWait {
    pub(super) fn active(&self, idle: std::time::Duration) -> bool {
        self.waiting.load(Ordering::Acquire)
            && self
                .channel
                .upgrade()
                .is_some_and(|sender| !sender.is_closed() && sender.capacity() > 0)
            && self.source.active(idle)
    }
}

impl Direct {
    pub(super) fn open(target: Target, check: bool, source: SourceActivity) -> Self {
        if check {
            return Self::Fixture(Box::new(target));
        }
        // Channel closure is interruption. Only an explicit finish may end the body cleanly.
        let (sender, receiver) = mpsc::channel::<Option<Vec<u8>>>(1);
        let waiting = Arc::new(AtomicBool::new(false));
        let input = SourceWait {
            waiting: waiting.clone(),
            channel: sender.downgrade(),
            source,
        };
        let blocks = stream::unfold((receiver, waiting), |(mut receiver, waiting)| async move {
            waiting.store(true, Ordering::Release);
            let block = receiver.recv().await;
            waiting.store(false, Ordering::Release);
            match block {
                Some(Some(block)) => Some((Ok(block), (receiver, waiting))),
                Some(None) => None,
                None => Some((Err(io::ErrorKind::Interrupted.into()), (receiver, waiting))),
            }
        });
        let task = tokio::spawn(transmit(target, blocks, None, Some(input)));
        Self::Live(Pump { sender, task })
    }

    pub(super) async fn write(&mut self, bytes: &[u8]) -> Result<Option<Download>, String> {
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

    pub(super) async fn finish(self, responses: Option<&Responses>) -> Result<Download, String> {
        match self {
            Self::Fixture(target) => target.send(Vec::new(), responses).await,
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
    input: Option<SourceWait>,
) -> Result<Download, String> {
    let (progress, observed) = watch::channel(false);
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    let body = stream::unfold(
        (Box::pin(blocks), progress, cancel, size),
        |(mut blocks, progress, cancel, mut left)| async move {
            let item = tokio::select! {
                biased;
                // An error or EOF here would tear down an early response or finish a partial request.
                _ = cancel.cancelled() => {
                    drop(blocks);
                    return std::future::pending().await;
                },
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
        .upload(reqwest::Body::wrap_stream(body), size, input)
        .await?;
    // An early rejection is useful to callers, but an incomplete upload is never a success.
    if (200..300).contains(&response.status) && !*observed.borrow() {
        return Err(FAILED.into());
    }
    Ok(response)
}
