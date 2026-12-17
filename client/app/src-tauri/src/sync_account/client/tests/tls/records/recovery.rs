use std::num::NonZeroU64;

use ring::signature::Ed25519KeyPair;
use sha2::Sha256;
use situate_core::{
    sync_mutation_journal::MutationJournal,
    sync_pin::{KeyRef, Pin, PinScope, PinStore},
};
use situate_sync_protocol::{
    EntryBody, Head, Id, LocalRecoveryRecipient, ReceivedRecoveryChallenge, RecoveryKey,
    RecoveryLogPage, RecoveryOpening, ReservationRejection, ReservationRequest,
    ReservationResponse, RetainedUnitRequest, SealedUnit, Transition, UnitPosition,
    manifest::{Chunk, Export, Manifest, Payload},
    seal,
};
use uuid::Uuid;

use super::*;
use crate::sync_account::download::{DownloadError, stage_member_revision};
use crate::sync_account::recovery::{
    RecoveryAttempt, RecoveryError, RecoveryKeys, RecoveryTarget, coordinate, reopen_member,
};

use crate::sync_account::portable::{EXPORTS, SINGLETON_EXPORT_ID, manifest_policy};

const STAGING_LIMIT: u64 = 128;

fn wire(name: &str) -> &'static str {
    fixture(
        include_str!(
            "../../../../../../../../../services/backend/sync-protocol/tests/vectors/recovery_wire_v1.txt"
        ),
        name,
    )
}

fn challenge_vector(name: &str) -> Vec<u8> {
    unhex(fixture(
        include_str!(
            "../../../../../../../../../services/backend/sync-protocol/tests/vectors/recovery_challenge_v1.txt"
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
    opening: Vec<u8>,
    manifest: SealedUnit,
    #[cfg(unix)]
    units: Vec<SealedUnit>,
}

impl Scenario {
    fn new() -> Self {
        Self::with_manifest_key(&[b'W'; 32])
    }

    fn with_manifest_key(manifest_key: &[u8; 32]) -> Self {
        Self::with_inventory(manifest_key, false)
    }

    fn with_inventory(manifest_key: &[u8; 32], with_payloads: bool) -> Self {
        let open = OpenRecoveryRequest::decode(&unhex(wire("open"))).unwrap();
        let opening_bytes = unhex(wire("opening"));
        let mut opening = RecoveryOpening::decode(open, &opening_bytes).unwrap();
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
        let member_request = RecoveryLogRequest::new(target.scope, None, 128, None).unwrap();
        let mut before =
            RecoveryLogPage::decode(member_request, &unhex(wire("full_page")), None).unwrap();
        let revision = [0x62; 32];
        let mut units = Vec::new();
        let mut make_payload = |parts: &[&[u8]]| {
            let start = units.len();
            units.extend(parts.iter().enumerate().map(|(index, bytes)| {
                seal(
                    &target.scope,
                    opening.challenge.epoch,
                    manifest_key,
                    revision,
                    UnitPosition::Payload(index as u64),
                    bytes,
                )
                .unwrap()
            }));
            let plaintext = parts.concat();
            Payload {
                byte_length: plaintext.len() as u64,
                digest: Sha256::digest(plaintext).into(),
                chunks: units[start..]
                    .iter()
                    .map(|unit| Chunk {
                        origin: revision,
                        unit: unit.reference,
                        segment: None,
                    })
                    .collect(),
            }
        };
        let mut inventory = Manifest {
            revision,
            parent: None,
            active: [0x63; 20],
            retained: vec![],
            packs: vec![],
            exports: vec![],
        };
        if with_payloads {
            inventory.packs.push(make_payload(&[b"pack ", b"chunks"]));
            for ((format, version), label) in EXPORTS.into_iter().zip([
                b"header".as_slice(),
                b"conversations",
                b"plugins",
                b"drafts",
            ]) {
                inventory.exports.push(Export {
                    format,
                    version,
                    id: SINGLETON_EXPORT_ID,
                    payload: make_payload(&[label]),
                });
            }
        }
        let plaintext = inventory.encode(&manifest_policy(STAGING_LIMIT)).unwrap();
        let manifest = seal(
            &target.scope,
            opening.challenge.epoch,
            manifest_key,
            revision,
            UnitPosition::Manifest,
            &plaintext,
        )
        .unwrap();
        let mut references: Vec<_> = units.iter().map(|unit| unit.reference).collect();
        references.sort_unstable_by_key(|reference| reference.id);
        let mut publication = before.entries[1].0.body().clone();
        publication.transition = Transition::Publication {
            counter: NonZeroU64::MIN,
            previous: before.entries[0].0.hash(&target.scope),
            head: Head::new(revision, manifest.reference, references).unwrap(),
        };
        let creator = Ed25519KeyPair::from_seed_unchecked(&[b'G'; 32]).unwrap();
        let publication = publication.sign(&target.scope, &creator).unwrap();
        before.tip = publication.hash(&target.scope);
        before.entries[1].0 = publication;
        opening.challenge.pin = before.tip;
        let log = before
            .verify_complete(target.scope, genesis_key, None)
            .unwrap();
        let local =
            LocalRecoveryRecipient::from_local_keys(target.device, &signing, &[b'J'; 32]).unwrap();
        let now = std::time::Instant::now();
        let proof = ReceivedRecoveryChallenge::new(target.scope, opening.challenge, now)
            .sign_proof(&log, &local, &key, opening.attachment, &operation, now)
            .unwrap();
        let entry = EntryBody {
            actor: target.device,
            operation,
            transition: Transition::RecoveryAdmission {
                counter: NonZeroU64::new(2).unwrap(),
                previous: opening.challenge.pin,
                challenge: opening.challenge,
                proof,
                recipient: open.recipient,
            },
        }
        .sign(&target.scope, &signing)
        .unwrap();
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
            head_revision: Some(revision),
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
            opening: opening.encode(open).unwrap(),
            manifest,
            #[cfg(unix)]
            units,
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
        reply(tls, wire("open"), &record_reply(&self.opening)).await;
        self.send_page(tls, "candidate_log", &self.before).await;
    }

    async fn send_page(&self, tls: &mut TlsFixture, request: &str, page: &RecoveryLogPage) {
        let query = RecoveryLogRequest::decode(&unhex(wire(request))).unwrap();
        reply(
            tls,
            wire(request),
            &record_reply(&page.encode(query).unwrap()),
        )
        .await;
    }

    async fn send_manifest(&self, tls: &mut TlsFixture) {
        self.send_unit(tls, &self.manifest).await;
    }

    async fn send_unit(&self, tls: &mut TlsFixture, unit: &SealedUnit) {
        let request = RetainedUnitRequest {
            scope: self.target.scope,
            id: unit.reference.id,
        };
        reply(
            tls,
            &hex(&request.encode()),
            &record_reply(&request.encode_unit(&unit.bytes).unwrap()),
        )
        .await;
    }

    async fn send_committed_page(&self, tls: &mut TlsFixture) {
        let mut page = self.before.clone();
        page.tip = self.pin.entry_hash;
        page.entries
            .push((self.submit.entry().unwrap().clone(), None));
        self.send_page(tls, "member_log", &page).await;
    }
}

async fn reply(tls: &mut TlsFixture, request: &str, response: &[u8]) {
    exchange_record(tls, request, response, std::future::ready(())).await;
}

struct GatedVault {
    inner: Arc<TestVault>,
    start: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Vault for GatedVault {
    fn read(&self, name: &str) -> Result<Option<[u8; 32]>, Reason> {
        self.inner.read(name)
    }

    fn write(&self, name: &str, key: &[u8; 32]) -> Result<(), Reason> {
        self.start.lock().unwrap().take().unwrap().send(()).unwrap();
        self.release
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| Reason::Storage)?;
        self.inner.write(name, key)
    }

    fn remove(&self, _name: &str) -> Result<(), Reason> {
        panic!("a recovery attempt must not remove any vault item")
    }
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
            vault.clone(),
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
            vault.clone(),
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
            vault.clone(),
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
            vault.clone(),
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
            vault.clone(),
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
            vault.clone(),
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
            vault.clone(),
            data.path(),
            target,
            RecoveryAttempt::Lookup,
            scenario.keys()
        ),
        async {
            scenario.identify(&mut tls).await;
            reply(&mut tls, &lookup_hex, &committed).await;
            scenario
                .send_page(&mut tls, "member_log", &scenario.before)
                .await;
        },
    );
    assert!(matches!(result, Err(RecoveryError::Unconfirmed)));
    assert!(matches!(pins.load(), Err(error) if error.kind() == std::io::ErrorKind::NotFound));

    let (start, started) = tokio::sync::oneshot::channel();
    let (release, proceed) = std::sync::mpsc::channel();
    let key_vault = Arc::new(GatedVault {
        inner: vault.clone(),
        start: std::sync::Mutex::new(Some(start)),
        release: std::sync::Mutex::new(proceed),
    });
    let ((), ()) = tokio::join!(
        async {
            tokio::select! {
                _ = coordinate(records(), key_vault, data.path(), target, RecoveryAttempt::Lookup, scenario.keys()) => {
                    panic!("the recovery must wait for the in-flight vault write");
                }
                signal = started => signal.unwrap(),
            }
        },
        async {
            scenario.identify(&mut tls).await;
            reply(&mut tls, &lookup_hex, &committed).await;
            scenario.send_committed_page(&mut tls).await;
            scenario.send_manifest(&mut tls).await;
        },
    );
    assert!(matches!(client.lock(data.path()), Err(Reason::Busy)));
    release.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match client.lock(data.path()) {
                Ok(_) => break,
                Err(Reason::Busy) => tokio::task::yield_now().await,
                Err(reason) => panic!("unexpected account lock error: {reason:?}"),
            }
        }
    })
    .await
    .unwrap();
    assert!(pins.load().unwrap() == scenario.pin);
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);
    let vault_entries_after_late_write = std::fs::read_dir(vault_dir.path()).unwrap().count();

    let (result, ()) = tokio::join!(
        coordinate(
            records(),
            vault.clone(),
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
            let revision = [0x71; 32];
            let manifest = seal(
                &target.scope,
                scenario.pin.epoch,
                &[b'W'; 32],
                revision,
                UnitPosition::Manifest,
                b"new revision",
            )
            .unwrap();
            let following = EntryBody {
                actor: target.device,
                operation: [0x72; 32],
                transition: Transition::Publication {
                    counter: NonZeroU64::new(3).unwrap(),
                    previous: first.tip,
                    head: Head::new(revision, manifest.reference, vec![]).unwrap(),
                },
            }
            .sign(&target.scope, &scenario.signing)
            .unwrap();
            let next = RecoveryLogPage {
                tip: following.hash(&target.scope),
                entries: vec![
                    (scenario.submit.entry().unwrap().clone(), None),
                    (following, None),
                ],
            };
            reply(
                &mut tls,
                &hex(&next_query.encode()),
                &record_reply(&next.encode(next_query).unwrap()),
            )
            .await;
            scenario.send_manifest(&mut tls).await;
        },
    );
    let confirmed = result.unwrap();
    assert_eq!(confirmed.log.tip(), (2, scenario.pin.entry_hash));
    assert_eq!(confirmed.content_key(), &[b'W'; 32]);
    let pinned = pins.load().unwrap();
    assert!(pinned.key_ref.is_some());
    assert!(
        Pin {
            key_ref: None,
            ..pinned
        } == scenario.pin
    );
    assert!(journal.pending().unwrap().is_none());
    assert_eq!(
        std::fs::read_dir(vault_dir.path()).unwrap().count(),
        vault_entries_after_late_write
    );
    drop(confirmed);
    let (result, ()) = tokio::join!(
        reopen_member(records(), vault.clone(), data.path(), target),
        async {
            scenario.identify(&mut tls).await;
            reply(
                &mut tls,
                wire("member_log"),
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
    let (result, ()) = tokio::join!(
        reopen_member(records(), vault.clone(), data.path(), target),
        async {
            scenario.identify(&mut tls).await;
            let mut committed = scenario.before.clone();
            committed.tip = scenario.pin.entry_hash;
            committed
                .entries
                .push((scenario.submit.entry().unwrap().clone(), None));
            scenario.send_page(&mut tls, "member_log", &committed).await;
            scenario.send_manifest(&mut tls).await;
        },
    );
    let reopened = result.unwrap();
    assert_eq!(reopened.log.tip(), (2, pinned.entry_hash));
    assert_eq!(reopened.content_key(), &[b'W'; 32]);
    assert!(journal.pending().unwrap().is_none());
    let (result, ()) = tokio::join!(
        stage_member_revision(records(), vault.clone(), data.path(), target, STAGING_LIMIT),
        async {
            scenario.identify(&mut tls).await;
            scenario.send_committed_page(&mut tls).await;
            scenario.send_manifest(&mut tls).await;
        },
    );
    assert!(matches!(result, Err(DownloadError::IncompleteInventory)));
    tls.stop().await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn reconnect_authenticates_the_current_manifest_without_advancing_the_saved_pin() {
    use crate::sync_account::recovery::{key_handoff, verify_returning_member};

    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let scenario = Scenario::new();
    let target = RecoveryTarget {
        returning: true,
        ..scenario.target
    };
    let key_ref = KeyRef::new(Uuid::new_v4()).unwrap();
    let saved = Pin {
        key_ref: Some(key_ref),
        ..scenario.pin
    };
    let pins = PinStore::open(data.path(), saved.scope).unwrap();
    pins.initialize_new(&saved).unwrap();
    let address = key_handoff::address(&saved, key_ref);
    let revision = [0x73; 32];
    let manifest = seal(
        &target.scope,
        saved.epoch,
        &[b'W'; 32],
        revision,
        UnitPosition::Manifest,
        b"new manifest",
    )
    .unwrap();
    let following = EntryBody {
        actor: target.device,
        operation: [0x74; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::new(3).unwrap(),
            previous: saved.entry_hash,
            head: Head::new(revision, manifest.reference, vec![]).unwrap(),
        },
    }
    .sign(&target.scope, &scenario.signing)
    .unwrap();
    let mut advanced = scenario.before.clone();
    advanced.tip = following.hash(&target.scope);
    advanced.entries.extend([
        (scenario.submit.entry().unwrap().clone(), None),
        (following, None),
    ]);
    for (key, valid) in [([b'W'; 32], true), ([b'X'; 32], false)] {
        vault.write(&address, &key).unwrap();
        let (proof, ()) = tokio::join!(
            verify_returning_member(records(), vault.clone(), data.path(), target),
            async {
                scenario.identify(&mut tls).await;
                scenario.send_page(&mut tls, "member_log", &advanced).await;
                scenario.send_unit(&mut tls, &manifest).await;
            },
        );
        if valid {
            assert!(proof.unwrap() == saved);
        } else {
            assert!(matches!(proof, Err(RecoveryError::Protocol(_))));
        }
        assert!(pins.load().unwrap() == saved);
    }
    let wrong = RecoveryTarget {
        device: UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap(),
        ..target
    };
    let (proof, ()) = tokio::join!(
        verify_returning_member(records(), vault.clone(), data.path(), wrong),
        scenario.identify(&mut tls),
    );
    assert!(matches!(
        proof,
        Err(RecoveryError::Transport(RecordError::InvalidInput))
    ));
    assert!(pins.load().unwrap() == saved);
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn a_valid_admission_does_not_pin_a_key_that_cannot_open_the_signed_manifest() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let entries_before = std::fs::read_dir(vault_dir.path()).unwrap().count();
    let scenario = Scenario::with_manifest_key(&[b'X'; 32]);
    let exact = scenario.submit.encode();
    let (result, ()) = tokio::join!(
        coordinate(
            client.records(data.path(), vault.clone(), ADDRESS).unwrap(),
            vault.clone(),
            data.path(),
            scenario.target,
            RecoveryAttempt::Begin(scenario.operation),
            scenario.keys()
        ),
        async {
            scenario.identify(&mut tls).await;
            scenario.candidate(&mut tls).await;
            reply(
                &mut tls,
                &hex(&exact),
                &record_reply(
                    &scenario
                        .submit
                        .encode_receipt(scenario.committed())
                        .unwrap(),
                ),
            )
            .await;
            let mut committed = scenario.before.clone();
            committed.tip = scenario.pin.entry_hash;
            committed
                .entries
                .push((scenario.submit.entry().unwrap().clone(), None));
            scenario.send_page(&mut tls, "member_log", &committed).await;
            scenario.send_manifest(&mut tls).await;
        },
    );
    assert!(matches!(
        result,
        Err(RecoveryError::Protocol(
            situate_sync_protocol::Error::Authentication
        ))
    ));
    let pins = PinStore::open(data.path(), scenario.pin.scope).unwrap();
    assert!(pins.load().unwrap() == scenario.pin);
    let journal = MutationJournal::open(data.path(), scenario.target.binding).unwrap();
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);
    assert_eq!(
        std::fs::read_dir(vault_dir.path()).unwrap().count(),
        entries_before
    );
    let lookup = scenario.lookup();
    let (result, ()) = tokio::join!(
        coordinate(
            client.records(data.path(), vault.clone(), ADDRESS).unwrap(),
            vault,
            data.path(),
            scenario.target,
            RecoveryAttempt::Lookup,
            scenario.keys()
        ),
        async {
            scenario.identify(&mut tls).await;
            reply(
                &mut tls,
                &hex(&lookup.encode()),
                &record_reply(&lookup.encode_receipt(scenario.committed()).unwrap()),
            )
            .await;
            scenario
                .send_page(&mut tls, "member_log", &scenario.before)
                .await;
        },
    );
    assert!(matches!(result, Err(RecoveryError::PinMismatch)));
    assert!(pins.load().unwrap() == scenario.pin);
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);
    tls.stop().await;
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn downloaded_revision_exposes_only_complete_authenticated_payloads() {
    use std::{fs, io::Read as _};

    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let scenario = Scenario::with_inventory(&[b'W'; 32], true);
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let (result, ()) = tokio::join!(
        coordinate(
            records(),
            vault.clone(),
            data.path(),
            scenario.target,
            RecoveryAttempt::Begin(scenario.operation),
            scenario.keys()
        ),
        async {
            scenario.identify(&mut tls).await;
            scenario.candidate(&mut tls).await;
            let receipt = scenario
                .submit
                .encode_receipt(scenario.committed())
                .unwrap();
            reply(
                &mut tls,
                &hex(&scenario.submit.encode()),
                &record_reply(&receipt),
            )
            .await;
            scenario.send_committed_page(&mut tls).await;
            scenario.send_manifest(&mut tls).await;
        },
    );
    drop(result.unwrap());
    let stage_count = || {
        fs::read_dir(data.path())
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".sync-download-")
            })
            .count()
    };
    let (result, ()) = tokio::join!(
        stage_member_revision(records(), vault.clone(), data.path(), scenario.target, 1),
        async {
            scenario.identify(&mut tls).await;
            scenario.send_committed_page(&mut tls).await;
            scenario.send_manifest(&mut tls).await;
        },
    );
    assert!(matches!(
        result,
        Err(DownloadError::Manifest(
            situate_sync_protocol::manifest::ManifestError::LimitExceeded
        ))
    ));
    assert_eq!(stage_count(), 0);

    let (result, ()) = tokio::join!(
        stage_member_revision(
            records(),
            vault.clone(),
            data.path(),
            scenario.target,
            STAGING_LIMIT
        ),
        async {
            scenario.identify(&mut tls).await;
            scenario.send_committed_page(&mut tls).await;
            scenario.send_manifest(&mut tls).await;
            scenario.send_unit(&mut tls, &scenario.units[0]).await;
            let request = RetainedUnitRequest {
                scope: scenario.target.scope,
                id: scenario.units[1].reference.id,
            };
            reply(
                &mut tls,
                &hex(&request.encode()),
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        },
    );
    assert!(matches!(result, Err(DownloadError::RevisionChanged)));
    assert_eq!(stage_count(), 0);

    let (result, ()) = tokio::join!(
        stage_member_revision(
            records(),
            vault.clone(),
            data.path(),
            scenario.target,
            STAGING_LIMIT
        ),
        async {
            scenario.identify(&mut tls).await;
            scenario.send_committed_page(&mut tls).await;
            scenario.send_manifest(&mut tls).await;
            // The manifest is always fresh. Only authenticated ciphertext survives the failed stage.
            for unit in &scenario.units[usize::from(cfg!(target_os = "macos"))..] {
                scenario.send_unit(&mut tls, unit).await;
            }
        },
    );
    let mut staged = result.unwrap();
    assert_eq!(staged.scope, scenario.target.scope);
    assert_eq!(
        (staged.checkpoint.counter, staged.checkpoint.hash),
        (2, scenario.pin.entry_hash)
    );
    assert_eq!(Some(staged.manifest.revision), scenario.pin.head_revision);
    assert_eq!(staged.packs.len(), 1);
    assert_eq!(staged.exports.len(), 4);
    let mut pack = Vec::new();
    staged.packs[0].read_to_end(&mut pack).unwrap();
    assert_eq!(pack, b"pack chunks");
    for (reader, expected) in staged.exports.iter_mut().zip([
        b"header".as_slice(),
        b"conversations",
        b"plugins",
        b"drafts",
    ]) {
        let mut export = Vec::new();
        reader.read_to_end(&mut export).unwrap();
        assert_eq!(export, expected);
    }
    drop(staged);
    assert_eq!(stage_count(), 0);
    assert!(!data.path().join(".situate").exists());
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
            client.records(data.path(), vault.clone(), ADDRESS).unwrap(),
            vault,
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
