#![cfg(feature = "postgres-tests")]

use situate_sync::{
    Error, Head, Limits, Publication, PublicationOutcome as Outcome, Rejection, StagedUnit, Store,
    UnitInfo,
};
use std::{sync::Barrier, thread};
#[path = "support/postgres.rs"]
mod fixture;
mod support;

use fixture::{TestDatabase, connect};

const OWNER: &str = "owner@example.test";

fn another_device(store: &mut Store, url: &str) -> situate_sync::Session {
    // Age the request fixture without waiting for the resend cooldown.
    connect(url)
        .execute(
            "UPDATE email_requests SET requested_at = 0 WHERE email = $1",
            &[&OWNER],
        )
        .unwrap();
    let situate_sync::account::VerifiedCode::SignedIn(bearer) =
        support::verify(store, OWNER, &support::fresh_device())
    else {
        panic!("expected sign-in to the existing account");
    };
    store.authenticate(bearer.expose()).unwrap()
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
            "UPDATE store_format SET version = 2;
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
