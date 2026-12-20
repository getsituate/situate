use situate_sync_protocol::{Error, GenesisAttachment, RecoveryRecord, Scope, SignedEntry};

#[path = "log_v1/git_range.rs"]
mod git_range;
#[path = "log_v1/replacement.rs"]
mod replacement;

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("vectors/log_v1.txt")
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

fn scope() -> Scope {
    Scope::decode(&vector("scope")).unwrap()
}

fn entry(name: &str) -> SignedEntry {
    SignedEntry::decode(&vector(name)).unwrap()
}

#[test]
fn canonical_log_entries_and_domains_match_independent_vectors() {
    let scope = scope();
    for name in [
        "genesis",
        "restart_genesis",
        "publication",
        "restart_publication",
        "replacement",
        "second",
    ] {
        let entry = entry(name);
        assert_eq!(entry.encode(), vector(name));
        assert_eq!(
            entry.body().signing_bytes(&scope),
            vector(&format!("{name}_message"))
        );
        assert_eq!(
            entry.hash(&scope).as_slice(),
            vector(&format!("{name}_hash"))
        );
    }
    let attachment_wire = vector("attachment");
    let attachment = GenesisAttachment::decode(&attachment_wire).unwrap();
    assert_eq!(attachment.encode(), attachment_wire);
    assert_eq!(
        RecoveryRecord::decode(&vector("record")).unwrap(),
        attachment.record
    );
    assert_eq!(attachment.record.encode(), vector("record"));
    assert_eq!(
        attachment.record.hash(&scope).as_slice(),
        vector("record_hash")
    );
    assert_eq!(
        RecoveryRecord::ciphertext_hash(&scope, attachment.ciphertext).as_slice(),
        vector("ct_hash")
    );
}

#[test]
fn malformed_and_unsupported_entries_are_rejected_without_crypto() {
    for (name, error) in [
        ("unknown_kind", Error::UnsupportedEntryKind),
        ("unimplemented_kind", Error::UnsupportedEntryKind),
        ("genesis_parent", Error::InvalidPredecessor),
        ("genesis_counter", Error::InvalidPredecessor),
        ("publication_null_parent", Error::InvalidPredecessor),
        ("replacement_null_parent", Error::InvalidPredecessor),
        ("publication_zero_counter", Error::InvalidPredecessor),
        ("head_unordered", Error::InvalidHead),
        ("head_duplicate", Error::InvalidHead),
        ("head_overlap", Error::InvalidHead),
        ("nonminimal_counter", Error::InvalidCbor),
        ("truncated_signature", Error::InvalidCbor),
        ("trailing_entry", Error::InvalidCbor),
        ("huge_head_count", Error::TooManyPayloadRefs),
    ] {
        assert_eq!(SignedEntry::decode(&vector(name)), Err(error), "{name}");
    }
    assert_eq!(
        RecoveryRecord::decode(&vector("trailing_record")),
        Err(Error::InvalidCbor)
    );
    assert_eq!(
        GenesisAttachment::decode(&vector("short_attachment")),
        Err(Error::InvalidLength)
    );
    let oversized = vec![0; situate_sync_protocol::MAX_LOG_ITEM_BYTES + 1];
    assert_eq!(SignedEntry::decode(&oversized), Err(Error::LogItemTooLarge));
}

#[test]
fn a_head_accepts_256_payload_refs_but_not_257() {
    use situate_sync_protocol::{Head, Transition, UnitRef};

    let mut body = entry("publication").body().clone();
    let Transition::Publication { head, .. } = &mut body.transition else {
        panic!("expected publication")
    };
    let manifest = *head.manifest();
    let revision = head.revision();
    let payload: Vec<_> = (0_u16..257)
        .map(|i| {
            let mut id = [0; 32];
            id[..2].copy_from_slice(&i.to_be_bytes());
            UnitRef::new(id, 100, [9; 32]).unwrap()
        })
        .collect();
    assert_eq!(
        Head::new(revision, manifest, payload.clone(), None, [1; 20]),
        Err(Error::TooManyPayloadRefs)
    );
    *head = Head::new(revision, manifest, payload[..256].to_vec(), None, [1; 20]).unwrap();
    let signed = SignedEntry::from_parts(body, [0; 64]).unwrap();
    assert_eq!(SignedEntry::decode(&signed.encode()), Ok(signed));
}

#[cfg(feature = "verify")]
mod verification {
    use super::*;
    use situate_sync_protocol::{
        LogPin, OperationBinding, PublicationByteBudget, PublicationRoute, ReturningLog,
        VerifiedLog,
    };

    const BUDGET: PublicationByteBudget = PublicationByteBudget::new(1_000_000_000);

    fn genesis_key() -> [u8; 32] {
        vector("rfc8032_key").try_into().unwrap()
    }

    fn record() -> RecoveryRecord {
        RecoveryRecord::decode(&vector("record")).unwrap()
    }

    fn log(name: &str) -> VerifiedLog {
        VerifiedLog::from_genesis(scope(), genesis_key(), &entry(name), record()).unwrap()
    }

    #[test]
    fn genesis_requires_an_independent_key_canonical_keys_and_the_exact_descriptor() {
        let genesis = entry("genesis");
        for (name, key, record, error) in [
            ("genesis", [4; 32], record(), Error::InvalidSigner),
            (
                "signed_wrong_genesis_actor",
                genesis_key(),
                record(),
                Error::InvalidSigner,
            ),
            (
                "signed_same_copy_restart",
                genesis_key(),
                record(),
                Error::RestartMismatch,
            ),
            (
                "signed_weak_hpke_key",
                genesis_key(),
                record(),
                Error::InvalidPublicKey,
            ),
            (
                "signed_wrong_generation",
                genesis_key(),
                RecoveryRecord::decode(&vector("wrong_generation_record")).unwrap(),
                Error::InvalidRecord,
            ),
            (
                "genesis",
                genesis_key(),
                RecoveryRecord {
                    id: [0; 32],
                    ..record()
                },
                Error::InvalidRecord,
            ),
        ] {
            assert_eq!(
                VerifiedLog::from_genesis(scope(), key, &entry(name), record).err(),
                Some(error),
                "{name}"
            );
        }
        let other_scope = Scope {
            service: [2; 32],
            ..scope()
        };
        assert_eq!(
            VerifiedLog::from_genesis(other_scope, genesis_key(), &genesis, record()).err(),
            Some(Error::InvalidRecord)
        );
        let fake = SignedEntry::from_parts(genesis.body().clone(), [0; 64]).unwrap();
        assert_eq!(
            VerifiedLog::from_genesis(scope(), genesis_key(), &fake, record()).err(),
            Some(Error::InvalidSignature)
        );
    }

    #[test]
    fn a_valid_genesis_signature_does_not_authorize_an_invalid_recovery_point() {
        for variant in ["off_curve", "noncanonical", "small_order"] {
            let genesis = entry(&format!("{variant}_recovery_genesis"));
            let record =
                RecoveryRecord::decode(&vector(&format!("{variant}_recovery_record"))).unwrap();
            assert_eq!(
                VerifiedLog::from_genesis(scope(), genesis_key(), &genesis, record).err(),
                Some(Error::InvalidPublicKey),
                "{variant} recovery key"
            );
        }
    }

    #[test]
    fn genesis_admission_checks_caller_reservation_operation_and_ciphertext() {
        let genesis = entry("restart_genesis");
        let attachment_wire = vector("attachment");
        let attachment = GenesisAttachment::decode(&attachment_wire).unwrap();
        let expected = log("restart_genesis").restart();
        let caller = genesis.body().actor;
        let mut modified = *attachment.ciphertext;
        modified[0] ^= 1;
        for (caller, restart, operation, ct, error) in [
            (
                scope().copy,
                expected,
                OperationBinding::Unused,
                attachment.ciphertext,
                Error::InvalidSigner,
            ),
            (
                caller,
                None,
                OperationBinding::Unused,
                attachment.ciphertext,
                Error::RestartMismatch,
            ),
            (
                caller,
                expected,
                OperationBinding::AlreadyBound,
                attachment.ciphertext,
                Error::DuplicateOperation,
            ),
            (
                caller,
                expected,
                OperationBinding::Unused,
                &modified,
                Error::InvalidRecord,
            ),
        ] {
            let result = VerifiedLog::admit_genesis(
                scope(),
                genesis_key(),
                caller,
                restart,
                operation,
                &genesis,
                GenesisAttachment {
                    ciphertext: ct,
                    ..attachment
                },
            );
            assert_eq!(result.err(), Some(error));
        }
        let admitted = VerifiedLog::admit_genesis(
            scope(),
            genesis_key(),
            caller,
            expected,
            OperationBinding::Unused,
            &genesis,
            attachment,
        )
        .unwrap();
        assert_eq!(
            admitted.tip(),
            (0, vector("restart_genesis_hash").try_into().unwrap())
        );
        assert!(admitted.head().is_none());
        assert_eq!(*admitted.record(), attachment.record);
    }

    #[test]
    fn only_a_contiguous_same_scope_publication_with_fresh_ids_advances_the_log() {
        let mut log = log("genesis");
        assert_eq!(
            log.replay_publication(&entry("second")),
            Err(Error::InvalidPredecessor)
        );
        log.replay_publication(&entry("publication")).unwrap();
        let first = log.tip();
        for (name, error) in [
            ("publication", Error::DuplicateOperation),
            ("genesis", Error::InvalidPredecessor),
            ("signed_gap", Error::InvalidPredecessor),
            ("signed_fork", Error::InvalidPredecessor),
            ("signed_duplicate_operation", Error::DuplicateOperation),
            ("signed_duplicate_revision", Error::DuplicateRevision),
            ("signed_payload_as_manifest", Error::InvalidHead),
            ("signed_changed_payload", Error::InvalidHead),
            ("signed_wrong_actor", Error::InvalidSigner),
            ("wrong_signer", Error::InvalidSignature),
            ("wrong_scope_signature", Error::InvalidSignature),
        ] {
            assert_eq!(log.replay_publication(&entry(name)), Err(error), "{name}");
            assert_eq!(log.tip(), first);
            assert_eq!(log.head().unwrap().revision(), [b'R'; 32]);
        }
        log.replay_publication(&entry("second")).unwrap();
        assert_eq!(log.tip(), (2, vector("second_hash").try_into().unwrap()));
        assert_eq!(log.head().unwrap().revision(), [b'S'; 32]);
        assert_eq!(*log.record(), record());
    }

    #[test]
    fn returning_replay_rejects_a_valid_prefix_shorter_than_the_saved_pin() {
        let pin = LogPin {
            counter: 2,
            hash: vector("second_hash").try_into().unwrap(),
        };
        let mut returning =
            ReturningLog::from_genesis(scope(), genesis_key(), pin, &entry("genesis"), record())
                .unwrap();
        returning.replay_publication(&entry("publication")).unwrap();
        assert_eq!(returning.finish().err(), Some(Error::PinNotReached));
    }

    #[test]
    fn returning_replay_requires_the_exact_pin_then_allows_a_contiguous_extension() {
        let pin = LogPin {
            counter: 1,
            hash: vector("publication_hash").try_into().unwrap(),
        };
        let mut returning =
            ReturningLog::from_genesis(scope(), genesis_key(), pin, &entry("genesis"), record())
                .unwrap();
        let fork = entry("first_fork");
        log("genesis").replay_publication(&fork).unwrap();
        assert_eq!(returning.replay_publication(&fork), Err(Error::PinMismatch));

        returning.replay_publication(&entry("publication")).unwrap();
        returning.replay_publication(&entry("second")).unwrap();
        let ready = returning.finish().unwrap();
        assert_eq!(ready.tip(), (2, vector("second_hash").try_into().unwrap()));
        assert_eq!(ready.head().unwrap().revision(), [b'S'; 32]);
    }

    #[test]
    fn returning_replay_checks_genesis_when_the_saved_pin_is_at_zero() {
        let genesis = entry("genesis");
        let pin = LogPin {
            counter: 0,
            hash: vector("genesis_hash").try_into().unwrap(),
        };
        let ready = ReturningLog::from_genesis(scope(), genesis_key(), pin, &genesis, record())
            .unwrap()
            .finish()
            .unwrap();
        assert_eq!(ready.tip(), (pin.counter, pin.hash));
        assert!(ready.head().is_none());
        assert_eq!(
            ReturningLog::from_genesis(
                scope(),
                genesis_key(),
                pin,
                &entry("restart_genesis"),
                record()
            )
            .err(),
            Some(Error::PinMismatch)
        );
    }

    #[test]
    fn publication_admission_checks_complete_scoped_bytes_and_preserves_state_on_failure() {
        let mut log = log("genesis");
        let before = log.tip();
        let publication = entry("publication");
        let actor = publication.body().actor;
        let manifest = vector("manifest");
        let chunk1 = vector("chunk1");
        let chunk2 = vector("chunk2");
        let mut changed_chunk2 = chunk2.clone();
        *changed_chunk2.last_mut().unwrap() ^= 1;
        for (bad_bytes, expected) in [
            (None, Error::MissingUnit),
            (Some(&changed_chunk2[..]), Error::DigestMismatch),
            (Some(&chunk2[..chunk2.len() - 1]), Error::InvalidLength),
        ] {
            let result = log.admit_publication(
                &publication,
                actor,
                OperationBinding::Unused,
                PublicationRoute::Ordinary,
                BUDGET,
                |_, _, unit| match unit.id[0] {
                    b'M' => Some(manifest.as_slice()),
                    b'A' => Some(chunk1.as_slice()),
                    _ => bad_bytes,
                },
            );
            assert_eq!(result, Err(expected));
            assert_eq!(log.tip(), before);
        }
        for (name, error) in [
            ("wrong_origin", Error::HeaderMismatch),
            ("wrong_kind", Error::HeaderMismatch),
            ("wrong_epoch", Error::EpochMismatch),
        ] {
            let wire = vector(&format!("{name}_unit"));
            assert_eq!(
                log.admit_publication(
                    &entry(name),
                    actor,
                    OperationBinding::Unused,
                    PublicationRoute::Ordinary,
                    BUDGET,
                    |_, _, _| Some(&wire)
                ),
                Err(error)
            );
            assert_eq!(log.tip(), before);
        }
        for (caller, operation, error) in [
            (scope().copy, OperationBinding::Unused, Error::InvalidSigner),
            (
                actor,
                OperationBinding::AlreadyBound,
                Error::DuplicateOperation,
            ),
        ] {
            assert_eq!(
                log.admit_publication(
                    &publication,
                    caller,
                    operation,
                    PublicationRoute::Ordinary,
                    BUDGET,
                    |_, _, _| -> Option<Vec<u8>> {
                        panic!("invalid admission must not fetch units")
                    }
                ),
                Err(error)
            );
        }
        assert!(log.head().is_none());

        let manifest2 = vector("manifest2");
        let lookup = |scope_arg: &Scope,
                      epoch: std::num::NonZeroU64,
                      unit: &situate_sync_protocol::UnitRef| {
            assert_eq!(*scope_arg, scope());
            assert_eq!(epoch.get(), 1);
            match unit.id[0] {
                b'M' => Some(manifest.as_slice()),
                b'A' => Some(chunk1.as_slice()),
                b'B' => Some(chunk2.as_slice()),
                b'N' => Some(manifest2.as_slice()),
                _ => None,
            }
        };
        log.admit_publication(
            &publication,
            actor,
            OperationBinding::Unused,
            PublicationRoute::Ordinary,
            BUDGET,
            lookup,
        )
        .unwrap();
        log.admit_publication(
            &entry("second"),
            actor,
            OperationBinding::Unused,
            PublicationRoute::Ordinary,
            BUDGET,
            lookup,
        )
        .unwrap();
        assert_eq!(log.tip(), (2, vector("second_hash").try_into().unwrap()));
    }

    #[cfg(feature = "client")]
    #[test]
    fn replay_preserves_uniqueness_beyond_8192_publications() {
        use ring::signature::Ed25519KeyPair;
        use situate_sync_protocol::{EntryBody, Head, Transition, UnitRef};
        use std::num::NonZeroU64;

        let mut log = log("genesis");
        let scope = scope();
        let actor = entry("genesis").body().actor;
        let key = Ed25519KeyPair::from_seed_unchecked(&vector("rfc8032_seed")).unwrap();
        let shared: Vec<_> = (10..=41)
            .map(|id| UnitRef::new([id; 32], 100, [9; 32]).unwrap())
            .collect();
        let mut wire_bytes = 0;
        for n in 1_u64..=8193 {
            let before = log.tip();
            let mut id = [1; 32];
            id[..8].copy_from_slice(&n.to_be_bytes());
            let manifest = UnitRef::new(id, 100, [9; 32]).unwrap();
            let body = EntryBody {
                actor,
                operation: id,
                transition: Transition::Publication {
                    counter: NonZeroU64::new(n).unwrap(),
                    previous: before.1,
                    head: Head::new(
                        id,
                        manifest,
                        shared.clone(),
                        log.head().map(Head::git_target),
                        id[..20].try_into().unwrap(),
                    )
                    .unwrap(),
                },
            };
            let signed = body.sign(&scope, &key).unwrap();
            wire_bytes += signed.encode().len();
            log.replay_publication(&signed).unwrap();
        }
        assert!(wire_bytes > 16 << 20);
        assert!(log.cache_weight() < 16 << 20);
        let tip = log.tip();
        assert_eq!(tip.0, 8193);
        let mut first = [1; 32];
        first[..8].copy_from_slice(&1u64.to_be_bytes());
        let duplicate = EntryBody {
            actor,
            operation: [0; 32],
            transition: Transition::Publication {
                counter: NonZeroU64::new(8194).unwrap(),
                previous: tip.1,
                head: Head::new(
                    first,
                    UnitRef::new([2; 32], 100, [9; 32]).unwrap(),
                    vec![],
                    log.head().map(Head::git_target),
                    [2; 20],
                )
                .unwrap(),
            },
        }
        .sign(&scope, &key)
        .unwrap();
        assert_eq!(
            log.replay_publication(&duplicate),
            Err(Error::DuplicateRevision)
        );
        assert_eq!(log.tip(), tip);
    }

    #[test]
    fn publication_budget_includes_the_manifest_and_checks_before_loading_any_unit() {
        use std::cell::Cell;

        struct OwnedUnit<'a> {
            bytes: Vec<u8>,
            live: &'a Cell<bool>,
        }
        impl AsRef<[u8]> for OwnedUnit<'_> {
            fn as_ref(&self) -> &[u8] {
                &self.bytes
            }
        }
        impl Drop for OwnedUnit<'_> {
            fn drop(&mut self) {
                self.live.set(false);
            }
        }

        let mut log = log("genesis");
        let before = log.tip();
        let publication = entry("publication");
        let actor = publication.body().actor;
        let bytes = [vector("manifest"), vector("chunk1"), vector("chunk2")];
        let total = bytes.iter().map(|unit| unit.len() as u64).sum::<u64>();
        assert_eq!(
            log.admit_publication(
                &publication,
                actor,
                OperationBinding::Unused,
                PublicationRoute::Ordinary,
                PublicationByteBudget::new(total - 1),
                |_, _, _| -> Option<Vec<u8>> {
                    panic!("over-budget publication must not fetch units")
                }
            ),
            Err(Error::PublicationBudgetExceeded)
        );
        assert_eq!(log.tip(), before);
        assert!(log.head().is_none());

        let live = Cell::new(false);
        log.admit_publication(
            &publication,
            actor,
            OperationBinding::Unused,
            PublicationRoute::Ordinary,
            PublicationByteBudget::new(total),
            |_, _, unit| {
                let index = match unit.id[0] {
                    b'M' => 0,
                    b'A' => 1,
                    b'B' => 2,
                    _ => return None,
                };
                assert!(!live.replace(true));
                Some(OwnedUnit {
                    bytes: bytes[index].clone(),
                    live: &live,
                })
            },
        )
        .unwrap();
        assert!(!live.get());
        assert_eq!(
            log.tip(),
            (1, vector("publication_hash").try_into().unwrap())
        );
    }

    #[test]
    fn restart_first_publication_requires_the_exact_cutover_binding_at_admission() {
        let mut successor = log("restart_genesis");
        let first = entry("restart_publication");
        let actor = first.body().actor;
        let restart = successor.restart().unwrap();
        let wrong = PublicationRoute::RestartCutover(situate_sync_protocol::RestartBinding {
            old_tip: [0; 32],
            ..restart
        });
        for route in [PublicationRoute::Ordinary, wrong] {
            assert_eq!(
                successor.admit_publication(
                    &first,
                    actor,
                    OperationBinding::Unused,
                    route,
                    BUDGET,
                    |_, _, _| -> Option<Vec<u8>> { panic!("wrong route must not fetch units") }
                ),
                Err(Error::RestartMismatch)
            );
            assert_eq!(successor.tip().0, 0);
        }
        let manifest = vector("manifest");
        let chunk1 = vector("chunk1");
        let chunk2 = vector("chunk2");
        successor
            .admit_publication(
                &first,
                actor,
                OperationBinding::Unused,
                PublicationRoute::RestartCutover(restart),
                BUDGET,
                |_, _, unit| match unit.id[0] {
                    b'M' => Some(&manifest),
                    b'A' => Some(&chunk1),
                    b'B' => Some(&chunk2),
                    _ => None,
                },
            )
            .unwrap();

        let mut replayed = log("restart_genesis");
        replayed.replay_publication(&first).unwrap();
        assert_eq!(successor.tip(), replayed.tip());
        assert_eq!(successor.head(), replayed.head());
    }
}

#[cfg(feature = "client")]
#[test]
fn client_signing_matches_independent_entry_vectors() {
    use ring::signature::Ed25519KeyPair;

    let key = Ed25519KeyPair::from_seed_unchecked(&vector("rfc8032_seed")).unwrap();
    assert_eq!(key.sign(b"").as_ref(), vector("rfc8032_signature"));
    for name in ["genesis", "restart_genesis", "publication"] {
        let signed = entry(name).body().clone().sign(&scope(), &key).unwrap();
        assert_eq!(signed.encode(), vector(name));
    }
}
