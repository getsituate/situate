use super::{Client, Vault};
use crate::sync_account::records::events::End;
use rand::Rng;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

type Locator = [u8; 32];

#[derive(Default)]
pub(in crate::sync_account) struct Streams(Mutex<HashMap<Locator, Weak<Stream>>>);

struct Stream {
    live: watch::Sender<bool>,
    stop: CancellationToken,
}

pub(in crate::sync_account) struct Subscription {
    locator: Locator,
    pub(in crate::sync_account) live: watch::Receiver<bool>,
}

impl Subscription {
    pub(in crate::sync_account) fn connected(&self) -> bool {
        self.live.has_changed().is_ok() && *self.live.borrow()
    }
}

impl Streams {
    fn subscribe(&self, locator: Locator) -> (Subscription, Option<Arc<Stream>>) {
        let mut streams = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(stream) = streams.get(&locator).and_then(Weak::upgrade)
            && !stream.live.is_closed()
            && !stream.stop.is_cancelled()
        {
            let mut live = stream.live.subscribe();
            // The first exchange may have missed a hint before joining this stream.
            if *live.borrow() {
                live.mark_changed();
            }
            return (Subscription { locator, live }, None);
        }
        streams.retain(|_, stream| stream.strong_count() > 0);
        let (sender, live) = watch::channel(false);
        let stream = Arc::new(Stream {
            live: sender,
            stop: CancellationToken::new(),
        });
        streams.insert(locator, Arc::downgrade(&stream));
        (Subscription { locator, live }, Some(stream))
    }

    pub(super) fn retire(&self, locator: Locator) {
        if let Some(stream) = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&locator)
            .and_then(|stream| stream.upgrade())
        {
            stream.stop.cancel();
        }
    }

    pub(crate) fn reset(&self) {
        for stream in self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain()
            .filter_map(|(_, stream)| stream.upgrade())
        {
            stream.stop.cancel();
        }
    }
}

impl Client {
    pub(in crate::sync_account) fn subscribe(
        self: &Arc<Self>,
        data: &std::path::Path,
        locator: Locator,
        vault: Arc<dyn Vault>,
        current: &mut Option<Subscription>,
    ) {
        if current
            .as_ref()
            .is_some_and(|s| s.locator == locator && s.live.has_changed().is_ok())
        {
            return;
        }
        let (subscription, start) = self.streams.subscribe(locator);
        *current = Some(subscription);
        if let Some(stream) = start {
            let client = self.clone();
            let data = data.to_owned();
            tokio::spawn(async move {
                tokio::select! {
                    biased;
                    _ = stream.stop.cancelled() => (),
                    _ = stream.live.closed() => (),
                    _ = stream.run(&client, data, locator, vault) => (),
                }
            });
        }
    }
}

impl Stream {
    async fn run(&self, client: &Client, data: PathBuf, locator: Locator, vault: Arc<dyn Vault>) {
        let mut backoff = Duration::from_secs(2);
        loop {
            let Ok(records) = client.records_by_locator(&data, vault.clone(), locator) else {
                return;
            };
            let started = tokio::time::Instant::now();
            let result = records
                .listen(|| {
                    self.live.send_replace(true);
                })
                .await;
            if started.elapsed() >= Duration::from_secs(60) {
                backoff = Duration::from_secs(2);
            }
            let delay = match result {
                End::Unauthorized => return,
                End::Retry(wait) => wait.max(backoff),
                End::Disconnected => backoff,
            };
            self.live.send_if_modified(std::mem::take);
            let jitter = rand::thread_rng()
                .gen_range(Duration::ZERO..(delay / 2).min(Duration::from_secs(30)));
            let Some(retry) = tokio::time::Instant::now().checked_add(delay.saturating_add(jitter))
            else {
                return;
            };
            tokio::time::sleep_until(retry).await;
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn workspaces_share_one_stream_and_own_independent_coalesced_wakeups() {
        let streams = Streams::default();
        let (mut first, start) = streams.subscribe([1; 32]);
        let stream = start.unwrap();
        assert!(!first.connected());
        stream.live.send_replace(true);
        first.live.changed().await.unwrap();
        assert!(first.connected());
        let (mut second, start) = streams.subscribe([1; 32]);
        assert!(start.is_none());
        assert!(second.live.has_changed().unwrap());
        second.live.changed().await.unwrap();
        stream.live.send_replace(true);
        stream.live.send_replace(true);
        first.live.changed().await.unwrap();
        assert!(!first.live.has_changed().unwrap());
        assert!(second.live.has_changed().unwrap());
        drop(first);
        assert!(!stream.live.is_closed());
        drop(second);
        stream.live.closed().await;
        let (_next, start) = streams.subscribe([1; 32]);
        assert!(start.is_some());
    }

    #[tokio::test]
    async fn replacing_a_saved_session_cancels_only_its_listener() {
        let streams = Streams::default();
        let (mut old, a) = streams.subscribe([1; 32]);
        let (_other, b) = streams.subscribe([2; 32]);
        let (a, b) = (a.unwrap(), b.unwrap());
        streams.retire([1; 32]);
        assert!(a.stop.is_cancelled());
        assert!(!b.stop.is_cancelled());
        let (_replacement, c) = streams.subscribe([1; 32]);
        drop(a);
        assert!(old.live.changed().await.is_err());
        assert!(!old.connected());
        streams.reset();
        assert!(c.unwrap().stop.is_cancelled());
        assert!(b.stop.is_cancelled());
    }
}
