use std::fs;

use ring::signature::Ed25519KeyPair;
use situate_core::content::ContentStore;
use situate_sync_protocol::{
    EntryBody, RecoveryRecord, SignedEntry, Transition, UnitPosition, VerifiedLog,
    assembly::{AuthenticatedInventory, Descriptor},
};

use super::*;

const KEY: [u8; 32] = [9; 32];
const REVISION: Id = [10; 32];

#[cfg(target_os = "macos")]
#[path = "incremental_tests.rs"]
mod incremental;

fn fixture(name: &str) -> Vec<u8> {
    let hex = include_str!(
        "../../../../../../services/backend/sync-protocol/tests/vectors/manifest_v1.txt"
    )
    .lines()
    .find_map(|line| {
        let (field, hex) = line.split_once(' ')?;
        (field == name).then_some(hex)
    })
    .unwrap();
    let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty());
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn genesis() -> VerifiedLog {
    VerifiedLog::from_genesis(
        Scope::decode(&fixture("scope")).unwrap(),
        fixture("genesis_key").try_into().unwrap(),
        &SignedEntry::decode(&fixture("genesis")).unwrap(),
        RecoveryRecord::decode(&fixture("record")).unwrap(),
    )
    .unwrap()
}

fn records() -> WorkspaceRecords {
    WorkspaceRecords {
        header: b"workspace header".to_vec(),
        conversations: ConversationExport::empty_fixture(),
        plugins: b"plugin records".to_vec(),
        file_drafts: b"draft records".to_vec(),
    }
}

fn history(source: &Path, staging: &Path) -> CapturedGitHistory {
    fs::create_dir(source.join(".situate")).unwrap();
    fs::write(source.join("Garden.md"), "Read at the destination").unwrap();
    let store = ContentStore::open(source).unwrap();
    store
        .capture_git_history(source, staging, 1024 * 1024)
        .unwrap()
}

fn context(scope: Scope) -> SealContext<'static> {
    SealContext {
        scope,
        epoch: NonZeroU64::MIN,
        content_key: &KEY,
        revision: REVISION,
        parent: None,
    }
}

#[test]
fn conversation_stream_hashes_the_canonical_bytes_even_on_short_writes() {
    struct ShortWrites(Vec<u8>);

    impl Write for ShortWrites {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.write(&bytes[..bytes.len().min(3)])
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let source = tempfile::tempdir().unwrap();
    let root = source.path().canonicalize().unwrap();
    fs::create_dir(root.join(".situate")).unwrap();
    let storage = Storage::open(&root, "test-workspace").unwrap();
    let mut output = ShortWrites(Vec::new());
    let digest = stream_conversations(&storage, &mut output, MAX_STAGED_BYTES).unwrap();
    assert_eq!(output.0, b"SITUCNV2\0E");
    assert_eq!(digest, <Digest>::from(Sha256::digest(b"SITUCNV2\0E")));
}

#[test]
fn conversation_stream_limits_are_distinct_from_file_size_errors() {
    struct FileSizeError;

    impl Write for FileSizeError {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::FileTooLarge.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let source = tempfile::tempdir().unwrap();
    let workspace = source.path().canonicalize().unwrap();
    fs::create_dir(workspace.join(".situate")).unwrap();
    let storage = Storage::open(&workspace, "test-workspace").unwrap();
    assert!(matches!(
        stream_conversations(&storage, io::sink(), 1),
        Err(PrepareError::Capacity)
    ));
    assert!(matches!(
        stream_conversations(&storage, FileSizeError, MAX_STAGED_BYTES),
        Err(PrepareError::Storage(error)) if error.kind() == io::ErrorKind::FileTooLarge
    ));
}

#[test]
fn prepares_stable_ciphertext_bound_to_real_git_roots_and_every_domain() {
    let source = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let mut git = history(source.path(), data.path());
    let expected_root = git.roots.active.as_bytes().to_vec();
    let mut expected_pack = Vec::new();
    git.pack.read_to_end(&mut expected_pack).unwrap();
    git.pack.rewind().unwrap();
    let mut log = genesis();
    let mut prepared = seal_revision(
        context(*log.scope()),
        git,
        records(),
        data.path(),
        1024 * 1024,
    )
    .unwrap();
    let entry = EntryBody {
        actor: log.creator().device,
        operation: [7; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::MIN,
            previous: log.tip().1,
            head: prepared.head.clone(),
        },
    }
    .sign(
        log.scope(),
        &Ed25519KeyPair::from_seed_unchecked(&[b'G'; 32]).unwrap(),
    )
    .unwrap();
    log.replay_publication(&entry).unwrap();
    let unit = prepared.units.last_mut().unwrap();
    assert_eq!(unit.reference, *prepared.head.manifest());
    let encrypted_manifest = unit.read().unwrap();
    assert_eq!(encrypted_manifest, unit.read().unwrap());
    let head = log.manifest_head().unwrap();
    let inventory = AuthenticatedInventory::open(
        &head,
        &KEY,
        &encrypted_manifest,
        &manifest_policy(1024 * 1024),
    )
    .unwrap();
    assert_eq!(inventory.manifest().active.as_slice(), expected_root);
    assert_eq!(inventory.manifest().exports[1].version, 2);
    let mut previous = inventory.manifest().clone();
    previous.exports[1].version = 1;
    assert!(!super::super::portable::lists_every_domain(&previous));
    for (selector, expected) in [
        (Descriptor::Pack(0), expected_pack.as_slice()),
        (Descriptor::Export(0), b"workspace header"),
        (Descriptor::Export(1), b"SITUCNV2\0E"),
        (Descriptor::Export(2), b"plugin records"),
        (Descriptor::Export(3), b"draft records"),
    ] {
        let payload = inventory
            .assemble(selector, data.path(), 1024 * 1024, |reference| {
                let unit = prepared
                    .units
                    .iter_mut()
                    .find(|unit| unit.reference == *reference)
                    .unwrap();
                let bytes = unit
                    .read()
                    .map_err(|error| io::Error::other(format!("{error:?}")))?;
                assert!(matches!(
                    ParsedUnit::parse(&bytes, NonZeroU64::MIN, reference.id)
                        .unwrap()
                        .header()
                        .position,
                    UnitPosition::Payload(_)
                ));
                Ok(io::Cursor::new(bytes))
            })
            .unwrap();
        let mut bytes = Vec::new();
        inventory
            .open_assembled(selector, payload)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, expected);
    }
    drop(prepared);
    assert_eq!(data.path().read_dir().unwrap().count(), 0);
}

#[test]
fn closed_workspace_preparation_collects_all_owned_domains_without_changing_the_source() {
    let source = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let git = history(source.path(), data.path());
    let marker = source.path().join(".situate");
    let identity = br#"{"version":1,"id":"1d44dd21-3194-42cc-bb00-a2a8e77456ca"}"#;
    let compatibility =
        br#"{"minimumAppVersion":"2026.12.42","minimumReaderEpoch":4,"lastAppliedMigration":4}"#;
    fs::write(marker.join("workspace.json"), identity).unwrap();
    fs::write(marker.join("migrations.json"), compatibility).unwrap();
    drop(git);
    let version = "2026.12.42";
    drop(situate_migrations::prepare(source.path()).unwrap());
    let workspace = source.path().canonicalize().unwrap();
    let storage = Storage::open(&workspace, "test-workspace").unwrap();
    for ordinal in 0..65 {
        storage
            .create_conversation(&format!("garden-{ordinal:02}"), "Garden notes")
            .unwrap();
    }
    let prepare = || {
        prepare_closed_workspace(
            context(*genesis().scope()),
            source.path(),
            "test-workspace",
            data.path(),
            1024 * 1024,
        )
    };
    fs::write(marker.join("unknown.json"), b"only on source").unwrap();
    let prepared = prepare().unwrap();
    assert_eq!(
        fs::read(marker.join("unknown.json")).unwrap(),
        b"only on source"
    );
    assert_eq!(prepared.head.payload().len(), 5);
    assert_eq!(prepared.units.len(), 6);
    assert_eq!(fs::read(marker.join("workspace.json")).unwrap(), identity);
    assert_eq!(
        fs::read(marker.join("migrations.json")).unwrap(),
        compatibility
    );
    assert_eq!(
        fs::read(source.path().join("Garden.md")).unwrap(),
        b"Read at the destination"
    );
    #[cfg(target_os = "macos")]
    reconstruct_example(prepared, version, identity, source.path());
}

#[cfg(target_os = "macos")]
fn reconstruct_example(
    mut prepared: PreparedRevision,
    version: &str,
    identity: &[u8],
    source: &Path,
) {
    use crate::sync_account::{
        download::StagedRevision, recovery::RecoveryTarget, setup::binding::attach_restored,
    };
    use situate_core::{
        sync_pin::{KeyRef, Pin, PinStore},
        sync_portable_inventory::{InstallError, NewWorkspaceFolder},
    };
    use situate_sync_protocol::LogPin;
    use std::sync::Arc;
    use uuid::Uuid;

    let mut log = genesis();
    let entry = EntryBody {
        actor: log.creator().device,
        operation: [7; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::MIN,
            previous: log.tip().1,
            head: prepared.head.clone(),
        },
    }
    .sign(
        log.scope(),
        &Ed25519KeyPair::from_seed_unchecked(&[b'G'; 32]).unwrap(),
    )
    .unwrap();
    log.replay_publication(&entry).unwrap();
    let manifest = prepared.units.last_mut().unwrap().read().unwrap();
    let head = log.manifest_head().unwrap();
    let inventory =
        AuthenticatedInventory::open(&head, &KEY, &manifest, &manifest_policy(1024 * 1024))
            .unwrap();
    assert_eq!(inventory.manifest().exports[1].version, 2);
    let receiver = tempfile::tempdir().unwrap();
    let staging = Arc::new(staging_dir(receiver.path(), ".sync-test-ciphertext-").unwrap());
    let mut assemble = |descriptor| {
        inventory
            .assemble(descriptor, staging.path(), 1024 * 1024, |reference| {
                let unit = prepared
                    .units
                    .iter_mut()
                    .find(|unit| unit.reference == *reference)
                    .unwrap();
                Ok(io::Cursor::new(unit.read().unwrap()))
            })
            .unwrap()
    };
    let pack = inventory
        .open_assembled_pack(0, assemble(Descriptor::Pack(0)))
        .unwrap();
    let exports = (0..inventory.manifest().exports.len())
        .map(|index| {
            let descriptor = Descriptor::Export(index);
            inventory
                .open_assembled(descriptor, assemble(descriptor))
                .unwrap()
        })
        .collect();
    let manifest = inventory.manifest().clone();
    let (counter, hash) = log.tip();
    let binding = RecoveryTarget {
        binding: Uuid::new_v4(),
        scope: *log.scope(),
        device: log.creator().device,
        returning: true,
    };
    let pin = Pin {
        scope: binding.pin_scope(),
        genesis_key: fixture("genesis_key").try_into().unwrap(),
        counter,
        entry_hash: hash,
        epoch: log.record().epoch,
        recovery_generation: log.record().generation,
        head_revision: Some(manifest.revision),
        key_ref: KeyRef::new(Uuid::new_v4()),
    };
    PinStore::open(receiver.path(), pin.scope)
        .unwrap()
        .initialize_new(&pin)
        .unwrap();
    let received = StagedRevision {
        scope: *log.scope(),
        checkpoint: LogPin { counter, hash },
        git_targets: log.git_targets().to_vec(),
        pin,
        head: log.head().unwrap().clone(),
        manifest,
        packs: vec![pack],
        exports,
        _staging: staging,
        lease: None,
    };
    let expected = WorkspaceRecords::capture(
        &source.canonicalize().unwrap(),
        "test-workspace",
        receiver.path(),
    )
    .unwrap();
    let (detached, identical) = received
        .reconstruct_against(receiver.path(), version, Some(expected.digests()))
        .unwrap();
    assert!(identical);
    assert_eq!(
        (detached.checkpoint.counter, detached.checkpoint.hash),
        log.tip()
    );
    assert_eq!(detached.scope, *log.scope());
    assert_eq!(
        fs::read(
            detached
                .header
                .path()
                .join(".portable-marker/workspace.json")
        )
        .unwrap(),
        identity
    );
    assert_eq!(
        fs::read_to_string(detached.history.path().join("HEAD")).unwrap(),
        "ref: refs/heads/main\n"
    );
    assert!(!detached.header.path().join(".situate").exists());
    assert!(!detached.plugins.path().join("plugins").exists());
    assert!(
        !detached
            .conversations
            .path()
            .join(".situate/conversations")
            .exists()
    );
    assert!(detached.drafts.is_empty());
    assert!(!receiver.path().join("Garden.md").exists());

    let parent = tempfile::tempdir().unwrap();
    let parent_path = parent.path().canonicalize().unwrap();
    let destination = NewWorkspaceFolder::select(&parent_path, "Restored").unwrap();
    let assembled = detached.assemble().unwrap();
    crate::sync_account::setup::binding::check_restore_destination(
        &receiver.path().canonicalize().unwrap(),
        parent_path.join("Restored").to_str().unwrap(),
        &assembled.workspace,
        binding.scope.service,
    )
    .unwrap();
    let (installed, baseline) = assembled.install_new_folder(binding, &destination).unwrap();
    let restored = installed.path();
    assert_eq!(restored, parent_path.join("Restored"));
    use crate::sync_account::setup::exchange::read_integrated;
    assert_eq!(read_integrated(receiver.path(), pin.scope).unwrap(), None);
    assert!(!restored.join(".situate/unknown.json").exists());
    assert_eq!(
        fs::read_dir(restored.join(".situate/conversations"))
            .unwrap()
            .count(),
        65
    );
    for ordinal in 0..65 {
        let metadata = format!(".situate/conversations/garden-{ordinal:02}/metadata.json");
        assert_eq!(
            fs::read(restored.join(&metadata)).unwrap(),
            fs::read(source.join(&metadata)).unwrap()
        );
    }
    assert_eq!(
        fs::read(restored.join(".situate/workspace.json")).unwrap(),
        identity
    );
    assert_eq!(
        fs::read(restored.join("Garden.md")).unwrap(),
        b"Read at the destination"
    );
    assert!(
        ContentStore::open(restored)
            .unwrap()
            .drafts()
            .unwrap()
            .is_empty()
    );
    let other_binding = RecoveryTarget {
        binding: Uuid::new_v4(),
        ..binding
    };

    let displaced = parent_path.join("Displaced");
    fs::rename(restored, &displaced).unwrap();
    fs::create_dir_all(restored.join(".situate")).unwrap();
    fs::write(restored.join(".situate/workspace.json"), identity).unwrap();
    fs::write(restored.join("Garden.md"), b"Separate workspace data").unwrap();
    assert!(installed.with_admission(attach_restored).is_err());
    assert!(!receiver.path().join("sync-bindings-v1").exists());
    assert_eq!(
        fs::read(restored.join("Garden.md")).unwrap(),
        b"Separate workspace data"
    );
    let replacement = parent_path.join("Separate workspace");
    fs::rename(restored, &replacement).unwrap();
    fs::rename(&displaced, restored).unwrap();
    let old_marker = parent_path.join("Original marker");
    installed
        .with_admission(|admission| {
            fs::rename(restored.join(".situate"), &old_marker).unwrap();
            fs::rename(replacement.join(".situate"), restored.join(".situate")).unwrap();
            assert!(attach_restored(admission).is_err());
            assert!(
                crate::workspace_preparation::prepare_installation(
                    receiver.path(),
                    admission,
                    None
                )
                .is_err()
            );
            assert!(!receiver.path().join("sync-bindings-v1").exists());
            fs::rename(restored.join(".situate"), replacement.join(".situate")).unwrap();
            fs::rename(&old_marker, restored.join(".situate")).unwrap();
        })
        .unwrap();

    use crate::sync_account::{Reason, restore_ipc::finish_install};
    assert!(
        finish_install(
            &installed,
            other_binding,
            baseline,
            || panic!("wrong binding locator"),
            |_| panic!("wrong binding open")
        )
        .is_err()
    );
    assert!(!receiver.path().join("sync-bindings-v1").exists());
    let archive = installed
        .with_admission(|admission| {
            crate::sync_account::setup::binding::seed_displaced_restore(
                admission,
                baseline,
                &source.canonicalize().unwrap(),
            )
        })
        .unwrap();
    let remembered = std::cell::Cell::new(false);
    finish_install(
        &installed,
        binding,
        baseline,
        || {
            assert!(receiver.path().join("sync-bindings-v1").exists());
            remembered.set(true);
            Err(Reason::Storage.into())
        },
        |admission| {
            assert!(remembered.get());
            let prepared = situate_migrations::prepare_opened_with_plugin_history(
                admission.path(),
                admission.root(),
                admission.marker(),
                situate_core::plugins::sources::migrate_manifest_revision,
            )
            .unwrap();
            prepared
                .matches_opened(admission.root(), admission.marker())
                .unwrap();
            Ok(())
        },
    )
    .unwrap();
    installed.with_admission(attach_restored).unwrap().unwrap();
    let recorded = read_integrated(receiver.path(), pin.scope)
        .unwrap()
        .unwrap();
    assert_eq!(recorded.head.revision, log.head().unwrap().revision());
    assert_eq!(recorded.domains.conversations, expected.digests()[1]);
    assert!(archive.is_file());
    let record = fs::read_dir(receiver.path().join("sync-bindings-v1"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "json"))
        .unwrap();
    let original = fs::read(&record).unwrap();
    let binding_record: serde_json::Value = serde_json::from_slice(&original).unwrap();
    assert_eq!(binding_record["id"], pin.scope.binding.to_string());
    assert_eq!(
        binding_record["origin"]["installed"]["revision"],
        serde_json::json!(pin.head_revision.unwrap())
    );

    let advanced = Pin {
        counter: pin.counter + 1,
        entry_hash: [9; 32],
        head_revision: Some([10; 32]),
        ..pin
    };
    PinStore::open(receiver.path(), pin.scope)
        .unwrap()
        .compare_and_replace(&pin, &advanced)
        .unwrap();
    assert!(matches!(
        installed.with_admission(attach_restored),
        Err(InstallError::PinChanged)
    ));
    assert_eq!(fs::read(&record).unwrap(), original);
    assert_eq!(
        fs::read(restored.join("Garden.md")).unwrap(),
        b"Read at the destination"
    );
}

#[test]
fn preparation_drops_partial_ciphertext_when_records_are_missing_or_over_budget() {
    let data = tempfile::tempdir().unwrap();
    let scope = *genesis().scope();
    let source = tempfile::tempdir().unwrap();
    let git = history(source.path(), data.path());
    let mut input = records();
    input.file_drafts.clear();
    assert!(matches!(
        seal_revision(context(scope), git, input, data.path(), 1024 * 1024),
        Err(PrepareError::EmptyPayload)
    ));
    assert_eq!(data.path().read_dir().unwrap().count(), 0);
    let source = tempfile::tempdir().unwrap();
    let git = history(source.path(), data.path());
    assert!(matches!(
        seal_revision(context(scope), git, records(), data.path(), 1),
        Err(PrepareError::Capacity)
    ));
    assert_eq!(data.path().read_dir().unwrap().count(), 0);
}
