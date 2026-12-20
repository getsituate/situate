use super::*;

// Preload intermediate signed heads in one transaction per interval. Measured calls
// still use the store, including signature verification and quota accounting.
// The encrypted bodies model sizes, not a restorable client inventory.
#[test]
#[ignore = "release-mode aging probe; requires a disposable PostgreSQL test runner"]
fn measure_aged_copies() {
    for incremental in [false, true] {
        measure(incremental);
    }
}

fn measure(incremental: bool) {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let copy = CopyFixture::new(&mut store, &owner, 1);
    let scope = copy.scope;
    let id = Uuid::from_bytes(*scope.copy.as_bytes()).to_string();
    let mut pg = connect(db.url());
    let mut previous = copy.genesis.hash(&scope);
    let mut following = 0;
    let mut payload = vec![];
    let mut tx = pg.transaction().unwrap();
    let mut bytes = 0_i64;
    let mut retired = 0;
    let mut uploaded = 0;
    let mut n = 0_u64;
    let mut batch = Vec::new();
    let mut base = None;
    let end = if incremental { 8256 } else { 5 * 365 * 75 };
    while n < end {
        n += 1;
        let mut revision = [0; 32];
        revision[..8].copy_from_slice(&n.to_le_bytes());
        let build = |position, len| {
            seal(
                &scope,
                NonZeroU64::MIN,
                &[3; 32],
                revision,
                position,
                &vec![7; len],
            )
            .unwrap()
        };
        let mut fresh = vec![];
        if n == 1 {
            for i in 0..if incremental { 4 } else { 1 } {
                let unit = build(UnitPosition::Payload(i), 4096);
                payload.push(unit.reference);
                fresh.push(unit);
            }
        }
        if incremental {
            if n > 1 && (n - 1).is_multiple_of(128) {
                payload.truncate(4);
            }
            let unit = build(UnitPosition::Payload(4 + (n - 1) % 128), 1024);
            payload.push(unit.reference);
            fresh.push(unit);
        }
        let manifest = build(UnitPosition::Manifest, 512 + 120 * payload.len());
        let mut refs = payload.clone();
        refs.sort_by_key(|r| r.id);
        // Synthetic object IDs exercise the signed range, not client Git ancestry.
        let target: [u8; 20] = revision[..20].try_into().unwrap();
        let head = Head::new(revision, manifest.reference, refs)
            .unwrap()
            .with_git_range(base, target)
            .unwrap();
        base = Some(target);
        fresh.push(manifest);
        let entry = copy.sign(EntryBody {
            actor: copy.genesis.body().actor,
            operation: revision,
            transition: Transition::Publication {
                counter: NonZeroU64::new(n).unwrap(),
                previous,
                head,
            },
        });
        let hash = entry.hash(&scope);
        let encoded = entry.encode();
        let next_size = following + if n > 1 { encoded.len() } else { 0 };
        let measure = matches!(
            n,
            1 | 250 | 1000 | 2500 | 3200 | 3201 | 3256 | 5000 | 8192 | 8193 | 8256 | 65537
        ) || n >= end - 1;
        if measure || batch.len() >= 512 {
            preload(&mut tx, &id, owner.device_id(), &mut batch);
        }
        if measure {
            tx.execute(
                "UPDATE service_state SET ciphertext_bytes = ciphertext_bytes + $1",
                &[&bytes],
            )
            .unwrap();
            bytes = 0;
            tx.commit().unwrap();
            let start = Instant::now();
            for unit in &fresh {
                copy.stage(&mut store, &owner, unit);
            }
            let stage_ms = millis(start);
            let start = Instant::now();
            let outcome = store.publish_v1(&owner, scope, &entry).unwrap();
            let publish_ms = millis(start);
            assert_eq!(outcome, Committed(hash));
            if incremental && n > 1 && (n - 1).is_multiple_of(128) {
                retired += 128;
            }
            let started = Instant::now();
            let mut idle = 0;
            while retired > 0 {
                let removed = store.collect_v1_retired_payloads().unwrap();
                if removed == 0 {
                    idle += 1;
                } else {
                    idle = 0;
                }
                assert!(idle < 2 && removed <= retired);
                retired -= removed;
            }
            let gc_ms = millis(started);
            let mut polls = vec![];
            for _ in 0..5 {
                let start = Instant::now();
                let page = store
                    .read_v1_member_log(&owner, scope, Some(hash), 1)
                    .unwrap();
                polls.push(millis(start));
                assert_eq!(page.tip.hash, hash);
                assert!(page.entries.is_empty());
            }
            polls.sort_by(f64::total_cmp);
            let start = Instant::now();
            let last = fresh.last().unwrap();
            assert_eq!(
                store
                    .read_v1_retained_unit(&owner, scope, last.reference.id)
                    .unwrap()
                    .as_ref(),
                Some(&last.bytes)
            );
            let get_ms = millis(start);
            let row = pg.query_one("SELECT sum(octet_length(unit)), count(*), count(unit),
                (SELECT ciphertext_bytes FROM service_state), pg_total_relation_size('encrypted_objects') + pg_total_relation_size('workspace_log'),
                (SELECT sum(octet_length(entry)) FROM workspace_log WHERE counter > 1)
                FROM encrypted_objects", &[]).unwrap();
            let charged: i64 = row.get(3);
            assert_eq!(row.get::<_, i64>(0), charged);
            assert_eq!(
                row.get::<_, Option<i64>>(5).unwrap_or_default(),
                next_size as i64
            );
            let physical: i64 = row.get(4);
            let rows: i64 = row.get(1);
            let live: i64 = row.get(2);
            assert_eq!(live, n as i64 + payload.len() as i64);
            eprintln!(
                "AGE incremental={incremental} n={n} refs={} poll_ms={:.1} range={:.1}-{:.1} stage_ms={stage_ms:.1} publish_ms={publish_ms:.1} get_ms={get_ms:.1} gc_ms={gc_ms:.1} log={next_size} db={physical} charged={charged} rows={rows} live={live} uploaded={}",
                payload.len(),
                polls[2],
                polls[0],
                polls[4],
                uploaded + fresh.iter().map(|u| u.bytes.len()).sum::<usize>()
            );
            if n == end || (incremental && matches!(n, 1 | 1000 | 3200)) {
                measure_readers(&db, &owner, scope, hash, n);
            }
            tx = pg.transaction().unwrap();
        } else if !incremental {
            let unit = fresh.pop().unwrap();
            assert!(fresh.is_empty());
            bytes += unit.bytes.len() as i64;
            uploaded += unit.bytes.len();
            batch.push((n as i64, revision, hash, encoded, unit));
        } else {
            if (n - 1).is_multiple_of(128) {
                let keep: Vec<_> = payload[..4].iter().map(|r| r.id.as_slice()).collect();
                retired += tx.execute("UPDATE encrypted_objects SET retired_at = 1 WHERE compactable AND retired_at IS NULL AND NOT (id = ANY($1))", &[&keep]).unwrap();
            }
            for (index, unit) in fresh.iter().enumerate() {
                let r = unit.reference;
                tx.execute("INSERT INTO encrypted_objects (copy_id,id,byte_length,digest,expires_at,unit,uploader_id,retained,compactable)
                    VALUES ($1,$2,$3,$4,1,$5,$6,true,$7)", &[&id,&r.id.as_slice(),&(r.byte_length() as i32),&r.digest.as_slice(),&unit.bytes,&owner.device_id(),&(index + 1 < fresh.len())]).unwrap();
                bytes += r.byte_length() as i64;
            }
            tx.execute("INSERT INTO workspace_log (copy_id,counter,kind,device_id,operation,entry_hash,entry)
                VALUES ($1,$2,'publish',$3,$4,$5,$6)", &[&id,&(n as i64),&owner.device_id(),&revision.as_slice(),&hash.as_slice(),&encoded]).unwrap();
        }
        uploaded += fresh.iter().map(|u| u.bytes.len()).sum::<usize>();
        previous = hash;
        following = next_size;
    }
    assert!(!incremental || following > 16 * 1024 * 1024);
}

type Publication = (i64, [u8; 32], [u8; 32], Vec<u8>, SealedUnit);

fn preload(
    tx: &mut postgres::Transaction<'_>,
    copy: &str,
    owner: &str,
    batch: &mut Vec<Publication>,
) {
    if batch.is_empty() {
        return;
    }
    let counters: Vec<_> = batch.iter().map(|p| p.0).collect();
    let operations: Vec<_> = batch.iter().map(|p| p.1.as_slice()).collect();
    let hashes: Vec<_> = batch.iter().map(|p| p.2.as_slice()).collect();
    let entries: Vec<_> = batch.iter().map(|p| p.3.as_slice()).collect();
    tx.execute("INSERT INTO workspace_log (copy_id,counter,kind,device_id,operation,entry_hash,entry)
        SELECT $1,n,'publish',$2,op,hash,entry FROM unnest($3::bigint[],$4::bytea[],$5::bytea[],$6::bytea[]) AS log(n,op,hash,entry)",
        &[&copy,&owner,&counters,&operations,&hashes,&entries]).unwrap();
    let ids: Vec<_> = batch.iter().map(|p| p.4.reference.id.as_slice()).collect();
    let digests: Vec<_> = batch
        .iter()
        .map(|p| p.4.reference.digest.as_slice())
        .collect();
    let units: Vec<_> = batch.iter().map(|p| p.4.bytes.as_slice()).collect();
    tx.execute("INSERT INTO encrypted_objects (copy_id,id,byte_length,digest,expires_at,unit,uploader_id,retained)
        SELECT $1,id,octet_length(unit),digest,1,unit,$2,true FROM unnest($3::bytea[],$4::bytea[],$5::bytea[]) AS manifests(id,digest,unit)",
        &[&copy,&owner,&ids,&digests,&units]).unwrap();
    batch.clear();
}

fn measure_readers(db: &TestDatabase, owner: &Session, scope: Scope, tip: [u8; 32], n: u64) {
    let mut stores: Vec<_> = (0..8)
        .map(|_| Store::open(db.url(), false).unwrap())
        .collect();
    let barrier = &Barrier::new(stores.len());
    let mut durations = thread::scope(|s| {
        let tasks: Vec<_> = stores
            .iter_mut()
            .map(|store| {
                s.spawn(move || {
                    barrier.wait();
                    let start = Instant::now();
                    let page = store
                        .read_v1_member_log(owner, scope, Some(tip), 1)
                        .unwrap();
                    assert!(page.entries.is_empty());
                    assert_eq!(page.tip.hash, tip);
                    millis(start)
                })
            })
            .collect();
        tasks
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    durations.sort_by(f64::total_cmp);
    eprintln!("BURST n={n} polls_ms={durations:.1?}");
    let start = Instant::now();
    let mut pages = 0;
    let mut count = 0;
    let mut anchor = None;
    while anchor != Some(tip) {
        let page = stores[0]
            .read_v1_member_log(owner, scope, anchor, 128)
            .unwrap();
        assert_eq!(page.tip.hash, tip);
        for (entry, _) in &page.entries {
            assert_eq!(entry.body().counter(), count);
            count += 1;
        }
        anchor = Some(page.entries.last().unwrap().0.hash(&scope));
        pages += 1;
    }
    assert_eq!(count, n + 1);
    eprintln!("HISTORY n={n} pages={pages} total_ms={:.1}", millis(start));
}

fn millis(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}
