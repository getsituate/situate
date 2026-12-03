use super::*;
use crate::{
    ai_storage::Storage,
    content::{Draft, portable_drafts},
    plugins::{runtime, sources},
    sync_git_snapshot::{
        CapturedGitHistory, allows_retained_ref, stage_authenticated_history, stage_local_history,
    },
    sync_pack::PackPreflightLimits,
    sync_portable_conversations as conversations, sync_portable_plugins as plugins,
};
use ring::signature::Ed25519KeyPair;
use sha2::{Digest, Sha256};
use situate_sync_protocol::{
    EntryBody, Head, RecoveryRecord, Scope, SignedEntry, Transition, UnitPosition, VerifiedLog,
    assembly::{AuthenticatedInventory, Descriptor},
    manifest::{Chunk, Manifest, ManifestPolicy, Payload, RetainedRoot},
    seal,
};
use std::{io::Write, num::NonZeroU64, os::unix::fs::PermissionsExt};

const APP: &str = "2026.12.4";
const IDENTITY: &str = include_str!("../fixtures/identity.fixture");
const COMPATIBILITY: &str = include_str!("../fixtures/migrations-2026.11.27.fixture");
const LIMIT: u64 = 1 << 20;
const PLUGIN: &str = "sample";
const MANIFEST: &str = r#"{"schemaVersion":3,"id":"sample","name":"Sample","description":"Sample","skills":["SKILL.md"]}"#;

#[test]
fn exact_revision_reopens_in_an_independent_workspace_without_activating_recovery_records() {
    let source = tempfile::tempdir().unwrap();
    let sender = source.path().canonicalize().unwrap();
    let marker = sender.join(MARKER);
    fs::create_dir(&marker).unwrap();
    fs::write(marker.join("workspace.json"), IDENTITY).unwrap();
    fs::write(marker.join("migrations.json"), COMPATIBILITY).unwrap();
    fs::write(marker.join("working-method.md"), b"Keep notes\r\n").unwrap();
    fs::write(marker.join("layout.json"), b"only on sender").unwrap();
    fs::create_dir(sender.join("assets")).unwrap();
    fs::write(sender.join("assets/run"), [0, 0xff, 13, 10]).unwrap();
    fs::set_permissions(sender.join("assets/run"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        sender.join(".gitattributes"),
        b"* text eol=lf filter=unavailable\n",
    )
    .unwrap();
    fs::write(sender.join("plugin.json"), b"original").unwrap();
    fs::write(sender.join("note.md"), b"same bytes").unwrap();
    let mut store = ContentStore::open(&sender).unwrap();
    let original = store
        .capture_reference("synthetic", "note.md", None)
        .unwrap();
    let original_revision = store.history().unwrap()[0].revision.clone();
    let ref_name = format!("refs/situate/migrations/plugin-manifests/{original_revision}");
    let retained = store
        .retain_revision_edit(&original_revision, "plugin.json", b"revised", &ref_name)
        .unwrap();
    let draft = Draft {
        path: "note.md".into(),
        base: Some(store.read_text("note.md").unwrap()),
        text: "Text from the first file".into(),
    };
    store.delete_entry("note.md").unwrap();
    store.create_text("note.md", "same bytes").unwrap();
    let replacement = store
        .capture_reference("synthetic", "note.md", None)
        .unwrap();
    store.stage_draft(&draft).unwrap();
    let expected_history = store.history().unwrap();
    let ai = Storage::open(&sender, "synthetic").unwrap();
    ai.create_conversation("retained", "Garden").unwrap();
    ai.set_conversation_archived("retained", true).unwrap();
    let attachment = ai
        .put_attachment("text/plain", "note.txt", b"Attachment")
        .unwrap();
    let chat = ai.read_conversation("retained").unwrap().unwrap();
    sources::create(&sender, PLUGIN).unwrap();
    sources::write(&sender, PLUGIN, "plugin.json", MANIFEST, None).unwrap();
    sources::write(&sender, PLUGIN, "SKILL.md", "Synthetic plugin\n", None).unwrap();
    let plugin = sources::snapshot(&sender, PLUGIN).unwrap();
    let activation = serde_json::to_vec(&serde_json::json!({
        "version": 1,
        "generation": "1a2b3c4d-1111-4111-8111-111111111111",
        "plugins": [{ "id": PLUGIN, "enabled": true, "incarnation": plugin.incarnation, "revision": plugin.revision }]
    })).unwrap();
    fs::write(
        marker.join("plugins/sample/.runtime/runtime-state.json"),
        &activation,
    )
    .unwrap();

    let receiver = tempfile::tempdir().unwrap();
    let prior = receiver.path().join("prior");
    fs::create_dir_all(prior.join(MARKER)).unwrap();
    fs::write(prior.join("note.md"), b"Prior copy").unwrap();
    let reserved = WorkspaceReservation::reserve(receiver.path()).unwrap();
    let path = reserved.path().to_owned();
    let history_stage = private_temp(receiver.path());
    let staged_domains = || {
        (
            stage_header(&capture_header(&sender).unwrap(), &path, APP).unwrap(),
            history(
                store.capture_git_history(&sender, &path, LIMIT).unwrap(),
                history_stage.path(),
            ),
            conversations::reconstruct(&conversations::capture(&ai).unwrap(), &path).unwrap(),
            plugins::reconstruct(&plugins::capture(&sender).unwrap(), &path).unwrap(),
            portable_drafts::stage_recovery(&portable_drafts::capture(&sender).unwrap(), &path)
                .unwrap(),
        )
    };
    let (header, history, conversations, plugins, drafts) = staged_domains();
    for path in [
        conversations.path(),
        drafts.recovery_root(),
        &plugins.path().join("plugins/sample"),
    ] {
        assert!(crate::workspaces::inspect(path).is_err());
    }
    fs::write(
        conversations.path().join("invalid"),
        b"Not a conversation record",
    )
    .unwrap();
    assert!(
        reserved
            .assemble(header, history, conversations, plugins, drafts)
            .is_err()
    );
    assert!(!path.exists());
    assert_eq!(fs::read(prior.join("note.md")).unwrap(), b"Prior copy");
    assert_eq!(store.history().unwrap(), expected_history);
    assert_eq!(store.drafts().unwrap(), std::slice::from_ref(&draft));
    assert_eq!(
        fs::read(marker.join("working-method.md")).unwrap(),
        b"Keep notes\r\n"
    );

    let reserved = WorkspaceReservation::reserve(receiver.path()).unwrap();
    let (header, history, conversations, plugins, drafts) = staged_domains();
    let ready = reserved
        .assemble(header, history, conversations, plugins, drafts)
        .unwrap();
    let restored = ready.path();
    assert_ne!(
        same_file::Handle::from_path(restored).unwrap(),
        same_file::Handle::from_path(&sender).unwrap()
    );
    assert!(!restored.join(MARKER).exists());
    assert!(!restored.join(".git").exists());
    let nested = restored.join(UNPUBLISHED_MARKER).join("plugins/sample");
    assert!(nested.join(MARKER).is_dir());
    assert!(crate::workspaces::inspect(&nested).is_err());
    assert_eq!(
        fs::read(
            ready
                .plugin_activation_evidence()
                .join("sample/runtime-state.json")
        )
        .unwrap(),
        activation
    );
    assert_eq!(ready.draft_recovery().read().unwrap(), [draft]);
    ready.publish_for_test().unwrap();
    assert!(ready.publish_for_test().is_err());

    assert_eq!(
        fs::read(restored.join("assets/run")).unwrap(),
        [0, 0xff, 13, 10]
    );
    assert_eq!(
        fs::metadata(restored.join("assets/run")).unwrap().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(restored.join("note.md")).unwrap().mode() & 0o777,
        0o600
    );
    assert!(!restored.join(".situate/layout.json").exists());
    assert_eq!(
        capture_header(restored).unwrap(),
        capture_header(&sender).unwrap()
    );
    assert_eq!(
        content::read_working_method(restored)
            .unwrap()
            .unwrap()
            .text,
        "Keep notes\r\n"
    );
    let reopened = ContentStore::open(restored).unwrap();
    assert_eq!(reopened.history().unwrap(), expected_history);
    assert!(reopened.drafts().unwrap().is_empty());
    assert!(reopened.resolve_reference(&original).unwrap().is_none());
    assert_eq!(
        reopened
            .resolve_reference(&replacement)
            .unwrap()
            .unwrap()
            .2
            .text,
        "same bytes"
    );
    assert_eq!(
        reopened.read_revision("plugin.json", &retained).unwrap(),
        b"revised"
    );
    let receiver_ai = Storage::open(restored, "synthetic").unwrap();
    assert_eq!(
        serde_json::to_value(receiver_ai.read_conversation("retained").unwrap().unwrap()).unwrap(),
        serde_json::to_value(chat).unwrap()
    );
    assert_eq!(
        receiver_ai.read_attachment(&attachment.id).unwrap(),
        (attachment, b"Attachment".to_vec())
    );
    assert_eq!(
        sources::read(restored, PLUGIN, "SKILL.md").unwrap().text,
        "Synthetic plugin\n"
    );
    assert_eq!(
        runtime::load(restored, PLUGIN).err().unwrap(),
        "native.plugins.disabled"
    );
    drop(reopened);
    drop(ready);
    assert!(!path.exists());
    assert_eq!(fs::read(prior.join("note.md")).unwrap(), b"Prior copy");
}

#[test]
fn reservation_excludes_other_attempts_and_reaps_only_its_reserved_directory() {
    let receiver = tempfile::tempdir().unwrap();
    let first = WorkspaceReservation::reserve(receiver.path()).unwrap();
    let path = first.path().to_owned();
    fs::write(path.join("unfinished"), b"partial").unwrap();
    assert!(WorkspaceReservation::reserve(receiver.path()).is_err());
    assert!(path.join("unfinished").exists());
    drop(first);
    DirBuilder::new().mode(0o700).create(&path).unwrap();
    let interrupted = path.join("unfinished");
    fs::create_dir_all(interrupted.join(MARKER)).unwrap();
    assert!(crate::workspaces::inspect(&interrupted).is_err());
    let unrelated = path.with_file_name("prior");
    fs::create_dir(&unrelated).unwrap();
    fs::write(unrelated.join("preserved"), b"unchanged").unwrap();
    let next = WorkspaceReservation::reserve(receiver.path()).unwrap();
    assert!(!interrupted.exists());
    drop(next);
    std::os::unix::fs::symlink(&unrelated, &path).unwrap();
    assert!(WorkspaceReservation::reserve(receiver.path()).is_err());
    assert_eq!(fs::read(unrelated.join("preserved")).unwrap(), b"unchanged");
}

fn private_temp(parent: &Path) -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent.canonicalize().unwrap())
        .unwrap()
}

fn history(capture: CapturedGitHistory, stage: &Path) -> ValidatedGitHistory {
    let roots = capture.roots.clone();
    let local = stage_local_history(capture, stage, LIMIT).unwrap();
    let bytes = ordinary_pack(local.repository());
    drop(local);
    let mut log = VerifiedLog::from_genesis(
        Scope::decode(&fixture("scope")).unwrap(),
        fixture("genesis_key").try_into().unwrap(),
        &SignedEntry::decode(&fixture("genesis")).unwrap(),
        RecoveryRecord::decode(&fixture("record")).unwrap(),
    )
    .unwrap();
    let epoch = NonZeroU64::MIN;
    let key = [9; 32];
    let revision = [10; 32];
    let unit = seal(
        log.scope(),
        epoch,
        &key,
        revision,
        UnitPosition::Payload(0),
        &bytes,
    )
    .unwrap();
    let manifest = Manifest {
        revision,
        parent: None,
        active: roots.active.as_bytes().try_into().unwrap(),
        retained: roots
            .retained
            .iter()
            .map(|(name, oid)| RetainedRoot {
                name: name.clone(),
                commit: oid.as_bytes().try_into().unwrap(),
            })
            .collect(),
        packs: vec![Payload {
            byte_length: bytes.len() as u64,
            digest: Sha256::digest(&bytes).into(),
            chunks: vec![Chunk {
                origin: revision,
                unit: unit.reference,
            }],
        }],
        exports: vec![],
    };
    let policy = ManifestPolicy {
        max_manifest_bytes: 4096,
        max_retained_refs: 1,
        max_ref_name_bytes: 128,
        max_payload_bytes: LIMIT,
        allows_retained_ref: &allows_retained_ref,
        supported_exports: &[],
    };
    let sealed = seal(
        log.scope(),
        epoch,
        &key,
        revision,
        UnitPosition::Manifest,
        &manifest.encode(&policy).unwrap(),
    )
    .unwrap();
    let publication = EntryBody {
        actor: log.creator().device,
        operation: [7; 32],
        transition: Transition::Publication {
            counter: epoch,
            previous: log.tip().1,
            head: Head::new(revision, sealed.reference, vec![unit.reference]).unwrap(),
        },
    }
    .sign(
        log.scope(),
        &Ed25519KeyPair::from_seed_unchecked(&[b'G'; 32]).unwrap(),
    )
    .unwrap();
    log.replay_publication(&publication).unwrap();
    let head = log.manifest_head().unwrap();
    let inventory = AuthenticatedInventory::open(&head, &key, &sealed.bytes, &policy).unwrap();
    let pack = inventory
        .assemble(Descriptor::Pack(0), stage, LIMIT, |_| {
            Ok(unit.bytes.as_slice())
        })
        .unwrap();
    let pack = inventory.open_assembled_pack(0, pack).unwrap();
    stage_authenticated_history(
        pack,
        &roots,
        PackPreflightLimits {
            pack_bytes: LIMIT,
            objects: 1024,
            object_bytes: LIMIT,
            inflated_bytes: LIMIT,
        },
        stage,
    )
    .unwrap()
}

fn ordinary_pack(repo: &git2::Repository) -> Vec<u8> {
    // The local exporter can emit deltas; the network reader accepts ordinary entries only.
    let db = repo.odb().unwrap();
    let mut ids = Vec::new();
    db.foreach(|id| {
        ids.push(*id);
        true
    })
    .unwrap();
    ids.sort_unstable();
    let mut pack = b"PACK\0\0\0\x02".to_vec();
    pack.extend((ids.len() as u32).to_be_bytes());
    for id in ids {
        let object = db.read(id).unwrap();
        let mut size = object.data().len();
        let mut byte = (object.kind() as u8) << 4 | (size & 15) as u8;
        size >>= 4;
        while size > 0 {
            pack.push(byte | 128);
            byte = (size & 127) as u8;
            size >>= 7;
        }
        pack.push(byte);
        let mut stream = flate2::write::ZlibEncoder::new(&mut pack, flate2::Compression::fast());
        stream.write_all(object.data()).unwrap();
        stream.finish().unwrap();
    }
    let mut sha = sha1collisiondetection::Sha1CD::default();
    sha.update(&pack);
    pack.extend(sha.finalize_cd().unwrap());
    pack
}

fn fixture(name: &str) -> Vec<u8> {
    let encoded =
        include_str!("../../../../../../services/sync/protocol/tests/vectors/manifest_v1.txt")
            .lines()
            .filter_map(|line| line.split_once(' '))
            .find_map(|(key, value)| (key == name).then_some(value))
            .unwrap();
    let (pairs, remainder) = encoded.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty());
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}
