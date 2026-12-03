use situate_sync::V1RecoveryOpening;
use situate_sync_protocol::{
    EntryReceipt, LocalRecoveryRecipient, ReceivedRecoveryChallenge, RecoveryChallenge,
    ReservationRejection, VerifiedLog,
};

use super::*;

fn sign_in(db: &TestDatabase, store: &mut Store, credential: &str) -> Session {
    connect(db.url())
        .execute(
            "UPDATE email_requests SET requested_at = 0 WHERE email = $1",
            &[&OWNER],
        )
        .unwrap();
    let VerifiedCode::SignedIn(bearer) = support::verify(store, OWNER, credential) else {
        panic!("expected a signed-in device for the existing account");
    };
    store.authenticate(bearer.expose()).unwrap()
}

fn recipient(session: &Session, seed: u8) -> (Ed25519KeyPair, LocalRecoveryRecipient) {
    let signer = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
    let recipient = LocalRecoveryRecipient::from_local_keys(
        session.device_id().parse().unwrap(),
        &signer,
        &[seed; 32],
    )
    .unwrap();
    (signer, recipient)
}

fn publish(copy: &CopyFixture, store: &mut Store, owner: &Session) -> SignedEntry {
    copy.stage(store, owner, &copy.manifest);
    copy.stage(store, owner, &copy.payload);
    let entry = copy.entry(1, copy.head());
    assert_eq!(
        store.publish_v1_first(owner, copy.scope, &entry).unwrap(),
        Committed(entry.hash(&copy.scope))
    );
    entry
}

fn admission(
    copy: &CopyFixture,
    first: &SignedEntry,
    opening: &V1RecoveryOpening,
    key: &RecoveryKey,
    signer: &Ed25519KeyPair,
    local: &LocalRecoveryRecipient,
    operation: [u8; 32],
) -> SignedEntry {
    let Transition::Genesis { creator, .. } = copy.genesis.body().transition else {
        unreachable!()
    };
    let mut log = VerifiedLog::from_genesis(
        copy.scope,
        creator.signing_key,
        &copy.genesis,
        opening.record,
    )
    .unwrap();
    log.replay_publication(first).unwrap();
    admission_at(&log, opening, key, signer, local, operation)
}

fn admission_at(
    log: &VerifiedLog,
    opening: &V1RecoveryOpening,
    key: &RecoveryKey,
    signer: &Ed25519KeyPair,
    local: &LocalRecoveryRecipient,
    operation: [u8; 32],
) -> SignedEntry {
    let attachment = GenesisAttachment {
        record: opening.record,
        ciphertext: &opening.ciphertext,
    };
    let scope = log.scope();
    let now = Instant::now();
    let proof = ReceivedRecoveryChallenge::new(*scope, opening.challenge, now)
        .sign_proof(log, local, key, attachment, &operation, now)
        .unwrap();
    EntryBody {
        actor: local.record().device,
        operation,
        transition: Transition::RecoveryAdmission {
            counter: NonZeroU64::new(log.tip().0 + 1).unwrap(),
            previous: log.tip().1,
            challenge: opening.challenge,
            proof,
            recipient: local.record(),
        },
    }
    .sign(scope, signer)
    .unwrap()
}

#[test]
fn opening_binds_the_exact_device_copy_and_published_chain_without_unit_access() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let candidate = sign_in(&db, &mut store, &support::fresh_device());
    let sibling = sign_in(&db, &mut store, &support::fresh_device());
    let outsider = support::register(&mut store, "other@example.test");
    let (_, local) = recipient(&candidate, 8);
    let (_, outsider_keys) = recipient(&outsider, 9);
    let (_, owner_keys) = recipient(&owner, 12);
    let (copy, _, envelope) = CopyFixture::with_recovery(&mut store, &owner, 1);
    let scope = copy.scope;
    assert!(matches!(
        store.open_v1_recovery(&candidate, scope, local.record()),
        Err(Error::Denied)
    ));
    let provisional = store.read_v1_member_log(&owner, scope, None, 1).unwrap();
    assert_eq!(provisional.tip.counter, 0);
    assert_eq!(
        provisional.entries,
        [(copy.genesis.clone(), Some(envelope.record))]
    );
    assert!(matches!(
        store.read_v1_member_log(&candidate, scope, None, 1),
        Err(Error::Denied)
    ));

    let first = publish(&copy, &mut store, &owner);
    for (caller, recipient) in [
        (&owner, owner_keys.record()),
        (&sibling, local.record()),
        (&outsider, outsider_keys.record()),
    ] {
        assert!(matches!(
            store.open_v1_recovery(caller, scope, recipient),
            Err(Error::Denied)
        ));
    }
    let mut wrong_service = scope;
    wrong_service.service[0] ^= 1;
    assert!(matches!(
        store.open_v1_recovery(&candidate, wrong_service, local.record()),
        Err(Error::Denied)
    ));
    let opening = store
        .open_v1_recovery(&candidate, scope, local.record())
        .unwrap();
    let issued: i64 = connect(db.url())
        .query_one("SELECT clock_floor FROM v1_deployment", &[])
        .unwrap()
        .get(0);
    assert_eq!(
        opening.challenge,
        RecoveryChallenge {
            id: opening.challenge.id,
            expires: issued as u64 + 300,
            pin: first.hash(&scope),
            epoch: NonZeroU64::MIN,
            generation: NonZeroU64::MIN,
            record_hash: envelope.record.hash(&scope),
            recipient: local.record(),
        }
    );
    assert_eq!(
        (opening.record, opening.ciphertext),
        (envelope.record, envelope.ciphertext)
    );
    let id = opening.challenge.id;
    let genesis_page = store
        .read_v1_recovery_log(&candidate, scope, id, None, 1)
        .unwrap();
    assert_eq!(genesis_page.tip.hash, opening.challenge.pin);
    assert_eq!(
        genesis_page.entries,
        [(copy.genesis.clone(), Some(envelope.record))]
    );
    let page = store
        .read_v1_recovery_log(&candidate, scope, id, Some(copy.genesis.hash(&scope)), 1)
        .unwrap();
    assert_eq!(page.entries, [(first, None)]);
    assert!(matches!(
        store.read_v1_recovery_log(&sibling, scope, id, None, 1),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.read_v1_member_log(&candidate, scope, Some([128; 32]), 1),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.read_v1_member_log(&owner, scope, Some([128; 32]), 1),
        Err(Error::NotFound)
    ));
    let other = CopyFixture::new(&mut store, &owner, 2);
    publish(&other, &mut store, &owner);
    assert!(matches!(
        store.read_v1_recovery_log(&candidate, other.scope, id, None, 1),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.read_v1_retained_unit(&candidate, scope, copy.manifest.reference.id),
        Err(Error::Denied)
    ));

    // Fences are v1 copy-scoped, not legacy transport grants.
    fence(db.url(), scope, &candidate);
    assert!(matches!(
        store.read_v1_recovery_log(&candidate, scope, id, None, 1),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.open_v1_recovery(&candidate, scope, local.record()),
        Err(Error::Denied)
    ));
    store
        .open_v1_recovery(&candidate, other.scope, local.record())
        .unwrap();
}

fn fence(url: &str, scope: Scope, session: &Session) {
    let copy_id = Uuid::from_bytes(*scope.copy.as_bytes()).to_string();
    connect(url)
        .execute(
            "INSERT INTO v1_device_fences VALUES ($1, $2)",
            &[&copy_id, &session.device_id()],
        )
        .unwrap();
}

#[test]
fn admission_consumes_challenge_and_enables_only_scoped_member_reads_and_exact_receipt() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let credential = support::fresh_device();
    let original = sign_in(&db, &mut store, &credential);
    let candidate = sign_in(&db, &mut store, &credential);
    let outsider = support::register(&mut store, "other@example.test");
    let (signer, local) = recipient(&candidate, 8);
    let (copy, key, _) = CopyFixture::with_recovery(&mut store, &owner, 1);
    let scope = copy.scope;
    let first = publish(&copy, &mut store, &owner);
    assert!(matches!(
        store.open_v1_recovery(&original, scope, local.record()),
        Err(Error::Denied)
    ));
    let opening = store
        .open_v1_recovery(&candidate, scope, local.record())
        .unwrap();
    let operation = first.body().operation; // Action-scoped independently of publication.
    let entry = admission(&copy, &first, &opening, &key, &signer, &local, operation);
    let forged = SignedEntry::from_parts(entry.body().clone(), [0; 64]).unwrap();
    let mut body = entry.body().clone();
    let Transition::RecoveryAdmission { proof, .. } = &mut body.transition else {
        unreachable!()
    };
    proof[0] ^= 1;
    let wrong_proof = body.sign(&scope, &signer).unwrap();
    for invalid in [&forged, &wrong_proof] {
        assert!(matches!(
            store.admit_v1_recovery(&candidate, scope, invalid),
            Err(Error::Invalid(_))
        ));
    }
    let mut substituted = V1RecoveryOpening {
        challenge: opening.challenge,
        record: opening.record,
        ciphertext: opening.ciphertext,
    };
    substituted.challenge.expires += 1;
    let changed = admission(
        &copy,
        &first,
        &substituted,
        &key,
        &signer,
        &local,
        operation,
    );
    assert!(matches!(
        store.admit_v1_recovery(&candidate, scope, &changed),
        Err(Error::Denied)
    ));
    assert_eq!(
        store
            .v1_recovery_receipt(&candidate, scope, operation)
            .unwrap(),
        None
    );
    assert!(matches!(
        store.admit_v1_recovery(&owner, scope, &entry),
        Err(Error::Denied)
    ));
    let expected = entry.hash(&scope);
    assert_eq!(
        store.admit_v1_recovery(&candidate, scope, &entry).unwrap(),
        EntryReceipt::Committed {
            entry_hash: expected
        }
    );
    assert!(matches!(
        store.read_v1_recovery_log(&candidate, scope, opening.challenge.id, None, 1),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.open_v1_recovery(&candidate, scope, local.record()),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.read_v1_retained_unit(&outsider, scope, copy.manifest.reference.id),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.put_v1_unit(
            &candidate,
            scope,
            None,
            copy.payload.reference.id,
            &copy.payload.bytes
        ),
        Err(Error::Denied)
    ));
    drop(store);
    connect(db.url())
        .execute(
            "UPDATE v1_deployment SET clock_floor = $1",
            &[&(opening.challenge.expires as i64 + 1)],
        )
        .unwrap();

    let mut store = Store::open(db.url(), false).unwrap();
    let renewed = sign_in(&db, &mut store, &credential);
    assert_eq!(renewed.device_id(), candidate.device_id());
    assert!(matches!(
        store.v1_recovery_receipt(&candidate, scope, operation),
        Err(Error::Denied)
    ));
    assert_eq!(
        store.v1_recovery_receipt(&owner, scope, operation).unwrap(),
        None
    );
    assert_eq!(
        store
            .v1_recovery_receipt(&renewed, scope, operation)
            .unwrap(),
        Some(expected)
    );
    assert_eq!(
        store.admit_v1_recovery(&renewed, scope, &entry).unwrap(),
        EntryReceipt::Committed {
            entry_hash: expected
        }
    );
    assert!(matches!(
        store.admit_v1_recovery(&renewed, scope, &forged),
        Err(Error::Conflict)
    ));
    let page = store
        .read_v1_member_log(&renewed, scope, Some(first.hash(&scope)), 1)
        .unwrap();
    assert_eq!((page.tip.counter, page.tip.hash), (2, expected));
    assert_eq!(page.entries, [(entry.clone(), None)]);
    assert_eq!(
        store
            .read_v1_retained_unit(&renewed, scope, copy.manifest.reference.id)
            .unwrap(),
        Some(copy.manifest.bytes)
    );
    fence(db.url(), scope, &renewed);
    assert!(matches!(
        store.v1_recovery_receipt(&renewed, scope, operation),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.admit_v1_recovery(&renewed, scope, &entry),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.read_v1_member_log(&renewed, scope, None, 1),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.read_v1_retained_unit(&renewed, scope, copy.manifest.reference.id),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.inspect_v1_unit(&renewed, scope, copy.manifest.reference.id),
        Err(Error::Denied)
    ));
}

#[test]
fn each_device_has_at_most_one_live_challenge_per_copy() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let (copy, _, _) = CopyFixture::with_recovery(&mut store, &owner, 1);
    publish(&copy, &mut store, &owner);
    let candidate = sign_in(&db, &mut store, &support::fresh_device());
    let sibling = sign_in(&db, &mut store, &support::fresh_device());
    let (_, local) = recipient(&candidate, 8);
    let (_, replacement) = recipient(&candidate, 9);
    let (_, sibling_keys) = recipient(&sibling, 10);
    let open = |store: &mut Store, candidate: &Session, local: &LocalRecoveryRecipient| {
        store.open_v1_recovery(candidate, copy.scope, local.record())
    };
    let first = open(&mut store, &candidate, &local).unwrap();
    assert_eq!(open(&mut store, &candidate, &local).unwrap(), first);
    assert!(matches!(
        open(&mut store, &candidate, &replacement),
        Err(Error::Conflict)
    ));
    assert_eq!(open(&mut store, &candidate, &local).unwrap(), first);
    let second = open(&mut store, &sibling, &sibling_keys).unwrap();
    assert_ne!(first.challenge.id, second.challenge.id);
    let count: i64 = connect(db.url())
        .query_one("SELECT count(*) FROM v1_recovery_challenges", &[])
        .unwrap()
        .get(0);
    assert_eq!(count, 2);
}

#[test]
fn expired_or_rollback_invalidated_challenges_never_admit() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let candidate = sign_in(&db, &mut store, &support::fresh_device());
    let (signer, local) = recipient(&candidate, 8);
    let (copy, key, _) = CopyFixture::with_recovery(&mut store, &owner, 1);
    let scope = copy.scope;
    let first = publish(&copy, &mut store, &owner);
    let mut opening = store
        .open_v1_recovery(&candidate, scope, local.record())
        .unwrap();
    let mut pg = connect(db.url());
    let expired: i64 = pg
        .query_one(
            "SELECT floor(extract(epoch FROM clock_timestamp()))::bigint - 1",
            &[],
        )
        .unwrap()
        .get(0);
    opening.challenge.expires = expired as u64;
    pg.execute(
        "UPDATE v1_recovery_challenges SET expires_at = $1, challenge = $2",
        &[&expired, &opening.challenge.encode()],
    )
    .unwrap();
    let expired_entry = admission(&copy, &first, &opening, &key, &signer, &local, [1; 32]);
    assert!(matches!(
        store.read_v1_recovery_log(&candidate, scope, opening.challenge.id, None, 2),
        Err(Error::Denied)
    ));
    for _ in 0..2 {
        assert_eq!(
            store
                .admit_v1_recovery(&candidate, scope, &expired_entry)
                .unwrap(),
            EntryReceipt::Rejected(ReservationRejection::UnusableProof)
        );
    }
    let bad_signature = SignedEntry::from_parts(expired_entry.body().clone(), [0; 64]).unwrap();
    assert!(matches!(
        store.admit_v1_recovery(&candidate, scope, &bad_signature),
        Err(Error::Invalid(_))
    ));
    assert_eq!(
        store
            .v1_recovery_receipt(&candidate, scope, [1; 32])
            .unwrap(),
        None
    );

    let opening = store
        .open_v1_recovery(&candidate, scope, local.record())
        .unwrap();
    assert_eq!(
        store
            .admit_v1_recovery(&candidate, scope, &expired_entry)
            .unwrap(),
        EntryReceipt::Rejected(ReservationRejection::UnusableProof)
    );
    let entry = admission(&copy, &first, &opening, &key, &signer, &local, [2; 32]);
    pg.batch_execute("UPDATE v1_deployment SET clock_floor = clock_floor + 60")
        .unwrap();
    assert!(matches!(
        store.open_v1_recovery(&candidate, scope, local.record()),
        Err(Error::InvalidClock)
    ));
    // Simulate the clock catching up, without waiting or changing the host clock.
    pg.batch_execute("UPDATE v1_deployment SET clock_floor = floor(extract(epoch FROM clock_timestamp()))::bigint").unwrap();
    assert!(matches!(
        store.read_v1_recovery_log(&candidate, scope, opening.challenge.id, None, 2),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.admit_v1_recovery(&candidate, scope, &entry),
        Err(Error::Denied)
    ));
    assert_eq!(
        store
            .v1_recovery_receipt(&candidate, scope, [2; 32])
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .read_v1_member_log(&owner, scope, None, 2)
            .unwrap()
            .tip
            .hash,
        first.hash(&scope)
    );
}

#[test]
fn v6_to_v7_preserves_existing_published_recovery_material_and_receipts() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let candidate = sign_in(&db, &mut store, &support::fresh_device());
    let (signer, local) = recipient(&candidate, 8);
    let (copy, key, envelope) = CopyFixture::with_recovery(&mut store, &owner, 1);
    let first = publish(&copy, &mut store, &owner);
    let scope = copy.scope;
    drop(store);
    let mut pg = connect(db.url());
    pg.batch_execute(
        "BEGIN;
         DROP TABLE v1_recovery_admissions, v1_recovery_challenges, v1_device_fences;
         UPDATE store_format SET version = 6, fingerprint = decode(CASE
             WHEN current_setting('server_version_num')::int >= 180000
               THEN '4e66618f31257848ef36f309d5017390a4944b24d3fb8d8987da6ce96e2ee8c5'
             ELSE 'd551e0134a7d76df4949401e6648f8fe2381014498d7d660199964f3e6ab2ac2' END, 'hex');
         COMMIT;",
    )
    .unwrap();
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    let target: String = pg.query_one(
        "SELECT system_identifier::text || ':' || oid::text FROM pg_control_system(), pg_database
         WHERE datname = current_database()", &[],
    ).unwrap().get(0);
    Store::migrate_v6_to_v7(db.url(), target.parse().unwrap()).unwrap();
    let mut store = Store::open(db.url(), false).unwrap();
    let opening = store
        .open_v1_recovery(&candidate, scope, local.record())
        .unwrap();
    assert_eq!(opening.challenge.pin, first.hash(&scope));
    assert_eq!(
        (opening.record, opening.ciphertext),
        (envelope.record, envelope.ciphertext)
    );
    assert_eq!(
        store
            .v1_first_publication_receipt(&owner, scope, first.body().operation)
            .unwrap(),
        Some(Committed(first.hash(&scope)))
    );
    assert_eq!(
        store
            .read_v1_retained_unit(&owner, scope, copy.manifest.reference.id)
            .unwrap(),
        Some(copy.manifest.bytes.clone())
    );
    let operation = [36; 32];
    let entry = admission(&copy, &first, &opening, &key, &signer, &local, operation);
    let committed = entry.hash(&scope);
    assert_eq!(
        store.admit_v1_recovery(&candidate, scope, &entry).unwrap(),
        EntryReceipt::Committed {
            entry_hash: committed
        }
    );
    drop(store);
    let mut reopened = Store::open(db.url(), false).unwrap();
    assert_eq!(
        reopened
            .v1_recovery_receipt(&candidate, scope, operation)
            .unwrap(),
        Some(committed)
    );
}

#[test]
fn competing_valid_recoveries_at_one_tip_commit_only_one() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let (copy, key, _) = CopyFixture::with_recovery(&mut store, &owner, 1);
    let first = publish(&copy, &mut store, &owner);
    let scope = copy.scope;
    let attempts = [8, 9].map(|seed| {
        let session = sign_in(&db, &mut store, &support::fresh_device());
        let (signer, local) = recipient(&session, seed);
        let opening = store
            .open_v1_recovery(&session, scope, local.record())
            .unwrap();
        let entry = admission(&copy, &first, &opening, &key, &signer, &local, [seed; 32]);
        (session, opening, entry)
    });
    let barrier = Barrier::new(2);
    let url = db.url();
    let run = |(session, _, entry): &(Session, V1RecoveryOpening, SignedEntry)| {
        let mut store = Store::open(url, false).unwrap();
        barrier.wait();
        store.admit_v1_recovery(session, scope, entry)
    };
    let results = thread::scope(|threads| {
        let left = threads.spawn(|| run(&attempts[0]));
        let right = threads.spawn(|| run(&attempts[1]));
        [left.join().unwrap(), right.join().unwrap()]
    });
    let rejected = EntryReceipt::Rejected(ReservationRejection::UnusableProof);
    let (winner, loser, hash) = match results {
        [Ok(EntryReceipt::Committed { entry_hash }), Ok(other)] if other == rejected => {
            (&attempts[0], &attempts[1], entry_hash)
        }
        [Ok(other), Ok(EntryReceipt::Committed { entry_hash })] if other == rejected => {
            (&attempts[1], &attempts[0], entry_hash)
        }
        result => panic!("expected one winner and one unusable proof, got {result:?}"),
    };
    assert_eq!(
        store.admit_v1_recovery(&loser.0, scope, &loser.2).unwrap(),
        rejected
    );
    assert_eq!(hash, winner.2.hash(&scope));
    assert_eq!(
        store
            .v1_recovery_receipt(&loser.0, scope, loser.2.body().operation)
            .unwrap(),
        None
    );
    assert!(matches!(
        store.read_v1_recovery_log(&loser.0, scope, loser.1.challenge.id, None, 2),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.read_v1_retained_unit(&loser.0, scope, copy.manifest.reference.id),
        Err(Error::Denied)
    ));
    let fresh = store
        .open_v1_recovery(&loser.0, scope, loser.1.challenge.recipient)
        .unwrap();
    assert_eq!(fresh.challenge.pin, hash);
    assert_ne!(fresh.challenge.id, loser.1.challenge.id);
    let Transition::Genesis { creator, .. } = copy.genesis.body().transition else {
        unreachable!()
    };
    let mut log =
        VerifiedLog::from_genesis(scope, creator.signing_key, &copy.genesis, fresh.record).unwrap();
    log.replay_publication(&first).unwrap();
    log.replay_recovery_admission(&winner.2).unwrap();
    let (signer, local) = recipient(&loser.0, loser.2.body().operation[0]);
    let next = admission_at(&log, &fresh, &key, &signer, &local, [0x73; 32]);
    assert_eq!(
        store.admit_v1_recovery(&loser.0, scope, &next).unwrap(),
        EntryReceipt::Committed {
            entry_hash: next.hash(&scope)
        }
    );
    assert_eq!(
        store.admit_v1_recovery(&loser.0, scope, &loser.2).unwrap(),
        rejected
    );
}
