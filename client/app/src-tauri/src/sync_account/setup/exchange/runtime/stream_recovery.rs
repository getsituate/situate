use super::*;
use crate::sync_account::records::events::tests::{OK, TestVault, accept, request, server};
use sha2::{Digest, Sha256};
use situate_sync_protocol::{RecoveryLogPage, RecoveryLogRequest, Scope, SignedEntry};
use tokio::{io::AsyncWriteExt, time::timeout};

fn vector(name: &str) -> Vec<u8> {
    let bytes = include_str!(
        "../../../../../../../../services/backend/sync-protocol/tests/vectors/log_v1.txt"
    )
    .lines()
    .filter_map(|line| line.split_once(' '))
    .find(|(key, _)| *key == name)
    .unwrap()
    .1
    .as_bytes();
    let (pairs, remainder) = bytes.as_chunks::<2>();
    assert!(remainder.is_empty(), "incomplete hex byte in {name}");
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

#[tokio::test]
async fn dropped_stream_wakes_a_quiet_poll_and_missed_publications_do_not_wait_for_reconnect() {
    let (client, listener, acceptor) = server().await;
    let data = tempfile::tempdir().unwrap();
    let mut subscription = None;
    client.subscribe(data.path(), [1; 32], Arc::new(TestVault), &mut subscription);
    let mut subscription = subscription.unwrap();
    let records = client
        .records_by_locator(data.path(), Arc::new(TestVault), [1; 32])
        .unwrap();
    let scope = Scope::decode(&vector("scope")).unwrap();
    let publication = SignedEntry::decode(&vector("publication")).unwrap();
    let previous = publication.body().previous().unwrap();
    let tip = publication.hash(&scope);
    let poll = async |anchor, page: RecoveryLogPage| {
        let query = RecoveryLogRequest::new(scope, Some(anchor), 1, None).unwrap();
        let binding = Sha256::digest("ab".repeat(32)).into();
        let (result, ()) = tokio::join!(records.poll_member(binding, query), async {
            let mut socket = request(&listener, &acceptor, Some(&query.encode())).await;
            let body = page.encode(query).unwrap();
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.situate.sync+cbor\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(headers.as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
        });
        assert_eq!(result.unwrap().unwrap(), page);
    };
    let mut peer = accept(&listener, &acceptor).await;
    peer.write_all(OK).await.unwrap();
    peer.write_all(b"event: ready\ndata: 1\n\n").await.unwrap();
    timeout(Duration::from_secs(3), subscription.live.changed())
        .await
        .unwrap()
        .unwrap();
    assert!(subscription.connected());
    let mut state = State::new(Uuid::new_v4(), false);
    let initial = state.begin().unwrap();
    state.finish(initial, Outcome::new(Phase::Quiet));
    let mut remote = RemoteTimer::default();
    let next = async |remote: &RemoteTimer,
                      subscription: &mut Subscription,
                      phase: Phase,
                      expected: Wake| {
        let wake = wait_for_cycle(
            &CancellationToken::new(),
            &Notify::new(),
            &Notify::new(),
            Some(phase),
            remote.remaining(),
            Some(&mut subscription.live),
        )
        .await;
        assert_eq!(wake, expected);
        assert_eq!(remote.scan(wake, Some(Instant::now())), Scan::Remote);
    };
    remote.schedule(subscription.connected(), false, &mut rand::thread_rng());
    let dropped = Instant::now();
    drop(peer);
    timeout(
        Duration::from_secs(3),
        next(&remote, &mut subscription, state.status.phase, Wake::Hint),
    )
    .await
    .unwrap();
    assert!(!subscription.connected());
    let check = state.begin().unwrap();
    assert!(state.status.phase == Phase::Quiet && state.status.problem.is_none());
    poll(
        previous,
        RecoveryLogPage {
            tip: previous,
            entries: vec![],
        },
    )
    .await;
    assert!(state.finish(check, Outcome::new(Phase::Quiet)).is_none());
    remote.schedule(subscription.connected(), false, &mut rand::thread_rng());

    let mut refused = accept(&listener, &acceptor).await;
    assert!(dropped.elapsed() >= Duration::from_secs(2));
    let failed = Instant::now();
    refused
        .write_all(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
    drop(refused);
    next(&remote, &mut subscription, state.status.phase, Wake::Timer).await;
    assert!(!subscription.connected());
    poll(
        previous,
        RecoveryLogPage {
            tip,
            entries: vec![(publication, None)],
        },
    )
    .await;
    remote.schedule(subscription.connected(), false, &mut rand::thread_rng());

    let mut restored = accept(&listener, &acceptor).await;
    assert!(failed.elapsed() >= Duration::from_secs(4));
    restored.write_all(OK).await.unwrap();
    restored
        .write_all(b"event: ready\ndata: 1\n\n")
        .await
        .unwrap();
    next(&remote, &mut subscription, state.status.phase, Wake::Hint).await;
    assert!(subscription.connected());
    poll(
        tip,
        RecoveryLogPage {
            tip,
            entries: vec![],
        },
    )
    .await;
}
