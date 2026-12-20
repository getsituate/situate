use std::{collections::BTreeMap, sync::Arc};

use situate_core::{
    conversation_runtime::Runtime,
    sync_pin::{Pin, PinStore},
    sync_portable_inventory::NewWorkspaceFolder,
};
use situate_sync_protocol::{LogPin, OperationBinding, PublicationByteBudget, PublicationRoute};

use super::*;
use crate::{
    sync_account::{
        download::{StagedRevision, open_inventory},
        recovery::RecoveryTarget,
    },
    workspaces::sync_capture_tests::{Source, VERSION, WINDOW},
};

#[test]
fn a_hundred_small_edits_retain_only_new_units_and_restore_without_a_source_device() {
    let source = Source::new();
    let root = source.root.path().canonicalize().unwrap();
    let scope = source.authorization.workspace_id();
    let storage = Storage::open(&root, scope).unwrap();
    let mut attachment_bytes = synthetic_binary(2 * 1024 * 1024);
    attachment_bytes[..9].copy_from_slice(b"%PDF-1.7\n");
    let attachment = storage
        .put_attachment("application/pdf", "Garden data.pdf", &attachment_bytes)
        .unwrap();
    let attachment_id = attachment.id.clone();
    storage
        .create_conversation_with_draft(
            "attachment",
            "Field data",
            "Use this attachment".into(),
            Runtime {
                draft_attachments: vec![attachment],
                ..Default::default()
            },
            None,
            false,
        )
        .unwrap();
    let (_, files) = source.authorization.file_context();
    let data = source.data.path();
    let mut log = genesis();
    let mut retained = BTreeMap::new();
    let mut previous = None;
    let mut basis = None;
    let private = staging_dir(data, ".verified-history-").unwrap();
    let signing = Ed25519KeyPair::from_seed_unchecked(&[b'G'; 32]).unwrap();
    let mut first_bytes = 0;
    for edit in 0..=100_u8 {
        if edit != 0 {
            crate::files::test_editor_store(&files, |store| {
                let base = store.read_text("Garden.md").unwrap();
                store
                    .save("Garden.md", &base, &format!("Observation number {edit}\n"))
                    .unwrap();
            });
        }
        let capture =
            capture_open_workspace(&source.state, WINDOW, &source.authorization, || false, data)
                .unwrap();
        let mut ctx = context(*log.scope());
        ctx.revision = [edit; 32];
        ctx.parent = log.head().map(Head::revision);
        let mut proposal = capture
            .seal_workspace(
                ctx,
                data,
                MAX_STAGED_BYTES,
                previous.as_ref().zip(basis.as_ref()),
            )
            .unwrap();
        assert_eq!(
            proposal.head.git_base(),
            log.head().and_then(Head::git_target)
        );
        assert!(proposal.head.git_target().is_some());
        let uploaded: usize = proposal
            .units
            .iter()
            .map(|u| u.reference.byte_length())
            .sum();
        if edit == 0 {
            first_bytes = uploaded;
            assert!(uploaded > attachment_bytes.len());
        } else {
            assert_eq!(
                proposal.units.len(),
                2,
                "only the new Git pack and manifest may be staged"
            );
            assert!(uploaded < 32 * 1024, "small edit staged {uploaded} bytes");
        }
        for unit in &mut proposal.units {
            let bytes = unit.read().unwrap();
            assert!(retained.insert(unit.reference.id, bytes).is_none());
        }
        let entry = EntryBody {
            actor: log.creator().device,
            operation: [edit; 32],
            transition: Transition::Publication {
                counter: NonZeroU64::new(u64::from(edit) + 1).unwrap(),
                previous: log.tip().1,
                head: proposal.head,
            },
        }
        .sign(log.scope(), &signing)
        .unwrap();
        log.admit_publication(
            &entry,
            log.creator().device,
            OperationBinding::Unused,
            PublicationRoute::Ordinary,
            PublicationByteBudget::new(MAX_STAGED_BYTES),
            |_, _, unit| retained.get(&unit.id),
        )
        .unwrap();
        let head = log.manifest_head().unwrap();
        let inventory = open_inventory(
            &head,
            &KEY,
            &retained[&log.head().unwrap().manifest().id],
            MAX_STAGED_BYTES,
        )
        .unwrap();
        let manifest = inventory.manifest();
        assert!(manifest.exports.is_empty());
        assert_eq!(manifest.packs.len(), usize::from(edit) + 1);
        assert_eq!(Some(manifest.active), log.head().unwrap().git_target());
        let index = usize::from(edit);
        let payload = inventory
            .assemble(
                Descriptor::Pack(index),
                private.path(),
                MAX_STAGED_BYTES,
                |unit| Ok(io::Cursor::new(&retained[&unit.id])),
            )
            .unwrap();
        let pack = inventory.open_assembled_pack(index, payload).unwrap();
        let roots = crate::sync_account::reconstruct::git::roots(manifest).unwrap();
        use situate_core::sync_git_snapshot::workspace;
        let history = match basis {
            Some(prior) => workspace::extend(
                prior.history,
                vec![pack],
                &roots,
                log.git_targets(),
                PACK_LIMITS,
            ),
            None => workspace::stage(
                vec![pack],
                &roots,
                log.git_targets(),
                PACK_LIMITS,
                private.path(),
            ),
        }
        .unwrap();
        basis = Some(
            crate::sync_account::reconstruct::git::GitWorkspace::open(history, private.path())
                .unwrap(),
        );
        previous = Some(manifest.clone());
    }
    let total: usize = retained.values().map(Vec::len).sum();
    assert!(
        total < 2 * first_bytes,
        "first {first_bytes} bytes; total {total} bytes"
    );
    eprintln!(
        "Initial encrypted bytes: {first_bytes}; after 100 edits: {total}; subsequent bytes: {}",
        total - first_bytes
    );
    drop(storage);
    drop(basis);
    drop(private);
    drop(source);

    let receiver = tempfile::tempdir().unwrap();
    let parent = tempfile::tempdir().unwrap();
    let parent = parent.path().canonicalize().unwrap();
    let head = log.head().unwrap();
    let context = log.manifest_head().unwrap();
    let inventory = open_inventory(
        &context,
        &KEY,
        &retained[&head.manifest().id],
        MAX_STAGED_BYTES,
    )
    .unwrap();
    let stage = Arc::new(staging_dir(receiver.path(), ".incoming-").unwrap());
    let assembled = |descriptor| {
        inventory
            .assemble(descriptor, stage.path(), MAX_STAGED_BYTES, |unit| {
                Ok(io::Cursor::new(&retained[&unit.id]))
            })
            .unwrap()
    };
    let packs = (0..inventory.manifest().packs.len())
        .map(|i| {
            inventory
                .open_assembled_pack(i, assembled(Descriptor::Pack(i)))
                .unwrap()
        })
        .collect();
    let exports = (0..inventory.manifest().exports.len())
        .map(|i| {
            inventory
                .open_assembled(Descriptor::Export(i), assembled(Descriptor::Export(i)))
                .unwrap()
        })
        .collect();
    let target = RecoveryTarget {
        binding: uuid::Uuid::new_v4(),
        scope: *log.scope(),
        device: log.creator().device,
        returning: true,
    };
    let (counter, hash) = log.tip();
    let pin = Pin {
        scope: target.pin_scope(),
        genesis_key: log.creator().signing_key,
        counter,
        entry_hash: hash,
        epoch: log.record().epoch,
        recovery_generation: log.record().generation,
        head_revision: Some(head.revision()),
        key_ref: situate_core::sync_pin::KeyRef::new(uuid::Uuid::new_v4()),
    };
    PinStore::open(receiver.path(), pin.scope)
        .unwrap()
        .initialize_new(&pin)
        .unwrap();
    let proposal = StagedRevision {
        scope: *log.scope(),
        checkpoint: LogPin { counter, hash },
        git_targets: log.git_targets().to_vec(),
        pin,
        head: head.clone(),
        manifest: inventory.manifest().clone(),
        packs,
        exports,
        _staging: stage,
        lease: None,
    };
    let destination = NewWorkspaceFolder::select(&parent, "Restored").unwrap();
    let (installed, _) = proposal
        .reconstruct(receiver.path(), VERSION)
        .unwrap()
        .assemble()
        .unwrap()
        .install_new_folder(target, &destination)
        .unwrap();
    let restored = parent.join("Restored");
    assert_eq!(
        fs::read_to_string(restored.join("Garden.md")).unwrap(),
        "Observation number 100\n"
    );
    assert!(
        ContentStore::open(&restored)
            .unwrap()
            .history()
            .unwrap()
            .len()
            >= 101
    );
    let storage = Storage::open(&restored, "restored").unwrap();
    assert!(storage.read_conversation("attachment").unwrap().is_some());
    assert_eq!(
        storage.read_attachment(&attachment_id).unwrap().1,
        attachment_bytes
    );
    drop(installed);
}

#[test]
fn inserting_bytes_near_the_start_of_an_export_reuses_later_ciphertext() {
    let data = tempfile::tempdir().unwrap();
    let log = genesis();
    let mut before = vec![b'x'; 3 * 1024 * 1024];
    before.extend(synthetic_binary(12 * 1024 * 1024));
    let seal = |contents: &[u8], revision, previous| {
        let mut input = tempfile::tempfile_in(data.path()).unwrap();
        input.write_all(contents).unwrap();
        input.rewind().unwrap();
        let dir = staging_dir(data.path(), ".chat-chunks-").unwrap();
        let mut ctx = context(*log.scope());
        ctx.revision = [revision; 32];
        let mut output = Output {
            dir,
            ctx,
            remaining: MAX_STAGED_BYTES,
            units: Vec::new(),
        };
        let payload = output.seal_conversations(input, previous).unwrap();
        (
            payload,
            output
                .units
                .iter()
                .map(|unit| unit.reference.byte_length())
                .sum::<usize>(),
        )
    };
    let (payload, first) = seal(&before, 10, None);
    assert!(
        first < before.len() - 1024 * 1024,
        "repeated text was not compressed"
    );
    let predecessor = Export {
        format: CONVERSATIONS,
        version: CONVERSATION_STREAM_VERSION,
        id: SINGLETON_EXPORT_ID,
        payload,
    };
    let insertion = b"A new turn was saved.\n";
    before.splice(27..27, insertion.iter().copied());
    let (next, written) = seal(&before, 11, Some(&predecessor));
    assert!(written < first / 2, "rewrote {written} of {first} bytes");
    assert!(next.chunks.iter().any(|chunk| chunk.origin == [10; 32]));
    assert_eq!(next.byte_length, before.len() as u64);
    assert_eq!(next.digest, <[u8; 32]>::from(Sha256::digest(&before)));
}

fn synthetic_binary(size: usize) -> Vec<u8> {
    let mut output = vec![0; size];
    let mut state = 0xae1c_bdf5_904d_701f_u64;
    for bytes in output.as_chunks_mut::<8>().0 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.copy_from_slice(&state.to_le_bytes());
    }
    output
}
