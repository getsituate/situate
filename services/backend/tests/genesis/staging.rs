use sha2::{Digest as _, Sha256};
use situate_backend::Limits;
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
                copy: UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap(),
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
    let row = pg
        .query_one(
            "SELECT unit, u.expires_at = r.reservation_expires_at
         FROM encrypted_objects u JOIN workspaces r USING (copy_id)",
            &[],
        )
        .unwrap();
    assert_eq!(row.get::<_, Vec<u8>>(0), bytes);
    assert!(row.get::<_, bool>(1));

    pg.batch_execute("UPDATE encrypted_objects SET unit = set_byte(unit, 90, 0)")
        .unwrap();
    assert!(matches!(
        store.inspect_v1_unit(&owner, scope, expected.id),
        Err(Error::CorruptData)
    ));
    for (id, epoch) in [([2; 32], 1), (expected.id, 2)] {
        let (altered, bytes) = unit(id, epoch, 0x67);
        pg.execute(
            "UPDATE encrypted_objects SET unit = $1, digest = $2",
            &[&bytes, &altered.digest.as_slice()],
        )
        .unwrap();
        assert!(matches!(
            store.inspect_v1_unit(&owner, scope, expected.id),
            Err(Error::CorruptData)
        ));
    }
    pg.execute(
        "UPDATE encrypted_objects SET unit = $1, digest = $2",
        &[&bytes, &expected.digest.as_slice()],
    )
    .unwrap();

    pg.batch_execute(
        "UPDATE workspace_log SET entry_hash = decode(repeat('00', 32), 'hex') WHERE counter = 0",
    )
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
        pg.query_one("SELECT expires_at FROM encrypted_objects", &[])
            .unwrap()
            .get::<_, i64>(0)
    };
    let charge = |pg: &mut postgres::Client| {
        pg.query_one("SELECT ciphertext_bytes FROM service_state", &[])
            .unwrap()
            .get::<_, i64>(0)
    };
    store
        .put_v1_unit(&owner, scope, None, initial.id, &bytes)
        .unwrap();

    pg.batch_execute("UPDATE encrypted_objects SET expires_at = expires_at - 3600")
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
        "UPDATE service_state SET clock_floor = (SELECT expires_at FROM encrypted_objects)",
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
        "UPDATE service_state SET clock_floor = (SELECT reservation_expires_at FROM workspaces)",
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
    pg.batch_execute(
        "UPDATE workspaces SET reservation_expires_at = reservation_expires_at + 86400",
    )
    .unwrap();
    store
        .put_v1_unit(&owner, second, None, b.id, &b_bytes)
        .unwrap();
    assert!(
        pg.query_one(
            "SELECT u.expires_at = d.clock_floor + 86400 AND u.expires_at < r.reservation_expires_at
         FROM encrypted_objects u JOIN workspaces r USING (copy_id) CROSS JOIN service_state d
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
fn concurrent_copies_share_the_staging_budget() {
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
    let other = reserve(&mut store, &owner, 2);
    install(&mut store, &owner, other);
    let (reference, bytes) = unit([1; 32], 1, 5);
    let barrier = Barrier::new(2);
    let url = db.url();
    let (other_copy, provisional) = thread::scope(|threads| {
        let other_copy = threads.spawn(|| {
            let mut store = Store::open(url, false).unwrap();
            barrier.wait();
            store.put_v1_unit(&owner, other, None, reference.id, &bytes)
        });
        barrier.wait();
        let provisional = store.put_v1_unit(&owner, scope, None, reference.id, &bytes);
        (other_copy.join().unwrap(), provisional)
    });
    assert!(matches!(
        (other_copy, provisional),
        (Ok(_), Err(Error::Capacity("staged ciphertext")))
            | (Err(Error::Capacity("staged ciphertext")), Ok(_))
    ));
}

#[test]
fn retained_bytes_count_toward_account_capacity() {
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
    let (retained, data) = unit([2; 32], 1, 5);
    store
        .put_v1_unit(&owner, scope, None, retained.id, &data)
        .unwrap();
    connect(db.url())
        .execute("UPDATE encrypted_objects SET retained = TRUE", &[])
        .unwrap();
    let (reference, bytes) = unit([1; 32], 1, 5);
    assert!(matches!(
        store.put_v1_unit(&owner, scope, None, reference.id, &bytes),
        Err(Error::Capacity("account ciphertext"))
    ));
}

#[test]
fn cleanup_timeout_preserves_expired_ciphertext_and_its_charge() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let scope = reserve(&mut store, &owner, 1);
    install(&mut store, &owner, scope);
    let (reference, bytes) = unit([1; 32], 1, 5);
    store
        .put_v1_unit(&owner, scope, None, reference.id, &bytes)
        .unwrap();

    let mut pg = connect(db.url());
    pg.batch_execute("UPDATE encrypted_objects SET expires_at = 1")
        .unwrap();
    let mut blocker = pg.transaction().unwrap();
    blocker
        .query_one("SELECT id FROM service_state FOR UPDATE", &[])
        .unwrap();
    assert!(matches!(
        store.expire_staged_batch(),
        Err(Error::Database(error)) if error.code() == Some(&postgres::error::SqlState::QUERY_CANCELED)
    ));
    blocker.rollback().unwrap();
    let state = |pg: &mut postgres::Client| {
        let row = pg
            .query_one(
                "SELECT unit, ciphertext_bytes FROM encrypted_objects CROSS JOIN service_state",
                &[],
            )
            .unwrap();
        (row.get::<_, Option<Vec<u8>>>(0), row.get::<_, i64>(1))
    };
    let length = bytes.len() as i64;
    assert_eq!(state(&mut pg), (Some(bytes), length));
    assert_eq!(store.expire_staged_batch().unwrap(), 1);
    assert_eq!(state(&mut pg), (None, 0));
}

#[test]
fn concurrent_accounts_cannot_overbook_the_store_or_double_charge_retries() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let attempts = [OWNER, "other@example.test"].map(|email| {
        let session = support::register(&mut store, email);
        let scope = reserve(&mut store, &session, 1);
        install(&mut store, &session, scope);
        (session, scope)
    });
    let (reference, bytes) = unit([1; 32], 1, 5);
    let mut pg = connect(db.url());
    let limit = 8_589_934_592_i64;
    pg.execute(
        "UPDATE service_state SET ciphertext_bytes = $1",
        &[&(limit - bytes.len() as i64)],
    )
    .unwrap();
    let barrier = Barrier::new(2);
    let put = |store: &mut Store, (session, scope): &(Session, Scope)| {
        store.put_v1_unit(session, *scope, None, reference.id, &bytes)
    };
    let mut other = Store::open(db.url(), false).unwrap();
    let results = thread::scope(|threads| {
        let peer = threads.spawn(|| {
            barrier.wait();
            put(&mut other, &attempts[1])
        });
        barrier.wait();
        [put(&mut store, &attempts[0]), peer.join().unwrap()]
    });
    let winner = match results {
        [Ok(_), Err(Error::Capacity("store ciphertext"))] => &attempts[0],
        [Err(Error::Capacity("store ciphertext")), Ok(_)] => &attempts[1],
        results => panic!("expected exactly one upload to fit: {results:?}"),
    };
    assert_eq!(put(&mut store, winner).unwrap(), reference);
    assert_eq!(
        pg.query_one("SELECT ciphertext_bytes FROM service_state", &[])
            .unwrap()
            .get::<_, i64>(0),
        limit
    );
}

#[test]
fn service_capacity_is_released_in_bounded_batches() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let scope = reserve(&mut store, &owner, 1);
    install(&mut store, &owner, scope);
    let mut pg = connect(db.url());
    let charge = |pg: &mut postgres::Client| {
        pg.query_one("SELECT ciphertext_bytes FROM service_state", &[])
            .unwrap()
            .get::<_, i64>(0)
    };
    let base_charge = 8_589_934_592_i64 - 65 * 91;
    pg.execute(
        "UPDATE service_state SET ciphertext_bytes = $1",
        &[&base_charge],
    )
    .unwrap();
    for id in 0..65 {
        let (reference, bytes) = unit([id; 32], 1, 5);
        store
            .put_v1_unit(&owner, scope, None, reference.id, &bytes)
            .unwrap();
    }
    let (overflow, bytes) = unit([65; 32], 1, 5);
    assert!(matches!(
        store.put_v1_unit(&owner, scope, None, overflow.id, &bytes),
        Err(Error::Capacity("store ciphertext"))
    ));
    pg.batch_execute(
        "UPDATE service_state SET clock_floor = (SELECT reservation_expires_at FROM workspaces)",
    )
    .unwrap();
    assert_eq!(store.expire_staged_batch().unwrap(), 64);
    assert_eq!(charge(&mut pg), base_charge + 91);
    assert_eq!(store.expire_staged_batch().unwrap(), 1);
    assert_eq!(charge(&mut pg), base_charge);
    assert_eq!(
        pg.query_one("SELECT count(*) FROM encrypted_objects", &[])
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
        "INSERT INTO encrypted_objects (copy_id, id, byte_length, digest, expires_at, uploader_id)
         SELECT copy_id, decode(lpad(to_hex(i), 64, '0'), 'hex'), 91, decode(repeat('00', 32), 'hex'), 1, creator_id
         FROM workspaces CROSS JOIN generate_series(1, 65535) i WHERE copy_id = $1", &[&copy],
    ).unwrap();
    pg.execute(
        "UPDATE workspaces SET reservation_expires_at = 86400 WHERE copy_id = $1",
        &[&copy],
    )
    .unwrap();
    pg.execute(
        "UPDATE encrypted_objects SET expires_at = 86400 WHERE copy_id = $1 AND unit IS NOT NULL",
        &[&copy],
    )
    .unwrap();
    assert!(matches!(
        store.put_v1_unit(&owner, live, None, reference.id, &bytes),
        Err(Error::Capacity("v1 unit bindings"))
    ));

    pg.batch_execute("UPDATE service_state SET ciphertext_bytes = 0")
        .unwrap();
    assert!(matches!(
        store.expire_staged_batch(),
        Err(Error::CorruptData)
    ));
    let remaining = |pg: &mut postgres::Client| {
        let row = pg
            .query_one(
                "SELECT count(*), count(unit) FROM encrypted_objects WHERE copy_id = $1",
                &[&copy],
            )
            .unwrap();
        (row.get::<_, i64>(0), row.get::<_, i64>(1))
    };
    assert_eq!(remaining(&mut pg), (65_536, 1));
    pg.batch_execute("UPDATE service_state SET ciphertext_bytes = 91")
        .unwrap();
    let count = store.expire_staged_batch().unwrap();
    assert!((2..=64).contains(&count));
    assert_eq!(remaining(&mut pg), (65_536 - count, 0));
    assert_eq!(
        pg.query_one("SELECT ciphertext_bytes FROM service_state", &[])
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
fn publication_frees_a_staging_slot_but_expired_bindings_still_count() {
    use situate_backend::V1PublicationOutcome;
    use situate_sync_protocol::{Head, UnitPosition, seal};
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let scope = reserve(&mut store, &owner, 1);
    let actor = owner.device_id().parse().unwrap();
    let (genesis, envelope) = genesis(scope, actor, 1, None);
    store
        .install_v1_genesis(&owner, scope, &genesis, attach(&envelope))
        .unwrap();
    let mut pg = connect(db.url());
    pg.execute(
        "INSERT INTO encrypted_objects (copy_id, id, byte_length, digest, expires_at, uploader_id)
         SELECT r.copy_id, decode(lpad(to_hex(i), 64, '0'), 'hex'), 91, decode(repeat('00', 32), 'hex'), 1, r.creator_id
         FROM workspaces r CROSS JOIN generate_series(1, 65535) i", &[],
    ).unwrap();
    let revision = [5; 32];
    let manifest = seal(
        &scope,
        NonZeroU64::MIN,
        &[3; 32],
        revision,
        UnitPosition::Manifest,
        b"inventory",
    )
    .unwrap();
    let reference = manifest.reference;
    let bytes = manifest.bytes;
    store
        .put_v1_unit(&owner, scope, None, reference.id, &bytes)
        .unwrap();
    let (overflow, surplus) = unit([0xff; 32], 1, 5);
    assert!(matches!(
        store.put_v1_unit(&owner, scope, None, overflow.id, &surplus),
        Err(Error::Capacity("v1 unit bindings"))
    ));
    store
        .put_v1_unit(&owner, scope, None, reference.id, &bytes)
        .unwrap();
    let entry = EntryBody {
        actor,
        operation: [2; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::MIN,
            previous: genesis.hash(&scope),
            head: Head::new(revision, reference, vec![], None, [1; 20]).unwrap(),
        },
    }
    .sign(
        &scope,
        &Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        store.publish_v1(&owner, scope, &entry).unwrap(),
        V1PublicationOutcome::Committed(entry.hash(&scope))
    );
    assert_eq!(
        store
            .put_v1_unit(&owner, scope, None, overflow.id, &surplus)
            .unwrap(),
        overflow
    );
    let (extra, bytes) = unit([0xfe; 32], 1, 5);
    assert!(matches!(
        store.put_v1_unit(&owner, scope, None, extra.id, &bytes),
        Err(Error::Capacity("v1 unit bindings"))
    ));
}
