use situate_sync_protocol::{
    AccountScope, CreatorLogPage, EntryReceipt, GenesisAttachment, GenesisReceipt,
    GenesisSubmission, OpenRecoveryRequest, RecoveryAdmissionRequest, RecoveryLogRequest,
    RecoveryRecord, ReservationReceipt, Scope, SessionIdentity, SignedEntry, UuidV4,
};

use super::*;
use crate::sync_account::records::RecordError;

#[cfg(any(target_os = "macos", windows))]
mod account_deletion;
mod catalog;
mod creator;
mod management;
mod pairing;

#[path = "../../../upload/publication/tls_tests.rs"]
mod publication;
mod recovery;
mod replacement;
mod restart;
#[cfg(any(target_os = "macos", windows))]
mod verified_cache;

const NAMESPACE: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const ACCOUNT: &str = "00112233445546778899aabbccddeeff";
const DEVICE: &str = "123456789abc4def80123456789abcde";
const COPY: &str = "12223242425242728292a2b2c2d2e2f2";

fn unhex(hex: &str) -> Vec<u8> {
    let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty());
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn vector(name: &str) -> &'static str {
    fixture(
        include_str!(
            "../../../../../../../../services/backend/sync-protocol/tests/vectors/log_v1.txt"
        ),
        name,
    )
}

fn fixture(source: &'static str, name: &str) -> &'static str {
    source
        .lines()
        .find_map(|line| {
            let (key, hex) = line.split_once(' ')?;
            (key == name).then_some(hex)
        })
        .unwrap()
}

fn fixture_client(launch: &Value, ca: &str, namespace: &str) -> Client {
    let url = format!("https://127.0.0.1:{}", launch["port"].as_u64().unwrap());
    let http = LocalHttp::from_handoff(Some(&url), launch[ca].as_str(), Some(namespace)).unwrap();
    Client::new(http, b"worktree-a")
}

async fn sign_in(
    fixture: &mut TlsFixture,
    authority: &str,
    client: &Client,
    data: &Path,
    vault: &TestVault,
) -> Value {
    request_tls_challenge(fixture, &format!("{authority} code"), client, data, vault).await;
    let (result, observed) = fixture
        .run(
            &format!("{authority} verify"),
            client.execute(data, vault, verify(ADDRESS, CHALLENGE)),
        )
        .await;
    assert_eq!(result, Ok(Reply::SignedIn));
    observed
}

async fn exchange_record<T>(
    fixture: &mut TlsFixture,
    request: &str,
    response: &[u8],
    operation: impl Future<Output = T>,
) -> T {
    let mut reply = String::new();
    for byte in response {
        write!(reply, "{byte:02x}").unwrap();
    }
    let (result, observed) = fixture
        .run(
            &format!(
                "a records {request} {}",
                if reply.is_empty() { "-" } else { &reply }
            ),
            operation,
        )
        .await;
    assert_eq!(observed, json!({"recordRequest": true}));
    result
}

fn canonical_reply(hex: &str) -> Vec<u8> {
    record_reply(&unhex(hex))
}

fn record_reply(body: &[u8]) -> Vec<u8> {
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.situate.sync+cbor\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ).into_bytes();
    response.extend_from_slice(body);
    response
}

#[cfg(any(target_os = "macos", windows))]
#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn local_preparation_releases_the_account_and_cannot_switch_bearers() {
    use situate_sync_protocol::{ReservationRequest, ReservationResponse};

    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let scope = Scope::decode(&unhex(vector("scope"))).unwrap();
    let device = UuidV4::from_bytes(unhex(DEVICE).try_into().unwrap()).unwrap();
    let identify = ReservationRequest::Identify {
        service: scope.service,
    };
    let identity = ReservationResponse::Identity(SessionIdentity {
        account: scope.account,
        device,
    });
    let packet: String = identify
        .encode()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let records = exchange_record(
        &mut tls,
        &packet,
        &record_reply(&identity.encode(identify).unwrap()),
        client
            .records(data.path(), vault.clone(), ADDRESS)
            .unwrap()
            .select_owner(scope, device),
    )
    .await
    .unwrap();

    let result = records
        .prepare_unlocked(|| {
            let _other = client
                .lock(data.path())
                .expect("foreground action can acquire the account");
            Ok::<_, ()>(42)
        })
        .await;
    assert_eq!(result, Ok(Ok(42)));
    assert!(matches!(client.lock(data.path()), Err(Reason::Busy)));

    let key = format!(
        "{}:bearer",
        client.account_scope(&canonical_email(ADDRESS).unwrap())
    );
    let replacement = [9; 32];
    let result = records
        .prepare_unlocked(|| {
            let _other = client.lock(data.path()).unwrap();
            vault.write(&key, &replacement).unwrap();
            Ok::<_, ()>(())
        })
        .await;
    assert_eq!(result, Err(RecordError::SessionExpired));
    assert_eq!(vault.read(&key).unwrap(), Some(replacement));
    assert!(client.lock(data.path()).is_ok());
    tls.stop().await;
}

#[cfg(any(target_os = "macos", windows))]
#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn dispatch_guard_rechecks_an_already_selected_owner() {
    use std::sync::atomic::{AtomicBool, Ordering};

    use situate_sync_protocol::{ReservationRequest, ReservationResponse};

    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let scope = Scope::decode(&unhex(vector("scope"))).unwrap();
    let device = UuidV4::from_bytes(unhex(DEVICE).try_into().unwrap()).unwrap();
    let open = AtomicBool::new(false);
    let allowed = || open.load(Ordering::Acquire);
    let guarded = || {
        client
            .records(data.path(), vault.clone(), ADDRESS)
            .unwrap()
            .with_dispatch_check(&allowed)
            .unwrap()
    };
    assert!(matches!(
        guarded().select_owner(scope, device).await,
        Err(RecordError::AdmissionClosed)
    ));

    open.store(true, Ordering::Release);
    let identify = ReservationRequest::Identify {
        service: scope.service,
    };
    let identity = ReservationResponse::Identity(SessionIdentity {
        account: scope.account,
        device,
    });
    let mut packet = String::new();
    for byte in identify.encode() {
        write!(packet, "{byte:02x}").unwrap();
    }
    let records = exchange_record(
        &mut tls,
        &packet,
        &record_reply(&identity.encode(identify).unwrap()),
        guarded().select_owner(scope, device),
    )
    .await
    .unwrap();
    open.store(false, Ordering::Release);
    let request = RecoveryLogRequest::new(scope, None, 128, None).unwrap();
    assert!(matches!(
        records.read_recovery_log(request, None).await,
        Err(RecordError::AdmissionClosed)
    ));
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn transports_bound_recovery_records_without_retrying_an_admission() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = client.records(data.path(), vault, ADDRESS).unwrap();
    let wire = |name| {
        fixture(
            include_str!(
                "../../../../../../../../services/backend/sync-protocol/tests/vectors/recovery_wire_v1.txt"
            ),
            name,
        )
    };
    let request = OpenRecoveryRequest::decode(&unhex(wire("open"))).unwrap();
    let before_open = std::time::Instant::now();
    let opened = exchange_record(
        &mut tls,
        wire("open"),
        &canonical_reply(wire("opening")),
        records.open_recovery(request.scope, request.recipient),
    )
    .await
    .unwrap();
    assert!((before_open..=std::time::Instant::now()).contains(&opened.received_at));
    assert_eq!(opened.challenge.recipient, request.recipient);
    let attachment = GenesisAttachment {
        record: opened.record,
        ciphertext: &opened.ciphertext,
    };
    attachment.verify_ciphertext(&request.scope).unwrap();

    let log_request =
        RecoveryLogRequest::new(request.scope, None, 128, Some(opened.challenge.id)).unwrap();
    let log = exchange_record(
        &mut tls,
        wire("candidate_log"),
        &canonical_reply(wire("full_page")),
        records.read_recovery_log(log_request, Some(opened.challenge.pin)),
    )
    .await
    .unwrap();
    assert_eq!(log.tip, opened.challenge.pin);
    assert_eq!(log.entries.len(), 2);

    let admission = |name| {
        fixture(
            include_str!(
                "../../../../../../../../services/backend/sync-protocol/tests/vectors/recovery_admission_v1.txt"
            ),
            name,
        )
    };
    let submitted = RecoveryAdmissionRequest::decode(&unhex(admission("submit"))).unwrap();
    let entry = submitted.entry().unwrap();
    assert_eq!(
        exchange_record(
            &mut tls,
            admission("submit"),
            &[],
            records.submit_recovery_admission(submitted.scope(), entry.clone()),
        )
        .await,
        Err(RecordError::Indeterminate)
    );
    assert_eq!(
        exchange_record(
            &mut tls,
            admission("lookup"),
            &canonical_reply(admission("lookup_pending")),
            records.read_recovery_receipt(submitted.scope(), submitted.operation()),
        )
        .await,
        Ok(EntryReceipt::NotRecorded)
    );
    tls.stop().await;
}

#[test]
fn native_creator_log_requires_a_complete_page() {
    let scope = Scope::decode(&unhex(vector("scope"))).unwrap();
    let request = crate::sync_account::records::creator_log_request(scope);
    assert_eq!(request.encode(), unhex(vector("genesis_read_log")));
    assert!(CreatorLogPage::decode(request, &unhex(vector("published_log_first_page"))).is_err());
    let full = CreatorLogPage::decode(request, &unhex(vector("published_log"))).unwrap();
    assert!(full.genesis.is_some());
    assert_eq!(
        full.publication.unwrap().hash(&scope).as_slice(),
        unhex(vector("publication_hash"))
    );
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn posts_typed_records_and_never_resolves_an_uncertain_mutation_by_retrying() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let mut fixture = TlsFixture::start(pki.path());
    let launch = fixture.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut fixture, "a", &client, data.path(), &vault).await;
    let records = client.records(data.path(), vault.clone(), ADDRESS).unwrap();

    let identify = format!("8401835820{NAMESPACE}f6f61834");
    let identity = format!("{identify}8250{ACCOUNT}50{DEVICE}");
    let request = format!("{identify}80");
    let scope = Scope::decode(&unhex(vector("scope"))).unwrap();
    let account = AccountScope {
        service: scope.service,
        account: scope.account,
    };
    assert_eq!(
        exchange_record(
            &mut fixture,
            &request,
            &canonical_reply(&identity),
            records.identify()
        )
        .await,
        Ok(SessionIdentity {
            account: scope.account,
            device: UuidV4::from_bytes(unhex(DEVICE).try_into().unwrap()).unwrap()
        })
    );

    let wrong = identity.replacen(NAMESPACE, &"7a".repeat(32), 1);
    assert_eq!(
        exchange_record(
            &mut fixture,
            &request,
            &canonical_reply(&wrong),
            records.identify()
        )
        .await,
        Err(RecordError::ReadFailed)
    );
    assert_eq!(
        exchange_record(
            &mut fixture,
            &request,
            &canonical_reply(&identity),
            records.identify()
        )
        .await
        .unwrap()
        .account,
        scope.account
    );

    let wrong_scope = AccountScope {
        service: [0x7a; 32],
        ..account
    };
    assert_eq!(
        records.reserve(wrong_scope, [b'R'; 32]).await,
        Err(RecordError::InvalidInput)
    );
    let reserve = format!("8401835820{NAMESPACE}50{ACCOUNT}f61820");
    let reserve_request = format!("{reserve}825820{}80", "52".repeat(32));
    let reserve_response = format!("{reserve}820050{COPY}");
    let copy = UuidV4::from_bytes(unhex(COPY).try_into().unwrap()).unwrap();
    assert_eq!(
        exchange_record(
            &mut fixture,
            &reserve_request,
            &canonical_reply(&reserve_response),
            records.reserve(account, [b'R'; 32])
        )
        .await,
        Ok(ReservationReceipt::Committed { copy })
    );

    for (response, error) in [
        (b"HTTP/1.1 507 Insufficient Storage\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(), RecordError::Rejected(StatusCode::INSUFFICIENT_STORAGE)),
        (Vec::new(), RecordError::Indeterminate),
        (b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(), RecordError::Indeterminate),
        (b"HTTP/1.1 408 Request Timeout\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(), RecordError::Indeterminate),
        (b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(), RecordError::Indeterminate),
        (b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /v1/account/email-code\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(), RecordError::Indeterminate),
        (b"HTTP/1.1 200 OK\r\nContent-Type: application/vnd.situate.sync+cbor\r\nContent-Length: 129\r\nConnection: close\r\n\r\n".to_vec(), RecordError::Indeterminate),
        (format!("HTTP/1.1 200 OK\r\nContent-Type: application/vnd.situate.sync+cbor\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n81\r\n{}\r\n0\r\n\r\n", "a".repeat(129)).into_bytes(), RecordError::Indeterminate),
        (b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec(), RecordError::Indeterminate),
        (canonical_reply(&format!("{reserve_response}00")), RecordError::Indeterminate),
    ] {
        assert_eq!(exchange_record(&mut fixture, &reserve_request, &response, records.reserve(account, [b'R'; 32])).await, Err(error));
    }
    let lookup = format!("8401835820{NAMESPACE}50{ACCOUNT}f61833");
    let lookup_request = format!("{lookup}8218205820{}", "52".repeat(32));
    assert_eq!(
        exchange_record(
            &mut fixture,
            &lookup_request,
            &canonical_reply(&format!("{lookup}8102")),
            records.read_reservation_receipt(account, [b'R'; 32])
        )
        .await,
        Ok(ReservationReceipt::NotRecorded)
    );

    let attachment_bytes = unhex(vector("attachment"));
    let attachment = GenesisAttachment::decode(&attachment_bytes).unwrap();
    let restart = SignedEntry::decode(&unhex(vector("restart_genesis"))).unwrap();
    let restart = GenesisSubmission::new(scope, restart, attachment).unwrap();
    assert_eq!(
        records.submit_genesis(restart).await,
        Err(RecordError::InvalidInput)
    );

    let entry = SignedEntry::decode(&unhex(vector("genesis"))).unwrap();
    let genesis = GenesisSubmission::new(scope, entry, attachment).unwrap();
    let committed = vector("genesis_committed");
    assert_eq!(
        exchange_record(
            &mut fixture,
            vector("genesis_submit"),
            &canonical_reply(committed),
            records.submit_genesis(genesis.clone())
        )
        .await,
        Ok(GenesisReceipt::Committed {
            entry_hash: unhex(vector("genesis_hash")).try_into().unwrap()
        })
    );
    let wrong_hash = format!("{}00", &committed[..committed.len() - 2]);
    assert_eq!(
        exchange_record(
            &mut fixture,
            vector("genesis_submit"),
            &canonical_reply(&wrong_hash),
            records.submit_genesis(genesis)
        )
        .await,
        Err(RecordError::Indeterminate)
    );
    assert_eq!(
        exchange_record(
            &mut fixture,
            vector("genesis_receipt_lookup"),
            &canonical_reply(vector("genesis_receipt_pending")),
            records.read_genesis_receipt(scope, [b'G'; 32])
        )
        .await,
        Ok(GenesisReceipt::NotRecorded)
    );
    assert_eq!(
        exchange_record(
            &mut fixture,
            vector("genesis_read_log"),
            &canonical_reply(vector("genesis_page")),
            records.read_initial_creator_log(scope)
        )
        .await,
        Ok(CreatorLogPage {
            tip: unhex(vector("genesis_hash")).try_into().unwrap(),
            genesis: Some((
                SignedEntry::decode(&unhex(vector("genesis"))).unwrap(),
                RecoveryRecord::decode(&unhex(vector("record"))).unwrap(),
            )),
            publication: None,
        })
    );
    let unit = unhex(vector("manifest"));
    let reference =
        situate_sync_protocol::UnitRef::decode(&unhex(vector("manifest_reference"))).unwrap();
    assert_eq!(
        exchange_record(
            &mut fixture,
            vector("put_unit"),
            &canonical_reply(vector("put_unit_reply")),
            records.put_staged_unit(scope, reference.id, &unit),
        )
        .await,
        Ok(reference)
    );
    assert_eq!(
        exchange_record(
            &mut fixture,
            vector("inspect_unit"),
            &canonical_reply(vector("inspect_unit_reply")),
            records.inspect_staged_unit(scope, reference.id),
        )
        .await,
        Ok(reference)
    );
    assert_eq!(
        exchange_record(
            &mut fixture,
            vector("put_unit"),
            &canonical_reply(vector("inspect_unit_reply")),
            records.put_staged_unit(scope, reference.id, &unit),
        )
        .await,
        Err(RecordError::Indeterminate)
    );
    let publication = SignedEntry::decode(&unhex(vector("publication"))).unwrap();
    assert_eq!(
        exchange_record(
            &mut fixture,
            vector("publish"),
            &canonical_reply(vector("publish_reply")),
            records.publish(scope, publication.clone()),
        )
        .await,
        Ok(EntryReceipt::Committed {
            entry_hash: unhex(vector("publication_hash")).try_into().unwrap(),
        })
    );
    assert_eq!(
        exchange_record(
            &mut fixture,
            vector("publish_lookup"),
            &canonical_reply(vector("publish_missing")),
            records.read_publication_receipt(scope, [b'G'; 32]),
        )
        .await,
        Ok(EntryReceipt::Rejected(
            situate_sync_protocol::ReservationRejection::MissingMaterial
        ))
    );
    let published = exchange_record(
        &mut fixture,
        vector("genesis_read_log"),
        &canonical_reply(vector("published_log")),
        records.read_initial_creator_log(scope),
    )
    .await
    .unwrap();
    assert!(published.genesis.is_some());
    assert_eq!(published.publication, Some(publication));
    assert_eq!(
        exchange_record(
            &mut fixture,
            vector("read_unit"),
            &canonical_reply(vector("read_unit_reply")),
            records.read_retained_unit(scope, std::num::NonZeroU64::MIN, &reference),
        )
        .await,
        Ok(unit)
    );
    fixture.stop().await;
}

#[test]
fn cancelled_vault_read_aborts_queued_work_and_keeps_stalled_worker_budgeted() {
    use futures_util::FutureExt as _;
    use std::sync::{Mutex, mpsc};
    use tokio::sync::oneshot;

    struct BlockedVault {
        started: Mutex<Option<oneshot::Sender<()>>>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl Vault for BlockedVault {
        fn read(&self, _: &str) -> Result<Option<Secret>, Reason> {
            self.started
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .send(())
                .unwrap();
            let _ = self.release.lock().unwrap().recv();
            Ok(Some([0xab; 32]))
        }

        fn write(&self, _: &str, _: &Secret) -> Result<(), Reason> {
            unreachable!("record admission must not write credentials")
        }

        fn remove(&self, _: &str) -> Result<(), Reason> {
            unreachable!("record admission must not delete credentials")
        }
    }

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build().unwrap().block_on(async {
    let data = tempfile::tempdir().unwrap();
    let ca = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../tools/dev-tui/tests/fixtures/sync-first-ca.b64"
    ))
    .trim_end();
    let client = fixture_client(&json!({"port": 123, "a": ca}), "a", NAMESPACE);
    let (started, mut observed) = oneshot::channel();
    let (release, wait) = mpsc::channel();
    let records = client
        .records(
            data.path(),
            Arc::new(BlockedVault {
                started: Mutex::new(Some(started)),
                release: Mutex::new(wait),
            }),
            ADDRESS,
        )
        .unwrap();
    let (occupied, occupying) = oneshot::channel();
    let (free_worker, await_free) = mpsc::channel();
    let blocker = tokio::task::spawn_blocking(move || {
        occupied.send(()).unwrap();
        let _ = await_free.recv();
    });
    occupying.await.unwrap();
    assert!(records.identify().now_or_never().is_none());
    free_worker.send(()).unwrap();
    blocker.await.unwrap();
    drop(timeout(Duration::from_secs(3), client.record_vault.acquire()).await.unwrap().unwrap());
    assert!(matches!(observed.try_recv(), Err(oneshot::error::TryRecvError::Empty)));

    let mut in_flight = Box::pin(records.identify());
    tokio::select! {
        observation = timeout(Duration::from_secs(3), observed) => observation.unwrap().unwrap(),
        result = &mut in_flight => panic!("exchange ended before the vault read: {result:?}"),
    }
    assert!(matches!(client.lock(data.path()), Err(Reason::Busy)));
    drop(in_flight);
    let other = client.records(data.path(), Arc::new(TestVault(data.path().to_owned())), OTHER_ADDRESS).unwrap();
    assert_eq!(other.identify().await, Err(RecordError::Busy));
    assert_eq!(records.identify().await, Err(RecordError::Busy));
    {
        let _lock = client.lock(data.path()).unwrap();
        let scope = client.account_scope("Person+sync@example.test");
        SessionMarkers::new(data.path(), &scope)
            .begin_sign_out()
            .unwrap();
    }
    release.send(()).unwrap();
    drop(timeout(Duration::from_secs(3), client.record_vault.acquire()).await.unwrap().unwrap());
    assert_eq!(records.identify().await, Err(RecordError::SessionExpired));
    });
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn unauthorized_retires_only_the_current_session_while_forbidden_leaves_it_usable() {
    struct NoDeleteVault(Arc<TestVault>);

    impl Vault for NoDeleteVault {
        fn read(&self, key: &str) -> Result<Option<Secret>, Reason> {
            self.0.read(key)
        }
        fn write(&self, key: &str, secret: &Secret) -> Result<(), Reason> {
            self.0.write(key, secret)
        }
        fn remove(&self, _: &str) -> Result<(), Reason> {
            unreachable!("retirement must not wait for vault deletion");
        }
    }

    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let mut fixture = TlsFixture::start(pki.path());
    let launch = fixture.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    let other = fixture_client(&launch, "a", &"7a".repeat(32));
    let email = "Person+sync@example.test";
    let scope = client.account_scope(email);
    let bearer = format!("{scope}:bearer");
    let continuity = format!("{scope}:continuity");
    let other_scope = other.account_scope(email);
    let other_bearer = format!("{other_scope}:bearer");
    vault.write(&other_bearer, &[0xcd; 32]).unwrap();
    sign_in(&mut fixture, "a", &client, data.path(), &vault).await;
    let original_continuity = vault.read(&continuity).unwrap().unwrap();
    let original_bearer = vault.read(&bearer).unwrap().unwrap();
    let sibling = client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let second_key = format!("{}:bearer", client.account_scope(OTHER_ADDRESS));
    vault.write(&second_key, &[0x17; 32]).unwrap();
    let records = client
        .records(data.path(), Arc::new(NoDeleteVault(vault.clone())), ADDRESS)
        .unwrap();

    let prefix = format!("8401835820{NAMESPACE}f6f61834");
    let request = format!("{prefix}80");
    assert_eq!(
        exchange_record(
            &mut fixture,
            &request,
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            records.identify()
        )
        .await,
        Err(RecordError::Rejected(StatusCode::NOT_FOUND))
    );
    assert_eq!(
        exchange_record(
            &mut fixture,
            &request,
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            records.identify()
        )
        .await,
        Err(RecordError::Rejected(StatusCode::FORBIDDEN))
    );
    assert!(
        exchange_record(
            &mut fixture,
            &request,
            &canonical_reply(&format!("{prefix}8250{ACCOUNT}50{DEVICE}")),
            records.identify()
        )
        .await
        .is_ok()
    );

    assert_eq!(exchange_record(&mut fixture, &request,
        b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        records.identify()).await, Err(RecordError::Rejected(StatusCode::UNAUTHORIZED)));
    assert_eq!(records.identify().await, Err(RecordError::SessionExpired));
    assert_eq!(sibling.identify().await, Err(RecordError::SessionExpired));
    assert_eq!(
        client
            .execute(
                data.path(),
                &*vault,
                Action::Session {
                    email: OTHER_ADDRESS.into(),
                },
            )
            .await,
        Ok(Reply::Session {
            has_saved_session: true
        })
    );
    let reopened = fixture_client(&launch, "a", NAMESPACE);
    let saved = reopened
        .records(data.path(), vault.clone(), ADDRESS)
        .unwrap();
    assert_eq!(saved.identify().await, Err(RecordError::SessionExpired));
    assert_eq!(vault.read(&bearer).unwrap(), Some(original_bearer));
    assert_eq!(vault.read(&other_bearer).unwrap(), Some([0xcd; 32]));
    assert_eq!(vault.read(&continuity).unwrap(), Some(original_continuity));
    let markers = SessionMarkers::new(data.path(), &scope);
    assert!(markers.retired().unwrap());
    assert!(!markers.pending.exists());
    assert!(
        SessionMarkers::new(data.path(), &other_scope)
            .usable()
            .unwrap()
    );
    fixture.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn first_reservation_keeps_its_session_through_prepare_and_dispatch() {
    use crate::sync_account::records::NewReservationError;
    use situate_core::sync_mutation_journal::{MutationJournal, MutationKey, PendingMutation};
    use std::{ops::ControlFlow, sync::mpsc};
    use tokio::sync::oneshot;

    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let mut fixture = TlsFixture::start(pki.path());
    let launch = fixture.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut fixture, "a", &client, data.path(), &vault).await;
    let records = client.records(data.path(), vault, ADDRESS).unwrap();
    let scope = Scope::decode(&unhex(vector("scope"))).unwrap();
    let account = AccountScope {
        service: scope.service,
        account: scope.account,
    };
    let device = UuidV4::from_bytes(unhex(DEVICE).try_into().unwrap()).unwrap();
    let operation = [b'R'; 32];
    let identify = format!("8401835820{NAMESPACE}f6f61834");
    let identify_request = format!("{identify}80");
    let identify_response = canonical_reply(&format!("{identify}8250{ACCOUNT}50{DEVICE}"));
    let reserve = format!(
        "8401835820{NAMESPACE}50{ACCOUNT}f61820825820{}80",
        "52".repeat(32)
    );

    assert!(client.lock(data.path()).is_ok());
    for (binding, cancel) in [(42, true), (43, false)] {
        let binding = uuid::Uuid::from_u128(binding);
        let stored = MutationJournal::open(data.path(), binding).unwrap();
        let journal = MutationJournal::open(data.path(), binding).unwrap();
        let body = unhex(&reserve);
        let original = PendingMutation::new(
            binding,
            MutationKey {
                action: 32,
                operation,
                service: scope.service,
                account: uuid::Uuid::from_bytes(*scope.account.as_bytes()),
                copy: None,
                device: uuid::Uuid::from_bytes(*device.as_bytes()),
            },
            body.clone(),
        )
        .unwrap();
        let (entered, waiting) = oneshot::channel();
        let (release, gate) = mpsc::channel();
        let mut operation = Box::pin(records.reserve_new(account, device, operation, move || {
            entered.send(()).unwrap();
            gate.recv().unwrap();
            assert!(journal.prepare_reservation(&original).unwrap().is_none());
            ControlFlow::<()>::Continue(())
        }));
        exchange_record(&mut fixture, &identify_request, &identify_response, async {
            tokio::select! {
                reached = timeout(Duration::from_secs(8), waiting) => reached.unwrap().unwrap(),
                result = &mut operation => panic!("reservation ended before prepare: {result:?}"),
            }
        })
        .await;
        assert!(stored.pending().unwrap().is_none());
        assert!(matches!(client.lock(data.path()), Err(Reason::Busy)));

        if cancel {
            drop(operation);
            assert!(matches!(client.lock(data.path()), Err(Reason::Busy)));
            release.send(()).unwrap();
            drop(
                timeout(Duration::from_secs(8), client.record_vault.acquire())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        } else {
            fixture
                .input
                .write_all(format!("a records {reserve} hold\n").as_bytes())
                .await
                .unwrap();
            release.send(()).unwrap();
            tokio::select! {
                observation = fixture.read() => assert_eq!(observation, json!({"held": true})),
                result = &mut operation => panic!("reservation ended before dispatch: {result:?}"),
            }
            assert_eq!(stored.pending().unwrap().unwrap().body(), body);
            assert!(matches!(client.lock(data.path()), Err(Reason::Busy)));
            fixture.input.write_all(b"release\n").await.unwrap();
            assert!(matches!(
                operation.await,
                Err(NewReservationError::Transport(RecordError::Indeterminate))
            ));
            assert_eq!(fixture.read().await, json!({"recordRequest": true}));
        }
        assert_eq!(stored.pending().unwrap().unwrap().body(), body);
        assert!(client.lock(data.path()).is_ok());
    }
    fixture.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn exchange_releases_lock_after_timeout_and_cancellation_and_idle_handle_observes_sign_out() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let mut fixture = TlsFixture::start(pki.path());
    let launch = fixture.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut fixture, "a", &client, data.path(), &vault).await;
    let records = client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let scope = Scope::decode(&unhex(vector("scope"))).unwrap();
    let account = AccountScope {
        service: scope.service,
        account: scope.account,
    };
    let request = format!(
        "8401835820{NAMESPACE}50{ACCOUNT}f61820825820{}80",
        "52".repeat(32)
    );
    let sign_out = || Action::SignOutAll {
        email: ADDRESS.into(),
    };

    for expire in [false, true] {
        fixture
            .input
            .write_all(format!("a records {request} hold\n").as_bytes())
            .await
            .unwrap();
        let mut in_flight = Box::pin(records.reserve(account, [b'R'; 32]));
        tokio::select! {
            observation = fixture.read() => assert_eq!(observation, json!({"held": true})),
            result = &mut in_flight => panic!("exchange ended before the fixture held it: {result:?}"),
        }
        assert_eq!(
            records.reserve(account, [b'R'; 32]).await,
            Err(RecordError::Busy)
        );
        assert_eq!(
            client.execute(data.path(), &*vault, sign_out()).await,
            Err(Reason::Busy.into())
        );
        if expire {
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(13)).await;
            assert_eq!(in_flight.await, Err(RecordError::Indeterminate));
            tokio::time::resume();
        } else {
            drop(in_flight);
        }
        assert!(client.lock(data.path()).is_ok());
        fixture.input.write_all(b"release\n").await.unwrap();
        assert_eq!(fixture.read().await, json!({"recordRequest": true}));
    }

    let identify = format!("8401835820{NAMESPACE}f6f6183480");
    fixture
        .input
        .write_all(format!("a records {identify} hold\n").as_bytes())
        .await
        .unwrap();
    let mut read = Box::pin(records.identify());
    tokio::select! {
        observation = fixture.read() => assert_eq!(observation, json!({"held": true})),
        result = &mut read => panic!("read ended before the fixture held it: {result:?}"),
    }
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(13)).await;
    assert_eq!(read.await, Err(RecordError::ReadTimeout));
    tokio::time::resume();
    assert!(client.lock(data.path()).is_ok());
    fixture.input.write_all(b"release\n").await.unwrap();
    assert_eq!(fixture.read().await, json!({"recordRequest": true}));

    let (result, observed) = fixture
        .run(
            "a signout",
            client.execute(data.path(), &*vault, sign_out()),
        )
        .await;
    assert_eq!(
        result,
        Ok(Reply::SignedOutAll {
            credential_cleanup_pending: false
        })
    );
    assert_eq!(observed, json!({"signOut": true}));
    assert_eq!(records.identify().await, Err(RecordError::SessionExpired));
    fixture.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn replacement_store_requires_sign_in_without_changing_old_credentials_or_markers() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let mut fixture = TlsFixture::start(pki.path());
    let launch = fixture.read().await;
    let store_a = fixture_client(&launch, "a", NAMESPACE);
    let email = "Person+sync@example.test";
    let legacy_scope = format!(
        "{:x}:{:x}",
        Sha256::digest(b"worktree-a"),
        Sha256::digest(email)
    );
    let legacy_bearer = format!("{legacy_scope}:bearer");
    let legacy_continuity = format!("{legacy_scope}:continuity");
    vault.write(&legacy_bearer, &[1; 32]).unwrap();
    vault.write(&legacy_continuity, &[2; 32]).unwrap();
    let legacy_markers = SessionMarkers::new(data.path(), &legacy_scope);
    {
        let _lock = store_a.lock(data.path()).unwrap();
        legacy_markers.begin_sign_out().unwrap();
    }
    let session = || Action::Session {
        email: ADDRESS.into(),
    };
    let sign_out = || Action::SignOutAll {
        email: ADDRESS.into(),
    };
    assert_eq!(
        store_a.execute(data.path(), &*vault, session()).await,
        Ok(Reply::Session {
            has_saved_session: false
        })
    );
    let records = store_a
        .records(data.path(), vault.clone(), ADDRESS)
        .unwrap();
    assert_eq!(records.identify().await, Err(RecordError::SessionExpired));
    sign_in(&mut fixture, "a", &store_a, data.path(), &vault).await;
    let rotated_ca = fixture_client(&launch, "b", NAMESPACE);
    assert_eq!(
        rotated_ca.execute(data.path(), &*vault, session()).await,
        Ok(Reply::Session {
            has_saved_session: true
        })
    );
    assert_eq!(
        sign_in(&mut fixture, "b", &rotated_ca, data.path(), &vault).await,
        json!({"accountRequest": true, "sameContinuity": true})
    );

    let old_scope = store_a.account_scope(email);
    let old_markers = SessionMarkers::new(data.path(), &old_scope);
    old_markers.begin_sign_out().unwrap();
    assert_eq!(records.identify().await, Err(RecordError::SessionExpired));
    let replacement = fixture_client(&launch, "b", &"7a".repeat(32));
    assert_eq!(
        replacement.execute(data.path(), &*vault, session()).await,
        Ok(Reply::Session {
            has_saved_session: false
        })
    );
    assert_eq!(
        replacement.execute(data.path(), &*vault, sign_out()).await,
        Err(Reason::SessionExpired.into())
    );
    let replacement_records = replacement
        .records(data.path(), vault.clone(), ADDRESS)
        .unwrap();
    assert_eq!(
        replacement_records.identify().await,
        Err(RecordError::SessionExpired)
    );
    assert_eq!(
        sign_in(&mut fixture, "b", &replacement, data.path(), &vault).await,
        json!({"accountRequest": true, "sameContinuity": false})
    );
    assert_eq!(
        replacement.execute(data.path(), &*vault, session()).await,
        Ok(Reply::Session {
            has_saved_session: true
        })
    );
    assert_eq!(vault.read(&legacy_bearer).unwrap(), Some([1; 32]));
    assert_eq!(vault.read(&legacy_continuity).unwrap(), Some([2; 32]));
    assert_eq!(
        vault.read(&format!("{old_scope}:bearer")).unwrap(),
        Some([0xab; 32])
    );
    assert!(legacy_markers.pending.is_file() && old_markers.pending.is_file());
    fixture.stop().await;
}
