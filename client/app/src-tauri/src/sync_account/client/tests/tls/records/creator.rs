use situate_core::{
    sync_mutation_journal::{MutationJournal, MutationKey, PendingMutation},
    sync_pin::{PinScope, PinStore},
};
use situate_sync_protocol::{GenesisRequest, ReservationRequest, ReservationResponse};
use uuid::Uuid;

use super::*;
use crate::sync_account::setup::creator::{
    CreatorTarget, GenesisAttempt, GenesisError, GenesisState, coordinate, prepare_draft,
};

fn hex(bytes: &[u8]) -> String {
    let mut result = String::new();
    for byte in bytes {
        write!(result, "{byte:02x}").unwrap();
    }
    result
}

async fn sequence<T>(
    fixture: &mut TlsFixture,
    exchanges: &[(&[u8], Option<&[u8]>)],
    operation: impl Future<Output = T>,
) -> T {
    let responses = async {
        for (request, response) in exchanges {
            let response = response.map_or_else(|| "-".into(), |body| hex(&record_reply(body)));
            let command = format!("a records {} {response}\n", hex(request));
            fixture.input.write_all(command.as_bytes()).await.unwrap();
            assert_eq!(fixture.read().await, json!({"recordRequest": true}));
        }
    };
    tokio::join!(operation, responses).0
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn creator_recovers_the_exact_genesis_after_response_loss() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let accounts = tempfile::tempdir().unwrap();
    let devices = tempfile::tempdir().unwrap();
    let content = tempfile::tempdir().unwrap();
    let account_vault = Arc::new(TestVault(accounts.path().to_owned()));
    let device_vault = Arc::new(TestVault(devices.path().to_owned()));
    let content_vault = Arc::new(TestVault(content.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &account_vault).await;

    let scope = Scope::decode(&unhex(vector("scope"))).unwrap();
    let device = UuidV4::from_bytes(unhex(DEVICE).try_into().unwrap()).unwrap();
    let binding = Uuid::new_v4();
    let target = CreatorTarget {
        binding,
        scope,
        device,
    };
    let reservation = ReservationRequest::Reserve {
        scope: AccountScope {
            service: scope.service,
            account: scope.account,
        },
        operation: [7; 32],
    };
    let journal = MutationJournal::open(data.path(), binding).unwrap();
    let original = PendingMutation::new(
        binding,
        MutationKey {
            action: 32,
            operation: [7; 32],
            service: scope.service,
            account: Uuid::from_bytes(*scope.account.as_bytes()),
            copy: None,
            device: Uuid::from_bytes(*device.as_bytes()),
        },
        reservation.encode(),
    )
    .unwrap();
    assert!(journal.prepare_reservation(&original).unwrap().is_none());
    let receipt = ReservationResponse::Receipt(ReservationReceipt::Committed { copy: scope.copy });
    journal
        .record_reservation_receipt(&original, &receipt.encode(reservation).unwrap())
        .unwrap();
    let pins = PinStore::open(
        data.path(),
        PinScope {
            binding,
            service: scope.service,
            account: Uuid::from_bytes(*scope.account.as_bytes()),
            copy: Uuid::from_bytes(*scope.copy.as_bytes()),
            device: Uuid::from_bytes(*device.as_bytes()),
        },
    )
    .unwrap();

    let identify = ReservationRequest::Identify {
        service: scope.service,
    };
    let identity = ReservationResponse::Identity(SessionIdentity {
        account: scope.account,
        device,
    });
    let identify = (identify.encode(), identity.encode(identify).unwrap());
    let owner = (&identify.0[..], Some(&identify.1[..]));
    let run = |attempt| {
        coordinate(
            client
                .records(data.path(), account_vault.clone(), ADDRESS)
                .unwrap(),
            data.path(),
            target,
            attempt,
            device_vault.clone(),
            content_vault.clone(),
        )
    };
    let draft = |operation| {
        prepare_draft(
            client
                .records(data.path(), account_vault.clone(), ADDRESS)
                .unwrap(),
            data.path(),
            target,
            operation,
        )
    };
    let operation = [8; 32];
    let (shown, recovery) = sequence(&mut tls, &[owner], draft(operation))
        .await
        .unwrap()
        .show();
    assert!(journal.pending().unwrap().is_none());
    assert_eq!(std::fs::read_dir(devices.path()).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(content.path()).unwrap().count(), 0);
    let confirmation = shown.confirm_saved();
    let submitted = confirmation.test_packet();
    let relay = async {
        let commands = format!(
            "a records {} {}\na records {} hold\n",
            hex(owner.0),
            hex(&record_reply(owner.1.unwrap())),
            hex(&submitted),
        );
        tls.input.write_all(commands.as_bytes()).await.unwrap();
        assert_eq!(tls.read().await, json!({"recordRequest": true}));
        assert_eq!(tls.read().await, json!({"held": true}));
        let packet = journal.pending().unwrap().unwrap();
        assert_eq!(packet.key().action, 0);
        assert_eq!(packet.key().operation, operation);
        assert_eq!(packet.body(), submitted);
        assert_eq!(std::fs::read_dir(devices.path()).unwrap().count(), 2);
        assert_eq!(std::fs::read_dir(content.path()).unwrap().count(), 1);
        assert_eq!(
            pins.load().err().unwrap().kind(),
            std::io::ErrorKind::NotFound
        );
        tls.input.write_all(b"release\n").await.unwrap();
        assert_eq!(tls.read().await, json!({"recordRequest": true}));
        packet
    };
    let dispatch = async {
        let error = run(GenesisAttempt::Start(Arc::new(confirmation)))
            .await
            .err()
            .expect("reply was lost");
        assert!(
            matches!(error, GenesisError::Transport(RecordError::Indeterminate)),
            "{error}"
        );
    };
    let ((), packet) = tokio::join!(dispatch, relay);
    assert!(matches!(
        sequence(&mut tls, &[owner], draft([9; 32])).await,
        Err(GenesisError::Conflict)
    ));
    let request = GenesisRequest::decode(packet.body()).unwrap();
    let GenesisRequest::Submit(submission) = &request else {
        panic!("expected action 0")
    };
    let entry = submission.entry();
    let attachment = submission.attachment();
    let entry_hash = entry.hash(&scope);
    let lookup = GenesisRequest::ReadReceipt { scope, operation };
    let missing = GenesisReceipt::NotRecorded.encode(&lookup).unwrap();
    assert!(
        matches!(sequence(&mut tls, &[owner, (&lookup.encode(), Some(&missing))], run(GenesisAttempt::Lookup)).await.unwrap(), GenesisState::Pending(id) if id == operation)
    );
    assert_eq!(journal.pending().unwrap().unwrap().body(), packet.body());

    let log_request = crate::sync_account::records::creator_log_request(scope);
    let log = CreatorLogPage {
        tip: entry_hash,
        genesis: Some((entry.clone(), attachment.record)),
        publication: None,
    }
    .encode(log_request)
    .unwrap();
    let commit = GenesisReceipt::Committed { entry_hash };
    let lookup_receipt = commit.encode(&lookup).unwrap();
    let submit_receipt = commit.encode(&request).unwrap();
    // A real positive receipt is not enough if the independently fetched log differs.
    let foreign_log = unhex(vector("genesis_page"));
    assert!(matches!(
        sequence(
            &mut tls,
            &[
                owner,
                (&lookup.encode(), Some(&lookup_receipt)),
                (&log_request.encode(), Some(&foreign_log))
            ],
            run(GenesisAttempt::Lookup)
        )
        .await,
        Err(GenesisError::Unconfirmed)
    ));
    assert!(journal.pending().unwrap().is_some());
    assert_eq!(
        pins.load().err().unwrap().kind(),
        std::io::ErrorKind::NotFound
    );

    let GenesisState::Ready(ready) = sequence(
        &mut tls,
        &[
            owner,
            (packet.body(), Some(&submit_receipt)),
            (&log_request.encode(), Some(&log)),
        ],
        run(GenesisAttempt::Retry),
    )
    .await
    .unwrap() else {
        panic!("expected verified creator")
    };
    assert_eq!(ready.log.tip(), (0, entry_hash));
    assert!(pins.load().unwrap() == ready.pin);
    let opened = situate_sync_protocol::open_recovery(
        &scope,
        &situate_sync_protocol::RecoveryKey::parse(&recovery).unwrap(),
        attachment,
    )
    .unwrap();
    assert_eq!(*ready.content_key, *opened.content_key);
    assert_eq!(
        ring::signature::KeyPair::public_key(&ready.signing).as_ref(),
        opened.genesis_signing_key
    );
    assert!(journal.pending().unwrap().is_none());
    // Recreate the state left by interruption after pinning but before journal removal.
    journal.prepare(&packet).unwrap();
    let result = sequence(
        &mut tls,
        &[
            owner,
            (&lookup.encode(), Some(&lookup_receipt)),
            (&log_request.encode(), Some(&log)),
        ],
        run(GenesisAttempt::Lookup),
    )
    .await
    .unwrap();
    assert!(matches!(result, GenesisState::Ready(creator) if creator.pin == ready.pin));
    assert!(journal.pending().unwrap().is_none());
    let result = sequence(
        &mut tls,
        &[owner, (&log_request.encode(), Some(&log))],
        run(GenesisAttempt::Lookup),
    )
    .await
    .unwrap();
    assert!(
        matches!(result, GenesisState::Ready(creator) if creator.pin == ready.pin && *creator.content_key == *opened.content_key)
    );
    tls.stop().await;
}
