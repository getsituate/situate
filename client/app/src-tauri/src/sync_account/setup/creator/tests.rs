use std::{collections::HashMap, sync::Mutex};

use situate_sync_protocol::{AccountScope, ReservationRequest};

use super::*;
use crate::sync_account::Reason;

#[derive(Default)]
struct TestVault {
    values: Mutex<HashMap<String, [u8; 32]>>,
    fail_writes: bool,
    wrong_readback: bool,
    fail_removes: bool,
}

impl Vault for TestVault {
    fn read(&self, key: &str) -> Result<Option<[u8; 32]>, Reason> {
        Ok(self
            .values
            .lock()
            .unwrap()
            .get(key)
            .map(|key| if self.wrong_readback { [0; 32] } else { *key }))
    }

    fn write(&self, key: &str, secret: &[u8; 32]) -> Result<(), Reason> {
        if self.fail_writes {
            return Err(Reason::Storage);
        }
        assert!(
            self.values
                .lock()
                .unwrap()
                .insert(key.into(), *secret)
                .is_none()
        );
        Ok(())
    }

    fn remove(&self, key: &str) -> Result<(), Reason> {
        if self.fail_removes {
            return Err(Reason::Storage);
        }
        self.values.lock().unwrap().remove(key);
        Ok(())
    }
}

fn target() -> CreatorTarget {
    CreatorTarget {
        binding: Uuid::new_v4(),
        scope: Scope {
            service: [2; 32],
            account: "7ed69152-b6b5-48d3-83f8-dcc2d33183ca".parse().unwrap(),
            copy: "2bbe1d65-1206-4824-8fd6-7d5972daca80".parse().unwrap(),
        },
        device: "7bca847d-870d-44c9-9384-9f49186e8455".parse().unwrap(),
    }
}

fn reserve(journal: &MutationJournal, target: CreatorTarget) {
    let request = ReservationRequest::Reserve {
        scope: AccountScope {
            service: target.scope.service,
            account: target.scope.account,
        },
        operation: [3; 32],
    };
    let scope = target.pin_scope();
    let original = PendingMutation::new(
        scope.binding,
        MutationKey {
            action: 32,
            operation: [3; 32],
            service: scope.service,
            account: scope.account,
            copy: None,
            device: scope.device,
        },
        request.encode(),
    )
    .unwrap();
    assert!(journal.prepare_reservation(&original).unwrap().is_none());
    let receipt = ReservationResponse::Receipt(ReservationReceipt::Committed {
        copy: target.scope.copy,
    });
    journal
        .record_reservation_receipt(&original, &receipt.encode(request).unwrap())
        .unwrap();
}

fn confirmed(target: CreatorTarget, operation: Id) -> Arc<ConfirmedSetup> {
    let (shown, _) = SetupDraft::new(target.binding, target.scope, target.device, operation)
        .unwrap()
        .show();
    Arc::new(shown.confirm_saved())
}

#[test]
fn creator_device_lookup_uses_only_the_selected_existing_slots() {
    let target = target();
    let confirmation = confirmed(target, [4; 32]);
    let submission = confirmation.genesis_submission().unwrap();
    let body =
        GenesisRequest::Submit(Box::new(confirmation.genesis_submission().unwrap())).encode();
    let pin = genesis_pin(target, &submission, &body);
    let mut vault = TestVault::default();
    load_device_keys(&vault, &pin, Some(&confirmation)).unwrap();
    vault.fail_writes = true;
    let keys = load_device_keys(&vault, &pin, None).unwrap();
    assert!(keys.scope == target.pin_scope());
    assert!(Some(keys.key_ref) == pin.key_ref);
    assert_eq!(keys.signing.public_key().as_ref(), pin.genesis_key);
    assert_eq!(*keys.hpke, *confirmation.hpke_secret);
    let other = Pin {
        scope: PinScope {
            binding: Uuid::new_v4(),
            ..pin.scope
        },
        ..pin
    };
    assert!(matches!(
        load_device_keys(&vault, &other, None),
        Err(GenesisError::KeyStorage)
    ));
    assert_eq!(vault.values.lock().unwrap().len(), 2);
}

#[test]
fn partial_vault_write_does_not_arm_dispatch_and_exact_confirmation_resumes() {
    let data = tempfile::tempdir().unwrap();
    let target = target();
    let journal = MutationJournal::open(data.path(), target.binding).unwrap();
    let pins = PinStore::open(data.path(), target.pin_scope()).unwrap();
    let device = TestVault::default();
    let failed = TestVault {
        fail_writes: true,
        ..Default::default()
    };
    let confirmation = confirmed(target, [4; 32]);
    let start = || GenesisAttempt::Start(Arc::clone(&confirmation));
    assert!(matches!(
        prepare(&journal, &pins, target, start(), &device, &failed),
        Err(GenesisError::ScopeMismatch)
    ));
    assert!(device.values.lock().unwrap().is_empty());
    reserve(&journal, target);
    assert!(matches!(
        prepare(&journal, &pins, target, start(), &failed, &failed),
        Err(GenesisError::KeyStorage)
    ));
    assert!(journal.pending().unwrap().is_none());
    assert_eq!(
        journal.creator_provisioning().unwrap().unwrap().body(),
        confirmation.test_packet()
    );
    assert!(matches!(
        prepare(&journal, &pins, target, start(), &device, &failed),
        Err(GenesisError::KeyStorage)
    ));
    assert_eq!(device.values.lock().unwrap().len(), 2);
    assert!(journal.pending().unwrap().is_none());
    let marker = journal.creator_provisioning().unwrap().unwrap();
    assert_eq!(marker.body(), confirmation.test_packet());
    assert!(load_pin(&pins).unwrap().is_none());

    drop(journal);
    let journal = MutationJournal::open(data.path(), target.binding).unwrap();
    let content = TestVault::default();
    assert!(
        prepare(
            &journal,
            &pins,
            target,
            GenesisAttempt::Retry,
            &device,
            &content
        )
        .unwrap()
        .is_none()
    );
    assert!(device.values.lock().unwrap().is_empty());
    assert!(journal.creator_provisioning().unwrap().is_none());
    let prepared = prepare(&journal, &pins, target, start(), &device, &content)
        .unwrap()
        .unwrap();
    let original = journal.pending().unwrap().unwrap();
    assert_eq!(original.key().action, 0);
    assert_eq!(
        original.body(),
        GenesisRequest::Submit(Box::new(confirmation.genesis_submission().unwrap())).encode()
    );
    assert_eq!(*prepared.keys.content, *confirmation.content_key);
    assert_eq!(content.values.lock().unwrap().len(), 1);
    assert!(load_pin(&pins).unwrap().is_none());

    let other = confirmed(target, [5; 32]);
    assert!(matches!(
        prepare(
            &journal,
            &pins,
            target,
            GenesisAttempt::Start(other),
            &device,
            &content
        ),
        Err(GenesisError::Conflict)
    ));
    assert_eq!(journal.pending().unwrap().unwrap().body(), original.body());
    assert_eq!(device.values.lock().unwrap().len(), 2);
    assert_eq!(content.values.lock().unwrap().len(), 1);
    content.values.lock().unwrap().clear();
    assert!(matches!(
        prepare(
            &journal,
            &pins,
            target,
            GenesisAttempt::Retry,
            &device,
            &content
        ),
        Err(GenesisError::KeyStorage)
    ));
    assert!(journal.pending().unwrap().is_some());
    assert!(content.values.lock().unwrap().is_empty());
}

#[test]
fn incorrect_vault_readback_never_arms_genesis_and_cannot_overwrite_slot() {
    let data = tempfile::tempdir().unwrap();
    let target = target();
    let journal = MutationJournal::open(data.path(), target.binding).unwrap();
    let pins = PinStore::open(data.path(), target.pin_scope()).unwrap();
    reserve(&journal, target);
    let device = TestVault::default();
    let content = TestVault {
        wrong_readback: true,
        ..Default::default()
    };
    let confirmation = confirmed(target, [4; 32]);
    for _ in 0..2 {
        assert!(matches!(
            prepare(
                &journal,
                &pins,
                target,
                GenesisAttempt::Start(Arc::clone(&confirmation)),
                &device,
                &content
            ),
            Err(GenesisError::KeyStorage)
        ));
    }
    assert_eq!(content.values.lock().unwrap().len(), 1);
    assert!(journal.pending().unwrap().is_none());
    assert!(load_pin(&pins).unwrap().is_none());
}

#[test]
fn completed_reservation_cannot_start_again_even_after_pin_loss() {
    let data = tempfile::tempdir().unwrap();
    let target = target();
    let journal = MutationJournal::open(data.path(), target.binding).unwrap();
    let pins = PinStore::open(data.path(), target.pin_scope()).unwrap();
    let device = TestVault::default();
    let content = TestVault::default();
    reserve(&journal, target);
    let original = confirmed(target, [4; 32]);
    let candidate = prepare(
        &journal,
        &pins,
        target,
        GenesisAttempt::Start(original),
        &device,
        &content,
    )
    .unwrap()
    .unwrap();
    let pending = candidate.pending.unwrap();
    pins.initialize_new(&candidate.pin).unwrap();
    journal
        .record_creator_completion(&pending, candidate.pin.entry_hash)
        .unwrap();
    assert!(journal.pending().unwrap().is_none());

    std::fs::remove_file(
        data.path()
            .join("sync-pins")
            .join(format!("{}.pin", target.binding)),
    )
    .unwrap();
    let journal = MutationJournal::open(data.path(), target.binding).unwrap();
    let pins = PinStore::open(data.path(), target.pin_scope()).unwrap();
    assert!(matches!(
        new_draft(&journal, &pins, target, [5; 32]),
        Err(GenesisError::Conflict)
    ));
    for attempt in [
        GenesisAttempt::Lookup,
        GenesisAttempt::Retry,
        GenesisAttempt::Start(confirmed(target, [5; 32])),
    ] {
        assert!(matches!(
            prepare(&journal, &pins, target, attempt, &device, &content),
            Err(GenesisError::Conflict)
        ));
    }
    let (key, entry_hash) = journal.creator_completion().unwrap().unwrap();
    assert_eq!(key.operation, [4; 32]);
    assert_eq!(entry_hash, candidate.pin.entry_hash);
    assert!(journal.pending().unwrap().is_none());
    assert_eq!(device.values.lock().unwrap().len(), 2);
    assert_eq!(content.values.lock().unwrap().len(), 1);
}

#[test]
fn cleanup_marker_survives_partial_cleanup_without_touching_other_slots() {
    let data = tempfile::tempdir().unwrap();
    let target = target();
    let journal = MutationJournal::open(data.path(), target.binding).unwrap();
    let pins = PinStore::open(data.path(), target.pin_scope()).unwrap();
    let device = TestVault::default();
    let mut content = TestVault {
        fail_removes: true,
        ..Default::default()
    };
    reserve(&journal, target);
    let confirmation = confirmed(target, [4; 32]);
    let marker = PendingMutation::new(
        target.binding,
        target.mutation_key([4; 32]),
        confirmation.test_packet(),
    )
    .unwrap();
    journal.record_creator_provisioning(&marker).unwrap();
    let pin = provisioning_pin(target, &marker).unwrap();
    load_keys(&device, &content, &pin, Some(&confirmation)).unwrap();
    device.write("other-attempt", &[11; 32]).unwrap();
    content.write("other-attempt", &[12; 32]).unwrap();

    assert!(matches!(
        prepare(
            &journal,
            &pins,
            target,
            GenesisAttempt::Lookup,
            &device,
            &content
        ),
        Err(GenesisError::KeyStorage)
    ));
    assert!(journal.pending().unwrap().is_none());
    assert!(journal.creator_provisioning().unwrap().is_some());
    assert_eq!(device.values.lock().unwrap().len(), 1);
    assert_eq!(content.values.lock().unwrap().len(), 2);

    content.fail_removes = false;
    let journal = MutationJournal::open(data.path(), target.binding).unwrap();
    assert!(
        prepare(
            &journal,
            &pins,
            target,
            GenesisAttempt::Lookup,
            &device,
            &content
        )
        .unwrap()
        .is_none()
    );
    assert!(journal.creator_provisioning().unwrap().is_none());
    assert_eq!(
        *device.values.lock().unwrap(),
        HashMap::from([("other-attempt".into(), [11; 32])])
    );
    assert_eq!(
        *content.values.lock().unwrap(),
        HashMap::from([("other-attempt".into(), [12; 32])])
    );
}

#[test]
fn cleanup_preserves_slots_referenced_by_pending_or_pin_and_fails_closed_on_damage() {
    for boundary in [
        "pending",
        "pin",
        "other pending",
        "damaged pending",
        "damaged pin",
        "damaged marker",
        "damaged completion",
    ] {
        let data = tempfile::tempdir().unwrap();
        let target = target();
        let journal = MutationJournal::open(data.path(), target.binding).unwrap();
        let pins = PinStore::open(data.path(), target.pin_scope()).unwrap();
        let device = TestVault::default();
        let content = TestVault::default();
        reserve(&journal, target);
        let confirmation = confirmed(target, [4; 32]);
        let packet = PendingMutation::new(
            target.binding,
            target.mutation_key([4; 32]),
            confirmation.test_packet(),
        )
        .unwrap();
        journal.record_creator_provisioning(&packet).unwrap();
        let pin = provisioning_pin(target, &packet).unwrap();
        load_keys(&device, &content, &pin, Some(&confirmation)).unwrap();
        let journal_path = data.path().join("sync-mutation-journal");
        let file = |suffix| format!("{}.{suffix}", target.binding);
        let damage = match boundary {
            "pending" => {
                journal.prepare(&packet).unwrap();
                None
            }
            "pin" => {
                pins.initialize_new(&pin).unwrap();
                None
            }
            "other pending" => {
                let other = confirmed(target, [5; 32]);
                let other = PendingMutation::new(
                    target.binding,
                    target.mutation_key([5; 32]),
                    other.test_packet(),
                )
                .unwrap();
                journal.prepare(&other).unwrap();
                None
            }
            "damaged pending" => Some(journal_path.join(file("pending"))),
            "damaged pin" => Some(data.path().join("sync-pins").join(file("pin"))),
            "damaged marker" => Some(journal_path.join(file("creator-provisioning"))),
            "damaged completion" => Some(journal_path.join(file("creator-completed"))),
            _ => unreachable!(),
        };
        if let Some(path) = damage {
            std::fs::write(path, b"damaged record").unwrap();
        }
        let result = prepare(
            &journal,
            &pins,
            target,
            GenesisAttempt::Retry,
            &device,
            &content,
        );
        if boundary == "pending" {
            let resumed = result.unwrap().unwrap().pending.unwrap();
            assert_eq!(resumed.body(), packet.body());
            assert_eq!(resumed.key().operation, [4; 32]);
            assert!(journal.creator_provisioning().unwrap().is_none());
        } else {
            assert!(result.is_err(), "{boundary}");
        }
        assert_eq!(device.values.lock().unwrap().len(), 2, "{boundary}");
        assert_eq!(content.values.lock().unwrap().len(), 1, "{boundary}");
    }
}
