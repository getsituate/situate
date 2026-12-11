#![cfg(feature = "postgres-tests")]

use situate_backend::{
    Error, Head, Limits, Publication, PublicationOutcome as Outcome, Rejection, StagedUnit, Store,
    UnitInfo, V1AccountScope,
    account::{AccountAuth, VerifiedCode},
};
use std::{
    sync::Barrier,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
#[path = "support/postgres.rs"]
mod fixture;
mod support;

use fixture::{TestDatabase, connect};

const OWNER: &str = "owner@example.test";

fn another_device(store: &mut Store, url: &str) -> situate_backend::Session {
    // Age the request fixture without waiting for the resend cooldown.
    connect(url)
        .execute(
            "UPDATE email_requests SET requested_at = 0 WHERE email = $1",
            &[&OWNER],
        )
        .unwrap();
    let situate_backend::account::VerifiedCode::SignedIn(bearer) =
        support::verify(store, OWNER, &support::fresh_device())
    else {
        panic!("expected sign-in to the existing account");
    };
    store.authenticate(bearer.expose()).unwrap()
}

fn v1_scope(store: &Store, url: &str, session: &situate_backend::Session) -> V1AccountScope {
    let id: String = connect(url)
        .query_one(
            "SELECT account_id FROM devices WHERE id = $1",
            &[&session.device_id()],
        )
        .unwrap()
        .get(0);
    V1AccountScope {
        service: store.v1_service_namespace(),
        account: *Uuid::parse_str(&id).unwrap().as_bytes(),
    }
}

#[test]
fn v1_reservation_receipts_are_scoped_and_do_not_grant_legacy_access() {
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
    let creator = store.authenticate(bearer.expose()).unwrap();
    let other_device = another_device(&mut store, db.url());
    let other_account = support::register(&mut store, "other@example.test");
    let scope = v1_scope(&store, db.url(), &creator);
    let creation = [1; 32];
    let legacy_copy = store
        .create_copy(&creator, std::str::from_utf8(&creation).unwrap(), b"legacy")
        .unwrap();
    assert_eq!(
        store
            .v1_reservation_receipt(&creator, scope, creation)
            .unwrap(),
        None
    );
    let copy = store.reserve_v1_copy(&creator, scope, creation).unwrap();
    let copy_uuid = Uuid::from_bytes(copy);
    assert_eq!(copy_uuid.get_version_num(), 4);
    assert_eq!(copy_uuid.get_variant(), uuid::Variant::RFC4122);
    assert_ne!(copy_uuid.to_string(), legacy_copy);
    drop(store);

    let mut store = Store::open(db.url(), false).unwrap();
    assert_eq!(store.v1_service_namespace(), scope.service);
    assert_eq!(
        store
            .v1_reservation_receipt(&creator, scope, creation)
            .unwrap(),
        Some(copy)
    );
    assert_eq!(
        store.reserve_v1_copy(&creator, scope, creation).unwrap(),
        copy
    );
    store.check_v1_reservation(&creator, scope, copy).unwrap();
    assert!(matches!(
        store.check_v1_reservation(&other_device, scope, copy),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.check_v1_reservation(
            &creator,
            scope,
            *Uuid::parse_str(&legacy_copy).unwrap().as_bytes()
        ),
        Err(Error::Denied)
    ));
    assert_eq!(
        store
            .v1_reservation_receipt(&other_device, scope, creation)
            .unwrap(),
        None
    );
    assert_ne!(
        store
            .reserve_v1_copy(&other_device, scope, creation)
            .unwrap(),
        copy
    );
    for (caller, target) in [
        (&other_account, scope),
        (
            &creator,
            V1AccountScope {
                service: [0; 32],
                ..scope
            },
        ),
    ] {
        assert!(matches!(
            store.v1_reservation_receipt(caller, target, creation),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.reserve_v1_copy(caller, target, creation),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.check_v1_reservation(caller, target, copy),
            Err(Error::Denied)
        ));
    }
    let foreign_scope = v1_scope(&store, db.url(), &other_account);
    assert_eq!(
        store
            .v1_reservation_receipt(&other_account, foreign_scope, creation)
            .unwrap(),
        None
    );
    assert_ne!(
        store
            .reserve_v1_copy(&other_account, foreign_scope, creation)
            .unwrap(),
        copy
    );
    assert!(matches!(
        store.check_transfer_scope(&creator, &copy_uuid.to_string(), "manifest"),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.recovery_record(&creator, &copy_uuid.to_string()),
        Err(Error::Denied)
    ));
    assert!(store.published_copies(&creator).unwrap().is_empty());

    connect(db.url())
        .batch_execute("UPDATE email_requests SET requested_at = 0")
        .unwrap();
    let VerifiedCode::SignedIn(renewed) = support::verify(&mut store, OWNER, &credential) else {
        panic!("expected session renewal");
    };
    let renewed = store.authenticate(renewed.expose()).unwrap();
    assert_eq!(
        store.reserve_v1_copy(&renewed, scope, creation).unwrap(),
        copy
    );
    assert!(matches!(
        store.v1_reservation_receipt(&creator, scope, creation),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.reserve_v1_copy(&creator, scope, creation),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.check_v1_reservation(&creator, scope, copy),
        Err(Error::Denied)
    ));
}

#[test]
fn v1_reservation_deadline_is_absolute_and_retries_preserve_identity() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let creator = support::register(&mut store, OWNER);
    let scope = v1_scope(&store, db.url(), &creator);
    let creation = [3; 32];
    let copy = store.reserve_v1_copy(&creator, scope, creation).unwrap();
    let mut pg = connect(db.url());
    let row = pg
        .query_one(
            "SELECT expires_at, clock_floor FROM v1_reservations CROSS JOIN v1_deployment",
            &[],
        )
        .unwrap();
    let deadline: i64 = row.get(0);
    assert_eq!(deadline - row.get::<_, i64>(1), 86_400);
    pg.execute(
        "UPDATE v1_deployment SET clock_floor = $1",
        &[&(deadline - 1)],
    )
    .unwrap();
    store.check_v1_reservation(&creator, scope, copy).unwrap();
    assert_eq!(
        store.reserve_v1_copy(&creator, scope, creation).unwrap(),
        copy
    );
    pg.execute("UPDATE v1_deployment SET clock_floor = $1", &[&deadline])
        .unwrap();
    drop(store);

    let mut store = Store::open(db.url(), false).unwrap();
    assert!(matches!(
        store.check_v1_reservation(&creator, scope, copy),
        Err(Error::Denied)
    ));
    assert_eq!(
        store
            .v1_reservation_receipt(&creator, scope, creation)
            .unwrap(),
        Some(copy)
    );
    assert_eq!(
        store.reserve_v1_copy(&creator, scope, creation).unwrap(),
        copy
    );
    assert!(matches!(
        store.check_v1_reservation(&creator, scope, copy),
        Err(Error::Denied)
    ));
    let later = store.reserve_v1_copy(&creator, scope, [4; 32]).unwrap();
    assert_ne!(later, copy);
    store.check_v1_reservation(&creator, scope, later).unwrap();
}

#[test]
fn v1_reservation_expires_while_waiting_for_the_deployment_row() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let creator = support::register(&mut store, OWNER);
    let account = v1_scope(&store, db.url(), &creator);
    let copy = store.reserve_v1_copy(&creator, account, [3; 32]).unwrap();

    let mut holder = connect(db.url());
    let holder_pid: i32 = holder
        .query_one("SELECT pg_backend_pid()", &[])
        .unwrap()
        .get(0);
    let mut lock = holder.transaction().unwrap();
    lock.query_one("SELECT id FROM v1_deployment WHERE id = 1 FOR UPDATE", &[])
        .unwrap();
    let mut monitor = connect(db.url());
    let result = thread::scope(|scope| {
        let check = scope.spawn(move || store.check_v1_reservation(&creator, account, copy));
        let limit = Instant::now() + Duration::from_secs(3);
        let expires_at: i64 = loop {
            if let Some(row) = monitor
                .query_opt(
                    "SELECT floor(extract(epoch FROM query_start))::bigint + 1
                 FROM pg_stat_activity WHERE datname = current_database()
                   AND $1 = ANY(pg_blocking_pids(pid))",
                    &[&holder_pid],
                )
                .unwrap()
            {
                break row.get(0);
            }
            assert!(
                Instant::now() < limit,
                "reservation check never waited for the row"
            );
            thread::sleep(Duration::from_millis(10));
        };
        // Put expiry after the blocked statement started and before that statement can finish.
        lock.execute("UPDATE v1_reservations SET expires_at = $1", &[&expires_at])
            .unwrap();
        while !monitor
            .query_one(
                "SELECT floor(extract(epoch FROM clock_timestamp()))::bigint >= $1",
                &[&expires_at],
            )
            .unwrap()
            .get::<_, bool>(0)
        {
            assert!(
                Instant::now() < limit,
                "database clock did not reach expiry"
            );
            thread::sleep(Duration::from_millis(10));
        }
        lock.commit().unwrap();
        check.join().unwrap()
    });
    assert!(matches!(result, Err(Error::Denied)), "got {result:?}");
}

#[test]
fn competing_v1_reservations_share_a_receipt_and_cannot_overbook() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let creator = support::register(&mut store, OWNER);
    let account = v1_scope(&store, db.url(), &creator);
    let race = |operations: [[u8; 32]; 2]| {
        let barrier = Barrier::new(2);
        thread::scope(|scope| {
            operations
                .map(|op| {
                    let (url, barrier, creator) = (db.url(), &barrier, &creator);
                    scope.spawn(move || {
                        let store = Store::open(url, false);
                        barrier.wait();
                        store.unwrap().reserve_v1_copy(creator, account, op)
                    })
                })
                .map(|handle| handle.join().unwrap())
        })
    };
    let [a, b] = race([[0; 32]; 2]);
    assert_eq!(a.unwrap(), b.unwrap());
    for op in 1..127 {
        store.reserve_v1_copy(&creator, account, [op; 32]).unwrap();
    }
    let [a, b] = race([[127; 32], [128; 32]]);
    let refused = match (a, b) {
        (Ok(_), Err(Error::Capacity(_))) => [128; 32],
        (Err(Error::Capacity(_)), Ok(_)) => [127; 32],
        other => panic!("expected one winner at capacity, got {other:?}"),
    };
    assert_eq!(
        store
            .v1_reservation_receipt(&creator, account, refused)
            .unwrap(),
        None
    );
    let mut pg = connect(db.url());
    pg.execute(
        "UPDATE v1_deployment SET clock_floor = (SELECT max(expires_at) FROM v1_reservations)",
        &[],
    )
    .unwrap();
    store.reserve_v1_copy(&creator, account, refused).unwrap();

    pg.execute(
        "INSERT INTO v1_reservations
         SELECT gen_random_uuid()::text, account_id, id, sha256(int8send(n)), 86400
         FROM devices CROSS JOIN generate_series(1, 8192 - (SELECT count(*) FROM v1_reservations)) n",
        &[],
    )
    .unwrap();
    assert!(matches!(
        store.reserve_v1_copy(&creator, account, [129; 32]),
        Err(Error::Capacity(_))
    ));
    let original = store
        .v1_reservation_receipt(&creator, account, [0; 32])
        .unwrap()
        .unwrap();
    assert_eq!(
        store.reserve_v1_copy(&creator, account, [0; 32]).unwrap(),
        original
    );
}

fn unit(id: &str) -> StagedUnit<'_> {
    ciphertext(
        id,
        b"abc",
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    )
}

fn ciphertext<'a>(id: &'a str, bytes: &'a [u8], hash: &str) -> StagedUnit<'a> {
    StagedUnit {
        id,
        info: UnitInfo {
            byte_length: bytes.len(),
            digest: std::array::from_fn(|i| {
                u8::from_str_radix(&hash[i * 2..i * 2 + 2], 16).unwrap()
            }),
        },
        ciphertext: bytes,
    }
}

fn publication<'a>(
    id: &'a str,
    expected_head: Option<&'a str>,
    payloads: &'a [&'a str],
) -> Publication<'a> {
    Publication {
        id,
        expected_head,
        manifest: "manifest",
        payloads,
    }
}

fn committed(outcome: Outcome) -> String {
    let Outcome::Committed { revision } = outcome else {
        panic!("expected a commit, got {outcome:?}")
    };
    revision
}

#[test]
fn accepted_material_and_decisions_survive_reopen() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let device = support::register(&mut store, OWNER);
    let copy = store.create_copy(&device, "setup", b"recovery").unwrap();
    let missing = publication("incomplete", None, &["pack"]);
    let first = publication("first", None, &["pack"]);
    let manifest = unit("manifest");
    store.stage_unit(&device, &copy, manifest).unwrap();
    assert_eq!(
        store.publish(&device, &copy, missing).unwrap(),
        Outcome::Rejected(Rejection::MissingMaterial)
    );
    assert_eq!(store.head(&device, &copy).unwrap(), None);
    assert!(store.published_copies(&device).unwrap().is_empty());
    assert_eq!(store.read_unit(&device, &copy, "manifest").unwrap(), None);
    drop(store);

    let mut store = Store::open(db.url(), false).unwrap();
    assert_eq!(
        store.unit_info(&device, &copy, "manifest").unwrap(),
        Some(manifest.info)
    );
    assert_eq!(store.unit_info(&device, &copy, "pack").unwrap(), None);
    assert_eq!(
        store.create_copy(&device, "setup", b"recovery").unwrap(),
        copy
    );
    assert!(matches!(
        store.create_copy(&device, "setup", b"different record"),
        Err(Error::Conflict)
    ));
    assert_eq!(store.recovery_record(&device, &copy).unwrap(), b"recovery");
    assert_eq!(
        store.publication_status(&device, &copy, "first").unwrap(),
        Outcome::NotRecorded
    );
    store.stage_unit(&device, &copy, manifest).unwrap();
    store.stage_unit(&device, &copy, unit("pack")).unwrap();
    assert_eq!(
        store.publish(&device, &copy, missing).unwrap(),
        Outcome::Rejected(Rejection::MissingMaterial)
    );
    store.publish(&device, &copy, first).unwrap(); // Discard the response.
    let head = store.head(&device, &copy).unwrap().unwrap();
    assert_eq!(head.manifest, "manifest");
    assert_eq!(head.payloads, ["pack"]);
    let first_head = head.revision;
    let second_head = committed(
        store
            .publish(
                &device,
                &copy,
                publication("second", Some(&first_head), &[]),
            )
            .unwrap(),
    );
    drop(store);

    let mut store = Store::open(db.url(), false).unwrap();
    let outcome = Outcome::Committed {
        revision: first_head,
    };
    assert_eq!(
        store.publication_status(&device, &copy, "first").unwrap(),
        outcome
    );
    assert_eq!(store.publish(&device, &copy, first).unwrap(), outcome);
    assert_eq!(
        store
            .publication_status(&device, &copy, "incomplete")
            .unwrap(),
        Outcome::Rejected(Rejection::MissingMaterial)
    );
    assert!(matches!(
        store.publish(&device, &copy, publication("first", None, &[])),
        Err(Error::Conflict)
    ));
    assert_eq!(
        store.head(&device, &copy).unwrap(),
        Some(Head {
            revision: second_head,
            manifest: "manifest".into(),
            payloads: vec![]
        })
    );
    assert_eq!(
        store.read_unit(&device, &copy, "pack").unwrap(),
        Some(b"abc".to_vec())
    );
    assert_eq!(store.published_copies(&device).unwrap(), [copy]);
}

#[test]
fn caller_ids_round_trip_without_text_normalization() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let session = support::register(&mut store, OWNER);
    let copy = store.create_copy(&session, "create\0α", b"record").unwrap();
    assert_eq!(
        store.create_copy(&session, "create\0α", b"record").unwrap(),
        copy
    );
    for id in ["manifest\0α", "payload\0β"] {
        store.stage_unit(&session, &copy, unit(id)).unwrap();
    }
    let request = Publication {
        id: "publish\0α",
        expected_head: None,
        manifest: "manifest\0α",
        payloads: &["payload\0β"],
    };
    let outcome = store.publish(&session, &copy, request).unwrap();
    let revision = committed(outcome.clone());
    assert_eq!(
        store
            .publication_status(&session, &copy, request.id)
            .unwrap(),
        outcome
    );
    assert_eq!(
        store.head(&session, &copy).unwrap(),
        Some(Head {
            revision,
            manifest: "manifest\0α".into(),
            payloads: vec!["payload\0β".into()],
        })
    );
    assert_eq!(
        store.read_unit(&session, &copy, "payload\0β").unwrap(),
        Some(b"abc".to_vec())
    );
}

#[test]
fn rejects_invalid_or_conflicting_units_and_oversized_publications() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let device = support::register(&mut store, OWNER);
    let copy = store.create_copy(&device, "setup", b"recovery").unwrap();
    let good = unit("manifest");
    let bad_length = StagedUnit {
        info: UnitInfo {
            byte_length: 4,
            ..good.info
        },
        ..good
    };
    let bad_hash = StagedUnit {
        ciphertext: b"def",
        ..good
    };
    assert!(matches!(
        store.stage_unit(&device, &copy, bad_length),
        Err(Error::Invalid("ciphertext length"))
    ));
    assert!(matches!(
        store.stage_unit(&device, &copy, bad_hash),
        Err(Error::Invalid("ciphertext digest"))
    ));
    let oversized = vec![0; 8 * 1024 * 1024 + 1];
    let oversized = StagedUnit {
        ciphertext: &oversized,
        info: UnitInfo {
            byte_length: oversized.len(),
            ..good.info
        },
        ..good
    };
    assert!(matches!(
        store.stage_unit(&device, &copy, oversized),
        Err(Error::Invalid("ciphertext length"))
    ));
    assert_eq!(store.unit_info(&device, &copy, "manifest").unwrap(), None);
    store.stage_unit(&device, &copy, good).unwrap();
    let conflicting = ciphertext(
        "manifest",
        b"def",
        "cb8379ac2098aa165029e3938a51da0bcecfc008fd6795f401178647f96c5b34",
    );
    assert!(matches!(
        store.stage_unit(&device, &copy, conflicting),
        Err(Error::Conflict)
    ));
    assert_eq!(
        store.unit_info(&device, &copy, "manifest").unwrap(),
        Some(good.info)
    );
    assert!(matches!(
        store.publish(&device, &copy, publication("too-many", None, &["p"; 257])),
        Err(Error::Invalid("publication payload count"))
    ));
    assert_eq!(store.head(&device, &copy).unwrap(), None);
}

#[test]
fn copy_grant_does_not_follow_accounts_devices_or_other_copies() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let other_device = another_device(&mut store, db.url());
    let foreign = support::register(&mut store, "foreign@example.test");
    let copy = store
        .create_copy(&owner, "setup", b"encrypted record")
        .unwrap();
    let another_copy = store
        .create_copy(&other_device, "setup", b"other record")
        .unwrap();
    assert_ne!(copy, another_copy);
    assert_eq!(
        store.recovery_record(&other_device, &copy).unwrap(),
        b"encrypted record"
    );
    assert!(matches!(
        store.recovery_record(&foreign, &copy),
        Err(Error::Denied)
    ));
    for unauthorized in [&other_device, &foreign] {
        assert!(matches!(
            store.head(unauthorized, &copy),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.unit_info(unauthorized, &copy, "manifest"),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.read_unit(unauthorized, &copy, "manifest"),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.stage_unit(unauthorized, &copy, unit("manifest")),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.publish(unauthorized, &copy, publication("publish", None, &[])),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.publication_status(unauthorized, &copy, "publish"),
            Err(Error::Denied)
        ));
    }
    assert!(matches!(
        store.head(&owner, &another_copy),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.revoke_grant(&foreign, &copy, owner.device_id()),
        Err(Error::Denied)
    ));
    store.stage_unit(&owner, &copy, unit("manifest")).unwrap();
    let mut management = Store::open(db.url(), false).unwrap();
    management
        .revoke_grant(&other_device, &copy, owner.device_id())
        .unwrap();
    drop(management);
    assert_eq!(
        store
            .create_copy(&owner, "setup", b"encrypted record")
            .unwrap(),
        copy
    );
    assert!(matches!(
        store.stage_unit(&owner, &copy, unit("manifest")),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.read_unit(&owner, &copy, "manifest"),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.publish(&owner, &copy, publication("publish", None, &[])),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.publication_status(&owner, &copy, "publish"),
        Err(Error::Denied)
    ));
    assert!(store.published_copies(&owner).unwrap().is_empty());
    drop(store);
    assert!(matches!(
        Store::open(db.url(), false).unwrap().head(&owner, &copy),
        Err(Error::Denied)
    ));
}

#[test]
fn concurrent_publications_record_one_commit_and_one_rejection() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let device = support::register(&mut store, OWNER);
    let copy = store.create_copy(&device, "setup", b"record").unwrap();
    let another_copy = store.create_copy(&device, "another", b"record").unwrap();
    store.stage_unit(&device, &copy, unit("manifest")).unwrap();
    // Material from one copy cannot satisfy a publication on another.
    assert_eq!(
        store
            .publish(&device, &another_copy, publication("left", None, &[]))
            .unwrap(),
        Outcome::Rejected(Rejection::MissingMaterial)
    );
    let connections = [
        Store::open(db.url(), false).unwrap(),
        Store::open(db.url(), false).unwrap(),
    ];
    let barrier = Barrier::new(2);
    let outcomes = thread::scope(|scope| {
        let handles = ["left", "right"]
            .into_iter()
            .zip(connections)
            .map(|(id, mut db)| {
                let (barrier, copy, device) = (&barrier, &copy, &device);
                scope.spawn(move || {
                    barrier.wait();
                    db.publish(device, copy, publication(id, None, &[]))
                        .unwrap()
                })
            })
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });
    let revision = store.head(&device, &copy).unwrap().unwrap().revision;
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| **outcome
                == Outcome::Committed {
                    revision: revision.clone()
                })
            .count(),
        1
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| **outcome == Outcome::Rejected(Rejection::StaleHead))
            .count(),
        1
    );
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    for (id, outcome) in ["left", "right"].into_iter().zip(outcomes) {
        assert_eq!(
            store.publication_status(&device, &copy, id).unwrap(),
            outcome
        );
        assert_eq!(
            store
                .publish(&device, &copy, publication(id, None, &[]))
                .unwrap(),
            outcome
        );
    }
}

#[test]
fn two_authorized_devices_have_separate_publication_ids() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let first = support::register(&mut store, OWNER);
    let second = another_device(&mut store, db.url());
    let copy = store.create_copy(&first, "setup", b"record").unwrap();
    // Seed a grant that would ordinarily come from verified enrollment.
    connect(db.url())
        .execute(
            "INSERT INTO grants SELECT id, account_id, $1, FALSE FROM copies WHERE id = $2",
            &[&second.device_id(), &copy],
        )
        .unwrap();
    store.stage_unit(&first, &copy, unit("manifest")).unwrap();
    let request = publication("shared-id", None, &[]);
    let outcome = store.publish(&first, &copy, request).unwrap();
    assert!(matches!(outcome, Outcome::Committed { .. }));
    assert_eq!(
        store
            .publication_status(&second, &copy, request.id)
            .unwrap(),
        Outcome::NotRecorded
    );
    assert_eq!(
        store.publish(&second, &copy, request).unwrap(),
        Outcome::Rejected(Rejection::StaleHead)
    );
    assert_eq!(
        store.publication_status(&first, &copy, request.id).unwrap(),
        outcome
    );
}

#[test]
fn interrupted_publication_rolls_back_receipt_references_and_retention() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let device = support::register(&mut store, OWNER);
    let copy = store.create_copy(&device, "setup", b"record").unwrap();
    store.stage_unit(&device, &copy, unit("manifest")).unwrap();
    let request = publication("publish", None, &[]);
    let mut injector = connect(db.url());
    // Fail after receipt and retention writes but before the head moves.
    injector
        .batch_execute(
            "CREATE FUNCTION stop_publication() RETURNS trigger LANGUAGE plpgsql
             AS $$ BEGIN RAISE EXCEPTION 'interrupted'; END; $$;
         CREATE TRIGGER stop_publication BEFORE UPDATE OF head ON copies
             FOR EACH ROW EXECUTE FUNCTION stop_publication();",
        )
        .unwrap();
    assert!(matches!(
        store.publish(&device, &copy, request),
        Err(Error::Database(_))
    ));
    injector
        .batch_execute("DROP TRIGGER stop_publication ON copies; DROP FUNCTION stop_publication();")
        .unwrap();
    drop(injector);
    drop(store);

    let mut store = Store::open(db.url(), false).unwrap();
    assert_eq!(store.head(&device, &copy).unwrap(), None);
    assert_eq!(
        store.publication_status(&device, &copy, "publish").unwrap(),
        Outcome::NotRecorded
    );
    assert_eq!(store.read_unit(&device, &copy, "manifest").unwrap(), None);
    assert_eq!(
        store.unit_info(&device, &copy, "manifest").unwrap(),
        Some(unit("manifest").info)
    );
    let revision = committed(store.publish(&device, &copy, request).unwrap());
    assert_eq!(
        store.head(&device, &copy).unwrap().unwrap().revision,
        revision
    );
}

#[test]
fn publication_verifies_staged_bytes_but_does_not_rescan_retained_history() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let device = support::register(&mut store, OWNER);
    let copy = store.create_copy(&device, "setup", b"record").unwrap();
    store.stage_unit(&device, &copy, unit("retained")).unwrap();
    let original = committed(
        store
            .publish(
                &device,
                &copy,
                Publication {
                    manifest: "retained",
                    ..publication("initial", None, &[])
                },
            )
            .unwrap(),
    );
    store.stage_unit(&device, &copy, unit("manifest")).unwrap();
    store.stage_unit(&device, &copy, unit("pack")).unwrap();
    let mut connection = connect(db.url());
    connection
        .execute(
            "UPDATE units SET ciphertext = decode('646566', 'hex') WHERE id = 'pack'::bytea",
            &[],
        )
        .unwrap();
    let request = publication("damaged", Some(&original), &["pack"]);
    assert!(matches!(
        store.publish(&device, &copy, request),
        Err(Error::CorruptData)
    ));
    assert_eq!(
        store
            .publication_status(&device, &copy, request.id)
            .unwrap(),
        Outcome::NotRecorded
    );
    assert_eq!(
        store.head(&device, &copy).unwrap().unwrap().revision,
        original
    );
    assert_eq!(store.read_unit(&device, &copy, "manifest").unwrap(), None);

    connection
        .execute(
            "UPDATE units SET ciphertext = decode('646566', 'hex') WHERE id = 'retained'::bytea",
            &[],
        )
        .unwrap();
    let revision = committed(
        store
            .publish(
                &device,
                &copy,
                publication("replacement", Some(&original), &["retained"]),
            )
            .unwrap(),
    );
    assert_eq!(
        store.head(&device, &copy).unwrap().unwrap().revision,
        revision
    );
    assert!(matches!(
        store.read_unit(&device, &copy, "retained"),
        Err(Error::CorruptData)
    ));
}

#[test]
fn concurrent_staging_shares_account_limits_and_publication_frees_staging_budget() {
    let db = TestDatabase::new();
    let limits = Limits {
        account_bytes: 6,
        staging_bytes: 3,
    };
    let mut store = Store::open_with_limits(db.url(), true, limits).unwrap();
    let device = support::register(&mut store, OWNER);
    let copies = ["left", "right"].map(|id| store.create_copy(&device, id, b"record").unwrap());
    let race = |candidates: [(&str, &str); 2]| {
        let connections = candidates.map(|_| Store::open(db.url(), false).unwrap());
        let barrier = Barrier::new(2);
        thread::scope(|scope| {
            let handles = candidates
                .into_iter()
                .zip(connections)
                .map(|((copy, id), mut db)| {
                    let (barrier, device) = (&barrier, &device);
                    scope.spawn(move || {
                        barrier.wait();
                        db.stage_unit(device, copy, unit(id))
                    })
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect::<Vec<_>>()
        })
    };
    let results = race([(&copies[0], "manifest"), (&copies[1], "manifest")]);
    let (winner, other) = match &results[..] {
        [Ok(()), Err(Error::Capacity("staged ciphertext"))] => (&copies[0], &copies[1]),
        [Err(Error::Capacity("staged ciphertext")), Ok(())] => (&copies[1], &copies[0]),
        _ => panic!("expected one successful upload, got {results:?}"),
    };
    let head = committed(
        store
            .publish(&device, winner, publication("publish", None, &[]))
            .unwrap(),
    );
    let results = race([(winner, "extra"), (other, "manifest")]);
    assert!(
        matches!(
            &results[..],
            [Ok(()), Err(Error::Capacity("account ciphertext"))]
                | [Err(Error::Capacity("account ciphertext")), Ok(())]
        ),
        "expected only one upload to fit beside the committed unit, got {results:?}"
    );
    store.stage_unit(&device, winner, unit("manifest")).unwrap();
    assert_eq!(store.head(&device, winner).unwrap().unwrap().revision, head);
}

#[test]
fn expiry_only_releases_unpublished_bytes_that_were_not_accepted_again() {
    let db = TestDatabase::new();
    let mut store = Store::open_with_limits(
        db.url(),
        true,
        Limits {
            account_bytes: 12,
            staging_bytes: 12,
        },
    )
    .unwrap();
    let device = support::register(&mut store, OWNER);
    let copy = store.create_copy(&device, "setup", b"record").unwrap();
    for id in ["manifest", "read", "replayed", "conflict"] {
        store.stage_unit(&device, &copy, unit(id)).unwrap();
    }
    let published = publication("published", None, &[]);
    let outcome = store.publish(&device, &copy, published).unwrap();
    let revision = committed(outcome.clone());
    let mut pg = connect(db.url());
    pg.batch_execute(
        "UPDATE units SET expires_at = clock_timestamp() - interval '1 second' WHERE NOT retained",
    )
    .unwrap();
    assert!(store.unit_info(&device, &copy, "read").unwrap().is_some());
    store.stage_unit(&device, &copy, unit("replayed")).unwrap();
    store.stage_unit(&device, &copy, unit("manifest")).unwrap();
    let conflict = ciphertext(
        "conflict",
        b"def",
        "cb8379ac2098aa165029e3938a51da0bcecfc008fd6795f401178647f96c5b34",
    );
    assert!(matches!(
        store.stage_unit(&device, &copy, conflict),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        store.stage_unit(&device, &copy, unit("extra")),
        Err(Error::Capacity("account ciphertext"))
    ));
    assert!(
        pg.query_one(
            "SELECT expires_at BETWEEN clock_timestamp() + interval '167 hours 59 minutes'
                               AND clock_timestamp() + interval '168 hours'
         FROM units WHERE id = 'replayed'::bytea",
            &[]
        )
        .unwrap()
        .get::<_, bool>(0)
    );
    assert_eq!(store.expire_staged_batch().unwrap(), 2);
    assert_eq!(
        pg.query_one("SELECT ciphertext_bytes FROM limits", &[])
            .unwrap()
            .get::<_, i64>(0),
        6
    );
    for id in ["read", "conflict"] {
        assert_eq!(store.unit_info(&device, &copy, id).unwrap(), None);
    }
    assert!(
        store
            .unit_info(&device, &copy, "replayed")
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .read_unit(&device, &copy, "manifest")
            .unwrap()
            .unwrap(),
        b"abc"
    );
    assert_eq!(store.publish(&device, &copy, published).unwrap(), outcome);

    let rejected = publication("after-expiry", Some(&revision), &["read"]);
    assert_eq!(
        store.publish(&device, &copy, rejected).unwrap(),
        Outcome::Rejected(Rejection::MissingMaterial)
    );
    store.stage_unit(&device, &copy, unit("read")).unwrap();
    assert_eq!(
        store.publish(&device, &copy, rejected).unwrap(),
        Outcome::Rejected(Rejection::MissingMaterial)
    );
    let new = publication("new-attempt", Some(&revision), &["read"]);
    assert!(matches!(
        store.publish(&device, &copy, new).unwrap(),
        Outcome::Committed { .. }
    ));
}

#[test]
fn cleanup_and_publication_agree_on_whether_expired_material_was_retained() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let device = support::register(&mut store, OWNER);
    let copy = store.create_copy(&device, "setup", b"record").unwrap();
    store.stage_unit(&device, &copy, unit("manifest")).unwrap();
    connect(db.url())
        .batch_execute("UPDATE units SET expires_at = clock_timestamp() - interval '1 second'")
        .unwrap();
    let mut cleaner = Store::open(db.url(), false).unwrap();
    let ready = Barrier::new(2);
    let request = publication("race", None, &[]);
    let (outcome, removed) = thread::scope(|scope| {
        let worker = scope.spawn(|| {
            ready.wait();
            cleaner.expire_staged_batch().unwrap()
        });
        ready.wait();
        (
            store.publish(&device, &copy, request).unwrap(),
            worker.join().unwrap(),
        )
    });
    match &outcome {
        Outcome::Committed { .. } => {
            assert_eq!(removed, 0);
            assert_eq!(
                store
                    .read_unit(&device, &copy, "manifest")
                    .unwrap()
                    .unwrap(),
                b"abc"
            );
        }
        Outcome::Rejected(Rejection::MissingMaterial) => {
            assert_eq!(removed, 1);
            assert_eq!(store.unit_info(&device, &copy, "manifest").unwrap(), None);
        }
        _ => panic!("unexpected publication outcome: {outcome:?}"),
    }
    assert_eq!(store.publish(&device, &copy, request).unwrap(), outcome);
}

#[test]
fn cleanup_is_bounded_and_rolls_back_if_it_cannot_release_the_charge() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let session = support::register(&mut store, OWNER);
    let copy = store.create_copy(&session, "setup", b"record").unwrap();
    let mut pg = connect(db.url());
    pg.execute(
        "INSERT INTO units SELECT $1, convert_to(i::text, 'UTF8'), 3, sha256('abc'::bytea),
              'abc', FALSE, statement_timestamp() - make_interval(secs => i)
         FROM generate_series(1, 65) i",
        &[&copy],
    )
    .unwrap();
    assert!(matches!(
        store.expire_staged_batch(),
        Err(Error::CorruptData)
    ));
    assert_eq!(
        pg.query_one("SELECT count(*) FROM units", &[])
            .unwrap()
            .get::<_, i64>(0),
        65
    );
    pg.batch_execute("UPDATE limits SET ciphertext_bytes = 195")
        .unwrap();
    assert_eq!(store.expire_staged_batch().unwrap(), 64);
    assert!(store.unit_info(&session, &copy, "1").unwrap().is_some());
    assert_eq!(
        pg.query_one("SELECT ciphertext_bytes FROM limits", &[])
            .unwrap()
            .get::<_, i64>(0),
        3
    );
    assert_eq!(store.expire_staged_batch().unwrap(), 1);
    assert_eq!(store.expire_staged_batch().unwrap(), 0);
    assert_eq!(
        pg.query_one("SELECT ciphertext_bytes FROM limits", &[])
            .unwrap()
            .get::<_, i64>(0),
        0
    );
}

#[test]
fn cleanup_statement_timeout_rolls_back_deletion_before_releasing_quota() {
    use postgres::error::SqlState;

    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let session = support::register(&mut store, OWNER);
    let copy = store.create_copy(&session, "setup", b"record").unwrap();
    store.stage_unit(&session, &copy, unit("expired")).unwrap();
    let mut pg = connect(db.url());
    pg.batch_execute("UPDATE units SET expires_at = clock_timestamp() - interval '1 second'")
        .unwrap();

    let mut blocker = pg.transaction().unwrap();
    blocker
        .query_one(
            "SELECT ciphertext_bytes FROM limits WHERE id = 1 FOR UPDATE",
            &[],
        )
        .unwrap();
    assert!(
        matches!(store.expire_staged_batch(), Err(Error::Database(error))
        if error.code() == Some(&SqlState::QUERY_CANCELED))
    );
    blocker.rollback().unwrap();
    assert!(
        store
            .unit_info(&session, &copy, "expired")
            .unwrap()
            .is_some()
    );
    assert_eq!(
        pg.query_one("SELECT ciphertext_bytes FROM limits", &[])
            .unwrap()
            .get::<_, i64>(0),
        3
    );
    assert_eq!(store.expire_staged_batch().unwrap(), 1);
    assert_eq!(
        pg.query_one("SELECT ciphertext_bytes FROM limits", &[])
            .unwrap()
            .get::<_, i64>(0),
        0
    );
}

#[test]
fn initialization_never_replaces_an_unknown_or_incompatible_store() {
    let foreign = TestDatabase::new();
    assert!(matches!(
        Store::open(foreign.url(), false),
        Err(Error::UninitializedStore)
    ));
    let mut connection = connect(foreign.url());
    connection
        .batch_execute(
            "CREATE SCHEMA other;
         CREATE TABLE other.foreign_contents (value TEXT);
         INSERT INTO other.foreign_contents VALUES ('untouched');",
        )
        .unwrap();
    assert!(matches!(
        Store::open(foreign.url(), true),
        Err(Error::NonEmptyDatabase)
    ));
    assert!(matches!(
        Store::open(foreign.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert_eq!(
        connection
            .query_one("SELECT value FROM other.foreign_contents", &[])
            .unwrap()
            .get::<_, String>(0),
        "untouched"
    );

    let initialized = TestDatabase::new();
    drop(Store::open(initialized.url(), true).unwrap());
    assert!(matches!(
        Store::open(initialized.url(), true),
        Err(Error::NonEmptyDatabase)
    ));
    let mut connection = connect(initialized.url());
    connection
        .execute("UPDATE store_format SET version = 42", &[])
        .unwrap();
    assert!(matches!(
        Store::open(initialized.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert_eq!(
        connection
            .query_one("SELECT version FROM store_format", &[])
            .unwrap()
            .get::<_, i32>(0),
        42
    );
    connection
        .batch_execute(
            "UPDATE store_format SET version = 3;
         ALTER TABLE grants DROP CONSTRAINT grants_copy_id_account_id_fkey",
        )
        .unwrap();
    assert!(matches!(
        Store::open(initialized.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(matches!(
        Store::open(initialized.url(), true),
        Err(Error::NonEmptyDatabase)
    ));
}

#[test]
fn concurrent_initialization_creates_exactly_one_schema() {
    let db = TestDatabase::new();
    let url = db.url();
    let barrier = Barrier::new(2);
    let [first, second] = thread::scope(|scope| {
        [(), ()]
            .map(|()| {
                scope.spawn(|| {
                    barrier.wait();
                    Store::open(url, true).map(drop)
                })
            })
            .map(|thread| thread.join().unwrap())
    });
    assert!(matches!(
        (first, second),
        (Ok(()), Err(Error::NonEmptyDatabase)) | (Err(Error::NonEmptyDatabase), Ok(()))
    ));
    let mut store = Store::open(db.url(), false).unwrap();
    support::register(&mut store, OWNER);
}

#[test]
fn startup_sees_the_last_commit_after_a_database_connection_is_interrupted() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let device = support::register(&mut store, OWNER);
    let copy = store.create_copy(&device, "setup", b"record").unwrap();
    drop(store);

    let mut interrupted = connect(db.url());
    let pid: i32 = interrupted
        .query_one("SELECT pg_backend_pid()", &[])
        .unwrap()
        .get(0);
    let mut tx = interrupted.transaction().unwrap();
    tx.batch_execute(
        "UPDATE copies SET recovery_record = 'uncommitted';
         CREATE TABLE uncommitted (value TEXT);",
    )
    .unwrap();
    assert!(
        connect(db.url())
            .query_one("SELECT pg_terminate_backend($1, 5000)", &[&pid])
            .unwrap()
            .get::<_, bool>(0)
    );
    drop(tx);
    let mut store = Store::open_for_service(db.url(), false).unwrap();
    assert_eq!(store.recovery_record(&device, &copy).unwrap(), b"record");
}

#[test]
fn store_ciphertext_limit_does_not_charge_replay_or_overflow_on_concurrent_uploads() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let left = support::register(&mut store, OWNER);
    let right = support::register(&mut store, "other@example.test");
    let left_copy = store.create_copy(&left, "setup", b"record").unwrap();
    let right_copy = store.create_copy(&right, "setup", b"record").unwrap();
    // Simulate preexisting usage without loading gigabytes of ciphertext.
    connect(db.url())
        .execute("UPDATE limits SET ciphertext_bytes = 8589934589", &[])
        .unwrap();
    let barrier = Barrier::new(2);
    let [first, second] = thread::scope(|scope| {
        [(&left, &left_copy), (&right, &right_copy)]
            .map(|(session, copy)| {
                let mut store = Store::open(db.url(), false).unwrap();
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    store.stage_unit(session, copy, unit("manifest"))
                })
            })
            .map(|thread| thread.join().unwrap())
    });
    let (winner, copy) = match (first, second) {
        (Ok(()), Err(Error::Capacity("store ciphertext"))) => (&left, &left_copy),
        (Err(Error::Capacity("store ciphertext")), Ok(())) => (&right, &right_copy),
        results => panic!("expected exactly one upload to fit: {results:?}"),
    };
    store.stage_unit(winner, copy, unit("manifest")).unwrap();
    assert_eq!(
        connect(db.url())
            .query_one("SELECT ciphertext_bytes FROM limits", &[])
            .unwrap()
            .get::<_, i64>(0),
        8 * 1024 * 1024 * 1024
    );
}
