use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use situate_sync_protocol::VerifiedLog;
use tokio::sync::watch;

use crate::{Result, RollingBudget, Session, Store, read_digest};

const CAPACITY: usize = 128;
const MAX_REPLACEMENTS: usize = 4;
pub const RETRY_DELAY: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hint {
    Changed,
    Reconnect,
}

type Queue = Mutex<VecDeque<(Arc<Session>, watch::Sender<Hint>)>>;

#[derive(Default)]
pub(crate) struct Registry {
    queue: Arc<Queue>,
    attempts: VecDeque<Instant>,
    replacements: VecDeque<Instant>,
}

pub struct Subscription {
    queue: Weak<Queue>,
    session: Arc<Session>,
    receiver: watch::Receiver<Hint>,
}

impl Subscription {
    pub async fn next(&mut self) -> Option<Hint> {
        self.receiver.changed().await.ok()?;
        let hint = *self.receiver.borrow_and_update();
        // A dropped sender revokes even a change still waiting in the channel.
        (hint == Hint::Reconnect || !self.receiver.is_closed()).then_some(hint)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(queue) = self.queue.upgrade() {
            let mut queue = queue.lock().unwrap();
            // A replacement may already be listening with the same bearer.
            queue.retain(|(session, _)| !Arc::ptr_eq(session, &self.session));
            tracing::info!(event = "sync_listener_closed", active = queue.len());
        }
    }
}

fn admit(window: &mut VecDeque<Instant>, limit: usize, now: Instant) -> bool {
    while window
        .front()
        .is_some_and(|t| now.duration_since(*t) >= RETRY_DELAY)
    {
        window.pop_front();
    }
    if window.len() == limit {
        return false;
    }
    window.push_back(now);
    true
}

impl Registry {
    fn register(&mut self, session: Session, now: Instant) -> Option<Subscription> {
        let mut queue = self.queue.lock().unwrap();
        let duplicate = queue.iter().position(|(existing, _)| {
            existing.account == session.account && existing.device == session.device
        });
        if duplicate.is_some() || queue.len() == CAPACITY {
            if !admit(&mut self.replacements, MAX_REPLACEMENTS, now) {
                tracing::info!(event = "sync_listener_deferred", active = queue.len());
                return None;
            }
            let (_, retired) = queue.remove(duplicate.unwrap_or(0)).unwrap();
            retired.send_replace(Hint::Reconnect);
            tracing::info!(
                event = "sync_listener_replaced",
                duplicate = duplicate.is_some()
            );
        }
        let session = Arc::new(session);
        let (sender, receiver) = watch::channel(Hint::Changed);
        queue.push_back((session.clone(), sender));
        tracing::info!(
            event = "sync_listener_opened",
            active = queue.len(),
            capacity = CAPACITY
        );
        Some(Subscription {
            queue: Arc::downgrade(&self.queue),
            session,
            receiver,
        })
    }
}

impl Store {
    fn listener_budget(&mut self, kind: &'static str, total: usize) -> Result<bool> {
        let budget = RollingBudget {
            kind,
            total,
            window: RETRY_DELAY,
            per_source: total,
            per_recipient: total,
            cooldown: Duration::ZERO,
        };
        Ok(self.spend_rolling(budget, None, None)?.is_none())
    }

    /// Register on the service writer after authenticating the current session.
    pub fn listen(&mut self, bearer: &str) -> Result<Option<Subscription>> {
        // Also bound authentication work when clients disconnect before each retry.
        let limit = CAPACITY + MAX_REPLACEMENTS;
        let admitted = if self.overlaps() {
            self.listener_budget("listener_attempts", limit)?
        } else {
            admit(&mut self.events.attempts, limit, Instant::now())
        };
        if !admitted {
            tracing::info!(event = "sync_listener_attempts_limited");
            return Ok(None);
        }
        let session = self.authenticate(bearer)?;
        if self.overlaps() {
            let replacing = {
                let queue = self.events.queue.lock().unwrap();
                queue.len() == CAPACITY
                    || queue.iter().any(|(old, _)| {
                        old.account == session.account && old.device == session.device
                    })
            };
            if replacing && !self.listener_budget("listener_replacements", MAX_REPLACEMENTS)? {
                return Ok(None);
            }
        }
        Ok(self.events.register(session, Instant::now()))
    }

    pub fn refresh_listeners(&self) {
        self.update_listeners(None);
    }

    pub(crate) fn notify_peers(&self, publisher: &Session, log: &VerifiedLog) {
        self.update_listeners(Some((publisher, log)));
    }

    fn update_listeners(&self, publication: Option<(&Session, &VerifiedLog)>) {
        let eligible = |session: &Session| {
            publication.is_none_or(|(publisher, log)| {
                session.account == publisher.account
                    && session.device != publisher.device
                    && session
                        .device
                        .parse()
                        .is_ok_and(|device| log.device(device).is_some())
            })
        };
        let digests: Vec<_> = self
            .events
            .queue
            .lock()
            .unwrap()
            .iter()
            .filter(|(session, _)| eligible(session))
            .map(|(session, _)| session.digest)
            .collect();
        if digests.is_empty() {
            return;
        }
        // Never fail a committed write or deliver a hint on uncertain authorization.
        let current = self.live_sessions(&digests).unwrap_or_else(|error| {
            tracing::warn!(
                event = "sync_listener_check_failed",
                reason = error.diagnostic_code()
            );
            HashSet::new()
        });
        self.events
            .queue
            .lock()
            .unwrap()
            .retain(|(session, sender)| {
                if !eligible(session) {
                    return true;
                }
                if !current.contains(session.as_ref()) {
                    return false;
                }
                if publication.is_some() {
                    sender.send_replace(Hint::Changed);
                }
                true
            });
    }

    fn live_sessions(&self, digests: &[crate::Digest]) -> Result<HashSet<Session>> {
        let keys: Vec<_> = digests.iter().map(|digest| digest.as_slice()).collect();
        self.db
            .borrow_mut()
            .query(
                "SELECT account_id, device_id, digest FROM sessions WHERE digest = ANY($1)",
                &[&keys],
            )?
            .iter()
            .map(|row| {
                Ok(Session {
                    account: row.try_get(0)?,
                    device: row.try_get(1)?,
                    digest: read_digest(row, 2)?,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
