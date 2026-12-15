use sha2::{Digest as _, Sha256};
use situate_backend::{Digest, Publication, PublicationOutcome, StagedUnit, UnitInfo};
use situate_sync_protocol::{
    AccountScope, CopyCatalogPage, CopyCatalogRequest, CopyCatalogRow, CopyCatalogState,
    CopyDeviceStatus,
};

use super::*;

fn account_scope(store: &mut Store, caller: &Session) -> AccountScope {
    let (account, _) = store.v1_session_identity(caller).unwrap();
    AccountScope {
        service: store.v1_service_namespace(),
        account: UuidV4::from_bytes(account).unwrap(),
    }
}

fn active(scope: Scope, tip: Digest, devices: Vec<(UuidV4, CopyDeviceStatus)>) -> CopyCatalogRow {
    CopyCatalogRow {
        copy: scope.copy,
        state: CopyCatalogState::Active { tip, devices },
    }
}

fn list(
    store: &mut Store,
    caller: &Session,
    scope: AccountScope,
    after: Option<UuidV4>,
    limit: u8,
) -> CopyCatalogPage {
    store
        .list_v1_copies(
            caller,
            CopyCatalogRequest::new(scope, after, limit).unwrap(),
        )
        .unwrap()
}

#[test]
fn labels_identify_published_workspaces_and_only_the_callers_device_can_set_its_hostname() {
    use situate_sync_protocol::{LabelRequest, Labels};

    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let other = support::register(&mut store, "other@example.test");
    let peer = sign_in(&db, &mut store, &support::fresh_device());
    let scope = account_scope(&mut store, &owner);
    let other_scope = account_scope(&mut store, &other);
    let device = owner.device_id().parse().unwrap();
    let copy = CopyFixture::new(&mut store, &owner, 1);
    let write = LabelRequest::Update {
        scope,
        device,
        hostname: Some("garden-mac.local".into()),
        workspace: Some((copy.scope.copy, "Garden log".into())),
    };
    assert!(matches!(store.v1_labels(&peer, &write), Err(Error::Denied)));
    store.v1_labels(&owner, &write).unwrap();
    let read = LabelRequest::Read {
        scope,
        copies: vec![copy.scope.copy],
        devices: vec![device],
    };
    let loaded = store.v1_labels(&peer, &read).unwrap().unwrap();
    assert!(loaded.copies.is_empty());
    assert_eq!(loaded.devices[&device], "garden-mac.local");
    publish(&copy, &mut store, &owner);
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    let loaded = store.v1_labels(&peer, &read).unwrap().unwrap();
    let wire = loaded.encode(&read).unwrap();
    let decoded = Labels::decode(&read, &wire).unwrap();
    assert_eq!(decoded.copies[&copy.scope.copy], "Garden log");
    assert_eq!(decoded.devices[&device], "garden-mac.local");
    assert!(matches!(store.v1_labels(&other, &read), Err(Error::Denied)));
    let foreign = LabelRequest::Read {
        scope: other_scope,
        copies: vec![copy.scope.copy],
        devices: vec![device],
    };
    let foreign = store.v1_labels(&other, &foreign).unwrap().unwrap();
    assert!(foreign.copies.is_empty() && foreign.devices.is_empty());
    assert!(matches!(
        store.read_v1_retained_unit(&peer, copy.scope, copy.manifest.reference.id),
        Err(Error::Denied)
    ));
}

#[test]
fn catalog_lists_verified_publications_without_granting_a_candidate_access() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let outsider = support::register(&mut store, "other@example.test");
    let candidate = sign_in(&db, &mut store, &support::fresh_device());
    let fenced = sign_in(&db, &mut store, &support::fresh_device());
    let owner_id = owner.device_id().parse().unwrap();
    let fenced_id = fenced.device_id().parse().unwrap();
    let scope = account_scope(&mut store, &owner);
    let outsider_scope = account_scope(&mut store, &outsider);
    let (copy, key, _) = CopyFixture::with_recovery(&mut store, &owner, 1);
    let other = CopyFixture::new(&mut store, &outsider, 1);
    publish(&other, &mut store, &outsider);
    let pending = CopyFixture::new(&mut store, &owner, 2);
    pending.stage(&mut store, &owner, &pending.manifest);
    assert_eq!(
        store
            .publish_v1(&owner, pending.scope, &pending.entry(1, pending.head()))
            .unwrap(),
        Rejected(MissingMaterial)
    );
    reserve(&mut store, &owner, 3);
    let legacy = store
        .create_copy(&owner, "legacy", b"legacy recovery data")
        .unwrap();
    let ciphertext = b"legacy ciphertext";
    store
        .stage_unit(
            &owner,
            &legacy,
            StagedUnit {
                id: "manifest",
                info: UnitInfo {
                    byte_length: ciphertext.len(),
                    digest: Sha256::digest(ciphertext).into(),
                },
                ciphertext,
            },
        )
        .unwrap();
    assert!(matches!(
        store
            .publish(
                &owner,
                &legacy,
                Publication {
                    id: "legacy-first",
                    expected_head: None,
                    manifest: "manifest",
                    payloads: &[],
                }
            )
            .unwrap(),
        PublicationOutcome::Committed { .. }
    ));
    let mut pg = connect(db.url());
    assert_eq!(store.published_copies(&owner).unwrap(), [legacy]);
    assert!(
        list(&mut store, &candidate, scope, None, 128)
            .rows
            .is_empty()
    );

    let first = publish(&copy, &mut store, &owner);
    let expected = active(
        copy.scope,
        first.hash(&copy.scope),
        vec![(owner_id, CopyDeviceStatus::Eligible)],
    );
    assert_eq!(
        list(&mut store, &candidate, scope, None, 128).rows,
        [expected]
    );
    assert!(matches!(
        store.read_v1_retained_unit(&candidate, copy.scope, copy.manifest.reference.id),
        Err(Error::Denied)
    ));
    let request = CopyCatalogRequest::new(scope, None, 128).unwrap();
    assert!(matches!(
        store.list_v1_copies(&outsider, request),
        Err(Error::Denied)
    ));
    assert_eq!(
        list(&mut store, &outsider, outsider_scope, None, 128).rows[0].copy,
        other.scope.copy
    );
    let wrong_service = AccountScope {
        service: [0; 32],
        ..scope
    };
    assert!(matches!(
        store.list_v1_copies(
            &candidate,
            CopyCatalogRequest::new(wrong_service, None, 1).unwrap()
        ),
        Err(Error::Denied)
    ));

    let (signer, recipient) = recipient(&candidate, 12);
    let opening = store
        .open_v1_recovery(&candidate, copy.scope, recipient.record())
        .unwrap();
    let admitted = admission(&copy, &first, &opening, &key, &signer, &recipient, [9; 32]);
    store
        .admit_v1_recovery(&candidate, copy.scope, &admitted)
        .unwrap();
    let copy_id = Uuid::from_bytes(*copy.scope.copy.as_bytes()).to_string();
    for id in [candidate.device_id(), fenced.device_id()] {
        pg.execute(
            "INSERT INTO v1_device_fences VALUES ($1, $2)",
            &[&copy_id, &id],
        )
        .unwrap();
    }
    let mut devices = vec![
        (owner_id, CopyDeviceStatus::Eligible),
        (
            candidate.device_id().parse().unwrap(),
            CopyDeviceStatus::FencedOrRetired,
        ),
        (fenced_id, CopyDeviceStatus::FencedOrRetired),
    ];
    devices.sort_by_key(|(id, _)| *id.as_bytes());
    assert_eq!(
        list(&mut store, &fenced, scope, None, 128).rows,
        [active(copy.scope, admitted.hash(&copy.scope), devices)]
    );
    assert!(matches!(
        store.read_v1_retained_unit(&candidate, copy.scope, copy.manifest.reference.id),
        Err(Error::Denied)
    ));

    // A forged account device row or damaged committed entry must not yield a partial catalog.
    pg.execute(
        "INSERT INTO v1_device_fences VALUES ($1, $2)",
        &[&copy_id, &outsider.device_id()],
    )
    .unwrap();
    assert!(matches!(
        store.list_v1_copies(&owner, request),
        Err(Error::CorruptData)
    ));
    pg.execute(
        "DELETE FROM v1_device_fences WHERE device_id = $1",
        &[&outsider.device_id()],
    )
    .unwrap();
    pg.execute(
        "UPDATE v1_recovery_admissions SET entry_hash = $2 WHERE copy_id = $1",
        &[&copy_id, &&[0u8; 32][..]],
    )
    .unwrap();
    assert!(matches!(
        store.list_v1_copies(&owner, request),
        Err(Error::CorruptData)
    ));
}

#[test]
fn catalog_pages_by_exclusive_uuid_even_when_the_cursor_is_not_listed() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let scope = account_scope(&mut store, &owner);
    let owner_id = owner.device_id().parse().unwrap();
    let publish_row = |store: &mut Store, creation| {
        let copy = CopyFixture::new(store, &owner, creation);
        let first = publish(&copy, store, &owner);
        active(
            copy.scope,
            first.hash(&copy.scope),
            vec![(owner_id, CopyDeviceStatus::Eligible)],
        )
    };
    let mut expected: Vec<_> = (1..=5).map(|id| publish_row(&mut store, id)).collect();
    let unlisted = reserve(&mut store, &owner, 6).copy;
    expected.sort_by_key(|row| *row.copy.as_bytes());
    assert_eq!(list(&mut store, &owner, scope, None, 128).rows, expected);
    for limit in [1, 2, 5, 6] {
        let mut after = None;
        for chunk in expected.chunks(usize::from(limit)) {
            let page = list(&mut store, &owner, scope, after, limit);
            assert_eq!(page.rows, chunk);
            after = page.rows.last().map(|row| row.copy);
        }
        assert!(
            list(&mut store, &owner, scope, after, limit)
                .rows
                .is_empty()
        );
    }
    let expected_after_unlisted: Vec<_> = expected
        .iter()
        .filter(|row| row.copy.as_bytes() > unlisted.as_bytes())
        .cloned()
        .collect();
    assert_eq!(
        list(&mut store, &owner, scope, Some(unlisted), 128).rows,
        expected_after_unlisted
    );

    // Expiring reservation leases must not hide their committed publications.
    connect(db.url())
        .execute("UPDATE v1_reservations SET expires_at = 86400", &[])
        .unwrap();
    expected.extend((7..=130).map(|id| publish_row(&mut store, id)));
    expected.sort_by_key(|row| *row.copy.as_bytes());
    let first = list(&mut store, &owner, scope, None, 128);
    assert_eq!(first.rows, expected[..128]);
    let last = list(&mut store, &owner, scope, Some(first.rows[127].copy), 128);
    assert_eq!(last.rows, expected[128..]);
    assert!(
        list(&mut store, &owner, scope, Some(last.rows[0].copy), 128)
            .rows
            .is_empty()
    );
}
