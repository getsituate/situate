use super::OwnerKey;
use situate_core::ai_storage::ConversationCache;
use std::collections::VecDeque;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub(super) struct Warmup {
    key: OwnerKey,
    scope: String,
    pub(super) cache: ConversationCache,
    pub(super) stop: CancellationToken,
    finished: CancellationToken,
    claimed: bool,
}

#[derive(Default)]
pub(super) struct Prefetch {
    active: Option<Warmup>,
    ready: VecDeque<Warmup>,
}

impl Prefetch {
    pub(super) fn start(&mut self, key: OwnerKey, scope: String) -> Option<Warmup> {
        if self.active.is_some() || self.ready.iter().any(|item| item.key == key) {
            return None;
        }
        let work = Warmup {
            key,
            scope,
            cache: ConversationCache::default(),
            stop: CancellationToken::new(),
            finished: CancellationToken::new(),
            claimed: false,
        };
        self.active = Some(work.clone());
        Some(work)
    }

    pub(super) fn foreground(
        &mut self,
        key: &OwnerKey,
    ) -> (ConversationCache, Option<CancellationToken>) {
        if let Some(active) = &mut self.active {
            if &active.key == key && !active.stop.is_cancelled() {
                active.claimed = true;
                return (active.cache.clone(), Some(active.finished.clone()));
            }
            if !active.claimed {
                active.stop.cancel();
            }
        }
        let cache = self
            .ready
            .iter()
            .position(|item| &item.key == key)
            .and_then(|index| self.ready.remove(index))
            .map(|work| work.cache)
            .unwrap_or_default();
        (cache, None)
    }

    pub(super) fn finish(&mut self, warmed: bool) {
        if let Some(work) = self.active.take() {
            work.finished.cancel();
            if warmed && !work.claimed && !work.stop.is_cancelled() {
                if self.ready.len() == 6 {
                    self.ready.pop_front();
                }
                self.ready.push_back(work);
            }
        }
    }

    pub(super) fn cancel(&self, key: &OwnerKey) {
        self.cancel_pending(|work| &work.key == key);
    }

    pub(super) fn cancel_scope(&self, scope: Option<&str>) {
        self.cancel_pending(|work| scope.is_none_or(|scope| work.scope == scope));
    }

    fn cancel_pending(&self, matches: impl FnOnce(&Warmup) -> bool) {
        if let Some(active) = &self.active
            && !active.claimed
            && matches(active)
        {
            active.stop.cancel();
        }
    }

    pub(super) fn invalidate_scope(&mut self, scope: &str) {
        self.ready.retain(|work| work.scope != scope);
        if let Some(active) = &self.active
            && active.scope == scope
        {
            active.stop.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(session: usize, id: &str) -> OwnerKey {
        OwnerKey {
            session,
            conversation: id.into(),
        }
    }

    #[test]
    fn opening_the_same_chat_joins_its_scan() {
        let mut prefetch = Prefetch::default();
        let first = chat(1, "first");
        let work = prefetch.start(first.clone(), "workspace".into()).unwrap();
        assert!(
            prefetch
                .start(chat(1, "second"), "workspace".into())
                .is_none()
        );
        let (_, wait) = prefetch.foreground(&first);
        let wait = wait.unwrap();
        assert!(!wait.is_cancelled());
        assert!(!work.stop.is_cancelled());
        prefetch.finish(true);
        assert!(wait.is_cancelled());
    }

    #[test]
    fn foreground_other_chat_does_not_wait_for_background() {
        let mut prefetch = Prefetch::default();
        let first = chat(1, "first");
        let work = prefetch.start(first.clone(), "workspace".into()).unwrap();
        assert!(prefetch.foreground(&chat(1, "second")).1.is_none());
        assert!(work.stop.is_cancelled());
        prefetch.finish(true);
        assert!(prefetch.start(first, "workspace".into()).is_some());
    }

    #[test]
    fn workspace_invalidation_clears_prepared_and_running_work() {
        let mut prefetch = Prefetch::default();
        let first = chat(1, "first");
        prefetch.start(first.clone(), "workspace".into()).unwrap();
        prefetch.finish(true);
        assert!(prefetch.start(first.clone(), "workspace".into()).is_none());
        let work = prefetch
            .start(chat(1, "second"), "workspace".into())
            .unwrap();
        prefetch.invalidate_scope("workspace");
        assert!(work.stop.is_cancelled());
        prefetch.finish(true);
        assert!(prefetch.start(first, "workspace".into()).is_some());
    }
}
