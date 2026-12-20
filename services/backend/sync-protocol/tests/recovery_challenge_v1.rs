use situate_sync_protocol::{Error, RecoveryChallenge, Scope};

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("vectors/recovery_challenge_v1.txt")
        .lines()
        .find_map(|line| {
            let (key, hex) = line.split_once(' ')?;
            (key == name).then_some(hex)
        })
        .unwrap_or_else(|| panic!("missing vector {name}"));
    let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty(), "odd-length vector {name}");
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

#[test]
fn canonical_challenge_and_proof_message_match_independent_vectors() {
    let scope = Scope::decode(&vector("scope")).unwrap();
    let bytes = vector("challenge");
    let challenge = RecoveryChallenge::decode(&bytes).unwrap();
    assert_eq!(challenge.id, [b'C'; 32]);
    assert_eq!(challenge.expires, 1_700_000_300);
    assert_eq!(challenge.encode(), bytes);
    let operation = vector("operation").try_into().unwrap();
    assert_eq!(
        challenge.proof_message(&scope, &operation),
        vector("message")
    );
    let largest = vector("challenge_max_uints");
    let challenge = RecoveryChallenge::decode(&largest).unwrap();
    assert_eq!(challenge.expires, u64::MAX);
    assert_eq!(challenge.epoch.get(), u64::MAX);
    assert_eq!(challenge.generation.get(), u64::MAX);
    assert_eq!(challenge.encode(), largest);
}

#[test]
fn rejects_malformed_noncanonical_or_oversized_challenges() {
    for (name, error) in [
        ("nonminimal_expiry", Error::InvalidCbor),
        ("zero_epoch", Error::InvalidRecord),
        ("zero_generation", Error::InvalidRecord),
        ("short_pin", Error::InvalidLength),
        ("invalid_recipient", Error::InvalidUuid),
    ] {
        assert_eq!(
            RecoveryChallenge::decode(&vector(name)),
            Err(error),
            "{name}"
        );
    }
    let mut bytes = vector("challenge");
    assert!(RecoveryChallenge::decode(&bytes[..bytes.len() - 1]).is_err());
    bytes.push(0xf6);
    assert_eq!(RecoveryChallenge::decode(&bytes), Err(Error::InvalidCbor));
    let mut largest = vector("challenge_max_uints");
    largest.push(0xf6);
    assert_eq!(
        RecoveryChallenge::decode(&largest),
        Err(Error::InvalidLength)
    );
}

#[cfg(feature = "verify")]
#[test]
fn verifier_accepts_only_the_proof_for_the_exact_published_predecessor_and_operation() {
    use situate_sync_protocol::{GenesisAttachment, SignedEntry, VerifiedLog};

    let scope = Scope::decode(&vector("scope")).unwrap();
    let challenge = RecoveryChallenge::decode(&vector("challenge")).unwrap();
    let genesis = SignedEntry::decode(&vector("genesis")).unwrap();
    let publication = SignedEntry::decode(&vector("publication")).unwrap();
    let attachment = vector("attachment");
    let record = GenesisAttachment::decode(&attachment).unwrap().record;
    let mut log = VerifiedLog::from_genesis(
        scope,
        vector("genesis_key").try_into().unwrap(),
        &genesis,
        record,
    )
    .unwrap();
    let operation = vector("operation").try_into().unwrap();
    let proof = vector("proof").try_into().unwrap();
    assert_eq!(
        challenge.verify_proof(&log, &challenge.recipient, &operation, &proof),
        Err(Error::InvalidPredecessor)
    );
    log.replay_publication(&publication).unwrap();
    assert_eq!(
        challenge.verify_proof(&log, &challenge.recipient, &operation, &proof),
        Ok(())
    );
    assert_eq!(
        challenge.verify_proof(&log, &challenge.recipient, &[0; 32], &proof),
        Err(Error::InvalidSignature)
    );
    assert_eq!(
        challenge.verify_proof(&log, log.creator(), &operation, &proof),
        Err(Error::InvalidSigner)
    );
}

#[cfg(feature = "client")]
mod proofs {
    use std::{
        num::NonZeroU64,
        time::{Duration, Instant},
    };

    use ring::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey};
    use situate_sync_protocol::{
        DeviceRecord, GenesisAttachment, Id, LocalRecoveryRecipient, LogPin,
        ReceivedRecoveryChallenge, RecoveryKey, RecoveryProofError, ReturningLog, SignedEntry,
        UuidV4, VerifiedLog, open_recovery,
    };

    use super::*;

    struct Scenario {
        scope: Scope,
        challenge: RecoveryChallenge,
        attachment: Vec<u8>,
        genesis: SignedEntry,
        publication: SignedEntry,
    }

    impl Scenario {
        fn new(prefix: &str) -> Self {
            let value = |name| vector(&format!("{prefix}{name}"));
            Self {
                scope: Scope::decode(&value("scope")).unwrap(),
                challenge: RecoveryChallenge::decode(&value("challenge")).unwrap(),
                attachment: value("attachment"),
                genesis: SignedEntry::decode(&value("genesis")).unwrap(),
                publication: SignedEntry::decode(&value("publication")).unwrap(),
            }
        }

        fn log(&self, published: bool) -> VerifiedLog {
            let mut log = VerifiedLog::from_genesis(
                self.scope,
                genesis_key(),
                &self.genesis,
                self.attachment().record,
            )
            .unwrap();
            if published {
                log.replay_publication(&self.publication).unwrap();
            }
            log
        }

        fn attachment(&self) -> GenesisAttachment<'_> {
            GenesisAttachment::decode(&self.attachment).unwrap()
        }

        fn receive(&self, at: Instant) -> ReceivedRecoveryChallenge {
            ReceivedRecoveryChallenge::new(self.scope, self.challenge, at)
        }
    }

    fn genesis_key() -> [u8; 32] {
        vector("genesis_key").try_into().unwrap()
    }

    fn own_device() -> LocalRecoveryRecipient {
        let device = UuidV4::from_bytes(vector("recipient_id").try_into().unwrap()).unwrap();
        let signing = Ed25519KeyPair::from_seed_unchecked(&[b'N'; 32]).unwrap();
        let recipient =
            LocalRecoveryRecipient::from_local_keys(device, &signing, &[b'J'; 32]).unwrap();
        assert_eq!(
            recipient.record().signing_key.as_slice(),
            vector("recipient_signing")
        );
        assert_eq!(
            recipient.record().hpke_key.as_slice(),
            vector("recipient_hpke")
        );
        recipient
    }

    fn key() -> RecoveryKey {
        RecoveryKey::parse(
            "situate-r1-000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
        )
        .unwrap()
    }

    fn operation() -> Id {
        vector("operation").try_into().unwrap()
    }

    #[test]
    fn signs_exact_independent_proof_after_saved_pin_replay() {
        let scenario = Scenario::new("");
        let mut returning = ReturningLog::from_genesis(
            scenario.scope,
            genesis_key(),
            LogPin {
                counter: 1,
                hash: scenario.challenge.pin,
            },
            &scenario.genesis,
            scenario.attachment().record,
        )
        .unwrap();
        returning.replay_publication(&scenario.publication).unwrap();
        let log = returning.finish().unwrap();
        let received_at = Instant::now();
        let proof = scenario
            .receive(received_at)
            .sign_proof(
                &log,
                &own_device(),
                &key(),
                scenario.attachment(),
                &operation(),
                received_at + Duration::from_millis(299_999),
            )
            .unwrap();
        assert_eq!(proof.as_slice(), vector("proof"));
        let verifier = UnparsedPublicKey::new(&ED25519, log.record().recovery_key);
        assert!(verifier.verify(&vector("message"), &proof).is_ok());
        let other_scope = Scenario::new("other_").scope;
        assert!(
            verifier
                .verify(
                    &scenario.challenge.proof_message(&other_scope, &operation()),
                    &proof
                )
                .is_err()
        );
        assert!(
            verifier
                .verify(
                    &scenario.challenge.proof_message(&scenario.scope, &[1; 32]),
                    &proof
                )
                .is_err()
        );
    }

    #[test]
    fn does_not_sign_at_expiry_or_when_local_time_precedes_receipt() {
        let scenario = Scenario::new("");
        let log = scenario.log(true);
        let before = Instant::now();
        let receipt = before + Duration::from_secs(1);
        let received = scenario.receive(receipt);
        for now in [before, receipt + Duration::from_secs(300)] {
            assert_eq!(
                received.sign_proof(
                    &log,
                    &own_device(),
                    &key(),
                    scenario.attachment(),
                    &operation(),
                    now
                ),
                Err(RecoveryProofError::Expired)
            );
        }
    }

    #[test]
    fn rejects_wrong_scope_unpublished_tip_and_another_scopes_challenge() {
        let scenario = Scenario::new("");
        let other = Scenario::new("other_");
        let log = scenario.log(true);
        let now = Instant::now();
        let sign = |received: ReceivedRecoveryChallenge, log: &VerifiedLog| {
            received.sign_proof(
                log,
                &own_device(),
                &key(),
                scenario.attachment(),
                &operation(),
                now,
            )
        };
        assert_eq!(
            sign(scenario.receive(now), &other.log(true)),
            Err(Error::Authentication.into())
        );
        assert_eq!(
            sign(
                ReceivedRecoveryChallenge::new(scenario.scope, other.challenge, now),
                &log
            ),
            Err(Error::PinMismatch.into())
        );
        let unpublished = scenario.log(false);
        let challenge = RecoveryChallenge {
            pin: unpublished.tip().1,
            ..scenario.challenge
        };
        assert_eq!(
            sign(
                ReceivedRecoveryChallenge::new(scenario.scope, challenge, now),
                &unpublished
            ),
            Err(Error::InvalidPredecessor.into())
        );
    }

    #[test]
    fn checks_exact_record_generation_epoch_and_all_recipient_fields() {
        let scenario = Scenario::new("");
        let log = scenario.log(true);
        let now = Instant::now();
        let sign = |challenge, attachment| {
            ReceivedRecoveryChallenge::new(scenario.scope, challenge, now).sign_proof(
                &log,
                &own_device(),
                &key(),
                attachment,
                &operation(),
                now,
            )
        };
        let base = scenario.challenge;
        let next = NonZeroU64::new(2).unwrap();
        for challenge in [
            RecoveryChallenge {
                record_hash: [1; 32],
                ..base
            },
            RecoveryChallenge {
                generation: next,
                ..base
            },
            RecoveryChallenge {
                epoch: next,
                ..base
            },
        ] {
            assert_eq!(
                sign(challenge, scenario.attachment()),
                Err(Error::InvalidRecord.into())
            );
        }
        let recipient = own_device().record();
        for recipient in [
            DeviceRecord {
                device: log.creator().device,
                ..recipient
            },
            DeviceRecord {
                signing_key: log.creator().signing_key,
                ..recipient
            },
            DeviceRecord {
                hpke_key: log.creator().hpke_key,
                ..recipient
            },
        ] {
            assert_eq!(
                sign(
                    RecoveryChallenge { recipient, ..base },
                    scenario.attachment()
                ),
                Err(Error::InvalidSigner.into())
            );
            let challenge = RecoveryChallenge { recipient, ..base };
            assert_eq!(
                challenge.verify_proof(&log, &recipient, &operation(), &[0; 64]),
                Err(Error::InvalidSigner)
            );
        }
        let wrong_local_key = Ed25519KeyPair::from_seed_unchecked(&[b'X'; 32]).unwrap();
        let wrong_local = LocalRecoveryRecipient::from_local_keys(
            recipient.device,
            &wrong_local_key,
            &[b'J'; 32],
        )
        .unwrap();
        assert_eq!(
            scenario.receive(now).sign_proof(
                &log,
                &wrong_local,
                &key(),
                scenario.attachment(),
                &operation(),
                now
            ),
            Err(Error::InvalidSigner.into()),
        );
        let other = Scenario::new("other_");
        assert_eq!(
            sign(base, other.attachment()),
            Err(Error::InvalidRecord.into())
        );
        let attachment = scenario.attachment();
        let wrong_ciphertext = [0; situate_sync_protocol::RECOVERY_CIPHERTEXT_BYTES];
        assert_eq!(
            sign(
                base,
                GenesisAttachment {
                    ciphertext: &wrong_ciphertext,
                    ..attachment
                }
            ),
            Err(Error::InvalidRecord.into())
        );
    }

    #[test]
    fn refuses_an_exact_signed_record_that_opens_to_a_different_genesis_key() {
        let scenario = Scenario::new("wrong_g_");
        let log = scenario.log(true);
        let attachment = scenario.attachment();
        let opened = open_recovery(&scenario.scope, &key(), attachment).unwrap();
        assert_ne!(opened.genesis_signing_key, log.creator().signing_key);
        let now = Instant::now();
        assert_eq!(
            scenario.receive(now).sign_proof(
                &log,
                &own_device(),
                &key(),
                attachment,
                &operation(),
                now
            ),
            Err(Error::InvalidRecord.into())
        );
    }
}
