use situate_sync_protocol::{
    EntryReceipt, Error, RecoveryAdmissionRequest, RecoveryChallenge, ReservationRejection, Scope,
    SignedEntry, Transition,
};

fn fixture(source: &str, name: &str) -> Vec<u8> {
    let (_, hex) = source
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|(key, _)| *key == name)
        .unwrap_or_else(|| panic!("missing vector {name}"));
    let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty());
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn log_vector(name: &str) -> Vec<u8> {
    fixture(include_str!("vectors/log_v1.txt"), name)
}

fn vector(name: &str) -> Vec<u8> {
    fixture(include_str!("vectors/recovery_admission_v1.txt"), name)
}

fn scope() -> Scope {
    Scope::decode(&log_vector("scope")).unwrap()
}

fn entry(name: &str) -> SignedEntry {
    SignedEntry::decode(&vector(name)).unwrap()
}

#[test]
fn canonical_entry_request_and_receipts_match_independent_vectors() {
    let entry = entry("admission");
    let scope = scope();
    assert_eq!(entry.encode(), vector("admission"));
    assert_eq!(
        entry.body().signing_bytes(&scope),
        vector("admission_message")
    );
    assert_eq!(entry.hash(&scope).as_slice(), vector("admission_hash"));
    assert_eq!(entry.body().counter(), 2);
    assert_eq!(
        entry.body().previous().unwrap().as_slice(),
        log_vector("publication_hash")
    );
    let Transition::RecoveryAdmission {
        challenge,
        recipient,
        ..
    } = entry.body().transition
    else {
        panic!("expected kind 2");
    };
    assert_eq!(
        challenge,
        RecoveryChallenge::decode(&vector("challenge")).unwrap()
    );
    assert_eq!(recipient, challenge.recipient);
    assert_eq!(recipient.device, entry.body().actor);

    let hash = entry.hash(&scope);
    let operation = entry.body().operation;
    let submit = RecoveryAdmissionRequest::admit(scope, entry.clone()).unwrap();
    assert_eq!(submit.entry(), Some(&entry));
    let lookup = RecoveryAdmissionRequest::read_receipt(scope, operation);
    assert_eq!(lookup.entry(), None);
    for (request, request_wire, receipt, receipt_wire) in [
        (
            submit.clone(),
            "submit",
            EntryReceipt::Committed { entry_hash: hash },
            "committed",
        ),
        (
            lookup.clone(),
            "lookup",
            EntryReceipt::NotRecorded,
            "lookup_pending",
        ),
    ] {
        assert_eq!(request.scope(), scope);
        assert_eq!(request.operation(), operation);
        assert_eq!(request.encode(), vector(request_wire));
        assert_eq!(
            RecoveryAdmissionRequest::decode(&vector(request_wire)),
            Ok(request.clone())
        );
        assert_eq!(request.encode_receipt(receipt), Ok(vector(receipt_wire)));
        assert_eq!(request.decode_receipt(&vector(receipt_wire)), Ok(receipt));
    }
    let unusable = EntryReceipt::Rejected(ReservationRejection::UnusableProof);
    assert_eq!(submit.encode_receipt(unusable), Ok(vector("unusable")));
    assert_eq!(submit.decode_receipt(&vector("unusable")), Ok(unusable));
    assert_eq!(
        lookup.decode_receipt(&vector("lookup_unusable")),
        Err(Error::InvalidCbor)
    );
    assert_eq!(lookup.encode_receipt(unusable), Err(Error::InvalidCbor));
    let mut wrong_hash = vector("committed");
    *wrong_hash.last_mut().unwrap() ^= 1;
    assert_eq!(submit.decode_receipt(&wrong_hash), Err(Error::InvalidCbor));
    assert_eq!(
        submit.decode_receipt(&vector("lookup_pending")),
        Err(Error::InvalidCbor)
    );
}

#[test]
fn kind_two_and_its_carrier_reject_noncanonical_or_wrong_shapes() {
    for (name, error) in [
        ("nonminimal_counter", Error::InvalidCbor),
        ("truncated_signature", Error::InvalidCbor),
        ("null_predecessor", Error::InvalidPredecessor),
    ] {
        assert_eq!(SignedEntry::decode(&vector(name)), Err(error), "{name}");
    }
    assert_eq!(
        RecoveryAdmissionRequest::decode(&vector("submit_attachment")),
        Err(Error::InvalidCbor)
    );
    assert_eq!(
        RecoveryAdmissionRequest::decode(&vector("submit_wrong_kind")),
        Err(Error::UnsupportedEntryKind)
    );
    let mut trailing = vector("submit");
    trailing.push(0xf6);
    assert_eq!(
        RecoveryAdmissionRequest::decode(&trailing),
        Err(Error::InvalidCbor)
    );
}

#[cfg(feature = "verify")]
mod verification {
    use super::*;
    use situate_sync_protocol::{
        DeviceRecord, LogPin, OperationBinding, RecoveryAdmissionContext, RecoveryRecord,
        ReturningLog, SessionIdentity, UuidV4, VerifiedLog,
    };

    fn genesis_material() -> ([u8; 32], SignedEntry, RecoveryRecord) {
        (
            log_vector("rfc8032_key").try_into().unwrap(),
            SignedEntry::decode(&log_vector("genesis")).unwrap(),
            RecoveryRecord::decode(&log_vector("record")).unwrap(),
        )
    }

    fn first_publication() -> SignedEntry {
        SignedEntry::decode(&log_vector("publication")).unwrap()
    }

    fn unpublished() -> VerifiedLog {
        let (key, genesis, record) = genesis_material();
        VerifiedLog::from_genesis(scope(), key, &genesis, record).unwrap()
    }

    fn published() -> VerifiedLog {
        let mut log = unpublished();
        log.replay(&first_publication()).unwrap();
        log
    }

    fn challenge() -> RecoveryChallenge {
        RecoveryChallenge::decode(&vector("challenge")).unwrap()
    }

    #[test]
    fn replays_admission_and_member_publication_from_trusted_genesis_through_pin() {
        let (key, genesis, record) = genesis_material();
        let first = first_publication();
        let admission = entry("admission");
        let pin = LogPin {
            counter: 2,
            hash: vector("admission_hash").try_into().unwrap(),
        };
        let returning = || ReturningLog::from_genesis(scope(), key, pin, &genesis, record).unwrap();
        let mut shorter = returning();
        shorter.replay(&first).unwrap();
        assert!(matches!(shorter.finish(), Err(Error::PinNotReached)));
        let mut chain = returning();
        chain.replay(&first).unwrap();
        assert_eq!(chain.replay(&entry("fork")), Err(Error::PinMismatch));
        chain.replay(&admission).unwrap();
        let mut verified = chain.finish().unwrap();
        assert_eq!(verified.tip(), (pin.counter, pin.hash));
        assert_eq!(verified.record(), &record);
        let Transition::Publication { head, .. } = &first.body().transition else {
            unreachable!()
        };
        assert_eq!(verified.head(), Some(head));
        assert_eq!(
            verified.roster(),
            &[challenge().recipient, *verified.creator()]
        );
        assert_eq!(
            verified.device(admission.body().actor),
            Some(&challenge().recipient)
        );
        assert_eq!(
            verified.replay(&entry("member_publication_wrong_key")),
            Err(Error::InvalidSignature)
        );
        // The same operation bytes in different (kind, actor) tuples are independent.
        verified.replay(&entry("member_publication")).unwrap();
        assert_eq!(verified.head().unwrap().revision(), [b'S'; 32]);
        assert_eq!(verified.record(), &record);
        assert_eq!(verified.roster().len(), 2);
    }

    #[test]
    fn rejects_invalid_signed_admission_evidence_without_advancing() {
        let mut log = published();
        let tip = log.tip();
        for (name, error) in [
            ("wrong_signer", Error::InvalidSignature),
            ("wrong_scope", Error::InvalidSignature),
            ("wrong_proof", Error::InvalidSignature),
            ("wrong_actor", Error::InvalidSigner),
            ("wrong_counter", Error::InvalidPredecessor),
            ("wrong_previous", Error::InvalidPredecessor),
            ("wrong_pin", Error::PinMismatch),
            ("wrong_epoch", Error::InvalidRecord),
            ("wrong_generation", Error::InvalidRecord),
            ("wrong_record", Error::InvalidRecord),
            ("wrong_recipient", Error::InvalidSigner),
        ] {
            assert_eq!(log.replay(&entry(name)), Err(error), "{name}");
            assert_eq!(log.tip(), tip);
            assert_eq!(log.roster(), &[*log.creator()]);
        }
        log.replay(&entry("admission")).unwrap();
    }

    #[test]
    fn rejects_reused_challenges_and_any_reused_device_credential() {
        let mut log = published();
        log.replay(&entry("admission")).unwrap();
        let tip = log.tip();
        for (name, error) in [
            ("reused_challenge", Error::DuplicateRecoveryChallenge),
            ("duplicate_operation", Error::InvalidSigner),
            ("duplicate_id", Error::InvalidSigner),
            ("duplicate_signing_key", Error::InvalidSigner),
            ("duplicate_hpke_key", Error::InvalidSigner),
        ] {
            assert_eq!(log.replay(&entry(name)), Err(error), "{name}");
            assert_eq!(log.tip(), tip);
            assert_eq!(log.roster().len(), 2);
        }
        log.replay(&entry("second_admission")).unwrap();
        assert_eq!(log.roster().len(), 3);
    }

    #[test]
    fn live_admission_requires_transactional_facts_and_checks_expiry_only_live() {
        let mut log = published();
        let before = log.tip();
        let admission = entry("admission");
        let challenge = challenge();
        let valid = RecoveryAdmissionContext {
            caller: SessionIdentity {
                account: scope().account,
                device: challenge.recipient.device,
            },
            operation: OperationBinding::Unused,
            stored_challenge: challenge,
            now: challenge.expires - 1,
            copy_current: true,
            cut_open: false,
            candidate_eligible: true,
        };
        for (context, error) in [
            (
                RecoveryAdmissionContext {
                    now: challenge.expires,
                    ..valid
                },
                Error::RecoveryChallengeExpired,
            ),
            (
                RecoveryAdmissionContext {
                    stored_challenge: RecoveryChallenge {
                        expires: challenge.expires + 1,
                        ..challenge
                    },
                    ..valid
                },
                Error::RecoveryChallengeMismatch,
            ),
            (
                RecoveryAdmissionContext {
                    caller: SessionIdentity {
                        account: scope().copy,
                        ..valid.caller
                    },
                    ..valid
                },
                Error::InvalidSigner,
            ),
            (
                RecoveryAdmissionContext {
                    caller: SessionIdentity {
                        device: log.creator().device,
                        ..valid.caller
                    },
                    ..valid
                },
                Error::InvalidSigner,
            ),
            (
                RecoveryAdmissionContext {
                    operation: OperationBinding::AlreadyBound,
                    ..valid
                },
                Error::DuplicateOperation,
            ),
            (
                RecoveryAdmissionContext {
                    cut_open: true,
                    ..valid
                },
                Error::RecoveryUnavailable,
            ),
            (
                RecoveryAdmissionContext {
                    copy_current: false,
                    ..valid
                },
                Error::RecoveryUnavailable,
            ),
            (
                RecoveryAdmissionContext {
                    candidate_eligible: false,
                    ..valid
                },
                Error::RecoveryUnavailable,
            ),
        ] {
            assert_eq!(log.admit_recovery(&admission, context), Err(error));
            assert_eq!(log.tip(), before);
        }
        log.admit_recovery(&admission, valid).unwrap();
        let mut historical = published();
        historical.replay(&admission).unwrap();
        assert_eq!(historical.tip(), log.tip());
        assert_eq!(historical.roster(), log.roster());
    }

    #[test]
    fn a_recovery_candidate_requires_publication_and_canonical_keys() {
        let recipient = challenge().recipient;
        assert_eq!(
            unpublished().check_recovery_candidate(&recipient),
            Err(Error::InvalidPredecessor)
        );
        let log = published();
        for bad in [
            DeviceRecord {
                signing_key: [0; 32],
                ..recipient
            },
            DeviceRecord {
                hpke_key: [0; 32],
                ..recipient
            },
        ] {
            assert_eq!(
                log.check_recovery_candidate(&bad),
                Err(Error::InvalidPublicKey)
            );
        }
        assert_eq!(log.check_recovery_candidate(&recipient), Ok(()));
    }

    #[test]
    fn a_full_roster_does_not_accept_an_additional_signed_admission() {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        use situate_sync_protocol::{EntryBody, MAX_LOG_ROSTER};
        use std::num::NonZeroU64;

        let mut log = published();
        let recovery = Ed25519KeyPair::from_seed_unchecked(&vector("recovery_seed")).unwrap();
        for i in 1..=MAX_LOG_ROSTER as u8 {
            let signer = Ed25519KeyPair::from_seed_unchecked(&[i; 32]).unwrap();
            let mut id = *challenge().recipient.device.as_bytes();
            id[15] = i;
            let mut hpke_key = [0; 32];
            hpke_key[0] = i + 2;
            let recipient = DeviceRecord {
                device: UuidV4::from_bytes(id).unwrap(),
                signing_key: signer.public_key().as_ref().try_into().unwrap(),
                hpke_key,
            };
            let tip = log.tip();
            let challenge = RecoveryChallenge {
                id: [i; 32],
                recipient,
                pin: tip.1,
                ..challenge()
            };
            let operation = [b'O'; 32];
            let proof = recovery.sign(&challenge.proof_message(&scope(), &operation));
            let body = EntryBody {
                actor: recipient.device,
                operation,
                transition: Transition::RecoveryAdmission {
                    counter: NonZeroU64::new(tip.0 + 1).unwrap(),
                    previous: tip.1,
                    challenge,
                    proof: proof.as_ref().try_into().unwrap(),
                    recipient,
                },
            };
            let signature = signer.sign(&body.signing_bytes(&scope()));
            let entry =
                SignedEntry::from_parts(body, signature.as_ref().try_into().unwrap()).unwrap();
            if usize::from(i) < MAX_LOG_ROSTER {
                log.replay(&entry).unwrap();
            } else {
                assert_eq!(log.replay(&entry), Err(Error::LogCapacityExceeded));
                assert_eq!(log.tip(), tip);
            }
        }
        assert_eq!(log.roster().len(), MAX_LOG_ROSTER);
    }
}
