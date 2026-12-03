use situate_sync_protocol::{PairingLogRequest, PairingRequest, PairingResponse, PairingView};

use super::*;

fn wire(name: &str) -> &'static str {
    fixture(
        include_str!(
            "../../../../../../../../../services/sync/protocol/tests/vectors/pairing_admission_v1.txt"
        ),
        name,
    )
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn transports_exact_pairing_admission_and_refuses_misbound_replies() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = client.records(data.path(), vault, ADDRESS).unwrap();

    let open = PairingRequest::decode(&unhex(wire("open"))).unwrap();
    let response = exchange_record(
        &mut tls,
        wire("open"),
        &canonical_reply(wire("opened")),
        records.pairing(&open),
    )
    .await
    .unwrap();
    let PairingResponse::Opened(context) = response else {
        panic!()
    };
    let view = PairingView {
        scope: open.scope,
        context,
    };
    let read = PairingLogRequest::decode(&unhex(wire("candidate_log"))).unwrap();
    let page = exchange_record(
        &mut tls,
        wire("candidate_log"),
        &canonical_reply(wire("candidate_page")),
        records.read_pairing_log(read, &view),
    )
    .await
    .unwrap();
    assert_eq!(page.tip, context.pin);
    assert_eq!(
        exchange_record(
            &mut tls,
            wire("candidate_log"),
            &canonical_reply(wire("admitted_page")),
            records.read_pairing_log(read, &view)
        )
        .await,
        Err(RecordError::ReadFailed)
    );
    let wrong = PairingView {
        context: situate_sync_protocol::PairingContext {
            attempt: [0; 32],
            ..context
        },
        ..view
    };
    assert_eq!(
        records.read_pairing_log(read, &wrong).await,
        Err(RecordError::InvalidInput)
    );

    let phase = PairingRequest::decode(&unhex(wire("read4"))).unwrap();
    assert_eq!(
        exchange_record(
            &mut tls,
            wire("read4"),
            &canonical_reply(wire("phase1")),
            records.pairing(&phase)
        )
        .await,
        Err(RecordError::ReadFailed)
    );
    let write = PairingRequest::decode(&unhex(wire("write4"))).unwrap();
    assert_eq!(
        exchange_record(
            &mut tls,
            wire("write4"),
            &canonical_reply(wire("written")),
            records.pairing(&write)
        )
        .await,
        Ok(PairingResponse::Written)
    );
    let cancel = PairingRequest::decode(&unhex(wire("cancel"))).unwrap();
    assert_eq!(
        exchange_record(
            &mut tls,
            wire("cancel"),
            &canonical_reply(wire("missing")),
            records.pairing(&cancel)
        )
        .await,
        Err(RecordError::Indeterminate)
    );

    let packet = unhex(wire("admit"));
    let request = PairingRequest::decode(&packet).unwrap();
    assert_eq!(
        records.pairing(&request).await,
        Err(RecordError::InvalidInput)
    );
    let mut edited = packet.clone();
    *edited.last_mut().unwrap() ^= 1;
    assert_eq!(
        records.post_pairing_admission(&request, &edited).await,
        Err(RecordError::InvalidInput)
    );
    assert_eq!(
        exchange_record(
            &mut tls,
            wire("admit"),
            b"",
            records.post_pairing_admission(&request, &packet)
        )
        .await,
        Err(RecordError::Indeterminate)
    );
    let lookup = PairingRequest::decode(&unhex(wire("lookup_admission"))).unwrap();
    assert_eq!(
        exchange_record(
            &mut tls,
            wire("lookup_admission"),
            &canonical_reply(wire("admission_unknown")),
            records.pairing(&lookup)
        )
        .await,
        Ok(PairingResponse::Admission(EntryReceipt::NotRecorded))
    );
    let admitted = exchange_record(
        &mut tls,
        wire("admit"),
        &canonical_reply(wire("admitted")),
        records.post_pairing_admission(&request, &packet),
    )
    .await
    .unwrap();
    assert_eq!(
        admitted,
        EntryReceipt::Committed {
            entry_hash: unhex(wire("entry_hash")).try_into().unwrap()
        }
    );
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn pairing_actor_sends_comparison_only_after_confirmation_by_its_exact_owner() {
    use crate::sync_account::pairing::{
        PairingError, PairingTarget,
        actor::{Action, DeviceKeys, Owner, Status, View},
        tests::recipient_actor_after_opening,
    };
    use ring::signature::Ed25519KeyPair;
    use situate_sync_protocol::{
        PairingAction, PairingPhase, PairingRole, PairingTranscript, PairingValue,
        ReservationRequest, ReservationResponse, pairing_envelope::sign_pairing_confirmation,
    };
    use std::time::{SystemTime, UNIX_EPOCH};
    use zeroize::Zeroizing;

    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = Arc::new(fixture_client(&launch, "a", NAMESPACE));
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;

    let open = PairingRequest::decode(&unhex(wire("open"))).unwrap();
    let PairingResponse::Opened(mut context) =
        open.decode_response(&unhex(wire("opened"))).unwrap()
    else {
        panic!()
    };
    context.expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 60;
    let scope = open.scope;
    let view = PairingView { scope, context };
    let target = PairingTarget {
        binding: uuid::Uuid::new_v4(),
        scope,
        device: context.recipient.device,
        returning: false,
    };
    let owner = Owner {
        window: "requester".into(),
        view: View::Chooser(uuid::Uuid::new_v4()),
        binding: target.pin_scope(),
    };
    let salts = ([3; 32], [4; 32]);
    let make_signer = || Ed25519KeyPair::from_seed_unchecked(&[b'B'; 32]).unwrap();
    let actor = recipient_actor_after_opening(
        (client, vault, data.path(), ADDRESS),
        owner.clone(),
        view,
        DeviceKeys {
            signing: make_signer(),
            hpke: Zeroizing::new([b'b'; 32]),
        },
        salts,
    );
    let matches = Action::ConfirmMatch;
    assert!(matches!(
        actor.call(&owner, matches).await,
        Err(PairingError::NotCompared)
    ));
    for foreign in [
        Owner {
            window: "different-window".into(),
            ..owner.clone()
        },
        Owner {
            view: View::Chooser(uuid::Uuid::new_v4()),
            ..owner.clone()
        },
        Owner {
            view: View::Workspace {
                location: "inactive".into(),
                session: 1,
            },
            ..owner.clone()
        },
        Owner {
            binding: situate_core::sync_pin::PinScope {
                copy: uuid::Uuid::new_v4(),
                ..owner.binding
            },
            ..owner.clone()
        },
    ] {
        assert!(matches!(
            actor.call(&foreign, Action::Poll).await,
            Err(PairingError::ScopeMismatch)
        ));
    }

    let identify = ReservationRequest::Identify {
        service: scope.service,
    };
    let identity = ReservationResponse::Identity(SessionIdentity {
        account: scope.account,
        device: target.device,
    })
    .encode(identify)
    .unwrap();
    let approval_commitment = view.salt_commitment(PairingRole::Approver, &salts.0);
    let (progress, ()) = tokio::join!(actor.call(&owner, Action::Poll), async {
        respond(&mut tls, &identify.encode(), &record_reply(&identity)).await;
        for (phase, value) in [
            (
                PairingPhase::ApproverCommitment,
                PairingValue::Commitment(approval_commitment),
            ),
            (PairingPhase::ApproverSalt, PairingValue::Salt(salts.0)),
        ] {
            let read = PairingRequest {
                scope,
                action: PairingAction::Read {
                    attempt: context.attempt,
                    phase,
                },
            };
            let reply = read
                .encode_response(&PairingResponse::Phase(Some(value)))
                .unwrap();
            respond(&mut tls, &read.encode().unwrap(), &record_reply(&reply)).await;
        }
    });
    let Status::Compare(code) = progress.unwrap() else {
        panic!()
    };

    let mut expected = PairingTranscript::new(view).unwrap();
    for (role, device, salt) in [
        (PairingRole::Approver, context.approver.device, salts.0),
        (PairingRole::Recipient, context.recipient.device, salts.1),
    ] {
        expected
            .record_commitment(&view, role, device, view.salt_commitment(role, &salt))
            .unwrap();
    }
    expected
        .record_opening(
            &view,
            PairingRole::Approver,
            context.approver.device,
            salts.0,
        )
        .unwrap();
    expected
        .record_opening(
            &view,
            PairingRole::Recipient,
            context.recipient.device,
            salts.1,
        )
        .unwrap();
    let compared = expected.comparison().unwrap();
    assert_eq!(code.as_str(), compared.code());
    assert!(matches!(
        actor.call(&owner, Action::Poll).await,
        Ok(Status::AwaitingDecision)
    ));
    let signed = sign_pairing_confirmation(&compared, &make_signer()).unwrap();
    let write = PairingRequest {
        scope,
        action: PairingAction::Write {
            attempt: context.attempt,
            phase: PairingPhase::Confirmation,
            value: PairingValue::Confirmation(signed),
        },
    };
    let (progress, ()) = tokio::join!(actor.call(&owner, matches), async {
        respond(&mut tls, &identify.encode(), &record_reply(&identity)).await;
        let reply = write.encode_response(&PairingResponse::Written).unwrap();
        respond(&mut tls, &write.encode().unwrap(), &record_reply(&reply)).await;
    });
    assert!(matches!(progress, Ok(Status::WaitingForPeer)));
    assert!(matches!(
        actor.call(&owner, matches).await,
        Err(PairingError::NotCompared)
    ));
    assert!(
        situate_core::sync_mutation_journal::MutationJournal::open(data.path(), target.binding)
            .unwrap()
            .pending()
            .unwrap()
            .is_none()
    );
    actor.stop();
    tls.stop().await;
}

fn hex(input: &[u8]) -> String {
    input.iter().fold(String::new(), |mut output, byte| {
        write!(output, "{byte:02x}").unwrap();
        output
    })
}

async fn respond(tls: &mut TlsFixture, request: &[u8], reply: &[u8]) {
    exchange_record(tls, &hex(request), reply, std::future::ready(())).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn pairing_resume_pins_a_key_only_after_authentication_of_the_current_signed_manifest() {
    use crate::sync_account::pairing::{
        PairingError, PairingKeys, PairingResume, PairingTarget, tests::resume_with_vaults,
    };
    use ring::signature::Ed25519KeyPair;
    use situate_core::{
        sync_mutation_journal::{MutationJournal, MutationKey, PendingMutation},
        sync_pin::{Pin, PinScope, PinStore},
    };
    use situate_sync_protocol::{
        Head, PairingAction, PairingRole, PairingTranscript, RecoveryLogPage, ReservationRequest,
        ReservationResponse, RetainedUnitRequest, Transition, UnitPosition,
        pairing_envelope::{
            LocalPairingConfirmation, PairingEpochKey, open_pairing_candidate,
            seal_pairing_envelope, sign_pairing_confirmation,
        },
        seal,
    };

    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let key_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let key_vault = Arc::new(TestVault(key_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = Arc::new(fixture_client(&launch, "a", NAMESPACE));
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;

    let open = PairingRequest::decode(&unhex(wire("open"))).unwrap();
    let PairingResponse::Opened(context) = open.decode_response(&unhex(wire("opened"))).unwrap()
    else {
        panic!()
    };
    let mut view = PairingView {
        scope: open.scope,
        context,
    };
    let scope = view.scope;
    let request = PairingLogRequest::decode(&unhex(wire("candidate_log"))).unwrap();
    let mut page = request
        .decode_page(&view, &unhex(wire("candidate_page")))
        .unwrap();
    let a = Ed25519KeyPair::from_seed_unchecked(&[b'A'; 32]).unwrap();
    let b = Ed25519KeyPair::from_seed_unchecked(&[b'B'; 32]).unwrap();
    let hpke = [b'b'; 32];
    let operation = [42; 32];

    // Start with a valid signed head whose manifest uses another key. A later
    // signed head in the same epoch will have a usable manifest.
    let bad_revision = [6; 32];
    let bad = seal(
        &scope,
        context.epoch,
        &[b'X'; 32],
        bad_revision,
        UnitPosition::Manifest,
        b"wrong key",
    )
    .unwrap();
    let mut body = page.entries[1].0.body().clone();
    body.transition = Transition::Publication {
        counter: 1.try_into().unwrap(),
        previous: page.entries[0].0.hash(&scope),
        head: Head::new(bad_revision, bad.reference, vec![]).unwrap(),
    };
    page.entries[1].0 = body.sign(&scope, &a).unwrap();
    page.tip = page.entries[1].0.hash(&scope);
    view.context.pin = page.tip;
    view.context.expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 600;
    let genesis = unhex(wire("genesis_key")).try_into().unwrap();
    let log = page.verify_complete(scope, genesis, None).unwrap();

    let mut transcript = PairingTranscript::new(view).unwrap();
    let roles = [
        (PairingRole::Approver, context.approver.device, [8; 32]),
        (PairingRole::Recipient, context.recipient.device, [9; 32]),
    ];
    for (role, device, salt) in roles {
        transcript
            .record_commitment(&view, role, device, view.salt_commitment(role, &salt))
            .unwrap();
    }
    for (role, device, salt) in roles {
        transcript
            .record_opening(&view, role, device, salt)
            .unwrap();
    }
    let comparison = transcript.comparison().unwrap();
    let confirmation = sign_pairing_confirmation(&comparison, &b).unwrap();
    let local = LocalPairingConfirmation::record_after_user_comparison(
        &comparison,
        std::time::Instant::now(),
    )
    .unwrap();
    let grant = seal_pairing_envelope(
        &comparison,
        local,
        confirmation,
        &log,
        &a,
        &[b'a'; 32],
        PairingEpochKey {
            scope: &scope,
            epoch: context.epoch,
            content_key: &[b'W'; 32],
        },
    )
    .unwrap();
    let opened = open_pairing_candidate(&comparison, &confirmation, &hpke, &grant).unwrap();
    let entry = opened.sign_admission(&log, operation, &b).unwrap();
    let entry_hash = entry.hash(&scope);
    let submit = PairingRequest {
        scope,
        action: PairingAction::Admit(Box::new(entry.clone())),
    };
    let receipt = PairingRequest {
        scope,
        action: PairingAction::AdmissionReceipt { operation },
    };

    let binding = uuid::Uuid::new_v4();
    let target = PairingTarget {
        binding,
        scope,
        device: context.recipient.device,
        returning: true,
    };
    let pin_scope = PinScope {
        binding,
        service: scope.service,
        account: uuid::Uuid::from_bytes(*scope.account.as_bytes()),
        copy: uuid::Uuid::from_bytes(*scope.copy.as_bytes()),
        device: uuid::Uuid::from_bytes(*target.device.as_bytes()),
    };
    let keys = PairingKeys {
        scope: pin_scope,
        signing: &b,
        hpke: &hpke,
    };
    let pins = PinStore::open(data.path(), pin_scope).unwrap();
    pins.initialize_new(&Pin {
        scope: pin_scope,
        genesis_key: genesis,
        counter: 1,
        entry_hash: log.tip().1,
        epoch: context.epoch,
        recovery_generation: context.recovery_generation,
        head_revision: Some(bad_revision),
        key_ref: None,
    })
    .unwrap();
    let journal = MutationJournal::open(data.path(), binding).unwrap();
    let exact = submit.encode().unwrap();
    journal
        .prepare(
            &PendingMutation::new(
                binding,
                MutationKey {
                    action: 1,
                    operation,
                    service: scope.service,
                    account: pin_scope.account,
                    copy: Some(pin_scope.copy),
                    device: pin_scope.device,
                },
                exact.clone(),
            )
            .unwrap()
            .with_sealed_pairing_grant(grant.encode())
            .unwrap(),
        )
        .unwrap();

    let identify = ReservationRequest::Identify {
        service: scope.service,
    };
    let identity = ReservationResponse::Identity(SessionIdentity {
        account: scope.account,
        device: target.device,
    })
    .encode(identify)
    .unwrap();
    let absent = receipt
        .encode_response(&PairingResponse::Admission(EntryReceipt::NotRecorded))
        .unwrap();
    let committed = receipt
        .encode_response(&PairingResponse::Admission(EntryReceipt::Committed {
            entry_hash,
        }))
        .unwrap();
    let resume = |mode| {
        resume_with_vaults(
            &client,
            data.path(),
            ADDRESS,
            target,
            &keys,
            mode,
            (vault.clone(), key_vault.clone()),
        )
    };
    let (result, ()) = tokio::join!(resume(PairingResume::Lookup), async {
        respond(&mut tls, &identify.encode(), &record_reply(&identity)).await;
        respond(&mut tls, &receipt.encode().unwrap(), &record_reply(&absent)).await;
    });
    assert!(matches!(result, Err(PairingError::Unconfirmed)));
    let (result, ()) = tokio::join!(resume(PairingResume::Retry), async {
        respond(&mut tls, &identify.encode(), &record_reply(&identity)).await;
        respond(&mut tls, &receipt.encode().unwrap(), &record_reply(&absent)).await;
        respond(&mut tls, &exact, &[]).await;
    });
    assert!(matches!(
        result,
        Err(PairingError::Transport(RecordError::Indeterminate))
    ));
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);

    let member = RecoveryLogRequest::new(scope, None, 128, None).unwrap();
    page.entries.push((entry, None));
    page.tip = entry_hash;
    let bad_unit = RetainedUnitRequest {
        scope,
        id: bad.reference.id,
    };
    let (result, ()) = tokio::join!(resume(PairingResume::Lookup), async {
        respond(&mut tls, &identify.encode(), &record_reply(&identity)).await;
        respond(
            &mut tls,
            &receipt.encode().unwrap(),
            &record_reply(&committed),
        )
        .await;
        respond(
            &mut tls,
            &member.encode(),
            &record_reply(&page.encode(member).unwrap()),
        )
        .await;
        respond(
            &mut tls,
            &bad_unit.encode(),
            &record_reply(&bad_unit.encode_unit(&bad.bytes).unwrap()),
        )
        .await;
    });
    assert!(matches!(result, Err(PairingError::Checkpoint(_))));
    assert_eq!(pins.load().unwrap().entry_hash, entry_hash);
    assert!(pins.load().unwrap().key_ref.is_none());
    assert_eq!(std::fs::read_dir(key_dir.path()).unwrap().count(), 0);
    assert_eq!(journal.pending().unwrap().unwrap().body(), exact);

    let revision = [7; 32];
    let good = seal(
        &scope,
        context.epoch,
        &[b'W'; 32],
        revision,
        UnitPosition::Manifest,
        b"current manifest",
    )
    .unwrap();
    let next = situate_sync_protocol::EntryBody {
        actor: context.approver.device,
        operation: [32; 32],
        transition: Transition::Publication {
            counter: 3.try_into().unwrap(),
            previous: entry_hash,
            head: Head::new(revision, good.reference, vec![]).unwrap(),
        },
    }
    .sign(&scope, &a)
    .unwrap();
    let tip = next.hash(&scope);
    page.entries.push((next, None));
    page.tip = tip;
    let good_unit = RetainedUnitRequest {
        scope,
        id: good.reference.id,
    };
    let (result, ()) = tokio::join!(resume(PairingResume::Lookup), async {
        respond(&mut tls, &identify.encode(), &record_reply(&identity)).await;
        respond(
            &mut tls,
            &receipt.encode().unwrap(),
            &record_reply(&committed),
        )
        .await;
        respond(
            &mut tls,
            &member.encode(),
            &record_reply(&RecoveryLogPage::encode(&page, member).unwrap()),
        )
        .await;
        respond(
            &mut tls,
            &good_unit.encode(),
            &record_reply(&good_unit.encode_unit(&good.bytes).unwrap()),
        )
        .await;
    });
    assert!(result.is_ok());
    let pin = pins.load().unwrap();
    assert_eq!(pin.entry_hash, tip);
    let key = pin.key_ref.unwrap();
    let address = crate::sync_account::recovery::key_handoff::address(&pin, key);
    assert_eq!(key_vault.read(&address).unwrap(), Some([b'W'; 32]));
    assert!(journal.pending().unwrap().is_none());
    tls.stop().await;
}
