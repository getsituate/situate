use std::num::NonZeroU64;

use ring::signature::Ed25519KeyPair;
use sha2::{Digest, Sha256};
use situate_core::{
    sync_mutation_journal::{MutationJournal, MutationKey, PendingMutation},
    sync_pin::{KeyRef, Pin, PinStore},
};
use situate_sync_protocol::{
    EntryBody, Head, PendingRecoveryReplacement, RecoveryKey, RecoveryLogPage,
    RecoveryReplacementRequest, ReservationRejection, ReservationRequest, ReservationResponse,
    RetainedUnitRequest, SealedUnit, Transition, UnitPosition, open_recovery, seal,
};
use uuid::Uuid;

use super::*;
use crate::sync_account::{
    recovery::{RecoveryError, RecoveryTarget, key_handoff, pin_for_log},
    replacement::{Outcome, Resume, prepare, resume},
};

const CONTENT_KEY: [u8; 32] = [62; 32];

struct Scenario {
    target: RecoveryTarget,
    signing: Ed25519KeyPair,
    pin: Pin,
    page: RecoveryLogPage,
    manifest: SealedUnit,
}

impl Scenario {
    fn new() -> Self {
        let scope = Scope::decode(&unhex(vector("scope"))).unwrap();
        let genesis = SignedEntry::decode(&unhex(vector("genesis"))).unwrap();
        let descriptor = RecoveryRecord::decode(&unhex(vector("record"))).unwrap();
        let signing = Ed25519KeyPair::from_seed_unchecked(&unhex(vector("rfc8032_seed"))).unwrap();
        let genesis_key = unhex(vector("rfc8032_key")).try_into().unwrap();
        let target = RecoveryTarget {
            scope,
            binding: Uuid::new_v4(),
            device: genesis.body().actor,
            returning: true,
        };
        let revision = [47; 32];
        let manifest = seal(
            &scope,
            NonZeroU64::MIN,
            &CONTENT_KEY,
            revision,
            UnitPosition::Manifest,
            b"inventory",
        )
        .unwrap();
        let first = EntryBody {
            actor: target.device,
            operation: [14; 32],
            transition: Transition::Publication {
                counter: NonZeroU64::MIN,
                previous: genesis.hash(&scope),
                head: Head::new(revision, manifest.reference, vec![], None, [7; 20]).unwrap(),
            },
        }
        .sign(&scope, &signing)
        .unwrap();
        let page = RecoveryLogPage {
            tip: first.hash(&scope),
            entries: vec![(genesis, Some(descriptor)), (first, None)],
        };
        let log = page.verify_complete(scope, genesis_key, None).unwrap();
        let pin = pin_for_log(
            target.pin_scope(),
            genesis_key,
            &log,
            Some(KeyRef::new(Uuid::new_v4()).unwrap()),
        );
        Self {
            target,
            signing,
            pin,
            page,
            manifest,
        }
    }

    fn initialize(&self, data: &Path, vault: &TestVault) {
        PinStore::open(data, self.pin.scope)
            .unwrap()
            .initialize_new(&self.pin)
            .unwrap();
        vault
            .write(
                &key_handoff::address(&self.pin, self.pin.key_ref.unwrap()),
                &CONTENT_KEY,
            )
            .unwrap();
    }

    async fn identify(&self, tls: &mut TlsFixture) {
        let request = ReservationRequest::Identify {
            service: self.target.scope.service,
        };
        let identity = ReservationResponse::Identity(SessionIdentity {
            account: self.target.scope.account,
            device: self.target.device,
        });
        send(tls, &request.encode(), &identity.encode(request).unwrap()).await;
    }

    async fn send_page(&self, tls: &mut TlsFixture, page: &RecoveryLogPage) {
        let request = RecoveryLogRequest::new(self.target.scope, None, 128, None).unwrap();
        send(tls, &request.encode(), &page.encode(request).unwrap()).await;
    }

    async fn preview(&self, tls: &mut TlsFixture) {
        self.identify(tls).await;
        self.send_page(tls, &self.page).await;
        self.send_manifest(tls).await;
    }

    async fn send_manifest(&self, tls: &mut TlsFixture) {
        let request = RetainedUnitRequest {
            scope: self.target.scope,
            id: self.manifest.reference.id,
        };
        send(
            tls,
            &request.encode(),
            &request.encode_unit(&self.manifest.bytes).unwrap(),
        )
        .await;
    }
}

async fn send(tls: &mut TlsFixture, request: &[u8], reply: &[u8]) {
    exchange_record(
        tls,
        &hex(request),
        &record_reply(reply),
        std::future::ready(()),
    )
    .await;
}

fn hex(bytes: &[u8]) -> String {
    let mut output = String::new();
    for byte in bytes {
        write!(output, "{byte:02x}").unwrap();
    }
    output
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn lost_replacement_reply_keeps_exact_ciphertext_until_replayed_and_pinned() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let fixture = Scenario::new();
    fixture.initialize(data.path(), &vault);
    let scope = fixture.target.scope;
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let journal = MutationJournal::open(data.path(), fixture.target.binding).unwrap();
    let pins = PinStore::open(data.path(), fixture.pin.scope).unwrap();
    let (consent, ()) = tokio::join!(
        prepare(
            records(),
            vault.clone(),
            data.path(),
            fixture.target,
            &fixture.signing
        ),
        fixture.preview(&mut tls)
    );
    let consent = consent.unwrap();
    let mut saved = None;
    consent.with_key_for_display(|key| saved = Some(RecoveryKey::parse(key).unwrap()));
    assert!(journal.pending().unwrap().is_none());

    let (outcome, exact) =
        tokio::join!(consent.confirm_saved(records(), &fixture.signing), async {
            fixture.identify(&mut tls).await;
            fixture.send_page(&mut tls, &fixture.page).await;
            tls.input
                .write_all(b"a records digest hold\n")
                .await
                .unwrap();
            let observed = tls.read().await;
            let pending = journal.pending().unwrap().unwrap();
            let digest = hex(&Sha256::digest(pending.body()));
            assert_eq!(observed["bodyDigest"], digest);
            assert!(pending.sealed_recovery().is_none());
            let request = RecoveryReplacementRequest::decode(pending.body()).unwrap();
            let (_, sealed) = request.submission().unwrap();
            let opened = open_recovery(&scope, &saved.unwrap(), sealed).unwrap();
            assert_eq!(*opened.content_key, CONTENT_KEY);
            assert_eq!(opened.genesis_signing_key, fixture.pin.genesis_key);
            tls.input.write_all(b"release\n").await.unwrap();
            assert_eq!(tls.read().await, json!({"recordRequest": true}));
            pending.body().to_vec()
        });
    assert!(matches!(
        outcome,
        Err(RecoveryError::Transport(RecordError::Indeterminate))
    ));
    assert!(pins.load().unwrap() == fixture.pin);
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);
    let (outcome, ()) = tokio::join!(
        prepare(
            records(),
            vault.clone(),
            data.path(),
            fixture.target,
            &fixture.signing
        ),
        fixture.identify(&mut tls)
    );
    let mut displayed = false;
    let outcome = outcome.map(|consent| consent.with_key_for_display(|_| displayed = true));
    assert!(
        !displayed,
        "an unresolved request must not produce a new preview"
    );
    assert!(matches!(outcome, Err(RecoveryError::Pending)));
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);

    let original = RecoveryReplacementRequest::decode(&exact).unwrap();
    let lookup = RecoveryReplacementRequest::read_receipt(scope, original.operation());
    let (entry, attachment) = original.submission().unwrap();
    let receipt = EntryReceipt::Committed {
        entry_hash: entry.hash(&scope),
    };
    let (outcome, ()) = tokio::join!(
        resume(
            records(),
            data.path(),
            fixture.target,
            [0; 32],
            Resume::Retry
        ),
        fixture.identify(&mut tls),
    );
    assert!(matches!(outcome, Err(RecoveryError::InvalidPacket)));
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);
    let (outcome, ()) = tokio::join!(
        resume(
            records(),
            data.path(),
            fixture.target,
            lookup.operation(),
            Resume::Lookup
        ),
        async {
            fixture.identify(&mut tls).await;
            send(
                &mut tls,
                &lookup.encode(),
                &lookup.encode_receipt(receipt).unwrap(),
            )
            .await;
            fixture.send_page(&mut tls, &fixture.page).await;
        }
    );
    assert!(matches!(outcome, Err(RecoveryError::Unconfirmed)));
    assert!(pins.load().unwrap() == fixture.pin);
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);

    let mut committed = fixture.page.clone();
    committed.tip = entry.hash(&scope);
    committed
        .entries
        .push((entry.clone(), Some(attachment.record)));
    let (outcome, ()) = tokio::join!(
        resume(
            records(),
            data.path(),
            fixture.target,
            lookup.operation(),
            Resume::Retry
        ),
        async {
            fixture.identify(&mut tls).await;
            send(
                &mut tls,
                &lookup.encode(),
                &lookup.encode_receipt(EntryReceipt::NotRecorded).unwrap(),
            )
            .await;
            send(&mut tls, &exact, &original.encode_receipt(receipt).unwrap()).await;
            fixture.send_page(&mut tls, &committed).await;
        }
    );
    assert_eq!(outcome.unwrap(), Outcome::Committed);
    assert!(journal.pending().unwrap().is_none());
    let pinned = pins.load().unwrap();
    assert_eq!(pinned.entry_hash, committed.tip);
    assert_eq!(pinned.recovery_generation.get(), 2);
    assert!(pinned.key_ref == fixture.pin.key_ref);
    assert_eq!(pinned.epoch, fixture.pin.epoch);
    assert_eq!(pinned.head_revision, fixture.pin.head_revision);
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn stale_lookup_is_not_terminal_for_the_sealed_request_until_exact_retry() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let fixture = Scenario::new();
    fixture.initialize(data.path(), &vault);
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let journal = MutationJournal::open(data.path(), fixture.target.binding).unwrap();
    let (consent, ()) = tokio::join!(
        prepare(
            records(),
            vault.clone(),
            data.path(),
            fixture.target,
            &fixture.signing
        ),
        fixture.preview(&mut tls)
    );
    drop(consent.unwrap());
    assert!(journal.pending().unwrap().is_none());
    let log = fixture
        .page
        .verify_complete(fixture.target.scope, fixture.pin.genesis_key, None)
        .unwrap();
    let request = PendingRecoveryReplacement::prepare(
        &log,
        fixture.target.device,
        &CONTENT_KEY,
        &fixture.manifest.bytes,
    )
    .unwrap()
    .confirm_saved(&log, &fixture.signing)
    .unwrap();
    let exact = request.encode();
    let scope = fixture.pin.scope;
    let key = MutationKey {
        action: 3,
        operation: request.operation(),
        service: scope.service,
        account: scope.account,
        copy: Some(scope.copy),
        device: scope.device,
    };
    let pending = PendingMutation::new(scope.binding, key, exact.clone()).unwrap();
    let (outcome, ()) = tokio::join!(
        prepare(
            records(),
            vault.clone(),
            data.path(),
            fixture.target,
            &fixture.signing
        ),
        async {
            fixture.identify(&mut tls).await;
            fixture.send_page(&mut tls, &fixture.page).await;
            journal.prepare(&pending).unwrap();
            fixture.send_manifest(&mut tls).await;
        }
    );
    assert!(matches!(outcome, Err(RecoveryError::Pending)));
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);
    let lookup =
        RecoveryReplacementRequest::read_receipt(fixture.target.scope, request.operation());
    let stale = EntryReceipt::Rejected(ReservationRejection::StaleState);
    let (outcome, ()) = tokio::join!(
        resume(
            records(),
            data.path(),
            fixture.target,
            lookup.operation(),
            Resume::Lookup
        ),
        async {
            fixture.identify(&mut tls).await;
            send(
                &mut tls,
                &lookup.encode(),
                &lookup.encode_receipt(stale).unwrap(),
            )
            .await;
        }
    );
    assert_eq!(outcome.unwrap(), Outcome::Unconfirmed);
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);
    let (outcome, ()) = tokio::join!(
        resume(
            records(),
            data.path(),
            fixture.target,
            lookup.operation(),
            Resume::Retry
        ),
        async {
            fixture.identify(&mut tls).await;
            send(
                &mut tls,
                &lookup.encode(),
                &lookup.encode_receipt(stale).unwrap(),
            )
            .await;
            send(&mut tls, &exact, &request.encode_receipt(stale).unwrap()).await;
        }
    );
    assert_eq!(outcome.unwrap(), Outcome::RejectedStale);
    assert!(journal.pending().unwrap().is_none());
    assert!(
        PinStore::open(data.path(), fixture.pin.scope)
            .unwrap()
            .load()
            .unwrap()
            == fixture.pin
    );
    tls.stop().await;
}
