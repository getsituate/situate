use std::{collections::BTreeMap, num::NonZeroU64, sync::Mutex};

use situate_core::{sync_mutation_journal::MutationKey, sync_pin::PinScope};
use uuid::Uuid;

use super::*;
use crate::sync_account::Reason;

const KEY: [u8; 32] = [0x71; 32];

#[derive(Default)]
struct TestVault(Mutex<VaultState>);

#[derive(Default)]
struct VaultState {
    values: BTreeMap<String, [u8; 32]>,
    writes: usize,
    lose_next_write_result: bool,
}

impl Vault for TestVault {
    fn read(&self, name: &str) -> Result<Option<[u8; 32]>, Reason> {
        Ok(self.0.lock().unwrap().values.get(name).copied())
    }

    fn write(&self, name: &str, key: &[u8; 32]) -> Result<(), Reason> {
        let mut state = self.0.lock().unwrap();
        state.writes += 1;
        state.values.insert(name.into(), *key);
        if std::mem::take(&mut state.lose_next_write_result) {
            return Err(Reason::Storage);
        }
        Ok(())
    }

    fn remove(&self, _name: &str) -> Result<(), Reason> {
        panic!("recovery must not remove content keys")
    }
}

struct Fixture {
    data: tempfile::TempDir,
    pin: Pin,
    pending: PendingMutation,
}

impl Fixture {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let scope = PinScope {
            binding: Uuid::new_v4(),
            service: [2; 32],
            account: Uuid::new_v4(),
            copy: Uuid::new_v4(),
            device: Uuid::new_v4(),
        };
        let pin = Pin {
            scope,
            genesis_key: [3; 32],
            epoch: NonZeroU64::MIN,
            recovery_generation: NonZeroU64::MIN,
            counter: 2,
            entry_hash: [4; 32],
            head_revision: Some([5; 32]),
            key_ref: None,
        };
        let pending = PendingMutation::new(
            scope.binding,
            MutationKey {
                action: 2,
                operation: [6; 32],
                service: scope.service,
                account: scope.account,
                copy: Some(scope.copy),
                device: scope.device,
            },
            vec![1, 2, 3],
        )
        .unwrap()
        .with_sealed_recovery(vec![4, 5, 6])
        .unwrap();
        let fixture = Self { data, pin, pending };
        let (journal, pins) = fixture.reopen();
        journal.prepare(&fixture.pending).unwrap();
        pins.initialize_new(&fixture.pin).unwrap();
        fixture
    }

    fn reopen(&self) -> (MutationJournal, PinStore) {
        let path = self.data.path();
        (
            MutationJournal::open(path, self.pin.scope.binding).unwrap(),
            PinStore::open(path, self.pin.scope).unwrap(),
        )
    }

    fn run(&self, vault: &TestVault, checkpoint: Pin) -> io::Result<()> {
        let (journal, pins) = self.reopen();
        secure(vault, self.pending.key().operation, checkpoint, &KEY)?.commit(
            &journal,
            &self.pending,
            &pins,
        )
    }
}

#[test]
fn lost_vault_reply_leaves_journal_and_reopens_the_same_key_slot() {
    let fixture = Fixture::new();
    let vault = TestVault::default();
    vault.0.lock().unwrap().lose_next_write_result = true;
    assert!(fixture.run(&vault, fixture.pin).is_err());

    let (journal, pins) = fixture.reopen();
    assert!(pins.load().unwrap() == fixture.pin);
    assert!(journal.pending().unwrap().as_ref() == Some(&fixture.pending));
    fixture.run(&vault, fixture.pin).unwrap();

    let (journal, pins) = fixture.reopen();
    let pinned = pins.load().unwrap();
    let name = address(&pinned, pinned.key_ref.unwrap());
    assert_eq!(vault.read(&name), Ok(Some(KEY)));
    assert_eq!(vault.0.lock().unwrap().writes, 1);
    assert!(journal.pending().unwrap().is_none());
}

#[test]
fn reopening_after_pin_publication_clears_only_the_original_journal() {
    let fixture = Fixture::new();
    let vault = TestVault::default();
    let key_ref = operation_key_ref(&fixture.pin, fixture.pending.key().operation);
    let pinned = Pin {
        key_ref: Some(key_ref),
        ..fixture.pin
    };
    vault.write(&address(&pinned, key_ref), &KEY).unwrap();
    fixture
        .reopen()
        .1
        .compare_and_replace(&fixture.pin, &pinned)
        .unwrap();

    let (journal, pins) = fixture.reopen();
    assert!(journal.pending().unwrap().as_ref() == Some(&fixture.pending));
    fixture.run(&vault, pins.load().unwrap()).unwrap();
    assert!(fixture.reopen().1.load().unwrap() == pinned);
    assert!(fixture.reopen().0.pending().unwrap().is_none());
    assert_eq!(vault.0.lock().unwrap().writes, 1);
}

#[test]
fn conflicting_or_missing_pinned_key_is_not_overwritten() {
    let fixture = Fixture::new();
    let key_ref = KeyRef::new(Uuid::new_v4()).unwrap();
    let pinned = Pin {
        key_ref: Some(key_ref),
        ..fixture.pin
    };
    let (journal, pins) = fixture.reopen();
    pins.compare_and_replace(&fixture.pin, &pinned).unwrap();
    let vault = TestVault::default();
    assert!(fixture.run(&vault, pinned).is_err());
    let name = address(&pinned, key_ref);
    vault.write(&name, &[0x59; 32]).unwrap();
    assert_eq!(
        fixture.run(&vault, pinned).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(vault.read(&name), Ok(Some([0x59; 32])));
    assert_eq!(vault.0.lock().unwrap().writes, 1);
    assert!(pins.load().unwrap() == pinned);
    assert!(journal.pending().unwrap().as_ref() == Some(&fixture.pending));
}

#[test]
fn pin_conflict_keeps_the_existing_checkpoint_and_exact_request() {
    let fixture = Fixture::new();
    let vault = TestVault::default();
    let (journal, pins) = fixture.reopen();
    let newer = Pin {
        counter: 3,
        entry_hash: [0x53; 32],
        ..fixture.pin
    };
    pins.compare_and_replace(&fixture.pin, &newer).unwrap();
    assert_eq!(
        fixture.run(&vault, fixture.pin).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(pins.load().unwrap() == newer);
    assert!(journal.pending().unwrap().as_ref() == Some(&fixture.pending));
}

#[test]
fn even_the_same_reference_cannot_alias_another_binding_or_epoch() {
    let fixture = Fixture::new();
    let pin = fixture.pin;
    let key_ref = KeyRef::new(Uuid::new_v4()).unwrap();
    let original = address(&pin, key_ref);
    for scope in [
        PinScope {
            binding: Uuid::new_v4(),
            ..pin.scope
        },
        PinScope {
            service: [8; 32],
            ..pin.scope
        },
        PinScope {
            account: Uuid::new_v4(),
            ..pin.scope
        },
        PinScope {
            copy: Uuid::new_v4(),
            ..pin.scope
        },
        PinScope {
            device: Uuid::new_v4(),
            ..pin.scope
        },
    ] {
        assert_ne!(original, address(&Pin { scope, ..pin }, key_ref));
    }
    let next = Pin {
        epoch: NonZeroU64::new(2).unwrap(),
        ..pin
    };
    assert_ne!(original, address(&next, key_ref));
    assert!(
        operation_key_ref(&pin, fixture.pending.key().operation)
            != operation_key_ref(&next, fixture.pending.key().operation)
    );
}
