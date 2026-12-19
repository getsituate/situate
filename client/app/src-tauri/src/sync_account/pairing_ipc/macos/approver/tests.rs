use std::{fs::File, num::NonZeroU64};

use situate_core::{
    sync_mutation_journal::{MutationJournal, MutationKey, PendingMutation},
    sync_pin::{KeyRef, Pin},
};

use super::*;
use crate::{
    sync_account::{
        pairing::PairingError, records::RecordError, recovery::RecoveryTarget,
        setup::exchange::create_fixture_binding,
    },
    workspaces::sync_capture_tests::{Source, WINDOW},
};

struct Published {
    workspace: Source,
    target: RecoveryTarget,
}

impl Published {
    fn new() -> Self {
        let workspace = Source::new();
        let target = Self::link(&workspace);
        Self { workspace, target }
    }

    fn link(workspace: &Source) -> RecoveryTarget {
        let id = || UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap();
        let mut target = RecoveryTarget {
            binding: Uuid::new_v4(),
            scope: Scope {
                service: [2; 32],
                account: id(),
                copy: id(),
            },
            device: id(),
            returning: true,
        };
        let location = workspace.authorization.file_context().0;
        let data = workspace.data.path();
        let (binding, reservation) = create_fixture_binding(data, &location, target).unwrap();
        target.binding = binding;
        let scope = target.pin_scope();
        let genesis = PendingMutation::new(
            binding,
            MutationKey {
                action: 0,
                operation: [3; 32],
                copy: Some(scope.copy),
                ..reservation
            },
            vec![1],
        )
        .unwrap();
        let journal = MutationJournal::open(data, binding).unwrap();
        journal.prepare(&genesis).unwrap();
        let genesis_pin = Pin {
            scope,
            genesis_key: [4; 32],
            counter: 0,
            entry_hash: [5; 32],
            epoch: NonZeroU64::MIN,
            recovery_generation: NonZeroU64::MIN,
            head_revision: None,
            key_ref: KeyRef::new(Uuid::new_v4()),
        };
        let pins = PinStore::open(data, scope).unwrap();
        pins.initialize_new(&genesis_pin).unwrap();
        journal
            .record_creator_completion(&genesis, genesis_pin.entry_hash)
            .unwrap();
        pins.compare_and_replace(
            &genesis_pin,
            &Pin {
                counter: 1,
                entry_hash: [6; 32],
                head_revision: Some([7; 32]),
                ..genesis_pin
            },
        )
        .unwrap();
        target
    }

    fn lock_journal(&self) -> File {
        let file = File::open(
            self.workspace
                .data
                .path()
                .join("sync-mutation-journal")
                .join(format!("{}.lock", self.target.binding)),
        )
        .unwrap();
        file.lock().unwrap();
        file
    }

    fn read(&self, wait: impl FnMut(Duration)) -> Result<(Scope, UuidV4), &'static str> {
        read_references(
            &self.workspace.state,
            WINDOW,
            &self.workspace.authorization,
            (self.workspace.data.path(), self.target.scope.service),
            || false,
            wait,
        )
    }
}

#[test]
fn an_inbox_failure_records_its_stage_and_status_without_request_data() {
    let event = super::super::failure_event(
        "pairing_inbox",
        &PairingError::Transport(RecordError::Rejected(reqwest::StatusCode::FORBIDDEN)),
    );
    assert!(event.is_valid());
    assert_eq!(
        serde_json::json!(event.attributes),
        serde_json::json!({
            "stage": "pairing_inbox",
            "outcome": "failure",
            "error_code": "http_status",
            "http_status": 403,
        })
    );
}

#[test]
fn references_recover_when_the_exact_journal_is_released() {
    let fixture = Published::new();
    let mut lock = Some(fixture.lock_journal());
    let references = fixture.read(|_| {
        fixture.workspace.with_available_lease(|| {
            drop(lock.take().expect("only the first read is busy"));
        });
    });
    assert_eq!(
        references,
        Ok((fixture.target.scope, fixture.target.device))
    );
    assert!(lock.is_none());
}

#[test]
fn references_do_not_follow_a_reopened_workspace_during_retry() {
    let fixture = Published::new();
    let mut lock = Some(fixture.lock_journal());
    let references = fixture.read(|_| {
        fixture.workspace.reopen_session();
        drop(lock.take().expect("only the original session can wait"));
    });
    assert_eq!(references, Err(CLOSED));
    assert!(lock.is_none());
}

#[test]
fn references_do_not_follow_a_replaced_binding_in_the_same_session() {
    let fixture = Published::new();
    let mut lock = Some(fixture.lock_journal());
    let mut replacement = None;
    let references = fixture.read(|_| {
        fixture.workspace.with_available_lease(|| {
            let records = fixture.workspace.data.path().join("sync-bindings-v1");
            let record = std::fs::read_dir(records)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| path.extension().is_some_and(|ext| ext == "json"))
                .unwrap();
            std::fs::remove_file(record).unwrap();
            replacement = Some(Published::link(&fixture.workspace));
            drop(lock.take().expect("only the original binding can wait"));
        });
    });
    assert_eq!(references, Err(FAILED));
    let replacement = replacement.unwrap();
    assert_ne!(replacement.binding, fixture.target.binding);
    assert_eq!(
        fixture.read(|_| panic!("replacement is not busy")),
        Ok((replacement.scope, replacement.device))
    );
}

#[test]
fn a_journal_that_stays_busy_reports_a_bounded_busy_error() {
    let fixture = Published::new();
    let _lock = fixture.lock_journal();
    let mut waits = 0;
    assert_eq!(fixture.read(|_| waits += 1), Err(REFERENCES_BUSY));
    assert_eq!(waits, REFERENCE_RETRIES);
}
