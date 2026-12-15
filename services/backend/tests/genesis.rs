#![cfg(feature = "postgres-tests")]

use std::{
    num::NonZeroU64,
    sync::Barrier,
    thread,
    time::{Duration, Instant},
};

use ring::signature::{Ed25519KeyPair, KeyPair};
use situate_backend::{
    Error, Session, Store, V1AccountScope,
    V1GenesisOutcome::{Committed, RejectedStaleState},
    account::{AccountAuth, VerifiedCode},
};
use situate_sync_protocol::{
    DeviceRecord, EntryBody, GenesisAttachment, RecoveryEnvelope, RecoveryKey, RestartBinding,
    Scope, SignedEntry, Transition, UuidV4, create_recovery,
};
use uuid::Uuid;

#[path = "support/postgres.rs"]
mod fixture;
#[path = "genesis/publication.rs"]
mod publication;
#[path = "genesis/staging.rs"]
mod staging;
mod support;

use fixture::{TestDatabase, connect};

const OWNER: &str = "owner@example.test";

fn reserve(store: &mut Store, caller: &Session, creation: u8) -> Scope {
    let (account, _) = store.v1_session_identity(caller).unwrap();
    let service = store.v1_service_namespace();
    let copy = store
        .reserve_v1_copy(caller, V1AccountScope { service, account }, [creation; 32])
        .unwrap();
    Scope {
        service,
        account: UuidV4::from_bytes(account).unwrap(),
        copy: UuidV4::from_bytes(copy).unwrap(),
    }
}

fn genesis(
    scope: Scope,
    actor: UuidV4,
    operation: u8,
    restart: Option<RestartBinding>,
) -> (SignedEntry, RecoveryEnvelope) {
    let (entry, envelope, _) = genesis_with_key(scope, actor, operation, restart);
    (entry, envelope)
}

fn genesis_with_key(
    scope: Scope,
    actor: UuidV4,
    operation: u8,
    restart: Option<RestartBinding>,
) -> (SignedEntry, RecoveryEnvelope, RecoveryKey) {
    let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let signing_key = key.public_key().as_ref().try_into().unwrap();
    let (recovery_key, envelope) = create_recovery(
        &scope,
        NonZeroU64::MIN,
        NonZeroU64::MIN,
        &[3; 32],
        &signing_key,
    )
    .unwrap();
    let mut hpke_key = [0; 32];
    hpke_key[0] = 9;
    let entry = EntryBody {
        actor,
        operation: [operation; 32],
        transition: Transition::Genesis {
            creator: DeviceRecord {
                device: actor,
                signing_key,
                hpke_key,
            },
            record_hash: envelope.record.hash(&scope),
            restart,
        },
    };
    (entry.sign(&scope, &key).unwrap(), envelope, recovery_key)
}

fn attach(envelope: &RecoveryEnvelope) -> GenesisAttachment<'_> {
    GenesisAttachment {
        record: envelope.record,
        ciphertext: &envelope.ciphertext,
    }
}

#[test]
fn ordinary_genesis_reconciliation_survives_reopen_and_reservation_expiry() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let credential = support::fresh_device();
    let VerifiedCode::CreationRequired(ticket) = support::verify(&mut store, OWNER, &credential)
    else {
        panic!("expected a creation ticket");
    };
    let auth = AccountAuth::new([42; 32]);
    let bearer = auth
        .confirm_creation(&mut store, ticket.expose(), &credential)
        .unwrap();
    let owner = store.authenticate(bearer.expose()).unwrap();
    let scope = reserve(&mut store, &owner, 1);
    let copy = Uuid::from_bytes(*scope.copy.as_bytes()).to_string();
    let actor = owner.device_id().parse().unwrap();
    let (entry, envelope) = genesis(scope, actor, 2, None);
    let operation = entry.body().operation;
    assert!(
        store
            .read_v1_provisional_genesis(&owner, scope)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.v1_genesis_receipt(&owner, scope, operation).unwrap(),
        None
    );
    store
        .install_v1_genesis(&owner, scope, &entry, attach(&envelope))
        .unwrap();
    drop(store);

    let mut pg = connect(db.url());
    let mut store = Store::open(db.url(), false).unwrap();
    let expected = entry.hash(&scope);
    let log = store
        .read_v1_provisional_genesis(&owner, scope)
        .unwrap()
        .unwrap();
    assert_eq!(log.entry, entry);
    assert_eq!(log.record, envelope.record);
    let persisted = pg.query_one(
        "SELECT entry, attachment, (SELECT count(*) FROM copies), (SELECT count(*) FROM grants) FROM v1_genesis",
        &[],
    ).unwrap();
    assert_eq!(persisted.get::<_, Vec<u8>>(0), entry.encode());
    assert_eq!(persisted.get::<_, Vec<u8>>(1), attach(&envelope).encode());
    assert_eq!(persisted.get::<_, i64>(2), 0);
    assert_eq!(persisted.get::<_, i64>(3), 0);
    assert!(store.published_copies(&owner).unwrap().is_empty());
    assert!(matches!(
        store.check_transfer_scope(&owner, &copy, "manifest"),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.recovery_record(&owner, &copy),
        Err(Error::Denied)
    ));

    pg.batch_execute(
        "UPDATE v1_deployment SET clock_floor = (SELECT expires_at FROM v1_reservations);
         UPDATE email_requests SET requested_at = 0",
    )
    .unwrap();
    let VerifiedCode::SignedIn(renewed) = support::verify(&mut store, OWNER, &credential) else {
        panic!("expected renewed session");
    };
    let renewed = store.authenticate(renewed.expose()).unwrap();
    assert_eq!(
        store
            .v1_genesis_receipt(&renewed, scope, operation)
            .unwrap(),
        Some(Committed(expected))
    );
    assert_eq!(
        store
            .install_v1_genesis(&renewed, scope, &entry, attach(&envelope))
            .unwrap(),
        Committed(expected)
    );
    assert!(matches!(
        store.read_v1_provisional_genesis(&renewed, scope),
        Err(Error::Denied)
    ));
    let evidence = store.read_v1_member_log(&renewed, scope, None, 1).unwrap();
    assert_eq!(evidence.tip.hash, expected);
    assert_eq!(
        evidence.entries,
        vec![(entry.clone(), Some(envelope.record))]
    );
    assert!(matches!(
        store.read_v1_member_log(&owner, scope, None, 1),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.v1_genesis_receipt(&owner, scope, operation),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.install_v1_genesis(&owner, scope, &entry, attach(&envelope)),
        Err(Error::Denied)
    ));

    let mut changed_ct = envelope;
    changed_ct.ciphertext[0] ^= 1;
    let mut changed_record = envelope;
    changed_record.record.id[0] ^= 1;
    for changed in [changed_ct, changed_record] {
        assert!(matches!(
            store.install_v1_genesis(&renewed, scope, &entry, attach(&changed)),
            Err(Error::Conflict)
        ));
    }
    let mut signature = *entry.signature();
    signature[0] ^= 1;
    let changed_entry = SignedEntry::from_parts(entry.body().clone(), signature).unwrap();
    assert!(matches!(
        store.install_v1_genesis(&renewed, scope, &changed_entry, attach(&envelope)),
        Err(Error::Conflict)
    ));
    let (new_operation, new_envelope) = genesis(scope, actor, 3, None);
    assert!(matches!(
        store.install_v1_genesis(&renewed, scope, &new_operation, attach(&new_envelope)),
        Err(Error::Denied)
    ));
    assert_eq!(
        store
            .v1_genesis_receipt(&renewed, scope, new_operation.body().operation)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .v1_genesis_receipt(&renewed, scope, operation)
            .unwrap(),
        Some(Committed(expected))
    );
}

#[test]
fn genesis_requires_the_exact_reservation_caller_scope_and_authenticated_ordinary_entry() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let other_account = support::register(&mut store, "other@example.test");
    let scope = reserve(&mut store, &owner, 1);
    let second = reserve(&mut store, &owner, 2);
    let legacy = store.create_copy(&owner, "legacy", b"recovery").unwrap();
    connect(db.url())
        .batch_execute("UPDATE email_requests SET requested_at = 0")
        .unwrap();
    let VerifiedCode::SignedIn(other_device) =
        support::verify(&mut store, OWNER, &support::fresh_device())
    else {
        panic!("expected a second device on this account");
    };
    let other_device = store.authenticate(other_device.expose()).unwrap();
    let actor = owner.device_id().parse().unwrap();
    let (entry, envelope) = genesis(scope, actor, 5, None);
    for (caller, target) in [
        (&other_device, scope),
        (&other_account, scope),
        (
            &owner,
            Scope {
                service: [0; 32],
                ..scope
            },
        ),
        (
            &owner,
            Scope {
                copy: legacy.parse().unwrap(),
                ..scope
            },
        ),
    ] {
        assert!(matches!(
            store.install_v1_genesis(caller, target, &entry, attach(&envelope)),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.read_v1_provisional_genesis(caller, target),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.v1_genesis_receipt(caller, target, entry.body().operation),
            Err(Error::Denied)
        ));
    }
    let (wrong_actor, wrong_actor_envelope) =
        genesis(scope, other_device.device_id().parse().unwrap(), 5, None);
    assert!(matches!(
        store.install_v1_genesis(&owner, scope, &wrong_actor, attach(&wrong_actor_envelope)),
        Err(Error::Denied)
    ));
    let (restart, restart_envelope) = genesis(
        scope,
        actor,
        5,
        Some(RestartBinding {
            old_copy: second.copy,
            old_tip: [6; 32],
            cutover_operation: [7; 32],
        }),
    );
    let mut wrong_ct = envelope;
    wrong_ct.ciphertext[0] ^= 1;
    let mut signature = *entry.signature();
    signature[0] ^= 1;
    let invalid_signature = SignedEntry::from_parts(entry.body().clone(), signature).unwrap();
    for (target, invalid, attachment) in [
        (second, &entry, attach(&envelope)),
        (scope, &restart, attach(&restart_envelope)),
        (scope, &entry, attach(&wrong_ct)),
        (scope, &invalid_signature, attach(&envelope)),
    ] {
        assert!(matches!(
            store.install_v1_genesis(&owner, target, invalid, attachment),
            Err(Error::Invalid(_))
        ));
        assert!(
            store
                .read_v1_provisional_genesis(&owner, target)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .v1_genesis_receipt(&owner, target, entry.body().operation)
                .unwrap(),
            None
        );
    }
    store
        .install_v1_genesis(&owner, scope, &entry, attach(&envelope))
        .unwrap();
    assert_eq!(
        store
            .v1_genesis_receipt(&owner, second, entry.body().operation)
            .unwrap(),
        None
    );
    assert!(matches!(
        store.read_v1_provisional_genesis(&other_device, scope),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.v1_genesis_receipt(&other_device, scope, entry.body().operation),
        Err(Error::Denied)
    ));
    assert_eq!(store.recovery_record(&owner, &legacy).unwrap(), b"recovery");
}

#[test]
fn competing_valid_genesis_entries_record_one_commit_and_one_stale_outcome() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let target = reserve(&mut store, &owner, 1);
    let actor = owner.device_id().parse().unwrap();
    let entries = [
        genesis(target, actor, 1, None),
        genesis(target, actor, 2, None),
    ];
    let connections = entries
        .each_ref()
        .map(|(entry, envelope)| (Store::open(db.url(), false).unwrap(), entry, envelope));
    let barrier = &Barrier::new(2);
    let results = thread::scope(|scope| {
        let owner = &owner;
        connections
            .map(|(mut connection, entry, envelope)| {
                scope.spawn(move || {
                    barrier.wait();
                    connection.install_v1_genesis(owner, target, entry, attach(envelope))
                })
            })
            .map(|join| join.join().unwrap())
    });
    let (winner, loser, hash) = match results {
        [Ok(Committed(hash)), Ok(RejectedStaleState)] => (0, 1, hash),
        [Ok(RejectedStaleState), Ok(Committed(hash))] => (1, 0, hash),
        results => panic!("expected one winner, got {results:?}"),
    };
    assert_eq!(hash, entries[winner].0.hash(&target));
    assert_eq!(
        store
            .read_v1_provisional_genesis(&owner, target)
            .unwrap()
            .unwrap()
            .entry,
        entries[winner].0
    );
    drop(store);
    connect(db.url())
        .batch_execute(
            "UPDATE v1_deployment SET clock_floor = (SELECT expires_at FROM v1_reservations)",
        )
        .unwrap();
    let mut store = Store::open(db.url(), false).unwrap();
    assert_eq!(
        store
            .v1_genesis_receipt(&owner, target, entries[winner].0.body().operation)
            .unwrap(),
        Some(Committed(hash))
    );
    let (entry, envelope) = &entries[loser];
    assert_eq!(
        store
            .v1_genesis_receipt(&owner, target, entry.body().operation)
            .unwrap(),
        Some(RejectedStaleState)
    );
    assert_eq!(
        store
            .install_v1_genesis(&owner, target, entry, attach(envelope))
            .unwrap(),
        RejectedStaleState
    );
    let mut changed = *envelope;
    changed.ciphertext[0] ^= 1;
    assert!(matches!(
        store.install_v1_genesis(&owner, target, entry, attach(&changed)),
        Err(Error::Conflict)
    ));
}

#[test]
fn stale_genesis_capacity_never_evicts_or_binds_an_overflow_operation() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let outsider = support::register(&mut store, "other@example.test");
    let target = reserve(&mut store, &owner, 1);
    let other_copy = reserve(&mut store, &owner, 2);
    let actor = owner.device_id().parse().unwrap();
    let (entry, envelope) = genesis(target, actor, 0, None);
    store
        .install_v1_genesis(&owner, target, &entry, attach(&envelope))
        .unwrap();

    let (earliest, envelope) = genesis(target, actor, 1, None);
    let mut changed = envelope;
    changed.ciphertext[0] ^= 1;
    assert!(matches!(
        store.install_v1_genesis(&owner, target, &earliest, attach(&changed)),
        Err(Error::Invalid(_))
    ));
    assert_eq!(
        store
            .v1_genesis_receipt(&owner, target, earliest.body().operation)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .install_v1_genesis(&owner, target, &earliest, attach(&envelope))
            .unwrap(),
        RejectedStaleState
    );
    for id in 2..=8 {
        let (entry, envelope) = genesis(target, actor, id, None);
        assert_eq!(
            store
                .install_v1_genesis(&owner, target, &entry, attach(&envelope))
                .unwrap(),
            RejectedStaleState
        );
    }
    let (overflow, overflow_attachment) = genesis(target, actor, 9, None);
    assert!(matches!(
        store.install_v1_genesis(&owner, target, &overflow, attach(&overflow_attachment)),
        Err(Error::Capacity(_))
    ));
    drop(store);

    let mut store = Store::open(db.url(), false).unwrap();
    assert_eq!(
        store
            .v1_genesis_receipt(&owner, target, overflow.body().operation)
            .unwrap(),
        None
    );
    assert!(matches!(
        store.install_v1_genesis(&owner, target, &overflow, attach(&overflow_attachment)),
        Err(Error::Capacity(_))
    ));
    assert_eq!(
        store
            .install_v1_genesis(&owner, target, &earliest, attach(&envelope))
            .unwrap(),
        RejectedStaleState
    );
    assert_eq!(
        store
            .v1_genesis_receipt(&owner, target, earliest.body().operation)
            .unwrap(),
        Some(RejectedStaleState)
    );
    assert_eq!(
        store
            .v1_genesis_receipt(&owner, other_copy, earliest.body().operation)
            .unwrap(),
        None
    );
    assert!(matches!(
        store.v1_genesis_receipt(&outsider, target, earliest.body().operation),
        Err(Error::Denied)
    ));
}

#[test]
fn both_v4_layouts_preserve_committed_genesis_and_convert_stale_receipts() {
    for with_rejections in [false, true] {
        let db = TestDatabase::new();
        let mut store = Store::open(db.url(), true).unwrap();
        let owner = support::register(&mut store, OWNER);
        let scope = reserve(&mut store, &owner, 1);
        let creator = owner.device_id().parse().unwrap();
        let (committed, current) = genesis(scope, creator, 1, None);
        let (stale, unused) = genesis(scope, creator, 2, None);
        store
            .install_v1_genesis(&owner, scope, &committed, attach(&current))
            .unwrap();
        drop(store);

        let mut pg = connect(db.url());
        let modern: bool = pg
            .query_one(
                "SELECT current_setting('server_version_num')::integer >= 180000",
                &[],
            )
            .unwrap()
            .get(0);
        let hash = match (with_rejections, modern) {
            (false, false) => "5b6b39dc6c52171dbf8ca35b381fd711db5e4a0cb543dde228b4681feab5a0c6",
            (false, true) => "7813c03edb8b1924253b051eacc7766e350c8a285c253019be5d340c71292ee9",
            (true, false) => "6e606951fb74b3045f51bd01d0ad249bb66c3d8a0a7ebbe312b788d6225aab0a",
            (true, true) => "6209ca9bddbe1a6b0c72921889cd0d1937697b1fe319cb556afde4293f1471a8",
        };
        pg.batch_execute(
            "DROP TABLE v1_device_hostnames, v1_workspace_names;
             DROP TABLE v1_download_leases, account_deletion_challenges, deleted_accounts, account_deleted_copies;
             DROP TABLE v1_recovery_replacements, v1_genesis_recovery_records;
         DROP TABLE v1_deleted_copies, v1_deletion_verifications, v1_management_receipts;
             DROP TABLE v1_pairing_phases, v1_pairing_admissions, v1_pairing_receipts, v1_pairing_attempts;
             DROP TABLE v1_restart_supersession_members, v1_restart_cutovers, v1_restart_reservation_rejections;
            ALTER TABLE v1_genesis ALTER COLUMN attachment SET NOT NULL;
            DROP TABLE v1_restart_verifications, v1_restarts;
             DROP TABLE v1_following_publications, v1_recovery_admissions, v1_recovery_challenges, v1_device_fences;
             DROP TABLE v1_first_publications, v1_staged_units, v1_genesis_rejections;
             DROP INDEX v1_reservation_expiry",
        )
        .unwrap();
        if with_rejections {
            let (_, ddl) = include_str!("../src/schema/v4.sql")
                .split_once("CREATE TABLE public.v1_genesis_rejections")
                .unwrap();
            pg.batch_execute(&format!("CREATE TABLE public.v1_genesis_rejections{ddl}"))
                .unwrap();
            pg.execute(
                "INSERT INTO v1_genesis_rejections
                 SELECT copy_id, $1, $2, $3, $4 FROM v1_genesis",
                &[
                    &stale.body().operation.as_slice(),
                    &stale.hash(&scope).as_slice(),
                    &stale.encode(),
                    &attach(&unused).encode(),
                ],
            )
            .unwrap();
        }
        pg.execute(
            "UPDATE store_format SET version = 4, fingerprint = decode($1, 'hex')",
            &[&hash],
        )
        .unwrap();
        let target: String = pg.query_one(
            "SELECT system_identifier::text || ':' || oid::text FROM pg_control_system(), pg_database
             WHERE datname = current_database()", &[],
        ).unwrap().get(0);
        let migrate = || Store::migrate_v4_to_v5(db.url(), target.parse().unwrap());
        assert!(matches!(
            Store::open(db.url(), false),
            Err(Error::IncompatibleStore)
        ));
        if with_rejections {
            let mut corrupted = unused;
            corrupted.ciphertext[0] ^= 1;
            pg.execute(
                "UPDATE v1_genesis_rejections SET attachment = $1",
                &[&attach(&corrupted).encode()],
            )
            .unwrap();
            assert!(matches!(migrate(), Err(Error::CorruptData)));
            assert_eq!(
                pg.query_one("SELECT version FROM store_format", &[])
                    .unwrap()
                    .get::<_, i32>(0),
                4
            );
            pg.execute(
                "UPDATE v1_genesis_rejections SET attachment = $1",
                &[&attach(&unused).encode()],
            )
            .unwrap();
        }
        migrate().unwrap();
        Store::migrate_v5_to_v6(db.url(), target.parse().unwrap()).unwrap();
        Store::migrate_v6_to_v7(db.url(), target.parse().unwrap()).unwrap();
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
        let actual = store
            .read_v1_provisional_genesis(&owner, scope)
            .unwrap()
            .unwrap();
        assert_eq!((actual.entry, actual.record), (committed, current.record));
        assert_eq!(
            store
                .v1_genesis_receipt(&owner, scope, stale.body().operation)
                .unwrap(),
            with_rejections.then_some(RejectedStaleState)
        );
        if with_rejections {
            assert_eq!(
                store
                    .install_v1_genesis(&owner, scope, &stale, attach(&unused))
                    .unwrap(),
                RejectedStaleState
            );
            let mut changed = unused;
            changed.ciphertext[0] ^= 1;
            assert!(matches!(
                store.install_v1_genesis(&owner, scope, &stale, attach(&changed)),
                Err(Error::Conflict)
            ));
            let row = pg
                .query_one(
                    "SELECT to_jsonb(j) - 'copy_id' - 'operation' - 'input_digest' = '{}'::jsonb,
                                 length(input_digest) FROM v1_genesis_rejections j",
                    &[],
                )
                .unwrap();
            assert!(row.get::<_, bool>(0));
            assert_eq!(row.get::<_, i32>(1), 32);
        }
    }
}

#[test]
fn tampered_committed_genesis_fails_closed_even_after_reopen() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let target = reserve(&mut store, &owner, 1);
    let actor = owner.device_id().parse().unwrap();
    let (entry, envelope) = genesis(target, actor, 1, None);
    store
        .install_v1_genesis(&owner, target, &entry, attach(&envelope))
        .unwrap();
    drop(store);

    let hash = entry.hash(&target);
    let op = entry.body().operation;
    let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let other = UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap();
    let (wrong_actor, wrong_actor_envelope) = genesis(target, other, 1, None);
    let mut wrong_creator_body = entry.body().clone();
    let Transition::Genesis { creator, .. } = &mut wrong_creator_body.transition else {
        unreachable!()
    };
    creator.device = other;
    let wrong_creator = wrong_creator_body.sign(&target, &key).unwrap();
    let mut bad_signature = *entry.signature();
    bad_signature[0] ^= 1;
    let bad_signature = SignedEntry::from_parts(entry.body().clone(), bad_signature).unwrap();
    let mut bad_ciphertext = envelope;
    bad_ciphertext.ciphertext[0] ^= 1;
    let mut pg = connect(db.url());
    let mut replace =
        |stored_op: [u8; 32], stored_hash: [u8; 32], signed: &SignedEntry, attachment| {
            pg.execute(
            "UPDATE v1_genesis SET operation = $1, entry_hash = $2, entry = $3, attachment = $4",
            &[&stored_op.as_slice(), &stored_hash.as_slice(), &signed.encode(), &attachment],
        ).unwrap();
        };
    for (field, stored_op, stored_hash, signed, attachment) in [
        (
            "operation",
            [2; 32],
            hash,
            &entry,
            attach(&envelope).encode(),
        ),
        ("hash", op, [0; 32], &entry, attach(&envelope).encode()),
        (
            "signature",
            op,
            bad_signature.hash(&target),
            &bad_signature,
            attach(&envelope).encode(),
        ),
        (
            "actor",
            op,
            wrong_actor.hash(&target),
            &wrong_actor,
            attach(&wrong_actor_envelope).encode(),
        ),
        (
            "creator",
            op,
            wrong_creator.hash(&target),
            &wrong_creator,
            attach(&envelope).encode(),
        ),
        (
            "ciphertext",
            op,
            hash,
            &entry,
            attach(&bad_ciphertext).encode(),
        ),
    ] {
        replace(stored_op, stored_hash, signed, attachment);
        let mut store = Store::open(db.url(), false).unwrap();
        assert!(
            matches!(
                store.install_v1_genesis(&owner, target, &entry, attach(&envelope)),
                Err(Error::CorruptData)
            ),
            "retry exposed a result for corrupted {field}"
        );
        assert!(
            matches!(
                store.v1_genesis_receipt(&owner, target, op),
                Err(Error::CorruptData)
            ),
            "lookup exposed a result for corrupted {field}"
        );
        assert!(
            matches!(
                store.read_v1_provisional_genesis(&owner, target),
                Err(Error::CorruptData)
            ),
            "log read exposed corrupted {field}"
        );
    }
    replace(op, hash, &entry, attach(&envelope).encode());
    let mut store = Store::open(db.url(), false).unwrap();
    assert_eq!(
        store.v1_genesis_receipt(&owner, target, op).unwrap(),
        Some(Committed(hash))
    );
}

#[test]
fn genesis_checks_the_latest_clock_floor_after_waiting_for_the_deployment_lock() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let target = reserve(&mut store, &owner, 1);
    let (entry, envelope) = genesis(target, owner.device_id().parse().unwrap(), 2, None);
    let mut holder = connect(db.url());
    let pid: i32 = holder
        .query_one("SELECT pg_backend_pid()", &[])
        .unwrap()
        .get(0);
    let mut lock = holder.transaction().unwrap();
    lock.batch_execute(
        "UPDATE v1_deployment SET clock_floor = (SELECT expires_at FROM v1_reservations)",
    )
    .unwrap();
    let mut monitor = connect(db.url());
    let result = thread::scope(|scope| {
        let pending =
            scope.spawn(|| store.install_v1_genesis(&owner, target, &entry, attach(&envelope)));
        let deadline = Instant::now() + Duration::from_secs(3);
        let blocked = loop {
            let blocked: bool = monitor.query_one(
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)))",
                &[&pid],
            ).unwrap().get(0);
            if blocked || pending.is_finished() || Instant::now() >= deadline {
                break blocked;
            }
            thread::sleep(Duration::from_millis(10));
        };
        lock.commit().unwrap();
        assert!(blocked, "genesis did not wait for the deployment row");
        pending.join().unwrap()
    });
    assert!(matches!(result, Err(Error::Denied)));
    assert_eq!(
        store
            .v1_genesis_receipt(&owner, target, entry.body().operation)
            .unwrap(),
        None
    );
    assert!(matches!(
        store.read_v1_provisional_genesis(&owner, target),
        Err(Error::Denied)
    ));
}
