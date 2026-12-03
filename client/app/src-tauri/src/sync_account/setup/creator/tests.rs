use std::{collections::HashMap, sync::Mutex};

use situate_sync_protocol::{AccountScope, ReservationRequest};

use super::*;
use crate::sync_account::Reason;

#[derive(Default)]
struct TestVault {
    values: Mutex<HashMap<String, [u8; 32]>>,
    fail_writes: bool,
    wrong_readback: bool,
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

    fn remove(&self, _: &str) -> Result<(), Reason> {
        panic!("setup must not delete existing keys");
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
        prepare(&journal, &pins, target, start(), &device, &failed),
        Err(GenesisError::KeyStorage)
    ));
    assert_eq!(device.values.lock().unwrap().len(), 2);
    assert!(journal.pending().unwrap().is_none());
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
