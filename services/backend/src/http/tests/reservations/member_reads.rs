use super::*;

// Seed retained manifests and signed publications in bulk so setup does not warm the index.
async fn append_publications(
    url: &str,
    scope: Scope,
    first: SignedEntry,
    through: u64,
) -> SignedEntry {
    let url = url.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut pg = fixture_database::connect(&url);
        let mut tx = pg.transaction().unwrap();
        let key = Ed25519KeyPair::from_seed_unchecked(&[1; 32]).unwrap();
        let actor = first.body().actor;
        let copy = uuid::Uuid::from_bytes(*scope.copy.as_bytes()).to_string();
        let start = first.body().counter();
        let Transition::Publication { head, .. } = &first.body().transition else {
            panic!("expected publication")
        };
        let mut base = head.git_target();
        let mut latest = first;
        let mut operations = Vec::new();
        let mut hashes = Vec::new();
        let mut entries = Vec::new();
        let mut ids = Vec::new();
        let mut digests = Vec::new();
        let mut units = Vec::new();
        for n in (start + 1)..=through {
            let mut revision = [0; 32];
            revision[..8].copy_from_slice(&n.to_le_bytes());
            let manifest = seal(
                &scope, NonZeroU64::MIN, &[1; 32], revision, UnitPosition::Manifest, b"inventory",
            ).unwrap();
            let target = revision[..20].try_into().unwrap();
            latest = EntryBody {
                actor,
                operation: revision,
                transition: Transition::Publication {
                    counter: NonZeroU64::new(n).unwrap(),
                    previous: latest.hash(&scope),
                    head: Head::new(revision, manifest.reference, vec![], Some(base), target).unwrap(),
                },
            }.sign(&scope, &key).unwrap();
            base = target;
            operations.push(revision.to_vec());
            hashes.push(latest.hash(&scope).to_vec());
            entries.push(latest.encode());
            ids.push(manifest.reference.id.to_vec());
            digests.push(manifest.reference.digest.to_vec());
            units.push(manifest.bytes);
        }
        tx.execute("INSERT INTO encrypted_objects (copy_id, id, byte_length, digest, expires_at, unit, uploader_id, retained)
            SELECT copy_id, id, octet_length(unit), digest, 1, unit, creator_id, true
            FROM workspaces CROSS JOIN unnest($2::bytea[], $3::bytea[], $4::bytea[]) AS u(id,digest,unit)
            WHERE copy_id = $1", &[&copy, &ids, &digests, &units]).unwrap();
        tx.execute("UPDATE service_state SET ciphertext_bytes = ciphertext_bytes + $1", &[&units.iter().map(|u| u.len() as i64).sum::<i64>()]).unwrap();
        tx.execute("INSERT INTO workspace_log (copy_id, counter, kind, device_id, operation, entry_hash, entry)
            SELECT copy_id, n + $5::bigint, 'publish', creator_id, operation, hash, entry
            FROM workspaces CROSS JOIN unnest($2::bytea[], $3::bytea[], $4::bytea[]) WITH ORDINALITY AS l(operation,hash,entry,n)
            WHERE copy_id = $1", &[&copy, &operations, &hashes, &entries, &(start as i64)]).unwrap();
        tx.commit().unwrap();
        latest
    }).await.unwrap()
}

async fn verifying(response: Response) {
    assert_eq!(response.headers().get(header::CONTENT_LENGTH).unwrap(), "0");
    assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
    assert!(!response.headers().contains_key(header::CONTENT_TYPE));
    empty(response, StatusCode::ACCEPTED).await;
}

#[test]
fn a_warm_member_index_cannot_authorize_a_write_at_an_externally_superseded_tip() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let (scope, first, _, _) = management::published_copy(&state, &app, &owner, [1; 32]).await;
        let poll = RecoveryLogRequest::new(scope, Some(first.hash(&scope)), 1, None).unwrap();
        let response = call_records(&app, Some(&owner), CBOR, poll.encode()).await;
        assert_eq!(response.status(), StatusCode::OK);

        let committed = append_publications(url, scope, first, 2).await;
        let mut stale = committed.body().clone();
        stale.operation = [99; 32];
        let key = Ed25519KeyPair::from_seed_unchecked(&[1; 32]).unwrap();
        let request =
            PublicationRequest::publish(scope, stale.sign(&scope, &key).unwrap()).unwrap();
        assert_eq!(
            publication_reply(&app, &owner, &request).await,
            EntryReceipt::Rejected(ReservationRejection::StaleState)
        );
        let response = call_records(&app, Some(&owner), CBOR, poll.encode()).await;
        let bytes = to_bytes(response.into_body(), MAX_RECOVERY_LOG_BYTES)
            .await
            .unwrap();
        let page = RecoveryLogPage::decode(poll, &bytes, None).unwrap();
        assert_eq!(page.tip, committed.hash(&scope));
        assert_eq!(page.entries, [(committed, None)]);
    });
}

#[test]
fn a_cold_member_page_resumes_without_exposing_a_partial_tip_or_preserving_access() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let stranger = sign_in(&app, &state, EMAIL, 2).await;
        let (scope, first, _, _) = management::published_copy(&state, &app, &owner, [1; 32]).await;
        let initial = append_publications(url, scope, first, 2052).await;
        let request = RecoveryLogRequest::new(scope, initial.body().previous(), 1, None).unwrap();
        verifying(call_records(&app, Some(&owner), CBOR, request.encode()).await).await;
        empty(
            call_records(&app, Some(&stranger), CBOR, request.encode()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        empty(
            sign_out(&app, Some(&format!("Bearer {owner}"))).await,
            StatusCode::NO_CONTENT,
        )
        .await;
        empty(
            call_records(&app, Some(&owner), CBOR, request.encode()).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
        end_email_cooldown(&state, url, EMAIL).await;
        let renewed = sign_in(&app, &state, EMAIL, 1).await;
        let latest = append_publications(url, scope, initial.clone(), 2055).await;
        for _ in 0..12 {
            let response = call_records(&app, Some(&renewed), CBOR, request.encode()).await;
            if response.status() == StatusCode::ACCEPTED {
                verifying(response).await;
                continue;
            }
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), MAX_RECOVERY_LOG_BYTES)
                .await
                .unwrap();
            let page = RecoveryLogPage::decode(request, &bytes, None).unwrap();
            assert_eq!(page.tip, latest.hash(&scope));
            assert_eq!(page.entries, [(initial, None)]);
            return;
        }
        panic!("member replay did not finish");
    });
}

#[test]
fn cold_poll_rejects_changed_target_and_damaged_anchor() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let (scope, first, _, _) = management::published_copy(&state, &app, &owner, [1; 32]).await;
        let fifth = append_publications(url, scope, first, 5).await;
        let anchor = fifth.hash(&scope);
        let tip = append_publications(url, scope, fifth, 2052)
            .await
            .hash(&scope);
        let request = RecoveryLogRequest::new(scope, Some(anchor), 1, None).unwrap();
        verifying(call_records(&app, Some(&owner), CBOR, request.encode()).await).await;
        let modify = async |counter: i64, hash: [u8; 32]| {
            let url = url.to_owned();
            tokio::task::spawn_blocking(move || {
                assert_eq!(
                    fixture_database::connect(&url)
                        .execute(
                            "UPDATE workspace_log SET entry_hash = $1 WHERE counter = $2",
                            &[&hash.as_slice(), &counter]
                        )
                        .unwrap(),
                    1
                );
            })
            .await
            .unwrap();
        };
        modify(2052, [0; 32]).await;
        empty(
            call_records(&app, Some(&owner), CBOR, request.encode()).await,
            StatusCode::INTERNAL_SERVER_ERROR,
        )
        .await;
        modify(2052, tip).await;
        modify(5, [0; 32]).await;
        for _ in 0..12 {
            let response = call_records(&app, Some(&owner), CBOR, request.encode()).await;
            if response.status() == StatusCode::ACCEPTED {
                verifying(response).await;
                continue;
            }
            empty(response, StatusCode::INTERNAL_SERVER_ERROR).await;
            return;
        }
        panic!("member replay did not check the anchor");
    });
}

#[test]
fn readers_require_the_initialized_service_namespace() {
    let primary = fixture_database::TestDatabase::new();
    let other = fixture_database::TestDatabase::new();
    let store = Store::open_for_service(primary.url(), true).unwrap();
    assert!(matches!(
        store.open_record_reader(other.url()),
        Err(Error::UninitializedStore)
    ));
    let _other = Store::open(other.url(), true).unwrap();
    let account = LocalAccount {
        store,
        auth: AccountAuth::new([42; 32]),
        mail: Inbox::default(),
    };
    assert!(matches!(
        ServiceState::open(account, other.url()),
        Err(Error::IncompatibleStore)
    ));
}

#[test]
fn published_polls_use_independent_connections_and_recheck_termination() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let (slow, publication, _, _) =
            management::published_copy(&state, &app, &owner, [1; 32]).await;
        let (fast, entry, _, _) = management::published_copy(&state, &app, &owner, [2; 32]).await;
        let blocked = RecoveryLogRequest::new(slow, None, 1, None).unwrap();
        let poll = RecoveryLogRequest::new(fast, Some(entry.hash(&fast)), 1, None).unwrap();
        let copy = uuid::Uuid::from_bytes(*slow.copy.as_bytes());
        // Block only the selected copy's signed genesis lookup, not session checks or other copies.
        let (observed, release, blocker) = block_query(
            url,
            format!(
                "ALTER TABLE sync.workspaces RENAME TO originals;
                CREATE VIEW sync.workspaces AS SELECT copy_id, account_id, creator_id, creation_id,
                    reservation_expires_at, workspace_name, deleted,
                    CASE WHEN copy_id = '{copy}' AND current_setting('default_transaction_read_only') = 'on' THEN
                        (SELECT w.recovery_attachment FROM pg_advisory_xact_lock(724))
                    ELSE recovery_attachment END AS recovery_attachment FROM sync.originals w;
                SELECT pg_advisory_lock(724)"
            ),
        )
        .await;

        let account = state.lock().await;
        let first = tokio::spawn({
            let app = app.clone();
            let owner = owner.clone();
            async move { call_records(&app, Some(&owner), CBOR, blocked.encode()).await }
        });
        observed.await.unwrap();
        let result = tokio::time::timeout(Duration::from_secs(3), async {
            let response = call_records(&app, Some(&owner), CBOR, poll.encode()).await;
            drop(account);
            let retry = PublicationRequest::publish(slow, publication.clone()).unwrap();
            assert_eq!(
                publication_reply(&app, &owner, &retry).await,
                EntryReceipt::Committed {
                    entry_hash: publication.hash(&slow),
                }
            );
            response
        })
        .await;
        release.send(()).unwrap();
        blocker.await.unwrap();
        assert_eq!(first.await.unwrap().status(), StatusCode::OK);
        let response = result.expect("independent poll waited for a busy connection");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), MAX_RECOVERY_LOG_BYTES)
            .await
            .unwrap();
        let page = RecoveryLogPage::decode(poll, &bytes, None).unwrap();
        assert_eq!(page.tip, entry.hash(&fast));
        assert!(page.entries.is_empty());
        empty(
            sign_out(&app, Some(&format!("Bearer {owner}"))).await,
            StatusCode::NO_CONTENT,
        )
        .await;
        let revoked = call_records(&app, Some(&owner), CBOR, poll.encode()).await;
        assert_eq!(revoked.headers()[header::WWW_AUTHENTICATE], "Bearer");
        empty(revoked, StatusCode::UNAUTHORIZED).await;
    });
}

async fn block_query(
    url: &str,
    sql: String,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    std::sync::mpsc::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let (ready, start) = tokio::sync::oneshot::channel();
    let (waiting, observed) = tokio::sync::oneshot::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let url = url.to_owned();
    let blocker = tokio::task::spawn_blocking(move || {
        let mut pg = fixture_database::connect(&url);
        pg.batch_execute(&sql).unwrap();
        ready.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !pg
            .query_one(
                "SELECT EXISTS (SELECT FROM pg_stat_activity WHERE datname = current_database()
                AND pg_backend_pid() = ANY(pg_blocking_pids(pid)))",
                &[],
            )
            .unwrap()
            .get::<_, bool>(0)
        {
            assert!(
                std::time::Instant::now() < deadline,
                "member read never reached the database"
            );
            std::thread::yield_now();
        }
        waiting.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(4)).unwrap();
    });
    start.await.unwrap();

    (observed, release, blocker)
}

#[test]
fn sign_out_allows_an_authorized_snapshot_to_finish_but_denies_the_next_poll() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let (scope, _, _, _) = management::published_copy(&state, &app, &owner, [1; 32]).await;
        let poll = RecoveryLogRequest::new(scope, None, 1, None).unwrap();
        let (observed, release, blocker) = block_query(
            url,
            "BEGIN; LOCK TABLE sync.workspace_log IN ACCESS EXCLUSIVE MODE".into(),
        )
        .await;
        let bytes = poll.encode();
        let request = tokio::spawn({
            let app = app.clone();
            let owner = owner.clone();
            async move { call_records(&app, Some(&owner), CBOR, bytes).await }
        });
        observed.await.unwrap();
        empty(
            sign_out(&app, Some(&format!("Bearer {owner}"))).await,
            StatusCode::NO_CONTENT,
        )
        .await;
        release.send(()).unwrap();
        blocker.await.unwrap();
        assert_eq!(request.await.unwrap().status(), StatusCode::OK);
        empty(
            call_records(&app, Some(&owner), CBOR, poll.encode()).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
    });
}

#[test]
fn reader_wait_times_out_without_using_the_writer() {
    fixture(async |state| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let (scope, _, _, _) = management::published_copy(&state, &app, &owner, [1; 32]).await;
        let request = RecoveryLogRequest::new(scope, None, 1, None).unwrap();
        let _first = state.readers[0].lock().await;
        let _second = state.readers[1].lock().await;
        tokio::time::pause();
        empty(
            call_records(&app, Some(&owner), CBOR, request.encode()).await,
            StatusCode::REQUEST_TIMEOUT,
        )
        .await;
    });
}
