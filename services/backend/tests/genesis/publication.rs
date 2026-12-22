use situate_backend::{
    V1PublicationOutcome::{Committed, Rejected},
    V1PublicationRejection::{InvalidTransition, MissingMaterial, StaleState},
};
use situate_sync_protocol::{
    DownloadLease, DownloadLeaseRequest, Head, SealedUnit, UnitPosition, UnitRef, seal,
};

use super::*;

mod aging;

#[path = "recovery.rs"]
mod recovery;

const REVISION: [u8; 32] = [40; 32];

struct CopyFixture {
    scope: Scope,
    genesis: SignedEntry,
    manifest: SealedUnit,
    payload: SealedUnit,
}

impl CopyFixture {
    fn new(store: &mut Store, owner: &Session, creation: u8) -> Self {
        Self::with_recovery(store, owner, creation).0
    }

    fn with_recovery(
        store: &mut Store,
        owner: &Session,
        creation: u8,
    ) -> (Self, RecoveryKey, RecoveryEnvelope) {
        let scope = reserve(store, owner, creation);
        let (genesis, recovery, key) =
            genesis_with_key(scope, owner.device_id().parse().unwrap(), 10, None);
        store
            .install_v1_genesis(owner, scope, &genesis, attach(&recovery))
            .unwrap();
        (
            Self {
                scope,
                genesis,
                manifest: seal(
                    &scope,
                    NonZeroU64::MIN,
                    &[3; 32],
                    REVISION,
                    UnitPosition::Manifest,
                    b"inventory",
                )
                .unwrap(),
                payload: seal(
                    &scope,
                    NonZeroU64::MIN,
                    &[3; 32],
                    REVISION,
                    UnitPosition::Payload(0),
                    b"payload",
                )
                .unwrap(),
            },
            key,
            recovery,
        )
    }

    fn stage(&self, store: &mut Store, owner: &Session, unit: &SealedUnit) {
        assert_eq!(
            store
                .put_v1_unit(owner, self.scope, None, unit.reference.id, &unit.bytes)
                .unwrap(),
            unit.reference
        );
    }

    fn head(&self) -> Head {
        Head::new(
            REVISION,
            self.manifest.reference,
            vec![self.payload.reference],
            None,
            [1; 20],
        )
        .unwrap()
    }

    fn entry(&self, operation: u8, head: Head) -> SignedEntry {
        self.sign(EntryBody {
            actor: self.genesis.body().actor,
            operation: [operation; 32],
            transition: Transition::Publication {
                counter: NonZeroU64::MIN,
                previous: self.genesis.hash(&self.scope),
                head,
            },
        })
    }

    fn sign(&self, body: EntryBody) -> SignedEntry {
        body.sign(
            &self.scope,
            &Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap(),
        )
        .unwrap()
    }
}

#[test]
fn collects_only_superseded_payload_without_an_unexpired_download_lease() {
    use DownloadLeaseRequest::{Protect, Release};

    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let unrelated = support::register(&mut store, "other@example.test");
    let copy = CopyFixture::new(&mut store, &owner, 1);
    let shared = seal(
        &copy.scope,
        NonZeroU64::MIN,
        &[3; 32],
        REVISION,
        UnitPosition::Payload(1),
        b"still current",
    )
    .unwrap();
    for unit in [&copy.manifest, &copy.payload, &shared] {
        copy.stage(&mut store, &owner, unit);
    }
    let refs = |extra| {
        let mut refs = vec![shared.reference, extra];
        refs.sort_unstable_by_key(|unit| unit.id);
        refs
    };
    let first = copy.entry(
        1,
        Head::new(
            REVISION,
            copy.manifest.reference,
            refs(copy.payload.reference),
            None,
            [1; 20],
        )
        .unwrap(),
    );
    assert!(matches!(
        store.publish_v1(&owner, copy.scope, &first).unwrap(),
        Committed(_)
    ));
    let owner_lease = DownloadLease {
        scope: copy.scope,
        id: [21; 32],
        revision: REVISION,
    };
    let other_lease = DownloadLease {
        id: [22; 32],
        ..owner_lease
    };
    for lease in [owner_lease, other_lease] {
        store.v1_download_lease(&owner, Protect(lease)).unwrap();
    }
    assert!(matches!(
        store.v1_download_lease(&unrelated, Release(owner_lease)),
        Err(Error::Denied)
    ));
    let next = |store: &mut Store, prior: &SignedEntry, n: u8| {
        let revision = [n; 32];
        let manifest = seal(
            &copy.scope,
            NonZeroU64::MIN,
            &[3; 32],
            revision,
            UnitPosition::Manifest,
            b"inventory",
        )
        .unwrap();
        let payload = seal(
            &copy.scope,
            NonZeroU64::MIN,
            &[3; 32],
            revision,
            UnitPosition::Payload(0),
            b"updated data",
        )
        .unwrap();
        for unit in [&manifest, &payload] {
            copy.stage(store, &owner, unit);
        }
        let entry = copy.sign(EntryBody {
            actor: copy.genesis.body().actor,
            operation: [n; 32],
            transition: Transition::Publication {
                counter: NonZeroU64::new(u64::from(n)).unwrap(),
                previous: prior.hash(&copy.scope),
                head: Head::new(
                    revision,
                    manifest.reference,
                    refs(payload.reference),
                    Some([n - 1; 20]),
                    [n; 20],
                )
                .unwrap(),
            },
        });
        assert!(matches!(
            store.publish_v1(&owner, copy.scope, &entry).unwrap(),
            Committed(_)
        ));
        (entry, manifest, payload)
    };
    let (second, second_manifest, second_payload) = next(&mut store, &first, 2);
    store
        .v1_download_lease(&owner, Protect(owner_lease))
        .unwrap();
    assert_eq!(store.collect_v1_retired_payloads().unwrap(), 0);
    store
        .v1_download_lease(&owner, Release(owner_lease))
        .unwrap();
    assert_eq!(store.collect_v1_retired_payloads().unwrap(), 0);
    store
        .v1_download_lease(&owner, Release(other_lease))
        .unwrap();
    let mut usage_db = connect(db.url());
    let charged = |db: &mut postgres::Client| {
        db.query_one("SELECT ciphertext_bytes FROM service_state", &[])
            .unwrap()
            .get::<_, i64>(0)
    };
    let before = charged(&mut usage_db);
    usage_db
        .execute("UPDATE service_state SET ciphertext_bytes = 0", &[])
        .unwrap();
    assert!(matches!(
        store.collect_v1_retired_payloads(),
        Err(Error::CorruptData)
    ));
    usage_db
        .execute("UPDATE service_state SET ciphertext_bytes = $1", &[&before])
        .unwrap();
    assert_eq!(store.collect_v1_retired_payloads().unwrap(), 1);
    assert_eq!(store.collect_v1_retired_payloads().unwrap(), 0);
    assert_eq!(
        charged(&mut usage_db),
        before - copy.payload.bytes.len() as i64
    );
    assert!(matches!(
        store.v1_download_lease(&owner, Protect(owner_lease)),
        Err(Error::Conflict)
    ));
    assert_eq!(
        store
            .read_v1_retained_unit(&owner, copy.scope, copy.payload.reference.id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inspect_v1_unit(&owner, copy.scope, copy.payload.reference.id)
            .unwrap(),
        None
    );
    assert!(matches!(
        store.put_v1_unit(
            &owner,
            copy.scope,
            None,
            copy.payload.reference.id,
            &copy.payload.bytes
        ),
        Err(Error::Conflict)
    ));
    assert_eq!(
        store
            .read_v1_retained_unit(&owner, copy.scope, copy.manifest.reference.id)
            .unwrap(),
        Some(copy.manifest.bytes.clone())
    );
    assert_eq!(
        store
            .v1_publication_receipt(&owner, copy.scope, first.body().operation)
            .unwrap(),
        Some(Committed(first.hash(&copy.scope)))
    );

    let expired = DownloadLease {
        revision: [2; 32],
        ..owner_lease
    };
    store.v1_download_lease(&owner, Protect(expired)).unwrap();
    let (_, latest_manifest, latest_payload) = next(&mut store, &second, 3);
    let mut pg = connect(db.url());
    pg.execute("UPDATE download_leases SET expires_at = 1", &[])
        .unwrap();
    assert_eq!(store.collect_v1_retired_payloads().unwrap(), 1);
    assert_eq!(
        store
            .read_v1_retained_unit(&owner, copy.scope, second_payload.reference.id)
            .unwrap(),
        None
    );
    for unit in [&latest_manifest, &latest_payload, &second_manifest, &shared] {
        assert_eq!(
            store
                .read_v1_retained_unit(&owner, copy.scope, unit.reference.id)
                .unwrap(),
            Some(unit.bytes.clone())
        );
    }
    let row = pg.query_one("SELECT count(*) FILTER (WHERE retired_at IS NOT NULL AND unit IS NULL), sum(byte_length) FILTER (WHERE unit IS NOT NULL) FROM encrypted_objects", &[]).unwrap();
    let bytes = [
        &copy.manifest.reference,
        &second_manifest.reference,
        &latest_manifest.reference,
        &latest_payload.reference,
        &shared.reference,
    ]
    .iter()
    .map(|unit| unit.byte_length())
    .sum::<usize>();
    assert_eq!(
        (row.get::<_, i64>(0), row.get::<_, i64>(1)),
        (2, bytes as i64)
    );
    let live_id = latest_payload.reference.id.as_slice();
    pg.execute(
        "UPDATE encrypted_objects SET retired_at = 1 WHERE id = $1",
        &[&live_id],
    )
    .unwrap();
    assert_eq!(store.collect_v1_retired_payloads().unwrap(), 0);
    pg.execute(
        "UPDATE encrypted_objects SET retired_at = NULL WHERE id = $1",
        &[&live_id],
    )
    .unwrap();
    assert_eq!(
        store
            .read_v1_retained_unit(&owner, copy.scope, latest_payload.reference.id)
            .unwrap(),
        Some(latest_payload.bytes)
    );
}

#[test]
fn ancestor_ciphertext_is_charged_once_across_a_hundred_publications() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    let base = seal(
        &copy.scope,
        NonZeroU64::MIN,
        &[3; 32],
        REVISION,
        UnitPosition::Payload(0),
        &[0xfe; 128 * 1024],
    )
    .unwrap();
    copy.stage(&mut store, &owner, &base);
    let mut previous = copy.genesis.hash(&copy.scope);
    let mut expected = base.reference.byte_length();
    for ordinal in 1..=101_u8 {
        let mut revision = REVISION;
        if ordinal > 1 {
            revision[0] = ordinal;
            revision[1] = 0;
        }
        let manifest = seal(
            &copy.scope,
            NonZeroU64::MIN,
            &[3; 32],
            revision,
            UnitPosition::Manifest,
            b"inventory",
        )
        .unwrap();
        expected += manifest.reference.byte_length();
        copy.stage(&mut store, &owner, &manifest);
        let entry = copy.sign(EntryBody {
            actor: copy.genesis.body().actor,
            operation: [ordinal; 32],
            transition: Transition::Publication {
                counter: NonZeroU64::new(u64::from(ordinal)).unwrap(),
                previous,
                head: Head::new(
                    revision,
                    manifest.reference,
                    vec![base.reference],
                    (ordinal > 1).then_some([ordinal - 1; 20]),
                    [ordinal; 20],
                )
                .unwrap(),
            },
        });
        previous = entry.hash(&copy.scope);
        assert_eq!(
            store.publish_v1(&owner, copy.scope, &entry).unwrap(),
            Committed(previous)
        );
    }
    let mut pg = connect(db.url());
    let row = pg.query_one("SELECT count(*), sum(byte_length) FROM encrypted_objects WHERE retained AND unit IS NOT NULL", &[]).unwrap();
    assert_eq!(row.get::<_, i64>(0), 102);
    assert_eq!(row.get::<_, i64>(1), expected as i64);
    assert_eq!(
        store
            .read_v1_retained_unit(&owner, copy.scope, base.reference.id)
            .unwrap(),
        Some(base.bytes)
    );
}

#[test]
fn concurrent_first_heads_pin_only_the_winners_material_and_reopen_its_receipt() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let outsider = support::register(&mut store, "other@example.test");
    let copy = CopyFixture::new(&mut store, &owner, 1);
    let alternative = seal(
        &copy.scope,
        NonZeroU64::MIN,
        &[3; 32],
        REVISION,
        UnitPosition::Manifest,
        b"other inventory",
    )
    .unwrap();
    for unit in [&copy.manifest, &copy.payload, &alternative] {
        copy.stage(&mut store, &owner, unit);
    }
    let provisional = store
        .read_v1_creator_log(&owner, copy.scope)
        .unwrap()
        .unwrap();
    assert_eq!(
        (provisional.tip.counter, provisional.tip.hash),
        (0, copy.genesis.hash(&copy.scope))
    );
    assert_eq!(provisional.genesis.entry, copy.genesis);
    assert!(provisional.first_publication.is_none());
    assert!(matches!(
        store.read_v1_retained_unit(&owner, copy.scope, copy.manifest.reference.id),
        Err(Error::Denied)
    ));
    let first = copy.entry(1, copy.head());
    let second = copy.entry(
        2,
        Head::new(
            REVISION,
            alternative.reference,
            vec![copy.payload.reference],
            None,
            [1; 20],
        )
        .unwrap(),
    );
    let barrier = Barrier::new(2);
    let url = db.url();
    let run = |entry: &SignedEntry| {
        let mut store = Store::open(url, false).unwrap();
        barrier.wait();
        store.publish_v1(&owner, copy.scope, entry).unwrap()
    };
    let [a, b] = thread::scope(|scope| {
        let a = scope.spawn(|| run(&first));
        let b = scope.spawn(|| run(&second));
        [a.join().unwrap(), b.join().unwrap()]
    });
    let (winner, loser, winning_manifest, losing_manifest) = match [a, b] {
        [Committed(hash), Rejected(StaleState)] if hash == first.hash(&copy.scope) => {
            (&first, &second, &copy.manifest, &alternative)
        }
        [Rejected(StaleState), Committed(hash)] if hash == second.hash(&copy.scope) => {
            (&second, &first, &alternative, &copy.manifest)
        }
        outcomes => panic!("expected one winner and one stale request, got {outcomes:?}"),
    };
    let committed = Committed(winner.hash(&copy.scope));
    let op = winner.body().operation;
    let mut pg = connect(db.url());
    let row = pg.query_one(
        "SELECT entry, ciphertext_bytes FROM workspace_log CROSS JOIN service_state WHERE counter = 1",
        &[],
    ).unwrap();
    assert_eq!(row.get::<_, Vec<u8>>(0), winner.encode());
    let pinned_bytes = (winning_manifest.bytes.len() + copy.payload.bytes.len()) as i64;
    assert_eq!(
        row.get::<_, i64>(1),
        pinned_bytes + losing_manifest.bytes.len() as i64
    );
    assert!(matches!(
        store.read_v1_provisional_genesis(&owner, copy.scope),
        Err(Error::Denied)
    ));
    copy.stage(&mut store, &owner, losing_manifest);
    assert_eq!(
        store
            .inspect_v1_unit(&owner, copy.scope, winning_manifest.reference.id)
            .unwrap(),
        Some(winning_manifest.reference)
    );
    assert_eq!(
        store
            .inspect_v1_unit(&owner, copy.scope, losing_manifest.reference.id)
            .unwrap(),
        Some(losing_manifest.reference)
    );
    let other_copy = reserve(&mut store, &owner, 2);
    assert_eq!(
        store
            .v1_publication_receipt(&owner, other_copy, op)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .read_v1_retained_unit(&owner, copy.scope, losing_manifest.reference.id)
            .unwrap(),
        None
    );
    assert!(matches!(
        store.read_v1_retained_unit(&owner, other_copy, winning_manifest.reference.id),
        Err(Error::Denied)
    ));
    pg.execute(
        "UPDATE encrypted_objects SET expires_at = 1 WHERE id = $1",
        &[&losing_manifest.reference.id.as_slice()],
    )
    .unwrap();
    assert_eq!(store.expire_staged_batch().unwrap(), 1);
    assert!(
        pg.query_one(
            "SELECT unit IS NULL FROM encrypted_objects WHERE id = $1",
            &[&losing_manifest.reference.id.as_slice()]
        )
        .unwrap()
        .get::<_, bool>(0)
    );
    assert_eq!(
        store
            .inspect_v1_unit(&owner, copy.scope, losing_manifest.reference.id)
            .unwrap(),
        None
    );
    drop(store);

    pg.batch_execute(
        "UPDATE service_state SET clock_floor = (SELECT max(reservation_expires_at) FROM workspaces)",
    )
    .unwrap();
    let mut store = Store::open(db.url(), false).unwrap();
    let log = store
        .read_v1_creator_log(&owner, copy.scope)
        .unwrap()
        .unwrap();
    assert_eq!(
        (log.tip.counter, log.tip.hash),
        (1, winner.hash(&copy.scope))
    );
    assert_eq!(log.genesis, provisional.genesis);
    assert_eq!(log.first_publication.as_ref(), Some(winner));
    assert_eq!(store.expire_staged_batch().unwrap(), 0);
    for unit in [winning_manifest, &copy.payload] {
        assert_eq!(
            store
                .read_v1_retained_unit(&owner, copy.scope, unit.reference.id)
                .unwrap(),
            Some(unit.bytes.clone())
        );
    }
    assert_eq!(
        pg.query_one("SELECT ciphertext_bytes FROM service_state", &[])
            .unwrap()
            .get::<_, i64>(0),
        pinned_bytes
    );
    assert_eq!(
        store
            .v1_publication_receipt(&owner, copy.scope, op)
            .unwrap(),
        Some(committed)
    );
    assert_eq!(
        store.publish_v1(&owner, copy.scope, winner).unwrap(),
        committed
    );
    assert_eq!(
        store.publish_v1(&owner, copy.scope, loser).unwrap(),
        Rejected(StaleState)
    );
    let mut changed = loser.body().clone();
    changed.operation = op;
    assert!(matches!(
        store.publish_v1(&owner, copy.scope, &copy.sign(changed)),
        Err(Error::Conflict)
    ));
    let new = copy.entry(3, copy.head());
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &new).unwrap(),
        Rejected(StaleState)
    );
    assert_eq!(
        store
            .v1_publication_receipt(&owner, copy.scope, [3; 32])
            .unwrap(),
        Some(Rejected(StaleState))
    );

    pg.batch_execute("UPDATE email_requests SET requested_at = 0")
        .unwrap();
    let VerifiedCode::SignedIn(other_device) =
        support::verify(&mut store, OWNER, &support::fresh_device())
    else {
        panic!("expected a second device on this account");
    };
    let other_device = store.authenticate(other_device.expose()).unwrap();
    for (caller, scope) in [
        (&other_device, copy.scope),
        (&outsider, copy.scope),
        (
            &owner,
            Scope {
                service: [0; 32],
                ..copy.scope
            },
        ),
    ] {
        assert!(matches!(
            store.v1_publication_receipt(caller, scope, op),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.publish_v1(caller, scope, winner),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.read_v1_creator_log(caller, scope),
            Err(Error::Denied)
        ));
        assert!(matches!(
            store.read_v1_retained_unit(caller, scope, winning_manifest.reference.id),
            Err(Error::Denied)
        ));
    }
    store.sign_out_all(&other_device).unwrap();
    assert!(matches!(
        store.v1_publication_receipt(&owner, copy.scope, op),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.read_v1_retained_unit(&owner, copy.scope, winning_manifest.reference.id),
        Err(Error::Denied)
    ));
}

#[test]
fn member_log_pages_bound_bytes_without_skipping_publications() {
    use situate_sync_protocol::{MAX_PAYLOAD_REFS, RecoveryLogPage, RecoveryLogRequest};

    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    let scope = copy.scope;
    let mut payload = Vec::new();
    for index in 0..MAX_PAYLOAD_REFS {
        let unit = seal(
            &scope,
            NonZeroU64::MIN,
            &[3; 32],
            REVISION,
            UnitPosition::Payload(index as u64),
            b"payload",
        )
        .unwrap();
        copy.stage(&mut store, &owner, &unit);
        payload.push(unit.reference);
    }
    payload.sort_by_key(|unit| unit.id);
    copy.stage(&mut store, &owner, &copy.manifest);
    let first = copy.entry(
        1,
        Head::new(
            REVISION,
            copy.manifest.reference,
            payload.clone(),
            None,
            [1; 20],
        )
        .unwrap(),
    );
    let mut expected = vec![(first.clone(), None)];
    let mut tip = first.hash(&scope);
    assert_eq!(
        store.publish_v1(&owner, scope, &first).unwrap(),
        Committed(tip)
    );
    for counter in 2u8..=10 {
        let revision = [counter; 32];
        let manifest = seal(
            &scope,
            NonZeroU64::MIN,
            &[3; 32],
            revision,
            UnitPosition::Manifest,
            b"inventory",
        )
        .unwrap();
        copy.stage(&mut store, &owner, &manifest);
        let entry = copy.sign(EntryBody {
            actor: first.body().actor,
            operation: [counter; 32],
            transition: Transition::Publication {
                counter: NonZeroU64::new(u64::from(counter)).unwrap(),
                previous: tip,
                head: Head::new(
                    revision,
                    manifest.reference,
                    payload.clone(),
                    Some([counter - 1; 20]),
                    [counter; 20],
                )
                .unwrap(),
            },
        });
        tip = entry.hash(&scope);
        assert_eq!(
            store.publish_v1(&owner, scope, &entry).unwrap(),
            Committed(tip)
        );
        expected.push((entry, None));
    }
    let mut anchor = copy.genesis.hash(&scope);
    let mut actual = Vec::new();
    for _ in 0..2 {
        let page = store
            .read_v1_member_log(&owner, scope, Some(anchor), 128)
            .unwrap();
        assert_eq!(page.tip.hash, tip);
        assert!(!page.entries.is_empty() && page.entries.len() < expected.len());
        let request = RecoveryLogRequest::new(scope, Some(anchor), 128, None).unwrap();
        anchor = page.entries.last().unwrap().0.hash(&scope);
        let page = RecoveryLogPage {
            tip,
            entries: page.entries,
        };
        let bytes = page.encode(request).unwrap();
        actual.extend(
            RecoveryLogPage::decode(request, &bytes, None)
                .unwrap()
                .entries,
        );
    }
    assert_eq!(anchor, tip);
    assert_eq!(actual, expected);

    let mut pg = connect(db.url());
    let middle = expected[4].0.hash(&scope);
    pg.execute(
        "UPDATE workspace_log SET entry_hash = $1 WHERE counter = 5",
        &[&[0u8; 32].as_slice()],
    )
    .unwrap();
    for anchor in [middle, expected[3].0.hash(&scope)] {
        assert!(matches!(
            store.read_v1_member_log(&owner, scope, Some(anchor), 1),
            Err(Error::CorruptData)
        ));
    }
    pg.execute(
        "UPDATE workspace_log SET entry_hash = $1 WHERE counter = 5",
        &[&middle.as_slice()],
    )
    .unwrap();
    let forged = SignedEntry::from_parts(expected[9].0.body().clone(), [0; 64]).unwrap();
    pg.execute(
        "UPDATE workspace_log SET entry = $1, entry_hash = $2 WHERE counter = 10",
        &[&forged.encode(), &forged.hash(&scope).as_slice()],
    )
    .unwrap();
    assert!(matches!(
        store.read_v1_member_log(&owner, scope, Some(tip), 1),
        Err(Error::CorruptData)
    ));
}

#[test]
fn analytics_counts_each_publication_rejection_once_and_never_blocks_a_commit() {
    use situate_backend::AnalyticsEvent::PublicationRejected;
    use situate_sync_protocol::ReservationRejection;

    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let (sender, mut events) = tokio::sync::mpsc::channel(2);
    store.set_analytics(sender);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    let missing = copy.entry(1, copy.head());
    for _ in 0..2 {
        assert_eq!(
            store.publish_v1(&owner, copy.scope, &missing).unwrap(),
            Rejected(MissingMaterial)
        );
    }
    assert_eq!(
        events.try_recv().unwrap(),
        PublicationRejected {
            first: true,
            reason: ReservationRejection::MissingMaterial,
        }
    );
    assert!(events.is_empty());

    copy.stage(&mut store, &owner, &copy.manifest);
    copy.stage(&mut store, &owner, &copy.payload);
    let valid = copy.entry(2, copy.head());
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &valid).unwrap(),
        Committed(valid.hash(&copy.scope))
    );
    for operation in [3, 4] {
        let stale = copy.entry(operation, copy.head());
        assert_eq!(
            store.publish_v1(&owner, copy.scope, &stale).unwrap(),
            Rejected(StaleState)
        );
    }
    assert_eq!(
        events.try_recv().unwrap(),
        situate_backend::AnalyticsEvent::CopyPublished
    );
    assert_eq!(
        events.try_recv().unwrap(),
        PublicationRejected {
            first: false,
            reason: ReservationRejection::StaleState,
        }
    );
}

#[test]
fn unresolved_material_is_bound_as_rejected_without_pinning_or_deleting_staging() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    let other = CopyFixture::new(&mut store, &owner, 2);
    other.stage(&mut store, &owner, &copy.payload);
    copy.stage(&mut store, &owner, &copy.manifest);
    let missing = copy.entry(1, copy.head());
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &missing).unwrap(),
        Rejected(MissingMaterial)
    );
    copy.stage(&mut store, &owner, &copy.payload);
    let mut pg = connect(db.url());
    pg.execute(
        "UPDATE encrypted_objects SET expires_at = 1 WHERE id = $1 AND copy_id = $2",
        &[
            &copy.payload.reference.id.as_slice(),
            &Uuid::from_bytes(*copy.scope.copy.as_bytes()).to_string(),
        ],
    )
    .unwrap();
    let expired = copy.entry(2, copy.head());
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &expired).unwrap(),
        Rejected(MissingMaterial)
    );
    let row = pg
        .query_one(
            "SELECT count(*) FILTER (WHERE retained), count(unit) FROM encrypted_objects",
            &[],
        )
        .unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (0, 3));
    assert_eq!(store.expire_staged_batch().unwrap(), 1);
    assert_eq!(
        store
            .publish_v1(&owner, copy.scope, &copy.entry(3, copy.head()))
            .unwrap(),
        Rejected(MissingMaterial)
    );
    copy.stage(&mut store, &owner, &copy.payload);
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &missing).unwrap(),
        Rejected(MissingMaterial)
    );
    assert_eq!(
        store
            .v1_publication_receipt(&owner, copy.scope, expired.body().operation)
            .unwrap(),
        Some(Rejected(MissingMaterial))
    );
    let valid = copy.entry(4, copy.head());
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &valid).unwrap(),
        Committed(valid.hash(&copy.scope))
    );
}

#[test]
fn forged_entries_do_not_bind_and_signed_mismatches_cannot_publish() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    for unit in [&copy.manifest, &copy.payload] {
        copy.stage(&mut store, &owner, unit);
    }
    let entry = copy.entry(1, copy.head());
    let mut stale = copy.entry(2, copy.head()).body().clone();
    let Transition::Publication { previous, .. } = &mut stale.transition else {
        unreachable!()
    };
    *previous = [0; 32];
    for body in [entry.body(), &stale] {
        let forged = SignedEntry::from_parts(body.clone(), [0; 64]).unwrap();
        assert!(matches!(
            store.publish_v1(&owner, copy.scope, &forged),
            Err(Error::Invalid(_))
        ));
        assert_eq!(
            store
                .v1_publication_receipt(&owner, copy.scope, body.operation)
                .unwrap(),
            None
        );
    }
    let mut different_actor = entry.body().clone();
    different_actor.actor = Uuid::new_v4().to_string().parse().unwrap();
    assert!(matches!(
        store.publish_v1(&owner, copy.scope, &copy.sign(different_actor)),
        Err(Error::Denied)
    ));
    assert_eq!(
        store
            .publish_v1(&owner, copy.scope, &copy.sign(stale))
            .unwrap(),
        Rejected(StaleState)
    );
    let wrong = UnitRef::new(copy.payload.reference.id, copy.payload.bytes.len(), [9; 32]).unwrap();
    let wrong_digest = copy.entry(
        3,
        Head::new(
            REVISION,
            copy.manifest.reference,
            vec![wrong],
            None,
            [1; 20],
        )
        .unwrap(),
    );
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &wrong_digest).unwrap(),
        Rejected(InvalidTransition)
    );
    let wrong_origin = copy.entry(
        4,
        Head::new(
            [41; 32],
            copy.manifest.reference,
            vec![copy.payload.reference],
            None,
            [1; 20],
        )
        .unwrap(),
    );
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &wrong_origin).unwrap(),
        Rejected(InvalidTransition)
    );
    let mut pg = connect(db.url());
    let mut changed = copy.payload.bytes.clone();
    *changed.last_mut().unwrap() ^= 1;
    let id = copy.payload.reference.id.as_slice();
    pg.execute(
        "UPDATE encrypted_objects SET unit = $1 WHERE id = $2",
        &[&changed, &id],
    )
    .unwrap();
    assert_eq!(
        store
            .publish_v1(&owner, copy.scope, &copy.entry(5, copy.head()))
            .unwrap(),
        Rejected(InvalidTransition)
    );
    let row = pg.query_one("SELECT count(*), (SELECT count(*) FROM encrypted_objects WHERE retained) FROM workspace_log WHERE counter = 1", &[]).unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (0, 0));
    pg.execute(
        "UPDATE encrypted_objects SET unit = $1 WHERE id = $2",
        &[&copy.payload.bytes, &id],
    )
    .unwrap();
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &entry).unwrap(),
        Committed(entry.hash(&copy.scope))
    );
}

#[test]
fn signed_history_rejects_gaps_and_duplicate_positions_across_kinds() {
    use postgres::error::SqlState;
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    let mut pg = connect(db.url());
    let insert = "INSERT INTO workspace_log (copy_id, counter, kind, device_id, operation, entry_hash, entry, record)
        SELECT copy_id, 2, 'replace', device_id, operation, entry_hash, entry, record FROM workspace_log WHERE counter = 0";
    assert_eq!(
        pg.execute(insert, &[]).unwrap_err().code(),
        Some(&SqlState::FOREIGN_KEY_VIOLATION)
    );

    copy.stage(&mut store, &owner, &copy.manifest);
    copy.stage(&mut store, &owner, &copy.payload);
    let first = copy.entry(1, copy.head());
    store.publish_v1(&owner, copy.scope, &first).unwrap();
    assert_eq!(pg.execute(insert, &[]).unwrap(), 1);
    let error = pg.execute(
        "INSERT INTO workspace_log (copy_id, counter, kind, device_id, operation, entry_hash, entry)
         SELECT copy_id, 2, 'publish', device_id, sha256(operation), entry_hash, entry FROM workspace_log WHERE counter = 1",
        &[],
    ).unwrap_err();
    assert_eq!(error.code(), Some(&SqlState::UNIQUE_VIOLATION));
    // The relationally valid replacement contains a genesis signature, not a replacement.
    assert!(matches!(
        store.v1_publication_receipt(&owner, copy.scope, [1; 32]),
        Err(Error::CorruptData)
    ));
}

#[test]
fn a_rejection_cannot_override_or_hide_a_signed_success() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    copy.stage(&mut store, &owner, &copy.manifest);
    copy.stage(&mut store, &owner, &copy.payload);
    let first = copy.entry(1, copy.head());
    let expected = Committed(first.hash(&copy.scope));
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &first).unwrap(),
        expected
    );
    let mut pg = connect(db.url());
    let insert = "INSERT INTO operation_receipts (copy_id, device_id, action, operation, input_digest, rejection, recorded_at)
         SELECT copy_id, device_id, $1, operation, entry_hash, 0, 1 FROM workspace_log WHERE counter = 1";
    pg.execute(insert, &[&"replace"]).unwrap();
    assert_eq!(
        store
            .v1_publication_receipt(&owner, copy.scope, [1; 32])
            .unwrap(),
        Some(expected)
    );
    pg.execute(insert, &[&"first_publish"]).unwrap();
    assert!(matches!(
        store.v1_publication_receipt(&owner, copy.scope, [1; 32]),
        Err(Error::CorruptData)
    ));
    assert!(matches!(
        store.publish_v1(&owner, copy.scope, &first),
        Err(Error::CorruptData)
    ));
}

#[test]
fn receipt_limit_leaves_room_to_commit_and_does_not_evict_old_outcomes() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    for operation in 1..=8 {
        assert_eq!(
            store
                .publish_v1(&owner, copy.scope, &copy.entry(operation, copy.head()))
                .unwrap(),
            Rejected(MissingMaterial)
        );
    }
    let overflow = copy.entry(9, copy.head());
    assert!(matches!(
        store.publish_v1(&owner, copy.scope, &overflow),
        Err(Error::Capacity(_))
    ));
    assert_eq!(
        store
            .v1_publication_receipt(&owner, copy.scope, [9; 32])
            .unwrap(),
        None
    );
    for unit in [&copy.manifest, &copy.payload] {
        copy.stage(&mut store, &owner, unit);
    }
    assert_eq!(
        store
            .publish_v1(&owner, copy.scope, &copy.entry(1, copy.head()))
            .unwrap(),
        Rejected(MissingMaterial)
    );
    let changed = copy.entry(
        1,
        Head::new(REVISION, copy.manifest.reference, vec![], None, [1; 20]).unwrap(),
    );
    assert!(matches!(
        store.publish_v1(&owner, copy.scope, &changed),
        Err(Error::Conflict)
    ));
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &overflow).unwrap(),
        Committed(overflow.hash(&copy.scope))
    );
}

#[test]
fn stale_publication_receipts_outlive_their_admission_window() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    copy.stage(&mut store, &owner, &copy.manifest);
    copy.stage(&mut store, &owner, &copy.payload);
    let first = copy.entry(1, copy.head());
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &first).unwrap(),
        Committed(first.hash(&copy.scope))
    );
    let stale = |id| copy.entry(id, copy.head());
    let mut pg = connect(db.url());
    pg.execute(
        "UPDATE service_state SET clock_floor = clock_floor + 120",
        &[],
    )
    .unwrap();
    for op in 2..=9 {
        assert_eq!(
            store.publish_v1(&owner, copy.scope, &stale(op)).unwrap(),
            Rejected(StaleState)
        );
    }
    pg.execute(
        "UPDATE service_state SET clock_floor = clock_floor + 3599",
        &[],
    )
    .unwrap();
    assert!(matches!(
        store.publish_v1(&owner, copy.scope, &stale(10)),
        Err(Error::Capacity(_))
    ));
    assert_eq!(
        store
            .v1_publication_receipt(&owner, copy.scope, [10; 32])
            .unwrap(),
        None
    );
    pg.execute(
        "UPDATE service_state SET clock_floor = clock_floor + 1",
        &[],
    )
    .unwrap();
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &stale(10)).unwrap(),
        Rejected(StaleState)
    );
    assert_eq!(
        store
            .v1_publication_receipt(&owner, copy.scope, [2; 32])
            .unwrap(),
        Some(Rejected(StaleState))
    );
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &stale(2)).unwrap(),
        Rejected(StaleState)
    );
    assert!(matches!(
        store.publish_v1(
            &owner,
            copy.scope,
            &copy.entry(
                2,
                Head::new(REVISION, copy.manifest.reference, vec![], None, [1; 20]).unwrap()
            )
        ),
        Err(Error::Conflict)
    ));
}

#[test]
fn receipt_write_failure_rolls_back_retention() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let (sender, mut events) = tokio::sync::mpsc::channel(2);
    store.set_analytics(sender);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    copy.stage(&mut store, &owner, &copy.manifest);
    copy.stage(&mut store, &owner, &copy.payload);
    let entry = copy.entry(1, copy.head());
    let mut pg = connect(db.url());
    pg.batch_execute(
        "ALTER TABLE workspace_log ADD CONSTRAINT refuse_receipt CHECK (FALSE) NOT VALID",
    )
    .unwrap();
    assert!(matches!(
        store.publish_v1(&owner, copy.scope, &entry),
        Err(Error::Database(_))
    ));
    assert!(events.is_empty());
    pg.batch_execute("ALTER TABLE workspace_log DROP CONSTRAINT refuse_receipt")
        .unwrap();
    assert_eq!(
        store
            .v1_publication_receipt(&owner, copy.scope, [1; 32])
            .unwrap(),
        None
    );
    assert_eq!(
        pg.query_one("SELECT count(*) FROM encrypted_objects WHERE retained", &[])
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &entry).unwrap(),
        Committed(entry.hash(&copy.scope))
    );
    assert_eq!(
        events.try_recv().unwrap(),
        situate_backend::AnalyticsEvent::CopyPublished
    );
}

#[test]
fn creator_log_and_committed_receipt_reject_corrupt_signed_state() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    for unit in [&copy.manifest, &copy.payload] {
        copy.stage(&mut store, &owner, unit);
    }
    let entry = copy.entry(1, copy.head());
    store.publish_v1(&owner, copy.scope, &entry).unwrap();
    let mut wrong_previous = entry.body().clone();
    let Transition::Publication { previous, .. } = &mut wrong_previous.transition else {
        unreachable!()
    };
    *previous = [7; 32];
    let wrong_previous = copy.sign(wrong_previous);
    let wrong_signature = SignedEntry::from_parts(entry.body().clone(), [0; 64]).unwrap();
    let wrong_operation = copy.entry(2, copy.head());
    let mut pg = connect(db.url());
    for (stored_entry, digest) in [
        (&entry, [0; 32]),
        (&wrong_previous, wrong_previous.hash(&copy.scope)),
        (&wrong_signature, wrong_signature.hash(&copy.scope)),
        (&wrong_operation, wrong_operation.hash(&copy.scope)),
    ] {
        pg.execute(
            "UPDATE workspace_log SET entry = $1, entry_hash = $2 WHERE counter = 1",
            &[&stored_entry.encode(), &digest.as_slice()],
        )
        .unwrap();
        assert!(matches!(
            store.read_v1_creator_log(&owner, copy.scope),
            Err(Error::CorruptData)
        ));
        assert!(matches!(
            store.v1_publication_receipt(&owner, copy.scope, [1; 32]),
            Err(Error::CorruptData)
        ));
        assert!(matches!(
            store.publish_v1(&owner, copy.scope, &entry),
            Err(Error::CorruptData)
        ));
    }
}

#[test]
fn retained_reads_fail_closed_on_corrupt_bytes_or_bindings() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    for unit in [&copy.manifest, &copy.payload] {
        copy.stage(&mut store, &owner, unit);
    }
    let entry = copy.entry(1, copy.head());
    let expected = store.publish_v1(&owner, copy.scope, &entry).unwrap();
    let id = copy.payload.reference.id;
    let mut pg = connect(db.url());
    pg.execute(
        "UPDATE encrypted_objects SET unit = set_byte(unit, 2, 2) WHERE id = $1",
        &[&id.as_slice()],
    )
    .unwrap();
    assert!(matches!(
        store.read_v1_retained_unit(&owner, copy.scope, id),
        Err(Error::CorruptData)
    ));
    assert!(
        store
            .read_v1_creator_log(&owner, copy.scope)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        store
            .v1_publication_receipt(&owner, copy.scope, [1; 32])
            .unwrap(),
        Some(expected)
    );
    pg.execute(
        "UPDATE encrypted_objects SET unit = $2 WHERE id = $1",
        &[&id.as_slice(), &copy.payload.bytes],
    )
    .unwrap();

    let corrupt = |store: &mut Store| {
        assert!(matches!(
            store.read_v1_retained_unit(&owner, copy.scope, copy.manifest.reference.id),
            Err(Error::CorruptData)
        ));
        assert!(matches!(
            store.inspect_v1_unit(&owner, copy.scope, copy.manifest.reference.id),
            Err(Error::CorruptData)
        ));
        assert!(matches!(
            store.read_v1_creator_log(&owner, copy.scope),
            Err(Error::CorruptData)
        ));
        assert!(matches!(
            store.v1_publication_receipt(&owner, copy.scope, [1; 32]),
            Err(Error::CorruptData)
        ));
        assert!(matches!(
            store.publish_v1(&owner, copy.scope, &entry),
            Err(Error::CorruptData)
        ));
    };
    pg.execute(
        "UPDATE encrypted_objects SET digest = decode(repeat('00', 32), 'hex') WHERE id = $1",
        &[&id.as_slice()],
    )
    .unwrap();
    corrupt(&mut store);
    pg.execute(
        "UPDATE encrypted_objects SET digest = $2, retained = FALSE, expires_at = 1 WHERE id = $1",
        &[&id.as_slice(), &copy.payload.reference.digest.as_slice()],
    )
    .unwrap();
    corrupt(&mut store);
    assert_eq!(store.expire_staged_batch().unwrap(), 0);
    assert_eq!(
        pg.query_one(
            "SELECT unit FROM encrypted_objects WHERE id = $1",
            &[&id.as_slice()]
        )
        .unwrap()
        .get::<_, Vec<u8>>(0),
        copy.payload.bytes
    );
    pg.execute(
        "DELETE FROM encrypted_objects WHERE id = $1",
        &[&id.as_slice()],
    )
    .unwrap();
    corrupt(&mut store);
}

#[test]
fn published_copy_preserves_expired_unit_bindings() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    let spare = seal(
        &copy.scope,
        NonZeroU64::MIN,
        &[3; 32],
        REVISION,
        UnitPosition::Payload(1),
        b"spare",
    )
    .unwrap();
    copy.stage(&mut store, &owner, &spare);
    let mut pg = connect(db.url());
    let id = spare.reference.id;
    pg.execute(
        "UPDATE encrypted_objects SET expires_at = 1 WHERE id = $1",
        &[&id.as_slice()],
    )
    .unwrap();
    assert_eq!(store.expire_staged_batch().unwrap(), 1);
    assert_eq!(store.expire_staged_batch().unwrap(), 0);
    let rows = |pg: &mut postgres::Client| {
        pg.query(
            "SELECT unit IS NULL FROM encrypted_objects WHERE id = $1",
            &[&id.as_slice()],
        )
        .unwrap()
    };
    assert!(rows(&mut pg)[0].get::<_, bool>(0));

    for unit in [&copy.manifest, &copy.payload] {
        copy.stage(&mut store, &owner, unit);
    }
    let entry = copy.entry(1, copy.head());
    let committed = store.publish_v1(&owner, copy.scope, &entry).unwrap();
    assert_eq!(store.expire_staged_batch().unwrap(), 0);
    assert!(rows(&mut pg)[0].get::<_, bool>(0));
    assert_eq!(
        store
            .v1_publication_receipt(&owner, copy.scope, [1; 32])
            .unwrap(),
        Some(committed)
    );
    let mut altered = spare.bytes.clone();
    *altered.last_mut().unwrap() ^= 1;
    assert!(matches!(
        store.put_v1_unit(&owner, copy.scope, None, id, &altered),
        Err(Error::Conflict)
    ));
    copy.stage(&mut store, &owner, &spare);
}

#[test]
fn corrupt_published_backlog_does_not_block_healthy_cleanup() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let mut published = [
        CopyFixture::new(&mut store, &owner, 1),
        CopyFixture::new(&mut store, &owner, 2),
    ];
    published.sort_by_key(|copy| *copy.scope.copy.as_bytes());
    let [corrupt, healthy] = published;
    let unused = |copy: &CopyFixture| {
        seal(
            &copy.scope,
            NonZeroU64::MIN,
            &[3; 32],
            REVISION,
            UnitPosition::Payload(1),
            b"unused",
        )
        .unwrap()
    };
    let corrupt_spare = unused(&corrupt);
    let healthy_spare = unused(&healthy);
    let publish = |store: &mut Store, copy: &CopyFixture, spare: &SealedUnit| {
        for unit in [&copy.manifest, &copy.payload, spare] {
            copy.stage(store, &owner, unit);
        }
        let entry = copy.entry(1, copy.head());
        store.publish_v1(&owner, copy.scope, &entry).unwrap();
        entry
    };
    let corrupt_entry = publish(&mut store, &corrupt, &corrupt_spare);
    let healthy_entry = publish(&mut store, &healthy, &healthy_spare);
    let provisional = CopyFixture::new(&mut store, &owner, 3);
    provisional.stage(&mut store, &owner, &provisional.manifest);
    let mut pg = connect(db.url());
    let bad_copy = Uuid::from_bytes(*corrupt.scope.copy.as_bytes()).to_string();
    let forged = SignedEntry::from_parts(corrupt_entry.body().clone(), [0; 64]).unwrap();
    pg.execute(
        "UPDATE workspace_log SET entry = $2, entry_hash = $3 WHERE copy_id = $1 AND counter = 1",
        &[
            &bad_copy,
            &forged.encode(),
            &forged.hash(&corrupt.scope).as_slice(),
        ],
    )
    .unwrap();
    pg.execute(
        "INSERT INTO encrypted_objects (copy_id, id, byte_length, digest, expires_at, uploader_id)
         SELECT copy_id, decode(lpad(to_hex(i), 64, '0'), 'hex'), 91, decode(repeat('00', 32), 'hex'), 1, creator_id
         FROM workspaces CROSS JOIN generate_series(1, 40) i WHERE copy_id = $1", &[&bad_copy],
    ).unwrap();
    pg.batch_execute("UPDATE encrypted_objects SET expires_at = 1 WHERE NOT retained")
        .unwrap();
    let usage = |pg: &mut postgres::Client| {
        pg.query_one("SELECT ciphertext_bytes FROM service_state", &[])
            .unwrap()
            .get::<_, i64>(0)
    };
    let before = usage(&mut pg);
    assert_eq!(store.expire_staged_batch().unwrap(), 2);
    assert_eq!(
        usage(&mut pg),
        before - provisional.manifest.bytes.len() as i64 - healthy_spare.bytes.len() as i64
    );
    assert_eq!(store.expire_staged_batch().unwrap(), 0);

    let row = pg
        .query_one(
            "SELECT count(*), count(unit) FROM encrypted_objects WHERE copy_id = $1",
            &[&bad_copy],
        )
        .unwrap();
    assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (43, 3));
    assert!(matches!(
        store.v1_publication_receipt(&owner, corrupt.scope, [1; 32]),
        Err(Error::CorruptData)
    ));
    assert_eq!(
        store
            .v1_publication_receipt(&owner, healthy.scope, [1; 32])
            .unwrap(),
        Some(Committed(healthy_entry.hash(&healthy.scope)))
    );
    assert_eq!(
        store
            .read_v1_retained_unit(&owner, healthy.scope, healthy.payload.reference.id)
            .unwrap(),
        Some(healthy.payload.bytes)
    );
    assert_eq!(
        store
            .inspect_v1_unit(&owner, healthy.scope, healthy_spare.reference.id)
            .unwrap(),
        None
    );
}

#[test]
fn ordinary_publication_fails_closed_for_restart_genesis() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let old = reserve(&mut store, &owner, 1);
    let mut successor = CopyFixture::new(&mut store, &owner, 2);
    for unit in [&successor.manifest, &successor.payload] {
        successor.stage(&mut store, &owner, unit);
    }
    let (entry, recovery) = genesis(
        successor.scope,
        owner.device_id().parse().unwrap(),
        10,
        Some(RestartBinding {
            old_copy: old.copy,
            old_tip: [6; 32],
            cutover_operation: [7; 32],
        }),
    );
    // Simulate an ordinary reservation incorrectly pointing to a valid restart genesis.
    let mut pg = connect(db.url());
    pg.execute(
        "WITH replaced AS (UPDATE workspace_log SET entry = $1, entry_hash = $3 WHERE counter = 0 RETURNING copy_id)
         UPDATE workspaces SET recovery_attachment = $2 FROM replaced WHERE workspaces.copy_id = replaced.copy_id",
        &[
            &entry.encode(),
            &attach(&recovery).encode(),
            &entry.hash(&successor.scope).as_slice(),
        ],
    )
    .unwrap();
    successor.genesis = entry;
    let publication = successor.entry(1, successor.head());
    assert!(matches!(
        store.publish_v1(&owner, successor.scope, &publication),
        Err(Error::CorruptData)
    ));
    assert_eq!(
        store
            .v1_publication_receipt(&owner, successor.scope, [1; 32])
            .unwrap(),
        None
    );
    assert_eq!(
        pg.query_one("SELECT count(*) FROM encrypted_objects WHERE retained", &[])
            .unwrap()
            .get::<_, i64>(0),
        0
    );
}
