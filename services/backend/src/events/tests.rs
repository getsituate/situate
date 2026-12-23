use futures_util::FutureExt;

use super::*;

fn session(id: usize) -> Session {
    Session {
        account: "owner".into(),
        device: id.to_string(),
        digest: [id as u8; 32],
    }
}

#[tokio::test]
async fn full_queue_rotates_in_order_and_defers_excess_turnover() {
    let mut registry = Registry::default();
    let now = Instant::now();
    let mut listeners: VecDeque<_> = (0..CAPACITY)
        .map(|id| registry.register(session(id), now).unwrap())
        .collect();
    for id in CAPACITY..CAPACITY + MAX_REPLACEMENTS {
        listeners.push_back(registry.register(session(id), now).unwrap());
        let mut oldest = listeners.pop_front().unwrap();
        assert_eq!(oldest.next().now_or_never(), Some(Some(Hint::Reconnect)));
        assert_eq!(oldest.next().now_or_never(), Some(None));
    }
    let next = session(CAPACITY + MAX_REPLACEMENTS);
    assert!(
        registry
            .register(next.clone(), now + RETRY_DELAY - Duration::from_millis(1))
            .is_none()
    );
    for listener in &mut listeners {
        assert!(listener.next().now_or_never().is_none());
    }
    let _admitted = registry.register(next, now + RETRY_DELAY).unwrap();
    assert_eq!(
        listeners.front_mut().unwrap().next().now_or_never(),
        Some(Some(Hint::Reconnect))
    );
}

#[tokio::test]
async fn displaced_clients_compete_with_new_listeners_for_the_same_turnover_budget() {
    let mut registry = Registry::default();
    let now = Instant::now();
    let mut active: VecDeque<_> = (0..128)
        .map(|id| registry.register(session(id), now).unwrap())
        .collect();
    let mut waiting = VecDeque::from_iter(128..136);
    for window in 0..3 {
        let at = now + Duration::from_secs(window * 10);
        let mut deferred = VecDeque::new();
        let mut displaced = VecDeque::new();
        for id in waiting {
            if let Some(listener) = registry.register(session(id), at) {
                let mut oldest = active.pop_front().unwrap();
                assert_eq!(oldest.next().now_or_never(), Some(Some(Hint::Reconnect)));
                displaced.push_back(oldest.session.device.parse::<usize>().unwrap());
                active.push_back(listener);
            } else {
                deferred.push_back(id);
            }
        }
        assert_eq!(registry.queue.lock().unwrap().len(), 128);
        assert_eq!(displaced.len(), 4);
        assert_eq!(deferred.len(), 4);
        waiting = deferred;
        waiting.extend(displaced);
    }
}

#[tokio::test]
async fn duplicate_retires_only_its_predecessor_and_disconnect_frees_capacity() {
    let mut registry = Registry::default();
    let now = Instant::now();
    let mut oldest = registry.register(session(1), now).unwrap();
    let mut duplicate = registry.register(session(2), now).unwrap();
    let mut replacement = registry.register(session(2), now).unwrap();
    assert_eq!(duplicate.next().now_or_never(), Some(Some(Hint::Reconnect)));
    drop(duplicate);
    assert_eq!(registry.queue.lock().unwrap().len(), 2);
    assert!(oldest.next().now_or_never().is_none());
    assert!(replacement.next().now_or_never().is_none());
    drop((oldest, replacement));
    assert!(registry.queue.lock().unwrap().is_empty());
}

#[tokio::test]
async fn slow_listener_coalesces_changes_and_loses_pending_hints_on_revocation() {
    let mut registry = Registry::default();
    let mut listener = registry.register(session(1), Instant::now()).unwrap();
    let changed = || {
        registry.queue.lock().unwrap()[0]
            .1
            .send_replace(Hint::Changed);
    };
    changed();
    changed();
    assert_eq!(listener.next().now_or_never(), Some(Some(Hint::Changed)));
    assert!(listener.next().now_or_never().is_none());
    changed();
    registry.queue.lock().unwrap().clear();
    assert_eq!(listener.next().now_or_never(), Some(None));
}
