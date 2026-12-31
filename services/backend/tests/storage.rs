#![cfg(feature = "postgres-tests")]

use situate_backend::{
    Error, Store, V1AccountScope,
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
fn reservation_receipts_are_scoped_to_the_creator_and_service() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let credential = support::fresh_device();
    let VerifiedCode::CreationRequired(ticket) = support::verify(&mut store, OWNER, &credential)
    else {
        panic!("expected a creation ticket");
    };
    let auth = AccountAuth::new([42; 32]);
    let bearer = auth
        .confirm_creation(&mut store, ticket.expose(), &credential, None)
        .unwrap();
    let creator = store.authenticate(bearer.expose()).unwrap();
    let other_device = another_device(&mut store, db.url());
    let other_account = support::register(&mut store, "other@example.test");
    let scope = v1_scope(&store, db.url(), &creator);
    let creation = [1; 32];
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
        store.check_v1_reservation(&creator, scope, *Uuid::new_v4().as_bytes()),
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
            "SELECT reservation_expires_at, clock_floor FROM workspaces CROSS JOIN service_state",
            &[],
        )
        .unwrap();
    let deadline: i64 = row.get(0);
    assert_eq!(deadline - row.get::<_, i64>(1), 86_400);
    pg.execute(
        "UPDATE service_state SET clock_floor = $1",
        &[&(deadline - 1)],
    )
    .unwrap();
    store.check_v1_reservation(&creator, scope, copy).unwrap();
    assert_eq!(
        store.reserve_v1_copy(&creator, scope, creation).unwrap(),
        copy
    );
    pg.execute("UPDATE service_state SET clock_floor = $1", &[&deadline])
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
    lock.query_one("SELECT id FROM service_state WHERE id = 1 FOR UPDATE", &[])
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
        lock.execute(
            "UPDATE workspaces SET reservation_expires_at = $1",
            &[&expires_at],
        )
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
fn overlap_requires_a_compatible_pair_and_transfers_maintenance_on_exit() {
    let db = TestDatabase::new();
    let join = || Store::open_for_overlap(db.url(), [1; 32]);
    assert!(matches!(join(), Err(Error::UninitializedStore)));
    let exclusive = Store::open_for_service(db.url(), true).unwrap();
    assert!(matches!(join(), Err(Error::StoreLocked)));
    drop(exclusive);
    let mut first = join().unwrap();
    assert!(first.owns_maintenance().unwrap());
    assert!(matches!(
        Store::open_for_service(db.url(), false),
        Err(Error::StoreLocked)
    ));
    assert!(matches!(
        Store::open_for_service(db.url(), true),
        Err(Error::StoreLocked)
    ));
    assert!(matches!(
        Store::open_for_overlap(db.url(), [2; 32]),
        Err(Error::IncompatibleStore)
    ));
    let mut pg = connect(db.url());
    pg.batch_execute("UPDATE admission.contract SET version = 2")
        .unwrap();
    assert!(matches!(join(), Err(Error::IncompatibleStore)));
    pg.batch_execute("UPDATE admission.contract SET version = 1")
        .unwrap();
    pg.batch_execute("UPDATE service_state SET account_bytes = account_bytes + 1")
        .unwrap();
    assert!(matches!(join(), Err(Error::IncompatibleStore)));
    pg.batch_execute("UPDATE service_state SET account_bytes = account_bytes - 1")
        .unwrap();
    let mut second = join().unwrap();
    assert!(!second.owns_maintenance().unwrap());
    assert!(matches!(join(), Err(Error::StoreLocked)));
    drop(first);
    assert!(second.owns_maintenance().unwrap());
    let mut replacement = join().unwrap();
    assert!(!replacement.owns_maintenance().unwrap());
    drop(second);
    drop(replacement);
    pg.batch_execute("ALTER TABLE admission.sources DROP COLUMN attempts")
        .unwrap();
    assert!(matches!(join(), Err(Error::IncompatibleStore)));
    Store::open_for_service(db.url(), false).unwrap();
}

#[test]
fn overlap_shares_source_recipient_and_global_rolling_limits() {
    use situate_backend::RollingBudget;
    let db = TestDatabase::new();
    drop(Store::open(db.url(), true).unwrap());
    let mut first = Store::open_for_overlap(db.url(), [1; 32]).unwrap();
    let mut second = Store::open_for_overlap(db.url(), [1; 32]).unwrap();
    let budget = RollingBudget {
        kind: "staff_requests",
        window: Duration::from_secs(3600),
        total: 2,
        per_source: 1,
        per_recipient: 2,
        cooldown: Duration::from_secs(60),
    };
    let spend = |store: &mut Store, source, recipient| {
        store
            .spend_rolling(
                budget,
                Some(std::net::Ipv4Addr::new(192, 0, 2, source).into()),
                Some([recipient; 32]),
            )
            .unwrap()
    };
    assert_eq!(spend(&mut first, 1, 1), None);
    assert!(matches!(spend(&mut second, 2, 1), Some(1..=60)));
    assert!(spend(&mut second, 1, 2).unwrap() > 60);
    assert_eq!(spend(&mut second, 2, 2), None);
    assert!(spend(&mut first, 3, 3).unwrap() > 60);
    connect(db.url())
        .batch_execute("UPDATE admission.attempts SET expires = now()")
        .unwrap();
    first.expire_admission().unwrap();
    assert_eq!(spend(&mut second, 1, 1), None);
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
                        let store = Store::open_for_overlap(url, [42; 32]);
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
        "UPDATE service_state SET clock_floor = (SELECT max(reservation_expires_at) FROM workspaces)",
        &[],
    )
    .unwrap();
    store.reserve_v1_copy(&creator, account, refused).unwrap();

    pg.execute(
        "INSERT INTO workspaces
         SELECT gen_random_uuid()::text, account_id, id, sha256(int8send(n)), 86400
         FROM devices CROSS JOIN generate_series(1, 8192 - (SELECT count(*) FROM workspaces)) n",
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

#[test]
fn fresh_store_separates_accounts_and_sync_and_rejects_misplaced_tables() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let scope = v1_scope(&store, db.url(), &owner);
    let copy = store.reserve_v1_copy(&owner, scope, [1; 32]).unwrap();
    drop(store);

    let mut pg = connect(db.url());
    let row = pg.query_one(
        "SELECT version, to_regclass('account.sessions') IS NOT NULL,
                to_regclass('sync.encrypted_objects') IS NOT NULL,
                (SELECT array_agg(tablename::text ORDER BY tablename) FROM pg_tables WHERE schemaname = 'public')
                    = ARRAY['retired_identifiers','service_state','store_format']
         FROM public.store_format", &[]).unwrap();
    assert_eq!(row.get::<_, i32>(0), 1);
    assert!(row.get::<_, bool>(1) && row.get::<_, bool>(2) && row.get::<_, bool>(3));
    pg.batch_execute("ALTER TABLE account.sessions SET SCHEMA sync")
        .unwrap();
    assert!(matches!(
        Store::open(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
    assert!(matches!(
        Store::open(db.url(), true),
        Err(Error::NonEmptyDatabase)
    ));
    pg.batch_execute("ALTER TABLE sync.sessions SET SCHEMA account")
        .unwrap();
    Store::open(db.url(), false)
        .unwrap()
        .check_v1_reservation(&owner, scope, copy)
        .unwrap();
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
            "UPDATE store_format SET version = 1;
             ALTER TABLE sync.workspaces DROP COLUMN workspace_name",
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
    let scope = v1_scope(&store, db.url(), &device);
    let copy = store.reserve_v1_copy(&device, scope, [1; 32]).unwrap();
    drop(store);

    let mut interrupted = connect(db.url());
    let pid: i32 = interrupted
        .query_one("SELECT pg_backend_pid()", &[])
        .unwrap()
        .get(0);
    let mut tx = interrupted.transaction().unwrap();
    tx.batch_execute(
        "DELETE FROM sync.workspaces;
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
    store.check_v1_reservation(&device, scope, copy).unwrap();
}
