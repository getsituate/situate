use situate_sync_protocol::{
    EntryReceipt, Error, PairingAction, PairingCancellationReceipt, PairingLogRequest,
    PairingPhase, PairingRequest, PairingResponse, PairingView, RecoveryLogRequest, SignedEntry,
};

fn fixture(name: &str) -> Vec<u8> {
    let hex = include_str!("vectors/pairing_admission_v1.txt")
        .lines()
        .find_map(|line| {
            let (key, hex) = line.split_once(' ')?;
            (key == name).then_some(hex)
        })
        .unwrap_or_else(|| panic!("missing fixture {name}"));
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

fn request(name: &str) -> PairingRequest {
    PairingRequest::decode(&fixture(name)).unwrap()
}

fn view() -> PairingView {
    let request = request("open");
    let PairingResponse::Opened(context) = request.decode_response(&fixture("opened")).unwrap()
    else {
        panic!()
    };
    PairingView {
        scope: request.scope,
        context,
    }
}

#[test]
fn canonical_mailbox_records_match_independent_bytes() {
    let cases = [
        ("open", "opened"),
        ("inbox", "inbox_page"),
        ("cancel", "cancelled"),
        ("lookup_cancel", "cancel_outcome"),
        ("admit", "admitted"),
        ("lookup_admission", "admission_unknown"),
    ];
    for (req, res) in cases
        .into_iter()
        .map(|(req, res)| (req.to_owned(), res.to_owned()))
        .chain((0..6).flat_map(|phase| {
            [
                (format!("write{phase}"), "written".to_owned()),
                (format!("read{phase}"), format!("phase{phase}")),
            ]
        }))
    {
        let request = request(&req);
        assert_eq!(request.encode().unwrap(), fixture(&req));
        let response = request.decode_response(&fixture(&res)).unwrap();
        assert_eq!(request.encode_response(&response).unwrap(), fixture(&res));
    }
    let view = view();
    assert_eq!(
        request("cancel")
            .cancellation_hash(view.context.recipient.device)
            .unwrap()
            .as_slice(),
        fixture("cancel_hash")
    );
    assert_eq!(
        request("cancel")
            .decode_response(&fixture("cancelled"))
            .unwrap(),
        PairingResponse::Cancellation(PairingCancellationReceipt::Committed)
    );
    assert_eq!(
        request("read3")
            .decode_response(&fixture("missing"))
            .unwrap(),
        PairingResponse::Phase(None)
    );
    assert_eq!(
        request("lookup_admission")
            .decode_response(&fixture("admission_unknown"))
            .unwrap(),
        PairingResponse::Admission(EntryReceipt::NotRecorded)
    );
    let entry = SignedEntry::decode(&fixture("entry")).unwrap();
    assert_eq!(entry.encode(), fixture("entry"));
    assert_eq!(entry.hash(&view.scope).as_slice(), fixture("entry_hash"));
}

#[test]
fn mailbox_carriers_reject_malformed_or_misrouted_values() {
    for name in [
        "open",
        "inbox",
        "cancel",
        "lookup_cancel",
        "admit",
        "write5",
        "read4",
    ] {
        let mut wire = fixture(name);
        assert!(PairingRequest::decode(&wire[..wire.len() - 1]).is_err());
        wire.push(0);
        assert!(PairingRequest::decode(&wire).is_err());
    }
    let mut bad = fixture("read4");
    *bad.last_mut().unwrap() = 6;
    assert!(PairingRequest::decode(&bad).is_err());
    bad.pop();
    bad.extend([0x18, 4]);
    assert!(PairingRequest::decode(&bad).is_err());
    let mut bad = fixture("admit");
    *bad.last_mut().unwrap() = 0x81;
    bad.push(0xf6);
    assert!(PairingRequest::decode(&bad).is_err());
    let mut bad = fixture("write5");
    let attempt = view().context.attempt;
    let index = bad.windows(32).position(|slot| slot == attempt).unwrap();
    bad[index] ^= 1;
    assert_eq!(
        PairingRequest::decode(&bad),
        Err(Error::PairingViewMismatch)
    );
    let mut read = request("read5");
    read.action = PairingAction::Read {
        attempt: [0; 32],
        phase: PairingPhase::Grant,
    };
    assert_eq!(
        read.decode_response(&fixture("phase5")),
        Err(Error::PairingViewMismatch)
    );
    assert!(
        request("read4")
            .decode_response(&fixture("phase1"))
            .is_err()
    );
    assert!(
        request("write0")
            .decode_response(&fixture("missing"))
            .is_err()
    );
    assert!(
        request("inbox")
            .decode_response(&fixture("unordered_inbox"))
            .is_err()
    );
    let mut inbox = request("inbox");
    inbox.action = PairingAction::Inbox {
        after: Some(attempt),
        limit: 128,
    };
    assert!(inbox.decode_response(&fixture("inbox_page")).is_err());
    inbox.action = PairingAction::Inbox {
        after: None,
        limit: 1,
    };
    assert!(inbox.decode_response(&fixture("inbox_page")).is_err());
    let mut open = request("open");
    let PairingAction::Open { recipient, .. } = &mut open.action else {
        panic!()
    };
    recipient.signing_key[0] ^= 1;
    assert!(open.decode_response(&fixture("opened")).is_err());
    let mut admit = request("admit");
    let mut bad = fixture("admitted");
    *bad.last_mut().unwrap() ^= 1;
    assert!(admit.decode_response(&bad).is_err());
    admit.scope.service[0] ^= 1;
    assert!(admit.decode_response(&fixture("admitted")).is_err());
}

#[test]
fn candidate_log_uses_purpose_zero_and_never_accepts_a_later_tip() {
    let view = view();
    let request = PairingLogRequest::decode(&fixture("candidate_log")).unwrap();
    assert_eq!(request.attempt(), view.context.attempt);
    assert_eq!(request.encode(), fixture("candidate_log"));
    let page = request
        .decode_page(&view, &fixture("candidate_page"))
        .unwrap();
    assert_eq!(page.tip, view.context.pin);
    assert_eq!(page.entries.len(), 2);
    assert_eq!(
        request.encode_page(&view, &page).unwrap(),
        fixture("candidate_page")
    );
    assert_eq!(
        request.decode_page(&view, &fixture("admitted_page")),
        Err(Error::PinMismatch)
    );
    let mut other = view;
    other.context.attempt[0] ^= 1;
    assert_eq!(
        request.decode_page(&other, &fixture("candidate_page")),
        Err(Error::PairingViewMismatch)
    );
    assert!(PairingLogRequest::decode(&fixture("recovery_log")).is_err());
    assert!(RecoveryLogRequest::decode(&fixture("candidate_log")).is_err());
}

#[cfg(feature = "verify")]
mod verification {
    use super::*;
    use situate_sync_protocol::{
        LogPin, OperationBinding, PairingAdmissionContext, PairingMailbox, PairingValue,
        RecoveryLogPage, SessionIdentity, VerifiedLog,
    };

    fn predecessor() -> VerifiedLog {
        let view = view();
        let page = PairingLogRequest::decode(&fixture("candidate_log"))
            .unwrap()
            .decode_page(&view, &fixture("candidate_page"))
            .unwrap();
        page.verify_complete(view.scope, fixture("genesis_key").try_into().unwrap(), None)
            .unwrap()
    }

    fn entry(name: &str) -> SignedEntry {
        SignedEntry::decode(&fixture(name)).unwrap()
    }

    fn phase(name: &str) -> (PairingPhase, PairingValue) {
        let PairingAction::Write { phase, value, .. } = request(name).action else {
            panic!()
        };
        (phase, value)
    }

    fn recipient() -> SessionIdentity {
        let view = view();
        SessionIdentity {
            account: view.scope.account,
            device: view.context.recipient.device,
        }
    }

    fn approver() -> SessionIdentity {
        SessionIdentity {
            device: view().context.approver.device,
            ..recipient()
        }
    }

    fn record(mailbox: &mut PairingMailbox, log: &VerifiedLog, index: u8) {
        let (phase, value) = phase(&format!("write{index}"));
        let caller = if [0, 2, 5].contains(&index) {
            approver()
        } else {
            recipient()
        };
        mailbox.record(log, caller, 1000, phase, value).unwrap();
    }

    fn live_context(mailbox: &PairingMailbox) -> PairingAdmissionContext<'_> {
        PairingAdmissionContext {
            caller: recipient(),
            operation: OperationBinding::Unused,
            now: 1000,
            pending_mailbox: mailbox,
            copy_current: true,
            cut_open: false,
            candidate_eligible: true,
            approver_unfenced: true,
        }
    }

    #[test]
    fn replays_historical_admissions_and_allows_any_active_approver() {
        let view = view();
        let request = RecoveryLogRequest::new(view.scope, None, 128, None).unwrap();
        let page = RecoveryLogPage::decode(request, &fixture("admitted_page"), None).unwrap();
        let mut log = page
            .verify_complete(
                view.scope,
                fixture("genesis_key").try_into().unwrap(),
                Some(LogPin {
                    counter: 2,
                    hash: fixture("entry_hash").try_into().unwrap(),
                }),
            )
            .unwrap();
        assert_eq!(
            log.device(view.context.recipient.device),
            Some(&view.context.recipient)
        );
        assert_eq!(log.tip(), (2, fixture("entry_hash").try_into().unwrap()));
        assert_eq!(
            log.replay(&entry("used_attempt")),
            Err(Error::DuplicatePairingAttempt)
        );
        assert_eq!(log.roster().len(), 2);
        log.replay(&entry("member_approver")).unwrap();
        assert_eq!(log.roster().len(), 3);
        assert_eq!(log.tip().0, 3);
        let other_pin = LogPin {
            counter: 2,
            hash: [0; 32],
        };
        assert!(matches!(
            page.verify_complete(
                view.scope,
                fixture("genesis_key").try_into().unwrap(),
                Some(other_pin)
            ),
            Err(Error::PinMismatch)
        ));
    }

    #[test]
    fn rejects_invalid_evidence_without_advancing_roster_or_tip() {
        let mut log = predecessor();
        let prior = log.tip();
        for (name, error) in [
            ("wrong_token", Error::Authentication),
            ("wrong_proof_operation", Error::InvalidSignature),
            ("wrong_proof_scope", Error::InvalidSignature),
            ("wrong_outer_key", Error::InvalidSignature),
            ("wrong_actor", Error::InvalidSigner),
            ("wrong_previous", Error::InvalidPredecessor),
            ("wrong_generation", Error::PairingViewMismatch),
            ("wrong_epoch", Error::EpochMismatch),
            ("wrong_pin", Error::PairingViewMismatch),
            ("wrong_roster_keys", Error::PairingRoleMismatch),
            ("bad_confirmation", Error::InvalidSignature),
            ("bad_approval", Error::InvalidSignature),
        ] {
            assert_eq!(log.replay(&entry(name)), Err(error), "{name}");
            assert_eq!(log.tip(), prior);
            assert_eq!(log.roster(), &[view().context.approver]);
        }
        log.replay(&entry("entry")).unwrap();
    }

    #[test]
    fn live_admission_requires_a_matching_verified_grant_and_recipient_proof() {
        let prior = view().context;
        let mut log = predecessor();
        let mut mailbox = PairingMailbox::open(
            &log,
            recipient(),
            approver().device,
            prior.recipient,
            prior.attempt,
            1000,
        )
        .unwrap();
        assert_eq!(*mailbox.view(), view());
        for index in 0..5 {
            record(&mut mailbox, &log, index);
        }
        let (grant_phase, _) = phase("write5");
        for (name, error) in [
            ("other_transcript", Error::PairingViewMismatch),
            ("corrupted_grant", Error::Authentication),
        ] {
            let (_, grant) = phase(name);
            assert_eq!(
                mailbox.record(&log, approver(), 1000, grant_phase, grant),
                Err(error)
            );
        }
        assert_eq!(
            mailbox.read(&log, recipient(), 1000, grant_phase).unwrap(),
            None
        );
        assert_eq!(
            log.admit_pairing(&entry("entry"), live_context(&mailbox)),
            Err(Error::PairingViewMismatch)
        );
        record(&mut mailbox, &log, 5);
        record(&mut mailbox, &log, 5); // exact retry
        assert_eq!(
            mailbox.read(&log, approver(), 1000, grant_phase),
            Err(Error::PairingRoleMismatch)
        );
        assert_eq!(
            mailbox.read(&log, recipient(), 1000, grant_phase).unwrap(),
            Some(&phase("write5").1)
        );
        assert_eq!(
            log.admit_pairing(&entry("different_grant"), live_context(&mailbox)),
            Err(Error::PairingViewMismatch)
        );
        assert_eq!(
            log.admit_pairing(&entry("wrong_token"), live_context(&mailbox)),
            Err(Error::Authentication)
        );
        assert_eq!(log.tip().1, prior.pin);
        assert_eq!(log.roster(), &[prior.approver]);
        log.admit_pairing(&entry("entry"), live_context(&mailbox))
            .unwrap();
        assert_eq!(log.device(prior.recipient.device), Some(&prior.recipient));
    }

    #[test]
    fn live_attempts_do_not_survive_expiry_stale_tips_fences_or_conflicts() {
        let mut log = predecessor();
        let mut mailbox = PairingMailbox::new(view()).unwrap();
        let (salt_phase, salt) = phase("write2");
        assert_eq!(
            mailbox.record(&log, recipient(), 1000, salt_phase, salt.clone()),
            Err(Error::PairingRoleMismatch)
        );
        assert_eq!(
            mailbox.record(&log, approver(), 1000, salt_phase, salt),
            Err(Error::PairingPhaseOutOfOrder)
        );
        for index in 0..6 {
            record(&mut mailbox, &log, index);
        }
        let mut context = live_context(&mailbox);
        context.now = view().context.expires;
        assert_eq!(
            log.admit_pairing(&entry("entry"), context),
            Err(Error::PairingStopped)
        );
        let mut context = live_context(&mailbox);
        context.approver_unfenced = false;
        assert_eq!(
            log.admit_pairing(&entry("entry"), context),
            Err(Error::PairingStopped)
        );
        let mut context = live_context(&mailbox);
        context.cut_open = true;
        assert_eq!(
            log.admit_pairing(&entry("entry"), context),
            Err(Error::PairingStopped)
        );
        let mut context = live_context(&mailbox);
        context.caller = approver();
        assert_eq!(
            log.admit_pairing(&entry("entry"), context),
            Err(Error::InvalidSigner)
        );
        let mut advanced = predecessor();
        advanced.replay(&entry("second")).unwrap();
        assert_eq!(
            advanced.admit_pairing(&entry("entry"), live_context(&mailbox)),
            Err(Error::InvalidPredecessor)
        );
        assert_eq!(
            mailbox.read(&advanced, recipient(), 1000, PairingPhase::Grant),
            Err(Error::PairingViewMismatch)
        );
        assert_eq!(
            mailbox.record(
                &log,
                approver(),
                1000,
                PairingPhase::ApproverCommitment,
                PairingValue::Commitment([0; 32])
            ),
            Err(Error::PairingPhaseConflict)
        );
        assert!(mailbox.is_poisoned());
        assert!(
            log.admit_pairing(&entry("entry"), live_context(&mailbox))
                .is_err()
        );
        assert_eq!(log.roster().len(), 1);
        assert_eq!(advanced.roster().len(), 1);
    }

    #[cfg(feature = "client")]
    #[test]
    fn client_opens_grant_and_signs_the_exact_independent_admission() {
        use ring::signature::Ed25519KeyPair;
        use situate_sync_protocol::{
            PairingRole, PairingTranscript, pairing_envelope::open_pairing_candidate,
        };
        let log = predecessor();
        let view = view();
        let mut transcript = PairingTranscript::new(view).unwrap();
        for (role, session, commit) in [
            (PairingRole::Approver, approver(), "write0"),
            (PairingRole::Recipient, recipient(), "write1"),
        ] {
            let PairingValue::Commitment(commitment) = phase(commit).1 else {
                panic!()
            };
            transcript
                .record_commitment(&view, role, session.device, commitment)
                .unwrap();
        }
        for (role, session, salt) in [
            (PairingRole::Approver, approver(), "write2"),
            (PairingRole::Recipient, recipient(), "write3"),
        ] {
            let PairingValue::Salt(salt) = phase(salt).1 else {
                panic!()
            };
            transcript
                .record_opening(&view, role, session.device, salt)
                .unwrap();
        }
        let PairingValue::Confirmation(confirmation) = phase("write4").1 else {
            panic!()
        };
        let PairingValue::Grant(grant) = phase("write5").1 else {
            panic!()
        };
        let candidate = open_pairing_candidate(
            &transcript.comparison().unwrap(),
            &confirmation,
            &fixture("recipient_hpke").try_into().unwrap(),
            &grant,
        )
        .unwrap();
        let key = Ed25519KeyPair::from_seed_unchecked(&[b'B'; 32]).unwrap();
        assert_eq!(*candidate.content_key, [b'W'; 32]);
        assert_eq!(
            candidate
                .sign_admission(&log, [b'O'; 32], &key)
                .unwrap()
                .encode(),
            fixture("entry")
        );
    }

    #[cfg(feature = "client")]
    #[test]
    fn reopens_only_the_exact_signed_grant_with_the_original_recipient_keys() {
        use ring::signature::Ed25519KeyPair;
        use situate_sync_protocol::pairing_envelope::reopen_pairing_grant;
        let mut log = predecessor();
        let scope = view().scope;
        let signer = Ed25519KeyPair::from_seed_unchecked(&[b'B'; 32]).unwrap();
        let wrong_signer = Ed25519KeyPair::from_seed_unchecked(&[b'Z'; 32]).unwrap();
        let hpke = fixture("recipient_hpke").try_into().unwrap();
        let PairingValue::Grant(grant) = phase("write5").1 else {
            panic!()
        };
        let original = entry("entry");
        let opened = reopen_pairing_grant(scope, &original, &signer, &hpke, &grant).unwrap();
        assert_eq!(opened.genesis_signing_key, log.creator().signing_key);
        log.replay(&original).unwrap();
        assert_eq!(*opened.content_key, [b'W'; 32]);
        let mut other = scope;
        other.service[0] ^= 1;
        assert!(reopen_pairing_grant(other, &original, &signer, &hpke, &grant).is_err());
        assert!(reopen_pairing_grant(scope, &original, &wrong_signer, &hpke, &grant).is_err());
        assert!(reopen_pairing_grant(scope, &original, &signer, &[8; 32], &grant).is_err());
        for name in [
            "wrong_token",
            "wrong_proof_operation",
            "wrong_previous",
            "different_grant",
        ] {
            assert!(
                reopen_pairing_grant(scope, &entry(name), &signer, &hpke, &grant).is_err(),
                "{name}"
            );
        }
        let PairingValue::Grant(corrupted) = phase("corrupted_grant").1 else {
            panic!()
        };
        assert!(reopen_pairing_grant(scope, &original, &signer, &hpke, &corrupted).is_err());
    }
}
