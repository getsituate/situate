use super::*;
use crate::{
    Limits,
    postgres_fixture::{TestDatabase, connect},
};
use serde_json::{json, to_value};

fn reader(database: &TestDatabase) -> Store {
    Store::open_with_limits(
        database.url(),
        true,
        Limits {
            account_bytes: 4096,
            staging_bytes: 2048,
        },
    )
    .unwrap()
    .open_record_reader(database.url())
    .unwrap()
}

#[test]
fn reader_rejects_writes_and_limits_statements_locally() {
    let database = TestDatabase::new();
    let mut store = reader(&database);
    let mut tx = store.admin_read().unwrap();
    assert_eq!(
        tx.query_one("SHOW statement_timeout", &[])
            .unwrap()
            .get::<_, String>(0),
        "2s"
    );
    let error = tx.execute("DELETE FROM accounts", &[]).unwrap_err();
    assert_eq!(
        error.code(),
        Some(&postgres::error::SqlState::READ_ONLY_SQL_TRANSACTION)
    );
    drop(tx);
    assert_ne!(
        store
            .db
            .get_mut()
            .query_one("SHOW statement_timeout", &[])
            .unwrap()
            .get::<_, String>(0),
        "2s"
    );
}

#[test]
fn reports_keep_precise_position_after_expiry_and_project_nested_fields() {
    let database = TestDatabase::new();
    let mut store = reader(&database);
    let mut db = connect(database.url());
    let event = json!({"occurredAt":23,"event":"runtime.failed","level":"error","category":"app","scriptLine":4,"errorType":"failure"});
    let expected = json!({"appVersion":"1.0","platform":"macos","platformVersion":"26","architecture":"arm64",
        "events":[event],"incidents":[{"occurredAt":23,"source":"script","code":"unknown","count":1,"appVersion":"1.0","events":[event]}]});
    let mut stored = expected.clone();
    stored["email"] = json!("private@example.test");
    stored["events"][0]["credentials"] = json!({"unknown":1});
    stored["incidents"][0]["name"] = json!("private");
    stored["incidents"][0]["events"][0]["key"] = json!("private");
    db.execute("INSERT INTO diagnostics.reports (id, received_at, description, details)
                SELECT ('00000000-0000-4000-8000-' || lpad(n::text,12,'0'))::uuid,
                       date_trunc('milliseconds', now()) - interval '1 day' +
                       CASE WHEN n = 27 THEN interval '1 microsecond' ELSE interval '2 microseconds' END,
                       '', $1::text::jsonb FROM generate_series(1,27) n", &[&stored.to_string()]).unwrap();
    let id = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
    let received_at: i64 = db.query_one("SELECT floor(extract(epoch FROM received_at)*1000)::bigint FROM diagnostics.reports LIMIT 1", &[]).unwrap().get(0);
    let page = store.admin_reports(ReportAccess::Browser, None).unwrap();
    assert_eq!(page.items.len(), 25);
    for (item, n) in page.items.iter().zip((2..=26).rev()) {
        assert_eq!(
            to_value(item).unwrap(),
            json!({"id":id(n),"receivedAt":received_at,"appVersion":"1.0","platform":"macos"})
        );
    }
    assert_eq!(
        to_value(store.admin_report(ReportAccess::Browser, &id(2)).unwrap()).unwrap(),
        json!({"id":id(2),"receivedAt":received_at,"description":"","details":expected})
    );
    db.execute("UPDATE diagnostics.reports SET received_at = now() - interval '31 days' WHERE id = $1::text::uuid", &[&id(2)]).unwrap();
    assert!(matches!(
        store.admin_report(ReportAccess::Browser, &id(2)),
        Err(Error::NotFound)
    ));
    let next = store
        .admin_reports(ReportAccess::Browser, Some(&page.next.unwrap()))
        .unwrap();
    assert_eq!(
        next.items
            .iter()
            .map(|item| item.id.clone())
            .collect::<Vec<_>>(),
        [id(1), id(27)]
    );
    assert!(next.next.is_none());
    db.execute(
        "UPDATE diagnostics.reports SET details = jsonb_set(details, '{events,0,action}', '{\"private\":42}') WHERE id = $1::text::uuid",
        &[&id(1)],
    ).unwrap();
    assert!(matches!(
        store.admin_report(ReportAccess::Browser, &id(1)),
        Err(Error::CorruptData)
    ));
    assert!(matches!(
        store.admin_report(ReportAccess::Browser, "bad"),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        store.admin_reports(ReportAccess::Browser, Some("bad")),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn account_list_masks_addresses_and_continues_after_deleted_account() {
    let database = TestDatabase::new();
    let mut store = reader(&database);
    let mut db = connect(database.url());
    db.batch_execute(
        "INSERT INTO accounts SELECT '00000000-0000-4000-8000-' || lpad(n::text,12,'0'),
                     'person' || n || '@example.test' FROM generate_series(1,26) n",
    )
    .unwrap();
    let page = store.admin_accounts(None).unwrap();
    assert_eq!(page.items.len(), 25);
    assert_eq!(
        to_value(&page.items[0]).unwrap(),
        json!({"id":"00000000-0000-4000-8000-000000000001","maskedEmail":"p***@example.test"})
    );
    db.execute(
        "DELETE FROM accounts WHERE email = 'person25@example.test'",
        &[],
    )
    .unwrap();
    let last = store.admin_accounts(Some(&page.next.unwrap())).unwrap();
    assert_eq!(
        to_value(last).unwrap(),
        json!({"items":[{"id":"00000000-0000-4000-8000-000000000026","maskedEmail":"p***@example.test"}],"next":null})
    );
    assert!(matches!(
        store.admin_accounts(Some("")),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        store.admin_account("person"),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        store.admin_account("person25@example.test"),
        Err(Error::NotFound)
    ));
}

#[test]
fn report_tokens_survive_reopening_but_never_cross_staff_identities() {
    use sha2::{Digest as _, Sha256};

    let database = TestDatabase::new();
    let mut store = Store::open(database.url(), true).unwrap();
    let mut db = connect(database.url());
    db.batch_execute("DROP SCHEMA support CASCADE").unwrap();
    let before = snapshot(&mut db);
    drop(store);
    assert!(matches!(
        Store::open_for_overlap(database.url(), [1; 32]),
        Err(Error::IncompatibleStore)
    ));
    assert!(
        db.query_one("SELECT to_regnamespace('support') IS NULL", &[])
            .unwrap()
            .get::<_, bool>(0)
    );
    store = Store::open_for_service(database.url(), false).unwrap();
    let owner = TokenOwner::for_staff(&[1; 32], "first@example.test");
    let other = TokenOwner::for_staff(&[1; 32], "second@example.test");
    let created = to_value(
        store
            .report_tokens(owner, TokenAction::CreateToken {})
            .unwrap(),
    )
    .unwrap();
    let token = &created["tokens"][0];
    assert_eq!(
        token["expiresAt"].as_u64().unwrap() - token["createdAt"].as_u64().unwrap(),
        30 * 86400000
    );
    let id = token["id"].as_str().unwrap().to_owned();
    assert_eq!(created["created"]["id"], id);
    let secret = created["created"]["secret"].as_str().unwrap();
    let digest = Sha256::digest(secret.as_bytes()).into();
    let access = ReportAccess::Bearer { owner, digest };
    drop(store);
    let mut store = Store::open_for_service(database.url(), false).unwrap();
    store.retain_report_tokens(Some(owner)).unwrap();
    let mut reader = store.open_record_reader(database.url()).unwrap();
    assert!(reader.admin_reports(access, None).is_ok());
    assert!(matches!(
        reader.admin_reports(
            ReportAccess::Bearer {
                owner: other,
                digest
            },
            None
        ),
        Err(Error::Denied)
    ));
    assert!(matches!(
        reader.admin_reports(
            ReportAccess::Bearer {
                owner,
                digest: [0; 32]
            },
            None
        ),
        Err(Error::Denied)
    ));
    for action in [
        TokenAction::ListTokens {},
        TokenAction::RevokeToken { id: id.clone() },
    ] {
        assert_eq!(
            to_value(store.report_tokens(other, action).unwrap()).unwrap(),
            json!({"tokens":[]})
        );
    }
    assert_eq!(
        to_value(
            store
                .report_tokens(owner, TokenAction::ListTokens {})
                .unwrap()
        )
        .unwrap(),
        json!({"tokens":[token]})
    );
    store
        .report_tokens(owner, TokenAction::RevokeToken { id })
        .unwrap();
    assert!(matches!(
        reader.admin_reports(access, None),
        Err(Error::Denied)
    ));
    assert_eq!(snapshot(&mut db), before);
}

#[test]
fn expired_or_disabled_keys_cannot_be_used_or_reactivated() {
    let database = TestDatabase::new();
    let mut store = Store::open(database.url(), true).unwrap();
    let owner = TokenOwner::for_staff(&[1; 32], "first@example.test");
    let other = TokenOwner::for_staff(&[1; 32], "second@example.test");
    for _ in 0..16 {
        store
            .report_tokens(owner, TokenAction::CreateToken {})
            .unwrap();
    }
    assert!(matches!(
        store.report_tokens(owner, TokenAction::CreateToken {}),
        Err(Error::Capacity(_))
    ));
    let mut db = connect(database.url());
    let row = db
        .query(
            "UPDATE support.report_tokens SET expires_at = now() RETURNING token_digest",
            &[],
        )
        .unwrap();
    let access = ReportAccess::Bearer {
        owner,
        digest: crate::read_digest(&row[0], 0).unwrap(),
    };
    assert!(matches!(
        store.admin_reports(access, None),
        Err(Error::Denied)
    ));
    store
        .report_tokens(owner, TokenAction::CreateToken {})
        .unwrap();
    store
        .report_tokens(other, TokenAction::CreateToken {})
        .unwrap();
    store.retain_report_tokens(Some(other)).unwrap();
    assert_eq!(
        to_value(
            store
                .report_tokens(owner, TokenAction::ListTokens {})
                .unwrap()
        )
        .unwrap(),
        json!({"tokens":[]})
    );
    store.retain_report_tokens(None).unwrap();
    assert!(
        db.query("SELECT id FROM support.report_tokens", &[])
            .unwrap()
            .is_empty()
    );
    db.batch_execute("ALTER TABLE support.report_tokens DROP COLUMN created_at")
        .unwrap();
    assert!(matches!(
        Store::open_for_service(database.url(), false),
        Err(Error::IncompatibleStore)
    ));
}

fn snapshot(db: &mut postgres::Client) -> String {
    db.query_one(
        "SELECT jsonb_build_array(
        (SELECT jsonb_agg(a ORDER BY id) FROM accounts a),
        (SELECT jsonb_agg(d ORDER BY id) FROM devices d),
        (SELECT jsonb_agg(s ORDER BY session_id) FROM sessions s),
        (SELECT jsonb_agg(w ORDER BY copy_id) FROM workspaces w),
        (SELECT jsonb_agg(u ORDER BY id) FROM encrypted_objects u),
        (SELECT jsonb_agg(r) FROM restarts r),
        (SELECT jsonb_agg(s) FROM service_state s))::text",
        &[],
    )
    .unwrap()
    .get(0)
}

#[test]
fn account_counts_only_active_publications_and_preserves_quota_and_sessions() {
    let database = TestDatabase::new();
    let mut store = reader(&database);
    let mut db = connect(database.url());
    let id = "00000000-0000-4000-8000-000000000001";
    db.batch_execute("
        INSERT INTO accounts VALUES ('00000000-0000-4000-8000-000000000001','One@example.test'),
                                    ('00000000-0000-4000-8000-000000000002','two@example.test');
        INSERT INTO devices SELECT id, 'device' || n, sha256((id || n)::bytea), 'private host'
            FROM accounts CROSS JOIN generate_series(1,2) n;
        INSERT INTO sessions SELECT gen_random_uuid()::text, sha256(credential_digest), account_id, id FROM devices;
        INSERT INTO workspaces (copy_id, account_id, creator_id, creation_id, reservation_expires_at, workspace_name)
            SELECT name, id, 'device1', sha256(name::bytea), 100000, 'private workspace'
            FROM accounts CROSS JOIN unnest(ARRAY['reserved','old','new','deleted','other']) name
            WHERE (name = 'other') = (email = 'two@example.test');
        INSERT INTO workspace_log (copy_id,counter,kind,device_id,operation,entry_hash,entry,record)
            SELECT copy_id,0,'genesis',creator_id,creation_id,creation_id,'x',repeat('x',106)::bytea
            FROM workspaces WHERE copy_id <> 'reserved';
        INSERT INTO workspace_log (copy_id,counter,kind,device_id,operation,entry_hash,entry)
            SELECT copy_id,1,'publish',creator_id,creation_id,creation_id,'x'
            FROM workspaces WHERE copy_id NOT IN ('reserved','new');
        INSERT INTO encrypted_objects (copy_id,id,byte_length,digest,expires_at,unit,uploader_id,retained)
            SELECT name,sha256(n::text::bytea),n,sha256(n::text::bytea),100000,repeat('x',n)::bytea,'device1',name <> 'new'
            FROM (VALUES ('old',100),('new',200),('other',300)) AS objects(name,n);
        INSERT INTO restarts (successor_id,old_copy_id,account_id,caller_id,reservation_operation,old_tip,cutover,allowance)
            SELECT 'new','old',account_id,creator_id,creation_id,creation_id,creation_id,100 FROM workspaces WHERE copy_id='new';
    ").unwrap();
    let before = snapshot(&mut db);
    let mut expected = json!({"id":id,"email":"One@example.test","devices":2,"sessions":2,"activeCopies":2,"usedBytes":300,"stagedBytes":200,"limitBytes":4096});
    assert_eq!(
        to_value(store.admin_account("One@EXAMPLE.TEST").unwrap()).unwrap(),
        expected
    );
    assert_eq!(
        to_value(store.admin_account(id).unwrap()).unwrap(),
        expected
    );
    assert!(matches!(
        store.admin_account("one@example.test"),
        Err(Error::NotFound)
    ));
    assert_eq!(snapshot(&mut db), before);
    db.batch_execute("
        DELETE FROM sessions WHERE device_id = 'device2' AND account_id IN (SELECT id FROM accounts WHERE email='One@example.test');
        UPDATE workspaces SET deleted=true, workspace_name=NULL WHERE copy_id='deleted';
        INSERT INTO workspace_log (copy_id,counter,kind,device_id,operation,entry_hash,entry)
            SELECT copy_id,1,'publish',creator_id,creation_id,creation_id,'x' FROM workspaces WHERE copy_id='new';
        UPDATE restarts SET input_digest=cutover,entry_hash=cutover;
        DELETE FROM encrypted_objects WHERE copy_id='old';
        UPDATE encrypted_objects SET retained=true WHERE copy_id='new';
    ").unwrap();
    expected["sessions"] = json!(1);
    expected["activeCopies"] = json!(1);
    expected["usedBytes"] = json!(200);
    expected["stagedBytes"] = json!(0);
    assert_eq!(
        to_value(store.admin_account(id).unwrap()).unwrap(),
        expected
    );
    let other = store.admin_account("two@example.test").unwrap();
    assert_eq!(
        (other.sessions, other.active_copies, other.used_bytes),
        (2, 1, 300)
    );
}
