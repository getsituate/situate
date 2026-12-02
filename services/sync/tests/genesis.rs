#![cfg(feature = "postgres-tests")]

use std::{
    num::NonZeroU64,
    sync::Barrier,
    thread,
    time::{Duration, Instant},
};

use ring::signature::{Ed25519KeyPair, KeyPair};
use situate_sync::{
    Error, Session, Store, V1AccountScope,
    account::{AccountAuth, VerifiedCode},
};
use situate_sync_protocol::{
    DeviceRecord, EntryBody, GenesisAttachment, RecoveryEnvelope, RestartBinding, Scope,
    SignedEntry, Transition, UuidV4, create_recovery,
};
use uuid::Uuid;

#[path = "support/postgres.rs"]
mod fixture;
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
    let key = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let signing_key = key.public_key().as_ref().try_into().unwrap();
    let (_, envelope) = create_recovery(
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
    (entry.sign(&scope, &key).unwrap(), envelope)
}

fn attach(envelope: &RecoveryEnvelope) -> GenesisAttachment<'_> {
    GenesisAttachment {
        record: envelope.record,
        ciphertext: &envelope.ciphertext,
    }
}

#[test]
fn genesis_survives_reopen_but_only_its_receipt_outlives_the_reservation() {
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
        Some(expected)
    );
    assert_eq!(
        store
            .install_v1_genesis(&renewed, scope, &entry, attach(&envelope))
            .unwrap(),
        expected
    );
    assert!(matches!(
        store.read_v1_provisional_genesis(&renewed, scope),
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
        Some(expected)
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
fn competing_genesis_entries_commit_only_one_immutable_receipt() {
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
        [Ok(hash), Err(Error::Conflict)] => (0, 1, hash),
        [Err(Error::Conflict), Ok(hash)] => (1, 0, hash),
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
    assert_eq!(
        store
            .v1_genesis_receipt(&owner, target, entries[winner].0.body().operation)
            .unwrap(),
        Some(hash)
    );
    assert_eq!(
        store
            .v1_genesis_receipt(&owner, target, entries[loser].0.body().operation)
            .unwrap(),
        None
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
