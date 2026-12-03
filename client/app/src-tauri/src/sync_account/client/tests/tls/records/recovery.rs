use std::num::NonZeroU64;

use ring::signature::Ed25519KeyPair;
use situate_core::{
    sync_mutation_journal::MutationJournal,
    sync_pin::{KeyRef, Pin, PinScope, PinStore},
};
use situate_sync_protocol::{
    EntryBody, Id, RecoveryKey, RecoveryLogPage, RecoveryOpening, ReservationRejection,
    ReservationRequest, ReservationResponse, Transition,
};
use uuid::Uuid;

use super::*;
use crate::sync_account::recovery::{
    RecoveryAttempt, RecoveryError, RecoveryKeys, RecoveryTarget, coordinate,
};

fn wire(name: &str) -> &'static str {
    fixture(
        include_str!(
            "../../../../../../../../../services/sync/protocol/tests/vectors/recovery_wire_v1.txt"
        ),
        name,
    )
}

fn challenge_vector(name: &str) -> Vec<u8> {
    unhex(fixture(
        include_str!(
            "../../../../../../../../../services/sync/protocol/tests/vectors/recovery_challenge_v1.txt"
        ),
        name,
    ))
}

fn hex(bytes: &[u8]) -> String {
    let mut value = String::new();
    for byte in bytes {
        write!(value, "{byte:02x}").unwrap();
    }
    value
}

struct Scenario {
    target: RecoveryTarget,
    operation: Id,
    submit: RecoveryAdmissionRequest,
    signing: Ed25519KeyPair,
    key: RecoveryKey,
    pin: Pin,
    before: RecoveryLogPage,
}

impl Scenario {
    fn new() -> Self {
        let open = OpenRecoveryRequest::decode(&unhex(wire("open"))).unwrap();
        let opening_bytes = unhex(wire("opening"));
        let opening = RecoveryOpening::decode(open, &opening_bytes).unwrap();
        let target = RecoveryTarget {
            binding: Uuid::new_v4(),
            scope: open.scope,
            device: open.recipient.device,
            returning: false,
        };
        let signing = Ed25519KeyPair::from_seed_unchecked(&[b'N'; 32]).unwrap();
        let key = RecoveryKey::parse(&format!("situate-r1-{}", hex(&(0..32).collect::<Vec<_>>())))
            .unwrap();
        let operation = challenge_vector("operation").try_into().unwrap();
        let genesis_key = challenge_vector("genesis_key").try_into().unwrap();
        let entry = EntryBody {
            actor: target.device,
            operation,
            transition: Transition::RecoveryAdmission {
                counter: NonZeroU64::new(2).unwrap(),
                previous: opening.challenge.pin,
                challenge: opening.challenge,
                proof: challenge_vector("proof").try_into().unwrap(),
                recipient: open.recipient,
            },
        }
        .sign(&target.scope, &signing)
        .unwrap();
        let member_request = RecoveryLogRequest::new(target.scope, None, 128, None).unwrap();
        let before =
            RecoveryLogPage::decode(member_request, &unhex(wire("full_page")), None).unwrap();
        let Transition::Publication { head, .. } = &before.entries[1].0.body().transition else {
            panic!("expected publication")
        };
        let pin = Pin {
            scope: PinScope {
                binding: target.binding,
                service: target.scope.service,
                account: Uuid::from_bytes(*target.scope.account.as_bytes()),
                copy: Uuid::from_bytes(*target.scope.copy.as_bytes()),
                device: Uuid::from_bytes(*target.device.as_bytes()),
            },
            genesis_key,
            counter: 2,
            entry_hash: entry.hash(&target.scope),
            epoch: opening.challenge.epoch,
            recovery_generation: opening.challenge.generation,
            head_revision: Some(head.revision()),
            key_ref: None,
        };
        let submit = RecoveryAdmissionRequest::admit(target.scope, entry).unwrap();
        Self {
            target,
            operation,
            submit,
            signing,
            key,
            pin,
            before,
        }
    }

    fn keys(&self) -> RecoveryKeys<'_> {
        RecoveryKeys {
            scope: self.pin.scope,
            signing: &self.signing,
            hpke: &[b'J'; 32],
            recovery: &self.key,
        }
    }

    fn lookup(&self) -> RecoveryAdmissionRequest {
        RecoveryAdmissionRequest::read_receipt(self.target.scope, self.operation)
    }

    fn committed(&self) -> EntryReceipt {
        EntryReceipt::Committed {
            entry_hash: self.pin.entry_hash,
        }
    }

    async fn identify(&self, tls: &mut TlsFixture) {
        let request = ReservationRequest::Identify {
            service: self.target.scope.service,
        };
        let response = ReservationResponse::Identity(SessionIdentity {
            account: self.target.scope.account,
            device: self.target.device,
        })
        .encode(request)
        .unwrap();
        reply(tls, &hex(&request.encode()), &record_reply(&response)).await;
    }

    async fn candidate(&self, tls: &mut TlsFixture) {
        reply(tls, wire("open"), &canonical_reply(wire("opening"))).await;
        reply(
            tls,
            wire("candidate_log"),
            &canonical_reply(wire("full_page")),
        )
        .await;
    }
}

async fn reply(tls: &mut TlsFixture, request: &str, response: &[u8]) {
    exchange_record(tls, request, response, std::future::ready(())).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn exact_terminal_reply_clears_the_request_without_pinning_or_opening_again() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let scenario = Scenario::new();
    let target = scenario.target;
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let pins = PinStore::open(data.path(), scenario.pin.scope).unwrap();
    let journal = MutationJournal::open(data.path(), target.binding).unwrap();
    let exact = scenario.submit.encode();
    let (result, ()) = tokio::join!(
        coordinate(
            records(),
            data.path(),
            target,
            RecoveryAttempt::Begin(scenario.operation),
            scenario.keys()
        ),
        async {
            scenario.identify(&mut tls).await;
            scenario.candidate(&mut tls).await;
            reply(&mut tls, &hex(&exact), &[]).await;
        },
    );
    assert!(matches!(
        result,
        Err(RecoveryError::Transport(RecordError::Indeterminate))
    ));
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);
    let lookup = scenario.lookup();
    let absent = record_reply(&lookup.encode_receipt(EntryReceipt::NotRecorded).unwrap());
    let unusable = EntryReceipt::Rejected(ReservationRejection::UnusableProof);
    let terminal = record_reply(&scenario.submit.encode_receipt(unusable).unwrap());
    let (result, ()) = tokio::join!(
        coordinate(
            records(),
            data.path(),
            target,
            RecoveryAttempt::Retry,
            scenario.keys()
        ),
        async {
            scenario.identify(&mut tls).await;
            reply(&mut tls, &hex(&lookup.encode()), &absent).await;
            reply(&mut tls, &hex(&exact), &terminal).await;
        },
    );
    assert!(matches!(result, Err(RecoveryError::AttemptClosed)));
    assert!(journal.pending().unwrap().is_none());
    assert!(matches!(pins.load(), Err(error) if error.kind() == std::io::ErrorKind::NotFound));
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn lost_recovery_reply_resolves_only_the_original_packet_and_signed_chain() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let scenario = Scenario::new();
    let target = scenario.target;
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let pins = PinStore::open(data.path(), scenario.pin.scope).unwrap();
    let journal = MutationJournal::open(data.path(), target.binding).unwrap();
    let exact = scenario.submit.encode();
    let (result, ()) = tokio::join!(
        coordinate(
            records(),
            data.path(),
            target,
            RecoveryAttempt::Begin(scenario.operation),
            scenario.keys()
        ),
        async {
            scenario.identify(&mut tls).await;
            scenario.candidate(&mut tls).await;
            tls.input
                .write_all(format!("a records {} hold\n", hex(&exact)).as_bytes())
                .await
                .unwrap();
            assert_eq!(tls.read().await, json!({"held": true}));
            assert!(matches!(client.lock(data.path()), Err(Reason::Busy)));
            // Observe the journal while the original packet is already at the relay.
            let pending = journal.pending().unwrap().unwrap();
            assert_eq!(pending.body(), exact);
            assert_eq!(
                pending.sealed_recovery().unwrap(),
                challenge_vector("attachment")
            );
            tls.input.write_all(b"release\n").await.unwrap();
            assert_eq!(tls.read().await, json!({"recordRequest": true}));
        },
    );
    assert!(matches!(
        result,
        Err(RecoveryError::Transport(RecordError::Indeterminate))
    ));
    assert!(matches!(pins.load(), Err(error) if error.kind() == std::io::ErrorKind::NotFound));

    // Neither a fresh start, absence, nor an access denial can replace the packet.
    let (result, ()) = tokio::join!(
        coordinate(
            records(),
            data.path(),
            target,
            RecoveryAttempt::Begin([9; 32]),
            scenario.keys()
        ),
        scenario.identify(&mut tls),
    );
    assert!(matches!(result, Err(RecoveryError::Pending)));
    let lookup = scenario.lookup();
    let lookup_hex = hex(&lookup.encode());
    let absent = record_reply(&lookup.encode_receipt(EntryReceipt::NotRecorded).unwrap());
    let (result, ()) = tokio::join!(
        coordinate(
            records(),
            data.path(),
            target,
            RecoveryAttempt::Lookup,
            scenario.keys()
        ),
        async {
            scenario.identify(&mut tls).await;
            reply(&mut tls, &lookup_hex, &absent).await;
        },
    );
    assert!(matches!(result, Err(RecoveryError::Unconfirmed)));
    let (result, ()) = tokio::join!(
        coordinate(
            records(),
            data.path(),
            target,
            RecoveryAttempt::Retry,
            scenario.keys()
        ),
        async {
            scenario.identify(&mut tls).await;
            reply(&mut tls, &lookup_hex, &absent).await;
            reply(
                &mut tls,
                &hex(&exact),
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        },
    );
    assert!(matches!(
        result,
        Err(RecoveryError::Transport(RecordError::Rejected(
            reqwest::StatusCode::FORBIDDEN
        )))
    ));
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);

    let committed = record_reply(&lookup.encode_receipt(scenario.committed()).unwrap());
    let (result, ()) = tokio::join!(
        coordinate(
            records(),
            data.path(),
            target,
            RecoveryAttempt::Lookup,
            scenario.keys()
        ),
        async {
            scenario.identify(&mut tls).await;
            reply(&mut tls, &lookup_hex, &committed).await;
            reply(
                &mut tls,
                wire("member_log"),
                &canonical_reply(wire("full_page")),
            )
            .await;
        },
    );
    assert!(matches!(result, Err(RecoveryError::Unconfirmed)));
    assert!(matches!(pins.load(), Err(error) if error.kind() == std::io::ErrorKind::NotFound));

    let (result, ()) = tokio::join!(
        coordinate(
            records(),
            data.path(),
            target,
            RecoveryAttempt::Lookup,
            scenario.keys()
        ),
        async {
            scenario.identify(&mut tls).await;
            reply(&mut tls, &lookup_hex, &committed).await;
            let mut first = scenario.before.clone();
            let previous = first.tip;
            first.tip = scenario.pin.entry_hash;
            let query = RecoveryLogRequest::decode(&unhex(wire("member_log"))).unwrap();
            reply(
                &mut tls,
                wire("member_log"),
                &record_reply(&first.encode(query).unwrap()),
            )
            .await;
            let next_query =
                RecoveryLogRequest::new(target.scope, Some(previous), 128, None).unwrap();
            let next = RecoveryLogPage {
                tip: first.tip,
                entries: vec![(scenario.submit.entry().unwrap().clone(), None)],
            };
            reply(
                &mut tls,
                &hex(&next_query.encode()),
                &record_reply(&next.encode(next_query).unwrap()),
            )
            .await;
        },
    );
    let confirmed = result.unwrap();
    assert_eq!(confirmed.log.tip(), (2, scenario.pin.entry_hash));
    assert_eq!(confirmed.content_key(), &[b'W'; 32]);
    assert!(pins.load().unwrap() == scenario.pin);
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn returning_recovery_rejects_a_valid_prefix_behind_its_pin() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let mut scenario = Scenario::new();
    scenario.target.returning = true;
    scenario.pin.key_ref = KeyRef::new(Uuid::new_v4());
    let pins = PinStore::open(data.path(), scenario.pin.scope).unwrap();
    pins.initialize_new(&scenario.pin).unwrap();
    let (result, ()) = tokio::join!(
        coordinate(
            client.records(data.path(), vault, ADDRESS).unwrap(),
            data.path(),
            scenario.target,
            RecoveryAttempt::Begin(scenario.operation),
            scenario.keys()
        ),
        async {
            scenario.identify(&mut tls).await;
            scenario.candidate(&mut tls).await;
        },
    );
    assert!(matches!(result, Err(RecoveryError::PinMismatch)));
    assert!(pins.load().unwrap() == scenario.pin);
    assert!(
        MutationJournal::open(data.path(), scenario.target.binding)
            .unwrap()
            .pending()
            .unwrap()
            .is_none()
    );
    tls.stop().await;
}
