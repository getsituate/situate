use std::{fs, num::NonZeroU64};

use ring::signature::Ed25519KeyPair;
use situate_core::{
    content::ContentStore,
    sync_mutation_journal::MutationJournal,
    sync_pin::{KeyRef, Pin, PinScope, PinStore},
};
use situate_sync_protocol::{
    EntryBody, Id, PublicationRequest, RecoveryLogPage, ReservationRejection, ReservationRequest,
    ReservationResponse, StagedUnitRequest, Transition, UnitRef, VerifiedLog,
};
use uuid::Uuid;

use super::*;
use crate::sync_account::upload::{
    ConversationExport, SealContext, WorkspaceRecords,
    publication::{
        NewPublication, PublicationAttempt, PublicationError, coordinate, validate_spool,
    },
    seal_revision,
};

type Units = Vec<(UnitRef, Vec<u8>)>;

#[cfg(target_os = "macos")]
#[path = "open_exchange_tls.rs"]
mod open_exchange;

struct Scenario {
    genesis: SignedEntry,
    record: RecoveryRecord,
    prefix: Option<SignedEntry>,
    scope: Scope,
    pin: Pin,
    signing: Ed25519KeyPair,
}

impl Scenario {
    fn new(following: bool) -> Self {
        let scope = Scope::decode(&unhex(vector("scope"))).unwrap();
        let genesis = SignedEntry::decode(&unhex(vector("genesis"))).unwrap();
        let record = RecoveryRecord::decode(&unhex(vector("record"))).unwrap();
        let prefix = following.then(|| SignedEntry::decode(&unhex(vector("publication"))).unwrap());
        let signing = Ed25519KeyPair::from_seed_unchecked(&unhex(vector("rfc8032_seed"))).unwrap();
        let Transition::Genesis { creator, .. } = genesis.body().transition else {
            panic!("expected genesis")
        };
        let mut projection =
            VerifiedLog::from_genesis(scope, creator.signing_key, &genesis, record).unwrap();
        if let Some(prefix) = &prefix {
            projection.replay(prefix).unwrap();
        }
        let (counter, entry_hash) = projection.tip();
        let pin = Pin {
            scope: PinScope {
                binding: Uuid::new_v4(),
                service: scope.service,
                account: Uuid::from_bytes(*scope.account.as_bytes()),
                copy: Uuid::from_bytes(*scope.copy.as_bytes()),
                device: Uuid::from_bytes(*creator.device.as_bytes()),
            },
            genesis_key: creator.signing_key,
            counter,
            entry_hash,
            epoch: record.epoch,
            recovery_generation: record.generation,
            head_revision: projection.head().map(|head| head.revision()),
            key_ref: KeyRef::new(Uuid::new_v4()),
        };
        Self {
            genesis,
            record,
            prefix,
            scope,
            pin,
            signing,
        }
    }

    fn prepare(
        &self,
        data: &Path,
        nonce: u8,
    ) -> (PublicationAttempt<'_>, PublicationRequest, Units) {
        let mut log =
            VerifiedLog::from_genesis(self.scope, self.pin.genesis_key, &self.genesis, self.record)
                .unwrap();
        if let Some(prefix) = &self.prefix {
            log.replay(prefix).unwrap();
        }
        let source = tempfile::tempdir().unwrap();
        fs::create_dir(source.path().join(".situate")).unwrap();
        fs::write(source.path().join("Note.md"), "Synthetic note").unwrap();
        let git = ContentStore::open(source.path())
            .unwrap()
            .capture_git_history(source.path(), data, 1 << 20)
            .unwrap();
        let revision = [nonce; 32];
        let mut prepared = seal_revision(
            SealContext {
                scope: self.scope,
                epoch: self.pin.epoch,
                content_key: &[0x35; 32],
                revision,
                parent: self.pin.head_revision,
            },
            git,
            WorkspaceRecords {
                header: b"synthetic header".to_vec(),
                conversations: ConversationExport::empty_fixture(),
                plugins: b"synthetic plugins".to_vec(),
                file_drafts: b"synthetic drafts".to_vec(),
            },
            data,
            1 << 20,
        )
        .unwrap();
        let units = std::iter::once(prepared.head.manifest())
            .chain(prepared.head.payload())
            .map(|r| {
                (
                    *r,
                    prepared
                        .units
                        .iter_mut()
                        .find(|u| u.reference == *r)
                        .unwrap()
                        .read()
                        .unwrap(),
                )
            })
            .collect();
        let operation: Id = [nonce.wrapping_add(1); 32];
        let entry = EntryBody {
            actor: self.genesis.body().actor,
            operation,
            transition: Transition::Publication {
                counter: NonZeroU64::new(self.pin.counter + 1).unwrap(),
                previous: self.pin.entry_hash,
                head: prepared.head.clone(),
            },
        }
        .sign(&self.scope, &self.signing)
        .unwrap();
        let request = PublicationRequest::publish(self.scope, entry).unwrap();
        (
            PublicationAttempt::Begin(Box::new(NewPublication {
                operation,
                predecessor: log,
                prepared,
                signing: &self.signing,
            })),
            request,
            units,
        )
    }

    async fn identify(&self, tls: &mut TlsFixture) {
        let request = ReservationRequest::Identify {
            service: self.scope.service,
        };
        let response = ReservationResponse::Identity(SessionIdentity {
            account: self.scope.account,
            device: self.genesis.body().actor,
        });
        reply(
            tls,
            &request.encode(),
            &record_reply(&response.encode(request).unwrap()),
        )
        .await;
    }

    async fn send_log(&self, tls: &mut TlsFixture, candidate: Option<&SignedEntry>) {
        let mut entries = vec![(self.genesis.clone(), Some(self.record))];
        entries.extend(
            self.prefix
                .iter()
                .chain(candidate)
                .map(|entry| (entry.clone(), None)),
        );
        let page = RecoveryLogPage {
            tip: entries.last().unwrap().0.hash(&self.scope),
            entries,
        };
        let request = RecoveryLogRequest::new(self.scope, None, 128, None).unwrap();
        reply(
            tls,
            &request.encode(),
            &record_reply(&page.encode(request).unwrap()),
        )
        .await;
    }
}

fn put(scope: Scope, unit: &(UnitRef, Vec<u8>)) -> StagedUnitRequest<'_> {
    StagedUnitRequest::Put {
        scope,
        id: unit.0.id,
        bytes: &unit.1,
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut value = String::new();
    for byte in bytes {
        write!(value, "{byte:02x}").unwrap();
    }
    value
}

async fn reply(tls: &mut TlsFixture, request: &[u8], response: &[u8]) {
    exchange_record(tls, &hex(request), response, std::future::ready(())).await;
}

async fn send_receipt(tls: &mut TlsFixture, request: &PublicationRequest, receipt: EntryReceipt) {
    reply(
        tls,
        &request.encode(),
        &record_reply(&request.encode_receipt(receipt).unwrap()),
    )
    .await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn first_publication_reopens_exact_spool_and_confirms_lost_commit() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let s = Scenario::new(false);
    let pins = PinStore::open(data.path(), s.pin.scope).unwrap();
    pins.initialize_new(&s.pin).unwrap();
    let (begin, submit, units) = s.prepare(data.path(), 0x9a);
    let journal = MutationJournal::open(data.path(), s.pin.scope.binding).unwrap();
    let lookup = PublicationRequest::read_receipt(s.scope, submit.operation());
    let entry = submit.entry().unwrap();
    let committed = EntryReceipt::Committed {
        entry_hash: entry.hash(&s.scope),
    };
    let progress = std::cell::RefCell::new(Vec::new());
    let authorized = std::cell::Cell::new(true);
    #[cfg(target_os = "macos")]
    let baseline =
        || crate::sync_account::setup::exchange::read_integrated(data.path(), s.pin.scope).unwrap();
    #[cfg(target_os = "macos")]
    let expected_domains = match &begin {
        PublicationAttempt::Begin(proposal) => proposal.prepared.owner_states,
        _ => unreachable!(),
    };
    let run = |attempt| {
        #[cfg(target_os = "macos")]
        let (publish, target) = (
            crate::sync_account::setup::exchange::publish_first,
            crate::sync_account::setup::creator::CreatorTarget {
                binding: s.pin.scope.binding,
                scope: s.scope,
                device: UuidV4::from_bytes(*s.pin.scope.device.as_bytes()).unwrap(),
            },
        );
        #[cfg(not(target_os = "macos"))]
        let (publish, target) = (
            crate::sync_account::upload::publication::coordinate_with_progress,
            s.pin.scope,
        );
        publish(
            records(),
            data.path(),
            target,
            attempt,
            || authorized.get(),
            |uploaded, total| {
                progress.borrow_mut().push((uploaded, total));
            },
        )
    };
    let total = units
        .iter()
        .map(|(_, bytes)| bytes.len() as u64)
        .sum::<u64>();

    let (result, ()) = tokio::join!(run(begin), async {
        s.identify(&mut tls).await;
        let first = put(s.scope, &units[0]).encode().unwrap();
        tls.input
            .write_all(format!("a records {} hold\n", hex(&first)).as_bytes())
            .await
            .unwrap();
        assert_eq!(tls.read().await, json!({"held": true}));
        let pending = journal.pending().unwrap().unwrap();
        assert_eq!(pending.body(), submit.encode());
        let mut ciphertext = Vec::new();
        let mut spool = journal.open_publication_spool(&pending).unwrap();
        let head = match &submit.entry().unwrap().body().transition {
            Transition::Publication { head, .. } => head,
            _ => panic!("expected publication"),
        };
        let new_units = validate_spool(&mut spool, head, s.pin.epoch).unwrap();
        assert!(
            new_units
                .iter()
                .eq(units.iter().map(|(reference, _)| reference))
        );
        std::io::Read::read_to_end(&mut spool, &mut ciphertext).unwrap();
        assert_eq!(
            ciphertext,
            units
                .iter()
                .flat_map(|(_, bytes)| bytes.iter().copied())
                .collect::<Vec<_>>()
        );
        tls.input.write_all(b"release\n").await.unwrap();
        assert_eq!(tls.read().await, json!({"recordRequest": true}));
    });
    assert!(matches!(
        result,
        Err(PublicationError::Transport(RecordError::Indeterminate))
    ));

    assert_eq!(progress.borrow().as_slice(), &[(0, total)]);
    #[cfg(target_os = "macos")]
    assert_eq!(baseline(), None);
    progress.borrow_mut().clear();
    let (result, ()) = tokio::join!(run(PublicationAttempt::Lookup), async {
        s.identify(&mut tls).await;
        send_receipt(&mut tls, &lookup, EntryReceipt::NotRecorded).await;
    });
    assert!(matches!(result, Err(PublicationError::Unconfirmed)));
    assert!(journal.pending().unwrap().is_some());
    assert!(progress.borrow().is_empty());

    authorized.set(false);
    let (result, ()) = tokio::join!(run(PublicationAttempt::Retry), async {
        s.identify(&mut tls).await;
        send_receipt(&mut tls, &lookup, EntryReceipt::NotRecorded).await;
    });
    assert!(matches!(result, Err(PublicationError::AdmissionClosed)));
    assert_eq!(journal.pending().unwrap().unwrap().body(), submit.encode());
    assert!(progress.borrow().is_empty());
    authorized.set(true);

    let (result, ()) = tokio::join!(run(PublicationAttempt::Retry), async {
        s.identify(&mut tls).await;
        send_receipt(&mut tls, &lookup, EntryReceipt::NotRecorded).await;
        for unit in &units {
            let request = put(s.scope, unit);
            reply(
                &mut tls,
                &request.encode().unwrap(),
                &record_reply(&request.encode_reference(unit.0).unwrap()),
            )
            .await;
        }
        reply(&mut tls, &submit.encode(), &[]).await;
    });
    assert!(matches!(
        result,
        Err(PublicationError::Transport(RecordError::Indeterminate))
    ));
    assert!(pins.load().unwrap() == s.pin);
    let acknowledged = std::iter::once((0, total))
        .chain(units.iter().scan(0, |uploaded, (_, bytes)| {
            *uploaded += bytes.len() as u64;
            Some((*uploaded, total))
        }))
        .collect::<Vec<_>>();
    assert_eq!(*progress.borrow(), acknowledged);

    let (result, ()) = tokio::join!(run(PublicationAttempt::Lookup), async {
        s.identify(&mut tls).await;
        send_receipt(
            &mut tls,
            &lookup,
            EntryReceipt::Committed {
                entry_hash: [0; 32],
            },
        )
        .await;
    });
    assert!(matches!(result, Err(PublicationError::Unconfirmed)));
    assert!(journal.pending().unwrap().is_some());

    let (result, ()) = tokio::join!(run(PublicationAttempt::Lookup), async {
        s.identify(&mut tls).await;
        send_receipt(&mut tls, &lookup, committed).await;
        let fork = SignedEntry::decode(&unhex(vector("first_fork"))).unwrap();
        s.send_log(&mut tls, Some(&fork)).await;
    });
    assert!(matches!(result, Err(PublicationError::Unconfirmed)));
    assert!(journal.pending().unwrap().is_some());
    assert!(pins.load().unwrap() == s.pin);

    let spool = data
        .path()
        .join("sync-mutation-journal")
        .join(format!("{}.publication", s.pin.scope.binding));
    fs::remove_file(spool).unwrap();
    let (result, ()) = tokio::join!(run(PublicationAttempt::Lookup), async {
        s.identify(&mut tls).await;
        send_receipt(&mut tls, &lookup, committed).await;
        s.send_log(&mut tls, Some(entry)).await;
    });
    assert_eq!(&result.unwrap(), entry);
    #[cfg(target_os = "macos")]
    assert_eq!(baseline().unwrap().domains, expected_domains);
    assert!(journal.pending().unwrap().is_none());
    let pin = pins.load().unwrap();
    assert_eq!(pin.counter, 1);
    assert_eq!(pin.entry_hash, entry.hash(&s.scope));
    assert_eq!(pin.head_revision, Some([0x9a; 32]));
    assert!(pin.key_ref == s.pin.key_ref);
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn following_publication_preserves_intent_until_exact_terminal_reply() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let s = Scenario::new(true);
    let pins = PinStore::open(data.path(), s.pin.scope).unwrap();
    pins.initialize_new(&s.pin).unwrap();
    let (begin, submit, units) = s.prepare(data.path(), 0x9b);
    let journal = MutationJournal::open(data.path(), s.pin.scope.binding).unwrap();
    let lookup = PublicationRequest::read_receipt(s.scope, submit.operation());
    let run = |attempt| coordinate(records(), data.path(), s.pin.scope, attempt);

    let (result, ()) = tokio::join!(run(begin), async {
        s.identify(&mut tls).await;
        let request = put(s.scope, &units[0]);
        let wrong = UnitRef::new(units[0].0.id, units[0].1.len(), [0; 32]).unwrap();
        reply(
            &mut tls,
            &request.encode().unwrap(),
            &record_reply(&request.encode_reference(wrong).unwrap()),
        )
        .await;
    });
    assert!(matches!(
        result,
        Err(PublicationError::Transport(RecordError::Indeterminate))
    ));
    let pending = journal.pending().unwrap().unwrap();
    assert_eq!(pending.body(), submit.encode());

    let spool = data
        .path()
        .join("sync-mutation-journal")
        .join(format!("{}.publication", s.pin.scope.binding));
    let original = fs::read(&spool).unwrap();
    let mut damaged = original.clone();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&spool, &damaged).unwrap();
    let (result, ()) = tokio::join!(run(PublicationAttempt::Retry), async {
        s.identify(&mut tls).await;
        send_receipt(&mut tls, &lookup, EntryReceipt::NotRecorded).await;
    });
    assert!(matches!(result, Err(PublicationError::Protocol(_))));
    assert!(journal.pending().unwrap().unwrap() == pending);
    fs::write(&spool, original).unwrap();

    let (result, ()) = tokio::join!(run(PublicationAttempt::Retry), async {
        s.identify(&mut tls).await;
        reply(
            &mut tls,
            &lookup.encode(),
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await;
    });
    assert!(matches!(
        result,
        Err(PublicationError::Transport(RecordError::Rejected(
            reqwest::StatusCode::FORBIDDEN
        )))
    ));
    assert!(journal.pending().unwrap().unwrap() == pending);

    let rejection = EntryReceipt::Rejected(ReservationRejection::StaleState);
    let (result, ()) = tokio::join!(run(PublicationAttempt::Lookup), async {
        s.identify(&mut tls).await;
        send_receipt(&mut tls, &lookup, rejection).await;
    });
    assert!(matches!(result, Err(PublicationError::Unconfirmed)));
    assert!(journal.pending().unwrap().unwrap() == pending);

    let (result, ()) = tokio::join!(run(PublicationAttempt::Retry), async {
        s.identify(&mut tls).await;
        send_receipt(&mut tls, &lookup, rejection).await;
        send_receipt(&mut tls, &submit, rejection).await;
    });
    assert!(matches!(
        result,
        Err(PublicationError::Rejected(ReservationRejection::StaleState))
    ));
    assert!(journal.pending().unwrap().is_none());
    assert!(!spool.exists());
    assert!(pins.load().unwrap() == s.pin);

    let (begin, submit, units) = s.prepare(data.path(), 0x9c);
    let entry = submit.entry().unwrap();
    let entry_hash = entry.hash(&s.scope);
    let (result, ()) = tokio::join!(run(begin), async {
        s.identify(&mut tls).await;
        for unit in &units {
            let request = put(s.scope, unit);
            reply(
                &mut tls,
                &request.encode().unwrap(),
                &record_reply(&request.encode_reference(unit.0).unwrap()),
            )
            .await;
        }
        send_receipt(&mut tls, &submit, EntryReceipt::Committed { entry_hash }).await;
        let request = RecoveryLogRequest::new(s.scope, Some(s.pin.entry_hash), 128, None).unwrap();
        let page = RecoveryLogPage {
            tip: s.pin.entry_hash,
            entries: vec![],
        };
        reply(
            &mut tls,
            &request.encode(),
            &record_reply(&page.encode(request).unwrap()),
        )
        .await;
    });
    assert!(matches!(result, Err(PublicationError::Unconfirmed)));
    assert!(pins.load().unwrap() == s.pin);
    assert_eq!(journal.pending().unwrap().unwrap().body(), submit.encode());

    let lookup = PublicationRequest::read_receipt(s.scope, submit.operation());
    let (result, ()) = tokio::join!(run(PublicationAttempt::Lookup), async {
        s.identify(&mut tls).await;
        send_receipt(&mut tls, &lookup, EntryReceipt::Committed { entry_hash }).await;
        s.send_log(&mut tls, Some(entry)).await;
    });
    assert_eq!(&result.unwrap(), entry);
    assert!(journal.pending().unwrap().is_none());
    let pin = pins.load().unwrap();
    assert_eq!(pin.counter, 2);
    assert_eq!(pin.entry_hash, entry_hash);
    assert!(pin.key_ref == s.pin.key_ref);
    tls.stop().await;
}
