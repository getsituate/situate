use std::{fs, path::Path, sync::Barrier, thread};

use rusqlite::Connection;
use situate_sync::{
    Error, Head, Limits, Publication, PublicationOutcome as Outcome, Rejection, StagedUnit, Store,
    UnitInfo,
};
use tempfile::tempdir;

mod support;

const OWNER: &str = "owner@example.test";

fn another_device(store: &mut Store, path: &Path) -> situate_sync::Session {
    // Age the request fixture without waiting for the resend cooldown.
    sqlite(path)
        .execute(
            "UPDATE email_requests SET requested_at = 0 WHERE email = ?1",
            [OWNER],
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

fn sqlite(data_dir: &Path) -> Connection {
    Connection::open(data_dir.join("sync.sqlite3")).unwrap()
}

#[test]
fn accepted_material_and_decisions_survive_reopen() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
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

    let mut store = Store::open(dir.path(), false).unwrap();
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

    let mut store = Store::open(dir.path(), true).unwrap();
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
fn rejects_invalid_or_conflicting_units_and_oversized_publications() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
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
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let other_device = another_device(&mut store, dir.path());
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
    let mut management = Store::open(dir.path(), false).unwrap();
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
        Store::open(dir.path(), false).unwrap().head(&owner, &copy),
        Err(Error::Denied)
    ));
}

#[test]
fn concurrent_publications_record_one_commit_and_one_rejection() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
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
        Store::open(dir.path(), false).unwrap(),
        Store::open(dir.path(), false).unwrap(),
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
    let mut store = Store::open(dir.path(), false).unwrap();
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
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
    let first = support::register(&mut store, OWNER);
    let second = another_device(&mut store, dir.path());
    let copy = store.create_copy(&first, "setup", b"record").unwrap();
    // Seed a grant that would ordinarily come from verified enrollment.
    sqlite(dir.path())
        .execute(
            "INSERT INTO grants SELECT id, account_id, ?1, 0 FROM copies WHERE id = ?2",
            rusqlite::params![second.device_id(), copy],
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
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
    let device = support::register(&mut store, OWNER);
    let copy = store.create_copy(&device, "setup", b"record").unwrap();
    store.stage_unit(&device, &copy, unit("manifest")).unwrap();
    let request = publication("publish", None, &[]);
    let injector = sqlite(dir.path());
    // Fail after receipt and retention writes but before the head moves.
    injector.execute_batch("CREATE TRIGGER stop_publication BEFORE UPDATE OF head ON copies BEGIN SELECT RAISE(FAIL, 'interrupted'); END;").unwrap();
    assert!(matches!(
        store.publish(&device, &copy, request),
        Err(Error::Database(_))
    ));
    injector
        .execute_batch("DROP TRIGGER stop_publication;")
        .unwrap();
    drop(injector);
    drop(store);

    let mut store = Store::open(dir.path(), false).unwrap();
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
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path(), true).unwrap();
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
    let db = sqlite(dir.path());
    db.execute(
        "UPDATE units SET ciphertext = x'646566' WHERE id = 'pack'",
        [],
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

    db.execute(
        "UPDATE units SET ciphertext = x'646566' WHERE id = 'retained'",
        [],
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
    let dir = tempdir().unwrap();
    let limits = Limits {
        account_bytes: 6,
        staging_bytes: 3,
    };
    let mut store = Store::open_with_limits(dir.path(), true, limits).unwrap();
    let device = support::register(&mut store, OWNER);
    let copies = ["left", "right"].map(|id| store.create_copy(&device, id, b"record").unwrap());
    let race = |candidates: [(&str, &str); 2]| {
        let connections = candidates.map(|_| Store::open(dir.path(), false).unwrap());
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
fn initialization_never_replaces_an_unknown_or_incompatible_store() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("data");
    assert!(matches!(
        Store::open(&data, false),
        Err(Error::UninitializedStore)
    ));
    assert!(!data.exists());
    fs::create_dir(&data).unwrap();
    let abandoned = data.join(".tmpAbandoned");
    fs::write(&abandoned, "preserve me").unwrap();
    assert!(matches!(
        Store::open(&data, true),
        Err(Error::NonEmptyDataDirectory)
    ));
    assert!(!data.join("sync.sqlite3").exists());
    assert_eq!(fs::read(&abandoned).unwrap(), b"preserve me");
    fs::remove_file(abandoned).unwrap();
    fs::write(data.join("sync.sqlite3"), "invalid SQLite file").unwrap();
    assert!(Store::open(&data, true).is_err());
    assert_eq!(
        fs::read(data.join("sync.sqlite3")).unwrap(),
        b"invalid SQLite file"
    );
    fs::remove_file(data.join("sync.sqlite3")).unwrap();
    drop(Store::open(&data, true).unwrap());
    let db = sqlite(&data);
    for incompatible_version in [2, 4] {
        db.pragma_update(None, "user_version", incompatible_version)
            .unwrap();
        assert!(matches!(
            Store::open(&data, true),
            Err(Error::IncompatibleStore)
        ));
        assert_eq!(
            db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            incompatible_version
        );
    }
    db.pragma_update(None, "user_version", 3).unwrap();
    db.execute("DROP TABLE revision_units", []).unwrap();
    assert!(matches!(
        Store::open(&data, true),
        Err(Error::IncompatibleStore)
    ));
}

fn v1_fixture(path: &Path) {
    sqlite(path)
        .execute_batch(
            "PRAGMA page_size = 4096;
             PRAGMA application_id = 0x53594e43;
             PRAGMA user_version = 1;
             CREATE TABLE accounts (id TEXT PRIMARY KEY NOT NULL) STRICT;
             CREATE TABLE devices (
                 account_id TEXT NOT NULL REFERENCES accounts(id),
                 id TEXT NOT NULL,
                 PRIMARY KEY (account_id, id)
             ) STRICT;
             INSERT INTO accounts VALUES ('legacy-account');
             INSERT INTO devices VALUES ('legacy-account', 'legacy-device');",
        )
        .unwrap();
}

#[test]
fn refuses_unpublished_v1_without_replacing_it() {
    let dir = tempdir().unwrap();
    v1_fixture(dir.path());
    let path = dir.path().join("sync.sqlite3");
    let before = fs::read(&path).unwrap();
    let guard = fs::File::open(dir.path()).unwrap();
    guard.try_lock().unwrap();
    for initialize in [true, false] {
        assert!(matches!(
            Store::open_for_service(dir.path(), initialize),
            Err(Error::IncompatibleStore)
        ));
        assert!(matches!(
            Store::open(dir.path(), initialize),
            Err(Error::IncompatibleStore)
        ));
        assert!(fs::read(&path).unwrap() == before);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

#[test]
#[ignore = "subprocess fixture for rollback-journal recovery"]
fn interrupted_sqlite_write_fixture() {
    let Some(path) = std::env::var_os("SITUATE_TEST_INTERRUPTED_SQLITE_DIR") else {
        return;
    };
    let db = sqlite(Path::new(&path));
    db.execute_batch(
        "PRAGMA synchronous = EXTRA; PRAGMA cache_size = 2;
        BEGIN IMMEDIATE;
        CREATE TABLE interrupted (value BLOB);
        INSERT INTO interrupted VALUES (zeroblob(131072));",
    )
    .unwrap();
    // Leave SQLite's rollback journal on disk without closing the connection.
    std::process::exit(0);
}

#[test]
fn preflight_recovers_only_a_compatible_hot_journal() {
    let compatible = tempdir().unwrap();
    let mut store = Store::open(compatible.path(), true).unwrap();
    let device = support::register(&mut store, OWNER);
    let copy = store.create_copy(&device, "setup", b"record").unwrap();
    drop(store);
    let foreign = tempdir().unwrap();
    sqlite(foreign.path())
        .execute_batch(
            "CREATE TABLE foreign_contents (value TEXT);
        INSERT INTO foreign_contents VALUES ('untouched');",
        )
        .unwrap();

    let legacy = tempdir().unwrap();
    v1_fixture(legacy.path());
    for (path, is_compatible) in [
        (compatible.path(), true),
        (foreign.path(), false),
        (legacy.path(), false),
    ] {
        let db_path = path.join("sync.sqlite3");
        let journal_path = path.join("sync.sqlite3-journal");
        let clean_db = fs::read(&db_path).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "interrupted_sqlite_write_fixture"])
            .env("SITUATE_TEST_INTERRUPTED_SQLITE_DIR", path)
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "fixture failed: {}",
            String::from_utf8_lossy(&child.stderr)
        );
        let dirty_db = fs::read(&db_path).unwrap();
        assert_ne!(clean_db, dirty_db, "fixture did not spill dirty pages");
        let journal = fs::read(&journal_path).unwrap();
        assert!(journal.starts_with(&[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]));

        let guard = fs::File::open(path).unwrap();
        guard.try_lock().unwrap();
        if is_compatible {
            let mut store = Store::open_for_service(path, false).unwrap();
            assert_eq!(store.recovery_record(&device, &copy).unwrap(), b"record");
            assert!(!journal_path.exists());
        } else {
            assert!(matches!(
                Store::open_for_service(path, true),
                Err(Error::IncompatibleStore)
            ));
            assert!(
                fs::read(&db_path).unwrap() == dirty_db,
                "incompatible database changed"
            );
            assert!(
                fs::read(&journal_path).unwrap() == journal,
                "incompatible journal changed"
            );
        }
    }
}
