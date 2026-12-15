use situate_backend::V1RecoveryOpening;
use situate_sync_protocol::{
    EntryReceipt, LocalRecoveryRecipient, ReceivedRecoveryChallenge, RecoveryChallenge,
    RecoveryReplacementRequest, ReservationRejection, VerifiedLog, open_recovery,
};

use super::*;

#[path = "catalog.rs"]
mod catalog;
#[path = "replacement.rs"]
mod replacement;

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
        store.publish_v1(owner, copy.scope, &entry).unwrap(),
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
    copy.stage(&mut store, &candidate, &copy.payload);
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
fn v7_to_v8_preserves_existing_published_recovery_material_and_receipts() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let candidate = sign_in(&db, &mut store, &support::fresh_device());
    let (signer, local) = recipient(&candidate, 8);
    let (copy, key, envelope) = CopyFixture::with_recovery(&mut store, &owner, 1);
    let first = publish(&copy, &mut store, &owner);
    let scope = copy.scope;
    let opening = store
        .open_v1_recovery(&candidate, scope, local.record())
        .unwrap();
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
    let mut pg = connect(db.url());
    let mut fixture = pg.transaction().unwrap();
    fixture.batch_execute(
        "CREATE TEMP TABLE staged_fixture ON COMMIT DROP AS
             SELECT copy_id, id, byte_length, digest, expires_at, unit, retained FROM v1_staged_units;
         CREATE TEMP TABLE first_fixture ON COMMIT DROP AS SELECT * FROM v1_first_publications;
         DROP TABLE v1_device_hostnames, v1_workspace_names;
         DROP TABLE v1_download_leases, account_deletion_challenges, deleted_accounts, account_deleted_copies;
         DROP TABLE v1_recovery_replacements, v1_genesis_recovery_records;
         DROP TABLE v1_deleted_copies, v1_deletion_verifications, v1_management_receipts;
         DROP TABLE v1_pairing_receipts, v1_pairing_admissions, v1_pairing_phases, v1_pairing_attempts;
         DROP TABLE v1_restart_supersession_members, v1_restart_cutovers, v1_restart_reservation_rejections;
         ALTER TABLE v1_genesis ALTER COLUMN attachment SET NOT NULL;
         DROP TABLE v1_restart_verifications, v1_restarts;
         DROP TABLE v1_following_publications, v1_first_publications, v1_staged_units;
         DROP INDEX v1_reservation_expiry;
         ALTER TABLE v1_recovery_admissions DROP CONSTRAINT v1_recovery_admissions_counter_check;
         ALTER TABLE v1_recovery_admissions ADD CONSTRAINT v1_recovery_admissions_counter_check
             CHECK (counter BETWEEN 2 AND 64);",
    ).unwrap();
    let (_, staging_ddl) = include_str!("../../src/schema/v5.sql")
        .split_once("CREATE TABLE public.v1_staged_units")
        .unwrap();
    fixture
        .batch_execute(&format!("CREATE TABLE public.v1_staged_units{staging_ddl}"))
        .unwrap();
    fixture
        .batch_execute(include_str!("../../src/schema/v6.sql"))
        .unwrap();
    fixture
        .batch_execute(
            "INSERT INTO v1_staged_units SELECT * FROM staged_fixture;
         INSERT INTO v1_first_publications SELECT * FROM first_fixture;
         UPDATE store_format SET version = 7, fingerprint = decode(CASE
             WHEN current_setting('server_version_num')::int >= 180000
               THEN '8a2bc16665c8dc7fe7112bb4e892108609955eb5cb184ba620b49e70a282411b'
             ELSE 'bf0729dfd7db6719e58316ac564d092f42efc33f8e7bf4103eacb65d14438048' END, 'hex');",
        )
        .unwrap();
    fixture.commit().unwrap();
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    let target: String = pg.query_one(
        "SELECT system_identifier::text || ':' || oid::text FROM pg_control_system(), pg_database
         WHERE datname = current_database()", &[],
    ).unwrap().get(0);
    Store::migrate_v7_to_v8(db.url(), target.parse().unwrap()).unwrap();
    Store::migrate_v8_to_v9(db.url(), target.parse().unwrap()).unwrap();
    Store::migrate_v9_to_v10(db.url(), target.parse().unwrap()).unwrap();
    Store::migrate_v10_to_v11(db.url(), target.parse().unwrap()).unwrap();
    Store::migrate_v11_to_v12(db.url(), target.parse().unwrap()).unwrap();
    Store::migrate_v12_to_v13(db.url(), target.parse().unwrap()).unwrap();
    Store::migrate_v13_to_v14(db.url(), target.parse().unwrap()).unwrap();
    Store::migrate_v14_to_v15(db.url(), target.parse().unwrap()).unwrap();
    Store::migrate_v15_to_v16(db.url(), target.parse().unwrap()).unwrap();
    let mut store = Store::open(db.url(), false).unwrap();
    let next_candidate = sign_in(&db, &mut store, &support::fresh_device());
    let (_, next_recipient) = recipient(&next_candidate, 9);
    let opening = store
        .open_v1_recovery(&next_candidate, scope, next_recipient.record())
        .unwrap();
    assert_eq!(opening.challenge.pin, committed);
    assert_eq!(
        (opening.record, opening.ciphertext),
        (envelope.record, envelope.ciphertext)
    );
    assert_eq!(
        store
            .v1_publication_receipt(&owner, scope, first.body().operation)
            .unwrap(),
        Some(Committed(first.hash(&scope)))
    );
    assert_eq!(
        store
            .read_v1_retained_unit(&owner, scope, copy.manifest.reference.id)
            .unwrap(),
        Some(copy.manifest.bytes.clone())
    );
    assert_eq!(
        store
            .v1_recovery_receipt(&candidate, scope, operation)
            .unwrap(),
        Some(committed)
    );
    assert_eq!(
        store.admit_v1_recovery(&candidate, scope, &entry).unwrap(),
        EntryReceipt::Committed {
            entry_hash: committed
        }
    );
}

#[test]
fn competing_member_publications_preserve_receipts_and_signed_material() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let member = sign_in(&db, &mut store, &support::fresh_device());
    let (signer, local) = recipient(&member, 8);
    let (copy, key, envelope) = CopyFixture::with_recovery(&mut store, &owner, 1);
    let scope = copy.scope;
    let first = publish(&copy, &mut store, &owner);
    assert!(matches!(
        store.put_v1_unit(
            &member,
            scope,
            None,
            copy.payload.reference.id,
            &copy.payload.bytes
        ),
        Err(Error::Denied)
    ));
    let opening = store
        .open_v1_recovery(&member, scope, local.record())
        .unwrap();
    let admitted = admission(&copy, &first, &opening, &key, &signer, &local, [0x51; 32]);
    store.admit_v1_recovery(&member, scope, &admitted).unwrap();
    let pin = admitted.hash(&scope);
    let candidate = sign_in(&db, &mut store, &support::fresh_device());
    let (candidate_signer, candidate_keys) = recipient(&candidate, 9);
    let challenge = store
        .open_v1_recovery(&candidate, scope, candidate_keys.record())
        .unwrap();
    let Transition::Genesis { creator, .. } = copy.genesis.body().transition else {
        unreachable!()
    };
    let mut verified =
        VerifiedLog::from_genesis(scope, creator.signing_key, &copy.genesis, envelope.record)
            .unwrap();
    verified.replay(&first).unwrap();
    verified.replay(&admitted).unwrap();
    let stale_admission = admission_at(
        &verified,
        &challenge,
        &key,
        &candidate_signer,
        &candidate_keys,
        [0x52; 32],
    );

    let make = |seed, counter| {
        let revision = [seed; 32];
        let manifest = seal(
            &scope,
            NonZeroU64::MIN,
            &[3; 32],
            revision,
            UnitPosition::Manifest,
            b"next inventory",
        )
        .unwrap();
        let entry = EntryBody {
            actor: local.record().device,
            operation: [seed; 32],
            transition: Transition::Publication {
                counter: NonZeroU64::new(counter).unwrap(),
                previous: pin,
                head: Head::new(revision, manifest.reference, vec![copy.payload.reference])
                    .unwrap(),
            },
        }
        .sign(&scope, &signer)
        .unwrap();
        (entry, manifest)
    };
    let attempts = [make(0x51, 3), make(0x72, 3)];
    for (entry, manifest) in &attempts {
        copy.stage(&mut store, &member, manifest);
        assert_eq!(
            store
                .inspect_v1_unit(&member, scope, manifest.reference.id)
                .unwrap(),
            Some(manifest.reference)
        );
        assert_eq!(
            store
                .inspect_v1_unit(&owner, scope, manifest.reference.id)
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .read_v1_retained_unit(&member, scope, manifest.reference.id)
                .unwrap(),
            None
        );
        assert!(matches!(
            store.publish_v1(&owner, scope, entry),
            Err(Error::Denied)
        ));
    }
    let bad_counter = make(0x73, 4).0;
    assert_eq!(
        store.publish_v1(&member, scope, &bad_counter).unwrap(),
        Rejected(StaleState)
    );
    let forged = SignedEntry::from_parts(attempts[0].0.body().clone(), [0; 64]).unwrap();
    assert!(matches!(
        store.publish_v1(&member, scope, &forged),
        Err(Error::Invalid(_))
    ));

    let mut pg = connect(db.url());
    pg.batch_execute("ALTER TABLE v1_following_publications ADD CONSTRAINT refuse_commit CHECK (counter IS NULL) NOT VALID").unwrap();
    assert!(matches!(
        store.publish_v1(&member, scope, &attempts[0].0),
        Err(Error::Database(_))
    ));
    assert_eq!(
        store
            .v1_publication_receipt(&member, scope, [0x51; 32])
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .read_v1_retained_unit(&member, scope, attempts[0].1.reference.id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .open_v1_recovery(&candidate, scope, candidate_keys.record())
            .unwrap(),
        challenge
    );
    pg.batch_execute("ALTER TABLE v1_following_publications DROP CONSTRAINT refuse_commit")
        .unwrap();

    let barrier = Barrier::new(2);
    let url = db.url();
    let run = |entry| {
        let mut store = Store::open(url, false).unwrap();
        barrier.wait();
        store.publish_v1(&member, scope, entry).unwrap()
    };
    let outcomes = thread::scope(|threads| {
        let left = threads.spawn(|| run(&attempts[0].0));
        let right = threads.spawn(|| run(&attempts[1].0));
        [left.join().unwrap(), right.join().unwrap()]
    });
    let (winner, loser, tip) = match outcomes {
        [Committed(hash), Rejected(StaleState)] => (&attempts[0], &attempts[1], hash),
        [Rejected(StaleState), Committed(hash)] => (&attempts[1], &attempts[0], hash),
        _ => panic!("expected one winner and one stale request, got {outcomes:?}"),
    };
    assert_eq!(winner.0.hash(&scope), tip);
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    assert_eq!(
        store
            .admit_v1_recovery(&candidate, scope, &stale_admission)
            .unwrap(),
        EntryReceipt::Rejected(ReservationRejection::UnusableProof)
    );
    let fresh = store
        .open_v1_recovery(&candidate, scope, candidate_keys.record())
        .unwrap();
    assert_eq!(fresh.challenge.pin, tip);
    for (entry, expected) in [
        (&winner.0, Committed(tip)),
        (&loser.0, Rejected(StaleState)),
    ] {
        let operation = entry.body().operation;
        assert_eq!(store.publish_v1(&member, scope, entry).unwrap(), expected);
        assert_eq!(
            store
                .v1_publication_receipt(&member, scope, operation)
                .unwrap(),
            Some(expected)
        );
        assert_eq!(
            store
                .v1_publication_receipt(&owner, scope, operation)
                .unwrap(),
            None
        );
        let changed = SignedEntry::from_parts(entry.body().clone(), [0; 64]).unwrap();
        assert!(matches!(
            store.publish_v1(&member, scope, &changed),
            Err(Error::Conflict)
        ));
    }
    assert_eq!(
        store
            .v1_recovery_receipt(&member, scope, [0x51; 32])
            .unwrap(),
        Some(pin)
    );
    let page = store
        .read_v1_member_log(&member, scope, Some(pin), 128)
        .unwrap();
    assert_eq!((page.tip.counter, page.tip.hash), (3, tip));
    assert_eq!(page.entries, [(winner.0.clone(), None)]);
    for unit in [&copy.manifest, &copy.payload, &winner.1] {
        assert_eq!(
            store
                .read_v1_retained_unit(&owner, scope, unit.reference.id)
                .unwrap(),
            Some(unit.bytes.clone())
        );
    }
    assert_eq!(
        store
            .read_v1_retained_unit(&owner, scope, loser.1.reference.id)
            .unwrap(),
        None
    );
    let (pending, staging) = make(0x74, 4);
    let mut body = pending.body().clone();
    let Transition::Publication { previous, .. } = &mut body.transition else {
        unreachable!()
    };
    *previous = tip;
    let pending = body.sign(&scope, &signer).unwrap();
    copy.stage(&mut store, &member, &staging);
    fence(db.url(), scope, &member);
    assert!(matches!(
        store.publish_v1(&member, scope, &pending),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.publish_v1(&member, scope, &winner.0),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.v1_publication_receipt(&member, scope, winner.0.body().operation),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.inspect_v1_unit(&member, scope, staging.reference.id),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.read_v1_retained_unit(&member, scope, winner.1.reference.id),
        Err(Error::Denied)
    ));
    assert_eq!(
        store
            .read_v1_member_log(&owner, scope, Some(tip), 1)
            .unwrap()
            .tip
            .hash,
        tip
    );
    verified.replay(&winner.0).unwrap();
    let next = admission_at(
        &verified,
        &fresh,
        &key,
        &candidate_signer,
        &candidate_keys,
        [0x52; 32],
    );
    assert_eq!(
        store.admit_v1_recovery(&candidate, scope, &next).unwrap(),
        EntryReceipt::Committed {
            entry_hash: next.hash(&scope)
        }
    );
    assert_eq!(
        store
            .read_v1_member_log(&owner, scope, Some(pin), 128)
            .unwrap()
            .entries,
        [(winner.0.clone(), None), (next, None)]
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
