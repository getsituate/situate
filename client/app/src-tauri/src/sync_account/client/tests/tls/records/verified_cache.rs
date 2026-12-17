use std::num::NonZeroU64;

use ring::signature::Ed25519KeyPair;
use situate_core::sync_pin::{KeyRef, PinStore};
use situate_sync_protocol::{
    Error as ProtocolError, Id, RecoveryLogPage, ReservationRequest, ReservationResponse,
    Transition,
};
use uuid::Uuid;

use super::*;
use crate::sync_account::recovery::{
    PinnedMemberLog, RecoveryError, RecoveryTarget, key_handoff, load_exchange_member, pin_for_log,
};

struct Fixture {
    _pki: tempfile::TempDir,
    _vault_dir: tempfile::TempDir,
    data: tempfile::TempDir,
    vault: Arc<TestVault>,
    tls: TlsFixture,
    client: Client,
    target: RecoveryTarget,
    pins: PinStore,
    first: RecoveryLogPage,
    replacement: (SignedEntry, Option<RecoveryRecord>),
}

impl Fixture {
    async fn start() -> Self {
        let pki = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let vault_dir = tempfile::tempdir().unwrap();
        let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
        let mut tls = TlsFixture::start(pki.path());
        let client = fixture_client(&tls.read().await, "a", NAMESPACE);
        sign_in(&mut tls, "a", &client, data.path(), &vault).await;
        let scope = Scope::decode(&unhex(vector("scope"))).unwrap();
        let target = RecoveryTarget {
            scope,
            binding: Uuid::new_v4(),
            device: UuidV4::from_bytes(unhex(DEVICE).try_into().unwrap()).unwrap(),
            returning: true,
        };
        let full = RecoveryLogPage::decode(
            log_request(scope, None),
            &unhex(vector("replacement_page")),
            None,
        )
        .unwrap();
        let mut first = full;
        let replacement = first.entries.pop().unwrap();
        first.tip = first.entries.last().unwrap().0.hash(&scope);
        let genesis = unhex(vector("rfc8032_key")).try_into().unwrap();
        let log = first.verify_complete(scope, genesis, None).unwrap();
        let pin = pin_for_log(
            target.pin_scope(),
            genesis,
            &log,
            Some(KeyRef::new(Uuid::new_v4()).unwrap()),
        );
        let pins = PinStore::open(data.path(), pin.scope).unwrap();
        pins.initialize_new(&pin).unwrap();
        vault
            .write(&key_handoff::address(&pin, pin.key_ref.unwrap()), &[62; 32])
            .unwrap();
        Self {
            _pki: pki,
            _vault_dir: vault_dir,
            data,
            vault,
            tls,
            client,
            target,
            pins,
            first,
            replacement,
        }
    }

    async fn poll(
        &mut self,
        seed: Option<PinnedMemberLog>,
        replies: Vec<(Option<Id>, Vec<u8>)>,
    ) -> Result<PinnedMemberLog, RecoveryError> {
        let target = self.target;
        let data = self.data.path();
        let records = self
            .client
            .records(data, self.vault.clone(), ADDRESS)
            .unwrap();
        let (result, ()) = tokio::join!(
            async {
                let records = records.select_owner(target.scope, target.device).await?;
                let (member, _) =
                    load_exchange_member(&records, self.vault.clone(), data, target, seed).await?;
                Ok(member)
            },
            async {
                let req = ReservationRequest::Identify {
                    service: target.scope.service,
                };
                let identity = ReservationResponse::Identity(SessionIdentity {
                    account: target.scope.account,
                    device: target.device,
                });
                send(
                    &mut self.tls,
                    &req.encode(),
                    &record_reply(&identity.encode(req).unwrap()),
                )
                .await;
                for (anchor, reply) in replies {
                    send(
                        &mut self.tls,
                        &log_request(target.scope, anchor).encode(),
                        &reply,
                    )
                    .await;
                }
            }
        );
        result
    }

    async fn seed(&mut self) -> PinnedMemberLog {
        let encoded = page_reply(self.target.scope, None, &self.first);
        self.poll(None, vec![(None, encoded)]).await.unwrap()
    }
}

fn log_request(scope: Scope, anchor: Option<Id>) -> RecoveryLogRequest {
    RecoveryLogRequest::new(scope, anchor, 128, None).unwrap()
}

fn page_reply(scope: Scope, anchor: Option<Id>, page: &RecoveryLogPage) -> Vec<u8> {
    record_reply(&page.encode(log_request(scope, anchor)).unwrap())
}

async fn send(tls: &mut TlsFixture, request: &[u8], reply: &[u8]) {
    let mut hex = String::new();
    for byte in request {
        write!(hex, "{byte:02x}").unwrap();
    }
    exchange_record(tls, &hex, reply, std::future::ready(())).await;
}

fn sign(scope: Scope, body: situate_sync_protocol::EntryBody) -> SignedEntry {
    body.sign(
        &scope,
        &Ed25519KeyPair::from_seed_unchecked(&unhex(vector("rfc8032_seed"))).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn verifying_server_repeats_only_the_same_read_and_requires_a_complete_reply() {
    let mut fixture = Fixture::start().await;
    let seed = fixture.seed().await;
    let old = fixture.pins.load().unwrap();
    let anchor = Some(old.entry_hash);
    let next = fixture.replacement.0.hash(&fixture.target.scope);
    let page = RecoveryLogPage {
        tip: next,
        entries: vec![fixture.replacement.clone()],
    };
    let pending =
        b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
    let verified = fixture
        .poll(
            Some(seed),
            vec![
                (anchor, pending.clone()),
                (anchor, pending),
                (anchor, page_reply(fixture.target.scope, anchor, &page)),
            ],
        )
        .await
        .unwrap();
    assert_eq!(verified.log.tip().1, next);
    let previous = fixture.pins.load().unwrap();
    let malformed =
        b"HTTP/1.1 202 Accepted\r\nContent-Length: 1\r\nConnection: close\r\n\r\nx".to_vec();
    assert!(matches!(
        fixture
            .poll(Some(verified), vec![(Some(next), malformed)])
            .await,
        Err(RecoveryError::Transport(RecordError::ReadFailed))
    ));
    assert!(fixture.pins.load().unwrap() == previous);
    fixture.tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn cached_member_checks_empty_anchor_then_replays_through_first_tip_only() {
    let mut fixture = Fixture::start().await;
    let seed = fixture.seed().await;
    let scope = fixture.target.scope;
    let old = fixture.pins.load().unwrap();
    let quiet = RecoveryLogPage {
        tip: old.entry_hash,
        entries: vec![],
    };
    let seed = fixture
        .poll(
            Some(seed),
            vec![(
                Some(old.entry_hash),
                page_reply(scope, Some(old.entry_hash), &quiet),
            )],
        )
        .await
        .unwrap();
    assert!(seed.pin == old);
    let replacement_hash = fixture.replacement.0.hash(&scope);
    let mut body = SignedEntry::decode(&unhex(vector("second")))
        .unwrap()
        .body()
        .clone();
    let Transition::Publication {
        counter, previous, ..
    } = &mut body.transition
    else {
        panic!("expected publication")
    };
    *counter = NonZeroU64::new(3).unwrap();
    *previous = replacement_hash;
    let next = sign(scope, body);
    let target = next.hash(&scope);
    let mut later = next.body().clone();
    later.operation = [94; 32];
    let Transition::Publication {
        counter, previous, ..
    } = &mut later.transition
    else {
        panic!("expected publication")
    };
    *counter = NonZeroU64::new(4).unwrap();
    *previous = target;
    // The later item reuses a signed revision and cannot be replayed as a new head.
    let beyond = sign(scope, later);
    let first = RecoveryLogPage {
        tip: target,
        entries: vec![fixture.replacement.clone()],
    };
    let continuation = RecoveryLogPage {
        tip: beyond.hash(&scope),
        entries: vec![(next, None), (beyond, None)],
    };
    let verified = fixture
        .poll(
            Some(seed),
            vec![
                (
                    Some(old.entry_hash),
                    page_reply(scope, Some(old.entry_hash), &first),
                ),
                (
                    Some(replacement_hash),
                    page_reply(scope, Some(replacement_hash), &continuation),
                ),
            ],
        )
        .await
        .unwrap();
    assert!(verified.pin == fixture.pins.load().unwrap());
    assert_eq!((verified.pin.counter, verified.pin.entry_hash), (3, target));
    assert_eq!(verified.pin.recovery_generation.get(), 2);
    assert!(verified.pin.key_ref == old.key_ref);
    fixture.tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn cached_member_rejects_unknown_anchor_rollback_and_invalid_suffix() {
    let mut fixture = Fixture::start().await;
    let scope = fixture.target.scope;
    let saved = fixture.pins.load().unwrap();
    let anchor = Some(saved.entry_hash);
    let unknown =
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec();
    let seed = fixture.seed().await;
    assert!(matches!(
        fixture.poll(Some(seed), vec![(anchor, unknown)]).await,
        Err(RecoveryError::Transport(RecordError::Rejected(
            reqwest::StatusCode::NOT_FOUND
        )))
    ));
    assert!(fixture.pins.load().unwrap() == saved);
    let old_tip = fixture.first.entries[0].0.hash(&scope);
    let old = RecoveryLogPage {
        tip: old_tip,
        entries: vec![],
    };
    let seed = fixture.seed().await;
    assert!(matches!(
        fixture
            .poll(
                Some(seed),
                vec![(anchor, page_reply(scope, Some(old_tip), &old))]
            )
            .await,
        Err(RecoveryError::Transport(RecordError::ReadFailed))
    ));
    assert!(fixture.pins.load().unwrap() == saved);

    let last = fixture.replacement.0.hash(&scope);
    let partial = RecoveryLogPage {
        tip: [91; 32],
        entries: vec![fixture.replacement.clone()],
    };
    let empty_continuation = RecoveryLogPage {
        tip: last,
        entries: vec![],
    };
    let seed = fixture.seed().await;
    assert!(matches!(
        fixture
            .poll(
                Some(seed),
                vec![
                    (anchor, page_reply(scope, anchor, &partial)),
                    (
                        Some(last),
                        page_reply(scope, Some(last), &empty_continuation)
                    ),
                ]
            )
            .await,
        Err(RecoveryError::Unconfirmed)
    ));
    assert!(fixture.pins.load().unwrap() == saved);

    let (entry, descriptor) = fixture.replacement.clone();
    let descriptor = descriptor.unwrap();
    let invalid = SignedEntry::from_parts(entry.body().clone(), [0; 64]).unwrap();
    let different_epoch = RecoveryRecord {
        epoch: NonZeroU64::new(2).unwrap(),
        ..descriptor
    };
    let mut wrong_body = entry.body().clone();
    let Transition::RecoveryReplacement { record_hash, .. } = &mut wrong_body.transition else {
        panic!("expected replacement")
    };
    *record_hash = different_epoch.hash(&scope);
    for (entry, record, expected) in [
        (invalid, descriptor, ProtocolError::InvalidSignature),
        (
            sign(scope, wrong_body),
            different_epoch,
            ProtocolError::EpochMismatch,
        ),
    ] {
        let page = RecoveryLogPage {
            tip: entry.hash(&scope),
            entries: vec![(entry, Some(record))],
        };
        let seed = fixture.seed().await;
        assert!(
            matches!(fixture.poll(Some(seed), vec![(anchor, page_reply(scope, anchor, &page))]).await,
            Err(RecoveryError::Protocol(error)) if error == expected)
        );
        assert!(fixture.pins.load().unwrap() == saved);
    }
    fixture.tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn changed_durable_pin_requires_genesis_even_with_cached_history() {
    let mut fixture = Fixture::start().await;
    let seed = fixture.seed().await;
    let old = fixture.pins.load().unwrap();
    let scope = fixture.target.scope;
    let mut current = fixture.first.clone();
    current.entries.push(fixture.replacement.clone());
    current.tip = fixture.replacement.0.hash(&scope);
    let log = current
        .verify_complete(scope, old.genesis_key, None)
        .unwrap();
    let newer = pin_for_log(old.scope, old.genesis_key, &log, old.key_ref);
    fixture.pins.compare_and_replace(&old, &newer).unwrap();
    let cold = fixture
        .poll(Some(seed), vec![(None, page_reply(scope, None, &current))])
        .await
        .unwrap();
    assert!(cold.pin == newer);
    fixture.tls.stop().await;
}
