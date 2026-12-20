use std::{collections::HashMap, fs, num::NonZeroU64, path::PathBuf, sync::Mutex};

use situate_core::{sync_pin::KeyRef, sync_reconciliation::OwnerStates, workspace_identity};
use situate_sync_protocol::{EntryBody, Head, RecoveryRecord, RestartBinding, UnitRef};

use super::*;
use crate::sync_account::{Reason, restart::Successor, setup::binding::Source};

const SERVICE: Id = [1; 32];
const CUTOVER: Id = [2; 32];
const CONTENT_KEY: Id = [3; 32];
const REVISION: Id = [4; 32];
const DOMAINS: OwnerStates = OwnerStates {
    files: [5; 32],
    header: [6; 32],
    reads: None,
    conversations: [7; 32],
    plugins: [8; 32],
    drafts: [9; 32],
};

#[derive(Default)]
struct MemoryVault(Mutex<HashMap<String, Id>>);

impl Vault for MemoryVault {
    fn read(&self, slot: &str) -> Result<Option<Id>, Reason> {
        Ok(self.0.lock().unwrap().get(slot).copied())
    }

    fn write(&self, slot: &str, value: &Id) -> Result<(), Reason> {
        self.0.lock().unwrap().insert(slot.into(), *value);
        Ok(())
    }

    fn remove(&self, _: &str) -> Result<(), Reason> {
        panic!("a restart handoff must not delete keys")
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    data: PathBuf,
    selected: PathBuf,
    other: PathBuf,
    source: Pin,
    other_pin: Pin,
    staged: Pin,
    prepared: PreparedRestart,
    device: MemoryVault,
    content: MemoryVault,
    head: Head,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let data = path.join("data");
        fs::create_dir(&data).unwrap();
        let selected = path.join("selected");
        fs::create_dir_all(selected.join(".situate")).unwrap();
        workspace_identity::admit(&selected).unwrap();
        let other = path.join("other");
        fs::create_dir_all(other.join(".situate")).unwrap();
        fs::copy(
            selected.join(".situate/workspace.json"),
            other.join(".situate/workspace.json"),
        )
        .unwrap();
        let actor = UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap();
        let old_scope = Scope {
            service: SERVICE,
            account: UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap(),
            copy: UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap(),
        };
        let source = Pin {
            scope: PinScope {
                binding: Uuid::new_v4(),
                service: SERVICE,
                account: Uuid::from_bytes(*old_scope.account.as_bytes()),
                copy: Uuid::from_bytes(*old_scope.copy.as_bytes()),
                device: Uuid::from_bytes(*actor.as_bytes()),
            },
            genesis_key: [6; 32],
            counter: 1,
            entry_hash: [7; 32],
            epoch: NonZeroU64::MIN,
            recovery_generation: NonZeroU64::MIN,
            head_revision: Some([8; 32]),
            key_ref: KeyRef::new(Uuid::new_v4()),
        };
        let other_pin = Pin {
            scope: PinScope {
                binding: Uuid::new_v4(),
                ..source.scope
            },
            ..source
        };
        write_link(&data, "selected", &selected, source);
        write_link(&data, "other", &other, other_pin);
        let scope = Scope {
            copy: UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap(),
            ..old_scope
        };
        let device = MemoryVault::default();
        let content = MemoryVault::default();
        let keys = RecipientKeys::load(&device, scope, actor, true).unwrap();
        let creator = LocalRecoveryRecipient::from_local_keys(actor, &keys.signing, &keys.hpke)
            .unwrap()
            .record();
        let descriptor = RecoveryRecord {
            epoch: NonZeroU64::MIN,
            generation: NonZeroU64::MIN,
            id: [9; 32],
            recovery_key: creator.signing_key,
            ciphertext_hash: [10; 32],
        };
        let genesis = EntryBody {
            actor,
            operation: [11; 32],
            transition: Transition::Genesis {
                creator,
                record_hash: descriptor.hash(&scope),
                restart: Some(RestartBinding {
                    old_copy: old_scope.copy,
                    old_tip: source.entry_hash,
                    cutover_operation: CUTOVER,
                }),
            },
        }
        .sign(&scope, &keys.signing)
        .unwrap();
        let staged = Pin {
            scope: successor_pin_scope(source.scope, CUTOVER, scope.copy).unwrap(),
            genesis_key: creator.signing_key,
            counter: 0,
            entry_hash: genesis.hash(&scope),
            epoch: descriptor.epoch,
            recovery_generation: descriptor.generation,
            head_revision: None,
            key_ref: KeyRef::new(Uuid::new_v4()),
        };
        PinStore::open(&data, staged.scope)
            .unwrap()
            .initialize_new(&staged)
            .unwrap();
        content.write(&key_address(staged), &CONTENT_KEY).unwrap();
        let head = Head::new(
            REVISION,
            UnitRef::new([12; 32], 256, [13; 32]).unwrap(),
            vec![],
            None,
            [7; 20],
        )
        .unwrap();
        let first = EntryBody {
            actor,
            operation: [14; 32],
            transition: Transition::Publication {
                counter: NonZeroU64::MIN,
                previous: staged.entry_hash,
                head: head.clone(),
            },
        }
        .sign(&scope, &keys.signing)
        .unwrap();
        let prepared = PreparedRestart::new(
            source,
            CUTOVER,
            Successor {
                copy: scope.copy,
                genesis_key: creator.signing_key,
                genesis,
                descriptor,
                first,
            },
        )
        .unwrap();
        Self {
            _root: root,
            data,
            selected,
            other,
            source,
            other_pin,
            staged,
            prepared,
            device,
            content,
            head,
        }
    }

    fn selected(&self) -> OpenLinkedBinding {
        OpenLinkedBinding::load(&self.data, "selected", &self.selected, SERVICE).unwrap()
    }

    fn store(&self) -> Store {
        Store::acquire(&self.data, self.staged.scope).unwrap()
    }

    fn offer(&self, head: &Head) {
        let store = self.store();
        let mut state = store.load().unwrap();
        state.offered = Some(Offer {
            operation: capture_tag(CUTOVER, &CONTENT_KEY),
            captured: Integrated {
                head: ExactHead::new(1, head),
                domains: DOMAINS,
            },
        });
        store.save(state).unwrap();
    }

    fn install<'a>(&self, binding: &'a OpenLinkedBinding) -> io::Result<Install<'a>> {
        Install::prepare(
            binding,
            self.source,
            &self.prepared,
            &self.content,
            &self.device,
        )
    }
}

fn key_address(pin: Pin) -> String {
    crate::sync_account::recovery::key_handoff::address(&pin, pin.key_ref.unwrap())
}

fn write_link(data: &Path, location: &str, workspace: &Path, pin: Pin) {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let directory = data.join("sync-bindings-v1");
    fs::create_dir_all(&directory).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let name = format!("{:x}.json", Sha256::digest(location));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(directory.join(name))
        .unwrap();
    write!(
        file,
        "{}",
        serde_json::json!({
            "id": pin.scope.binding,
            "source": Source::read(workspace).unwrap(),
            "service": pin.scope.service,
            "account": pin.scope.account,
            "device": pin.scope.device,
            "origin": { "kind": "restored", "copy": pin.scope.copy }
        })
    )
    .unwrap();
    PinStore::open(data, pin.scope)
        .unwrap()
        .initialize_new(&pin)
        .unwrap();
}

#[test]
fn requires_the_exact_pinned_successor_capture_and_selected_source() {
    let fixture = Fixture::new();
    let selected = fixture.selected();
    assert!(fixture.install(&selected).is_err());
    let wrong = Head::new(
        REVISION,
        UnitRef::new([12; 32], 256, [99; 32]).unwrap(),
        vec![],
        None,
        [7; 20],
    )
    .unwrap();
    fixture.offer(&wrong);
    assert!(fixture.install(&selected).is_err());
    fixture.offer(&fixture.head);
    let other = OpenLinkedBinding::load(&fixture.data, "other", &fixture.other, SERVICE).unwrap();
    assert!(fixture.install(&other).is_err());
    fixture
        .content
        .write(&key_address(fixture.staged), &[99; 32])
        .unwrap();
    assert!(fixture.install(&selected).is_err());
    assert_eq!(fixture.selected().id(), fixture.source.scope.binding);
    assert!(fixture.store().load().unwrap().integrated.is_none());
}

#[test]
fn exact_terminal_rejection_clears_only_the_initiating_requests() {
    use situate_core::sync_mutation_journal::{MutationJournal, MutationKey, PendingMutation};
    use situate_sync_protocol::{RestartAction, RestartRequest};

    for exact in [false, true] {
        let fixture = Fixture::new();
        let target = fixture.prepared.target();
        let (_, successor) = fixture.prepared.rebind_preview();
        let key = MutationKey {
            action: RestartAction::Cutover as u8,
            operation: target.cutover,
            service: fixture.source.scope.service,
            account: fixture.source.scope.account,
            copy: Some(fixture.source.scope.copy),
            device: fixture.source.scope.device,
        };
        let original = RestartRequest::Cutover {
            scope: target.old_scope,
            operation: target.cutover,
            old_tip: if exact {
                fixture.source.entry_hash
            } else {
                [99; 32]
            },
            successor: target.successor,
            verification: [100; 32],
            entry: Box::new(successor.first.clone()),
        };
        let journal = MutationJournal::open(&fixture.data, fixture.source.scope.binding).unwrap();
        let request =
            PendingMutation::new(fixture.source.scope.binding, key, original.encode()).unwrap();
        journal.prepare(&request).unwrap();
        let reserve_id = Uuid::new_v4();
        let reserve = MutationJournal::open(&fixture.data, reserve_id).unwrap();
        let reservation = RestartRequest::Reserve {
            scope: target.old_scope,
            operation: [101; 32],
            old_tip: fixture.source.entry_hash,
            cutover: target.cutover,
        };
        let saved = PendingMutation::new(
            reserve_id,
            MutationKey {
                action: RestartAction::Reserve as u8,
                operation: [101; 32],
                ..key
            },
            reservation.encode(),
        )
        .unwrap();
        reserve.prepare(&saved).unwrap();
        let result =
            super::product::resolve_rejection(&fixture.prepared, &journal, &reserve, Some(&saved));
        assert_eq!(result.is_ok(), exact);
        assert_eq!(journal.pending().unwrap().is_none(), exact);
        assert_eq!(reserve.pending().unwrap().is_none(), exact);
        assert_eq!(fixture.selected().id(), fixture.source.scope.binding);
    }
}

#[test]
fn stale_old_pin_cannot_install_even_after_preparation() {
    let fixture = Fixture::new();
    let selected = fixture.selected();
    fixture.offer(&fixture.head);
    let install = fixture.install(&selected).unwrap();
    PinStore::open(&fixture.data, fixture.source.scope)
        .unwrap()
        .compare_and_replace(
            &fixture.source,
            &Pin {
                counter: 2,
                entry_hash: [22; 32],
                ..fixture.source
            },
        )
        .unwrap();
    assert!(install.install_local().is_err());
    assert_eq!(fixture.selected().id(), fixture.source.scope.binding);
    assert!(fixture.store().load().unwrap().integrated.is_none());
    assert!(
        PinStore::open(&fixture.data, fixture.staged.scope)
            .unwrap()
            .load()
            .unwrap()
            == fixture.staged
    );
}

#[test]
fn reopens_an_interrupted_handoff_without_touching_files_or_other_links() {
    let fixture = Fixture::new();
    let selected = fixture.selected();
    fixture.offer(&fixture.head);
    let install = fixture.install(&selected).unwrap();
    // Simulate interruption after the successor checkpoint and cursor were flushed.
    install
        .successor_pins
        .compare_and_replace(&install.genesis, &install.next)
        .unwrap();
    let mut state = install.cursor.load().unwrap();
    state.integrated = Some(install.captured);
    install.cursor.save(state).unwrap();
    drop(install);
    assert_eq!(fixture.selected().id(), fixture.source.scope.binding);
    fs::write(fixture.selected.join("notes.txt"), b"Edits since capture\n").unwrap();
    fixture.install(&selected).unwrap().install_local().unwrap();
    let opened = fixture.selected();
    assert!(opened.pin_scope() == fixture.staged.scope);
    assert_eq!(opened.scope().copy, fixture.prepared.target().successor);
    assert!(selected.recheck().is_err());
    let checkpoint = PinStore::open(&fixture.data, opened.pin_scope())
        .unwrap()
        .load()
        .unwrap();
    assert_eq!(checkpoint.counter, 1);
    assert_eq!(checkpoint.head_revision, Some(REVISION));
    assert_eq!(
        fixture.store().load().unwrap().integrated.unwrap().domains,
        DOMAINS
    );
    assert_eq!(
        fs::read(fixture.selected.join("notes.txt")).unwrap(),
        b"Edits since capture\n"
    );
    let other = OpenLinkedBinding::load(&fixture.data, "other", &fixture.other, SERVICE).unwrap();
    assert!(other.pin_scope() == fixture.other_pin.scope);
    assert!(
        PinStore::open(&fixture.data, fixture.source.scope)
            .unwrap()
            .load()
            .unwrap()
            == fixture.source
    );
}
