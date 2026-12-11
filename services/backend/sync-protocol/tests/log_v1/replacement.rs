use super::*;
use situate_sync_protocol::{
    EntryReceipt, RecoveryLogPage, RecoveryLogRequest, RecoveryReplacementRequest,
};

#[test]
fn action_three_and_its_receipt_use_the_canonical_carrier() {
    let packet = vector("replacement_submit");
    let request = RecoveryReplacementRequest::decode(&packet).unwrap();
    let (entry, attachment) = request.submission().unwrap();
    assert_eq!(entry.encode(), vector("replacement"));
    assert_eq!(request.encode(), packet);
    assert_eq!(attachment.record.generation.get(), 2);
    let reply = EntryReceipt::Committed {
        entry_hash: vector("replacement_hash").try_into().unwrap(),
    };
    assert_eq!(
        request.encode_receipt(reply).unwrap(),
        vector("replacement_reply")
    );
    assert_eq!(
        request.decode_receipt(&vector("replacement_reply")),
        Ok(reply)
    );
    assert_eq!(
        request.encode_receipt(EntryReceipt::NotRecorded),
        Err(Error::InvalidCbor)
    );
    assert_eq!(
        request.encode_receipt(EntryReceipt::Committed {
            entry_hash: [0; 32]
        }),
        Err(Error::InvalidCbor)
    );
    let lookup = RecoveryReplacementRequest::read_receipt(scope(), request.operation());
    assert_eq!(lookup.encode(), vector("replacement_lookup"));
    assert_eq!(
        RecoveryReplacementRequest::decode(&lookup.encode()),
        Ok(lookup)
    );
    assert_eq!(
        RecoveryReplacementRequest::decode(&vector("genesis_submit")),
        Err(Error::InvalidCbor)
    );
    assert_eq!(
        RecoveryReplacementRequest::decode(&vector("genesis_receipt_lookup")),
        Err(Error::InvalidCbor)
    );

    let mut tampered = packet.clone();
    *tampered.last_mut().unwrap() ^= 1;
    assert!(RecoveryReplacementRequest::decode(&tampered).is_err());
    let mut trailing = packet;
    trailing.push(0);
    assert_eq!(
        RecoveryReplacementRequest::decode(&trailing),
        Err(Error::InvalidCbor)
    );
}

#[test]
fn history_requires_the_signed_public_descriptor_at_replacement() {
    let request = RecoveryLogRequest::new(scope(), None, 128, None).unwrap();
    let bytes = vector("replacement_page");
    let mut page = RecoveryLogPage::decode(request, &bytes, None).unwrap();
    assert_eq!(page.encode(request).unwrap(), bytes);
    let descriptor = page.entries[2].1.take().unwrap();
    assert_eq!(page.encode(request), Err(Error::InvalidRecord));
    page.entries[2].1 = Some(RecoveryRecord {
        generation: 1.try_into().unwrap(),
        ..descriptor
    });
    assert_eq!(page.encode(request), Err(Error::InvalidRecord));
}

#[cfg(feature = "verify")]
mod verify {
    use super::*;
    use situate_sync_protocol::{
        LogPin, OperationBinding, RecoveryReplacementContext, SessionIdentity, VerifiedLog,
    };

    fn published() -> VerifiedLog {
        let mut log = VerifiedLog::from_genesis(
            scope(),
            vector("rfc8032_key").try_into().unwrap(),
            &entry("genesis"),
            RecoveryRecord::decode(&vector("record")).unwrap(),
        )
        .unwrap();
        log.replay(&entry("publication")).unwrap();
        log
    }

    #[test]
    fn replacement_history_verifies_at_a_returning_pin_and_preserves_head_and_roster() {
        let log = published();
        let request = RecoveryLogRequest::new(scope(), None, 128, None).unwrap();
        let bytes = vector("replacement_page");
        let page = RecoveryLogPage::decode(request, &bytes, None).unwrap();
        let key = log.creator().signing_key;
        let new_pin = LogPin {
            counter: 2,
            hash: vector("replacement_hash").try_into().unwrap(),
        };
        let verified = page.verify_complete(scope(), key, Some(new_pin)).unwrap();
        assert_eq!(verified.tip(), (2, new_pin.hash));
        assert_eq!(verified.head(), log.head());
        assert_eq!(verified.roster(), log.roster());
        assert_eq!(verified.record().epoch.get(), 1);
        assert_eq!(verified.record().generation.get(), 2);
        assert_ne!(verified.record().recovery_key, log.record().recovery_key);
        assert_eq!(
            page.verify_complete(
                scope(),
                key,
                Some(LogPin {
                    hash: [0; 32],
                    ..new_pin
                })
            )
            .err(),
            Some(Error::PinMismatch)
        );
    }

    #[test]
    fn live_replacement_requires_authorization_before_advancing() {
        let request = RecoveryReplacementRequest::decode(&vector("replacement_submit")).unwrap();
        let (entry, attachment) = request.submission().unwrap();
        let mut log = published();
        let original_tip = log.tip();
        let context = RecoveryReplacementContext {
            caller: SessionIdentity {
                account: scope().account,
                device: entry.body().actor,
            },
            operation: OperationBinding::Unused,
            copy_current: true,
            cut_open: false,
            member_unfenced: true,
        };
        for (invalid, error) in [
            (
                RecoveryReplacementContext {
                    member_unfenced: false,
                    ..context
                },
                Error::RecoveryUnavailable,
            ),
            (
                RecoveryReplacementContext {
                    cut_open: true,
                    ..context
                },
                Error::RecoveryUnavailable,
            ),
            (
                RecoveryReplacementContext {
                    copy_current: false,
                    ..context
                },
                Error::RecoveryUnavailable,
            ),
            (
                RecoveryReplacementContext {
                    operation: OperationBinding::AlreadyBound,
                    ..context
                },
                Error::DuplicateOperation,
            ),
            (
                RecoveryReplacementContext {
                    caller: SessionIdentity {
                        device: scope().copy,
                        ..context.caller
                    },
                    ..context
                },
                Error::InvalidSigner,
            ),
        ] {
            assert_eq!(
                log.admit_recovery_replacement(entry, attachment, invalid),
                Err(error)
            );
        }
        let fake = SignedEntry::from_parts(entry.body().clone(), [0; 64]).unwrap();
        assert_eq!(
            log.replay_item(&fake, Some(attachment.record)),
            Err(Error::InvalidSignature)
        );
        assert_eq!(log.replay(entry), Err(Error::InvalidRecord));
        assert_eq!(log.tip(), original_tip);
        assert_eq!(log.record().generation.get(), 1);
        log.admit_recovery_replacement(entry, attachment, context)
            .unwrap();
        assert_eq!(
            log.admit_recovery_replacement(entry, attachment, context),
            Err(Error::InvalidPredecessor)
        );
        assert_eq!(log.record(), &attachment.record);
    }

    #[cfg(feature = "client")]
    mod client {
        use super::*;
        use ring::signature::Ed25519KeyPair;
        use situate_sync_protocol::{
            EntryBody, Head, PendingRecoveryReplacement, RecoveryKey, Transition, UnitPosition,
            create_recovery, open_recovery, seal,
        };

        fn signer() -> Ed25519KeyPair {
            Ed25519KeyPair::from_seed_unchecked(&vector("rfc8032_seed")).unwrap()
        }

        fn replace(
            log: &VerifiedLog,
            operation: [u8; 32],
            descriptor: RecoveryRecord,
        ) -> SignedEntry {
            let (counter, previous) = log.tip();
            EntryBody {
                actor: log.creator().device,
                operation,
                transition: Transition::RecoveryReplacement {
                    counter: (counter + 1).try_into().unwrap(),
                    previous,
                    record_hash: descriptor.hash(log.scope()),
                },
            }
            .sign(log.scope(), &signer())
            .unwrap()
        }

        #[test]
        fn valid_signatures_cannot_skip_generations_rotate_or_reuse_an_operation() {
            let mut log = published();
            let proof_key = vector("rfc8032_key").try_into().unwrap();
            let first = RecoveryRecord {
                generation: 2.try_into().unwrap(),
                id: [27; 32],
                recovery_key: proof_key,
                ..*log.record()
            };
            for (record, error) in [
                (
                    RecoveryRecord {
                        epoch: 2.try_into().unwrap(),
                        ..first
                    },
                    Error::EpochMismatch,
                ),
                (
                    RecoveryRecord {
                        generation: 3.try_into().unwrap(),
                        ..first
                    },
                    Error::InvalidRecord,
                ),
                (
                    RecoveryRecord {
                        id: log.record().id,
                        ..first
                    },
                    Error::InvalidRecord,
                ),
                (
                    RecoveryRecord {
                        recovery_key: [0; 32],
                        ..first
                    },
                    Error::InvalidPublicKey,
                ),
            ] {
                assert_eq!(
                    log.replay_item(&replace(&log, [33; 32], record), Some(record)),
                    Err(error)
                );
            }
            log.replay_item(&replace(&log, [33; 32], first), Some(first))
                .unwrap();
            let next = RecoveryRecord {
                generation: 3.try_into().unwrap(),
                id: [28; 32],
                ..first
            };
            assert_eq!(
                log.replay_item(&replace(&log, [33; 32], next), Some(next)),
                Err(Error::DuplicateOperation)
            );
            log.replay_item(&replace(&log, [34; 32], next), Some(next))
                .unwrap();
            assert_eq!(log.record(), &next);
        }

        #[test]
        fn one_shot_confirmation_seals_the_current_authenticated_key_and_rejects_stale_tip() {
            let scope = scope();
            let genesis_key = vector("rfc8032_key").try_into().unwrap();
            let content_key = [62; 32];
            let (old_key, old_envelope) = create_recovery(
                &scope,
                1.try_into().unwrap(),
                1.try_into().unwrap(),
                &content_key,
                &genesis_key,
            )
            .unwrap();
            let mut genesis = entry("genesis").body().clone();
            let Transition::Genesis { record_hash, .. } = &mut genesis.transition else {
                unreachable!()
            };
            *record_hash = old_envelope.record.hash(&scope);
            let genesis = genesis.sign(&scope, &signer()).unwrap();
            let mut log =
                VerifiedLog::from_genesis(scope, genesis_key, &genesis, old_envelope.record)
                    .unwrap();
            let actor = log.creator().device;
            let revision = [33; 32];
            let manifest = seal(
                &scope,
                1.try_into().unwrap(),
                &content_key,
                revision,
                UnitPosition::Manifest,
                b"synthetic manifest",
            )
            .unwrap();
            let first = EntryBody {
                actor,
                operation: [32; 32],
                transition: Transition::Publication {
                    counter: 1.try_into().unwrap(),
                    previous: log.tip().1,
                    head: Head::new(revision, manifest.reference, vec![]).unwrap(),
                },
            }
            .sign(&scope, &signer())
            .unwrap();
            log.replay(&first).unwrap();
            assert_eq!(
                PendingRecoveryReplacement::prepare(&log, actor, &[0; 32], &manifest.bytes).err(),
                Some(Error::Authentication)
            );
            let pending =
                PendingRecoveryReplacement::prepare(&log, actor, &content_key, &manifest.bytes)
                    .unwrap();
            let concurrent =
                PendingRecoveryReplacement::prepare(&log, actor, &content_key, &manifest.bytes)
                    .unwrap();
            let mut saved = None;
            pending.with_key_for_display(|key| saved = Some(RecoveryKey::parse(key).unwrap()));
            let request = pending.confirm_saved(&log, &signer()).unwrap();
            let (replacement, attachment) = request.submission().unwrap();
            let opened = open_recovery(&scope, &saved.unwrap(), attachment).unwrap();
            assert_eq!(*opened.content_key, content_key);
            assert_eq!(opened.genesis_signing_key, genesis_key);
            assert_eq!(
                open_recovery(&scope, &old_key, attachment).err(),
                Some(Error::Authentication)
            );
            let historical = GenesisAttachment {
                record: old_envelope.record,
                ciphertext: &old_envelope.ciphertext,
            };
            assert_eq!(
                *open_recovery(&scope, &old_key, historical)
                    .unwrap()
                    .content_key,
                content_key
            );
            log.replay_item(replacement, Some(attachment.record))
                .unwrap();
            assert_eq!(
                concurrent.confirm_saved(&log, &signer()),
                Err(Error::InvalidPredecessor)
            );
            let retry = RecoveryReplacementRequest::decode(&request.encode()).unwrap();
            assert_eq!(retry, request);
        }
    }
}
