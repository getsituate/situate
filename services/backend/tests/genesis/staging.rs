use sha2::{Digest as _, Sha256};
use situate_backend::{Limits, Publication, PublicationOutcome, StagedUnit, UnitInfo};
use situate_sync_protocol::UnitRef;

use super::*;

fn install(store: &mut Store, owner: &Session, scope: Scope) {
    let (entry, envelope) = genesis(scope, owner.device_id().parse().unwrap(), 1, None);
    store
        .install_v1_genesis(owner, scope, &entry, attach(&envelope))
        .unwrap();
}

fn unit(id: [u8; 32], epoch: u8, ciphertext: u8) -> (UnitRef, Vec<u8>) {
    let mut bytes = vec![0x82, 0x85, epoch, 0x58, 0x20];
    bytes.extend([0x45; 32]);
    bytes.extend([0x58, 0x20]);
    bytes.extend(id);
    bytes.extend([0, 0, 0x51]);
    bytes.extend([ciphertext; 17]);
    (reference(id, &bytes), bytes)
}

fn reference(id: [u8; 32], bytes: &[u8]) -> UnitRef {
    UnitRef::new(id, bytes.len(), Sha256::digest(bytes).into()).unwrap()
}

fn legacy_unit(id: &str) -> StagedUnit<'_> {
    StagedUnit {
        id,
        info: UnitInfo {
            byte_length: 3,
            digest: Sha256::digest(b"abc").into(),
        },
        ciphertext: b"abc",
    }
}

#[test]
fn staging_requires_exact_authorized_scope_and_verified_genesis() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let outsider = support::register(&mut store, "other@example.test");
    let scope = reserve(&mut store, &owner, 1);
    let (expected, bytes) = unit([1; 32], 1, 0x67);
    let mut pg = connect(db.url());

    let assert_denied = |store: &mut Store, caller, target| {
        assert!(matches!(
            store.put_v1_unit(caller, target, None, expected.id, &bytes),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.inspect_v1_unit(caller, target, expected.id),
            Err(Error::Denied)
        ));
    };
    assert_denied(&mut store, &owner, scope);
    install(&mut store, &owner, scope);
    assert_eq!(
        store.inspect_v1_unit(&owner, scope, expected.id).unwrap(),
        None
    );
    pg.batch_execute("UPDATE email_requests SET requested_at = 0")
        .unwrap();
    let VerifiedCode::SignedIn(other_device) =
        support::verify(&mut store, OWNER, &support::fresh_device())
    else {
        panic!("expected a second device on this account");
    };
    let other_device = store.authenticate(other_device.expose()).unwrap();
    let (outside_account, _) = store.v1_session_identity(&outsider).unwrap();
    let legacy = store.create_copy(&owner, "legacy", b"recovery").unwrap();
    let other = reserve(&mut store, &owner, 2);
    for (caller, target) in [
        (&other_device, scope),
        (&outsider, scope),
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
                account: UuidV4::from_bytes(outside_account).unwrap(),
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
        (&owner, other),
    ] {
        assert_denied(&mut store, caller, target);
    }
    assert!(matches!(
        store.put_v1_unit(&owner, scope, Some([9; 32]), expected.id, &bytes),
        Err(Error::Denied)
    ));

    let (_, bad_epoch) = unit(expected.id, 2, 0x67);
    let mut trailing = bytes.clone();
    trailing.push(0);
    let mut long_epoch = bytes.clone();
    long_epoch.splice(2..3, [0x18, 1]);
    for (id, input) in [
        ([2; 32], bytes.as_slice()),
        (expected.id, &bad_epoch),
        (expected.id, &trailing),
        (expected.id, &long_epoch),
        (expected.id, &bytes[..bytes.len() - 1]),
    ] {
        assert!(matches!(
            store.put_v1_unit(&owner, scope, None, id, input),
            Err(Error::Invalid(_))
        ));
    }
    assert_eq!(
        store.inspect_v1_unit(&owner, scope, expected.id).unwrap(),
        None
    );
    assert_eq!(
        store
            .put_v1_unit(&owner, scope, None, expected.id, &bytes)
            .unwrap(),
        expected
    );
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    assert_eq!(
        store.inspect_v1_unit(&owner, scope, expected.id).unwrap(),
        Some(expected)
    );
    assert_denied(&mut store, &other_device, scope);
    assert!(matches!(
        store.read_unit(
            &owner,
            &Uuid::from_bytes(*scope.copy.as_bytes()).to_string(),
            &hex::encode(expected.id)
        ),
        Err(Error::Denied)
    ));
    let row = pg
        .query_one(
            "SELECT unit, u.expires_at = r.expires_at, (SELECT count(*) FROM units)
         FROM v1_staged_units u JOIN v1_reservations r USING (copy_id)",
            &[],
        )
        .unwrap();
    assert_eq!(row.get::<_, Vec<u8>>(0), bytes);
    assert!(row.get::<_, bool>(1));
    assert_eq!(row.get::<_, i64>(2), 0);

    pg.batch_execute("UPDATE v1_staged_units SET unit = set_byte(unit, 90, 0)")
        .unwrap();
    assert!(matches!(
        store.inspect_v1_unit(&owner, scope, expected.id),
        Err(Error::CorruptData)
    ));
    for (id, epoch) in [([2; 32], 1), (expected.id, 2)] {
        let (altered, bytes) = unit(id, epoch, 0x67);
        pg.execute(
            "UPDATE v1_staged_units SET unit = $1, digest = $2",
            &[&bytes, &altered.digest.as_slice()],
        )
        .unwrap();
        assert!(matches!(
            store.inspect_v1_unit(&owner, scope, expected.id),
            Err(Error::CorruptData)
        ));
    }
    pg.execute(
        "UPDATE v1_staged_units SET unit = $1, digest = $2",
        &[&bytes, &expected.digest.as_slice()],
    )
    .unwrap();

    pg.batch_execute("UPDATE v1_genesis SET entry_hash = decode(repeat('00', 32), 'hex')")
        .unwrap();
    assert!(matches!(
        store.inspect_v1_unit(&owner, scope, expected.id),
        Err(Error::CorruptData)
    ));
    assert!(matches!(
        store.put_v1_unit(&owner, scope, None, expected.id, &bytes),
        Err(Error::CorruptData)
    ));
    pg.execute(
        "DELETE FROM sessions WHERE device_id = $1",
        &[&owner.device_id()],
    )
    .unwrap();
    assert_denied(&mut store, &owner, scope);
}

#[test]
fn cleanup_makes_v1_progress_while_legacy_has_a_full_batch_backlog() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let mut pg = connect(db.url());
    let owner = support::register(&mut store, OWNER);
    let scope = reserve(&mut store, &owner, 1);
    install(&mut store, &owner, scope);
    let (reference, bytes) = unit([1; 32], 1, 4);
    store
        .put_v1_unit(&owner, scope, None, reference.id, &bytes)
        .unwrap();
    let legacy = store.create_copy(&owner, "legacy", b"recovery").unwrap();
    for ordinal in 0..70 {
        store
            .stage_unit(&owner, &legacy, legacy_unit(&format!("unit-{ordinal}")))
            .unwrap();
    }
    pg.batch_execute(
        "UPDATE units SET expires_at = statement_timestamp() - interval '1 minute';
         UPDATE v1_staged_units SET expires_at = (SELECT clock_floor FROM v1_deployment)",
    )
    .unwrap();

    assert_eq!(store.expire_staged_batch().unwrap(), 64);
    let remaining = pg
        .query_one(
            "SELECT ciphertext_bytes, (SELECT count(*) FROM units),
                (SELECT count(*) FROM v1_staged_units WHERE unit IS NOT NULL)
         FROM limits",
            &[],
        )
        .unwrap();
    assert_eq!(remaining.get::<_, i64>(0), 21);
    assert_eq!(remaining.get::<_, i64>(1), 7);
    assert_eq!(remaining.get::<_, i64>(2), 0);
}

#[test]
fn expiry_clears_bytes_but_not_bindings_and_does_not_extend_retries() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let mut pg = connect(db.url());
    let owner = support::register(&mut store, OWNER);
    let scope = reserve(&mut store, &owner, 1);
    install(&mut store, &owner, scope);
    let (initial, bytes) = unit([1; 32], 1, 4);
    let (changed, changed_bytes) = unit(initial.id, 1, 6);
    let deadline = |pg: &mut postgres::Client| {
        pg.query_one("SELECT expires_at FROM v1_staged_units", &[])
            .unwrap()
            .get::<_, i64>(0)
    };
    let charge = |pg: &mut postgres::Client| {
        pg.query_one("SELECT ciphertext_bytes FROM limits", &[])
            .unwrap()
            .get::<_, i64>(0)
    };
    store
        .put_v1_unit(&owner, scope, None, initial.id, &bytes)
        .unwrap();

    pg.batch_execute("UPDATE v1_staged_units SET expires_at = expires_at - 3600")
        .unwrap();
    let original_deadline = deadline(&mut pg);
    assert_eq!(
        store.inspect_v1_unit(&owner, scope, initial.id).unwrap(),
        Some(initial)
    );
    assert_eq!(
        store
            .put_v1_unit(&owner, scope, None, initial.id, &bytes)
            .unwrap(),
        initial
    );
    assert_eq!(deadline(&mut pg), original_deadline);
    assert_eq!(charge(&mut pg), 91);
    assert!(matches!(
        store.put_v1_unit(&owner, scope, None, changed.id, &changed_bytes),
        Err(Error::Conflict)
    ));

    pg.batch_execute(
        "UPDATE v1_deployment SET clock_floor = (SELECT expires_at FROM v1_staged_units)",
    )
    .unwrap();
    assert_eq!(
        store.inspect_v1_unit(&owner, scope, initial.id).unwrap(),
        None
    );
    assert_eq!(store.expire_staged_batch().unwrap(), 1);
    assert_eq!(store.expire_staged_batch().unwrap(), 0);
    assert_eq!(charge(&mut pg), 0);
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    assert!(matches!(
        store.put_v1_unit(&owner, scope, None, changed.id, &changed_bytes),
        Err(Error::Conflict)
    ));
    store
        .put_v1_unit(&owner, scope, None, initial.id, &bytes)
        .unwrap();
    assert_eq!(charge(&mut pg), 91);
    assert_eq!(
        store.inspect_v1_unit(&owner, scope, initial.id).unwrap(),
        Some(initial)
    );

    pg.batch_execute(
        "UPDATE v1_deployment SET clock_floor = (SELECT expires_at FROM v1_reservations)",
    )
    .unwrap();
    assert!(matches!(
        store.inspect_v1_unit(&owner, scope, initial.id),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.put_v1_unit(&owner, scope, None, initial.id, &bytes),
        Err(Error::Denied)
    ));
    assert_eq!(store.expire_staged_batch().unwrap(), 1);
    assert_eq!(charge(&mut pg), 0);
}

#[test]
fn unit_ids_are_copy_scoped_and_acceptance_is_capped_at_24_hours() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let first = reserve(&mut store, &owner, 1);
    let second = reserve(&mut store, &owner, 2);
    install(&mut store, &owner, first);
    install(&mut store, &owner, second);
    let (a, a_bytes) = unit([1; 32], 1, 4);
    let (b, b_bytes) = unit(a.id, 1, 5);
    store
        .put_v1_unit(&owner, first, None, a.id, &a_bytes)
        .unwrap();
    assert_eq!(store.inspect_v1_unit(&owner, second, a.id).unwrap(), None);

    let mut pg = connect(db.url());
    pg.batch_execute("UPDATE v1_reservations SET expires_at = expires_at + 86400")
        .unwrap();
    store
        .put_v1_unit(&owner, second, None, b.id, &b_bytes)
        .unwrap();
    assert!(
        pg.query_one(
            "SELECT u.expires_at = d.clock_floor + 86400 AND u.expires_at < r.expires_at
         FROM v1_staged_units u JOIN v1_reservations r USING (copy_id) CROSS JOIN v1_deployment d
         WHERE u.copy_id = $1",
            &[&Uuid::from_bytes(*second.copy.as_bytes()).to_string()],
        )
        .unwrap()
        .get::<_, bool>(0)
    );
    assert_eq!(store.inspect_v1_unit(&owner, first, a.id).unwrap(), Some(a));
    assert_eq!(
        store.inspect_v1_unit(&owner, second, a.id).unwrap(),
        Some(b)
    );
}

#[test]
fn legacy_and_v1_admission_serialize_against_the_same_staging_budget() {
    let db = TestDatabase::new();
    let mut store = Store::open_with_limits(
        db.url(),
        true,
        Limits {
            account_bytes: 200,
            staging_bytes: 91,
        },
    )
    .unwrap();
    let owner = support::register(&mut store, OWNER);
    let scope = reserve(&mut store, &owner, 1);
    install(&mut store, &owner, scope);
    let copy = store.create_copy(&owner, "legacy", b"recovery").unwrap();
    let (reference, bytes) = unit([1; 32], 1, 5);
    let barrier = Barrier::new(2);
    let url = db.url();
    let (legacy, provisional) = thread::scope(|threads| {
        let legacy = threads.spawn(|| {
            let mut store = Store::open(url, false).unwrap();
            barrier.wait();
            store.stage_unit(&owner, &copy, legacy_unit("manifest"))
        });
        barrier.wait();
        let provisional = store.put_v1_unit(&owner, scope, None, reference.id, &bytes);
        (legacy.join().unwrap(), provisional)
    });
    assert!(matches!(
        (legacy, provisional),
        (Ok(()), Err(Error::Capacity("staged ciphertext")))
            | (Err(Error::Capacity("staged ciphertext")), Ok(_))
    ));
}

#[test]
fn v1_admission_charges_legacy_retained_bytes_and_never_uses_restart_credit() {
    let db = TestDatabase::new();
    let mut store = Store::open_with_limits(
        db.url(),
        true,
        Limits {
            account_bytes: 93,
            staging_bytes: 93,
        },
    )
    .unwrap();
    let owner = support::register(&mut store, OWNER);
    let scope = reserve(&mut store, &owner, 1);
    install(&mut store, &owner, scope);
    let copy = store.create_copy(&owner, "legacy", b"recovery").unwrap();
    store
        .stage_unit(&owner, &copy, legacy_unit("manifest"))
        .unwrap();
    assert!(matches!(
        store
            .publish(
                &owner,
                &copy,
                Publication {
                    id: "first",
                    expected_head: None,
                    manifest: "manifest",
                    payloads: &[],
                }
            )
            .unwrap(),
        PublicationOutcome::Committed { .. }
    ));
    let (reference, bytes) = unit([1; 32], 1, 5);
    assert!(matches!(
        store.put_v1_unit(&owner, scope, None, reference.id, &bytes),
        Err(Error::Capacity("account ciphertext"))
    ));
}

#[test]
fn v1_and_legacy_share_service_bytes_and_the_cleanup_batch() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let scope = reserve(&mut store, &owner, 1);
    install(&mut store, &owner, scope);
    let copy = store.create_copy(&owner, "legacy", b"recovery").unwrap();
    let mut pg = connect(db.url());
    let charge = |pg: &mut postgres::Client| {
        pg.query_one("SELECT ciphertext_bytes FROM limits", &[])
            .unwrap()
            .get::<_, i64>(0)
    };
    let base_charge = 8_589_934_592_i64 - 64 * 91 - 3;
    pg.execute("UPDATE limits SET ciphertext_bytes = $1", &[&base_charge])
        .unwrap();
    store
        .stage_unit(&owner, &copy, legacy_unit("manifest"))
        .unwrap();
    for id in 0..64 {
        let (reference, bytes) = unit([id; 32], 1, 5);
        store
            .put_v1_unit(&owner, scope, None, reference.id, &bytes)
            .unwrap();
    }
    let (overflow, bytes) = unit([64; 32], 1, 5);
    assert!(matches!(
        store.put_v1_unit(&owner, scope, None, overflow.id, &bytes),
        Err(Error::Capacity("store ciphertext"))
    ));
    assert!(matches!(
        store.stage_unit(&owner, &copy, legacy_unit("payload")),
        Err(Error::Capacity("store ciphertext"))
    ));
    pg.batch_execute(
        "UPDATE units SET expires_at = clock_timestamp() - interval '1 second';
         UPDATE v1_deployment SET clock_floor = (SELECT expires_at FROM v1_reservations)",
    )
    .unwrap();
    assert_eq!(store.expire_staged_batch().unwrap(), 64);
    assert_eq!(charge(&mut pg), base_charge + 91);
    assert_eq!(store.expire_staged_batch().unwrap(), 1);
    assert_eq!(charge(&mut pg), base_charge);
    assert_eq!(
        pg.query_one("SELECT count(*) FROM v1_staged_units", &[])
            .unwrap()
            .get::<_, i64>(0),
        0
    );
}

#[test]
fn expired_unpublished_bindings_release_capacity_and_roll_back_with_the_charge() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let expired = reserve(&mut store, &owner, 1);
    install(&mut store, &owner, expired);
    let live = reserve(&mut store, &owner, 2);
    install(&mut store, &owner, live);
    let (reference, bytes) = unit([0; 32], 1, 5);
    store
        .put_v1_unit(&owner, expired, None, reference.id, &bytes)
        .unwrap();

    let copy = Uuid::from_bytes(*expired.copy.as_bytes()).to_string();
    let mut pg = connect(db.url());
    pg.execute(
        "INSERT INTO v1_staged_units (copy_id, id, byte_length, digest, expires_at, unit)
         SELECT $1, decode(lpad(to_hex(i), 64, '0'), 'hex'), 91, decode(repeat('00', 32), 'hex'), 1, NULL
         FROM generate_series(1, 65535) i", &[&copy],
    ).unwrap();
    pg.execute(
        "UPDATE v1_reservations SET expires_at = 86400 WHERE copy_id = $1",
        &[&copy],
    )
    .unwrap();
    pg.execute(
        "UPDATE v1_staged_units SET expires_at = 86400 WHERE copy_id = $1 AND unit IS NOT NULL",
        &[&copy],
    )
    .unwrap();
    assert!(matches!(
        store.put_v1_unit(&owner, live, None, reference.id, &bytes),
        Err(Error::Capacity("v1 unit bindings"))
    ));

    pg.batch_execute("UPDATE limits SET ciphertext_bytes = 0")
        .unwrap();
    assert!(matches!(
        store.expire_staged_batch(),
        Err(Error::CorruptData)
    ));
    let remaining = |pg: &mut postgres::Client| {
        let row = pg
            .query_one(
                "SELECT count(*), count(unit) FROM v1_staged_units WHERE copy_id = $1",
                &[&copy],
            )
            .unwrap();
        (row.get::<_, i64>(0), row.get::<_, i64>(1))
    };
    assert_eq!(remaining(&mut pg), (65_536, 1));
    pg.batch_execute("UPDATE limits SET ciphertext_bytes = 91")
        .unwrap();
    let count = store.expire_staged_batch().unwrap();
    assert!((2..=64).contains(&count));
    assert_eq!(remaining(&mut pg), (65_536 - count, 0));
    assert_eq!(
        pg.query_one("SELECT ciphertext_bytes FROM limits", &[])
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    assert_eq!(reserve(&mut store, &owner, 1), expired);
    assert!(
        store
            .v1_genesis_receipt(&owner, expired, [1; 32])
            .unwrap()
            .is_some()
    );
    assert!(matches!(
        store.put_v1_unit(&owner, expired, None, reference.id, &bytes),
        Err(Error::Denied)
    ));
    store
        .put_v1_unit(&owner, live, None, reference.id, &bytes)
        .unwrap();
}

#[test]
fn binding_cap_counts_tombstones_and_item_cap_counts_legacy_and_v1_payloads() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let scope = reserve(&mut store, &owner, 1);
    install(&mut store, &owner, scope);
    let copy = store.create_copy(&owner, "legacy", b"recovery").unwrap();
    let mut pg = connect(db.url());
    pg.execute(
        "INSERT INTO v1_staged_units
         SELECT r.copy_id, decode(lpad(to_hex(i), 64, '0'), 'hex'), 91, decode(repeat('00', 32), 'hex'), 1, NULL
         FROM v1_reservations r CROSS JOIN generate_series(1, 65535) i", &[],
    ).unwrap();
    let (reference, bytes) = unit([0; 32], 1, 5);
    store
        .put_v1_unit(&owner, scope, None, reference.id, &bytes)
        .unwrap();
    let (overflow, surplus) = unit([0xff; 32], 1, 5);
    assert!(matches!(
        store.put_v1_unit(&owner, scope, None, overflow.id, &surplus),
        Err(Error::Capacity("v1 unit bindings"))
    ));
    store
        .stage_unit(&owner, &copy, legacy_unit("manifest"))
        .unwrap();
    pg.batch_execute(
        "UPDATE v1_staged_units SET unit = decode(repeat('00', 91), 'hex')
         WHERE unit IS NULL AND id <> decode(lpad('ffff', 64, '0'), 'hex')",
    )
    .unwrap();
    assert!(matches!(
        store.stage_unit(&owner, &copy, legacy_unit("payload")),
        Err(Error::Capacity("account ciphertext"))
    ));
    store
        .put_v1_unit(&owner, scope, None, reference.id, &bytes)
        .unwrap();
}
