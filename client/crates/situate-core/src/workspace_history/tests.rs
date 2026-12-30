use super::*;
use crate::sync_portable_conversations as chats;
use crate::{
    appearance,
    content::{ContentStore, Draft},
    plugins::sources,
};
use std::fs;

fn workspace() -> tempfile::TempDir {
    let source = tempfile::tempdir().unwrap();
    let marker = source.path().join(".situate");
    fs::create_dir(&marker).unwrap();
    fs::write(
        marker.join("workspace.json"),
        include_bytes!("../sync_portable_inventory/fixtures/identity.fixture"),
    )
    .unwrap();
    fs::write(
        marker.join("migrations.json"),
        include_bytes!("../sync_portable_inventory/fixtures/migrations-2026.11.27.fixture"),
    )
    .unwrap();
    fs::write(source.path().join("notes.md"), "Seeds").unwrap();
    source
}

fn checkpoint(root: &Path, store: &ContentStore) -> Result<Oid> {
    let private = tempfile::tempdir()?;
    store.record_workspace(&WorkspaceSnapshot::capture(root, "sender", private.path())?)
}

#[cfg(target_os = "macos")]
#[test]
fn known_checkpoints_install_each_changed_subtree_before_advancing_main() {
    let source = workspace();
    let root = source.path().canonicalize().unwrap();
    let data = tempfile::tempdir().unwrap();
    let _device = crate::ai_storage::ConversationDevice::prepare(&root, data.path()).unwrap();
    let storage = Storage::open(&root, "writer").unwrap();
    let store = ContentStore::open(&root).unwrap();
    let trees = chats::ChatTrees::default();
    let capture =
        || WorkspaceSnapshot::capture_known(&root, "writer", data.path(), &trees).unwrap();
    storage.create_conversation("first", "First").unwrap();
    let before = store.record_workspace(&capture()).unwrap();
    storage.create_conversation("second", "Second").unwrap();
    let after = store.record_workspace(&capture()).unwrap();
    assert_ne!(before, after);
    drop(store);
    drop(trees);
    let repo = Repository::open_bare(root.join(".situate/history.git")).unwrap();
    assert_eq!(local_tip(&repo).unwrap(), Some(after));
    assert_eq!(
        repo.find_commit(after).unwrap().parent_id(0).unwrap(),
        before
    );
    let tree = repo
        .find_commit(after)
        .unwrap()
        .tree()
        .unwrap()
        .get_path(Path::new(".situate/conversations"))
        .unwrap()
        .id();
    let mut actual = Vec::new();
    chats::read_git_tree(&repo, tree, &mut actual, 1_000_000).unwrap();
    let mut expected = Vec::new();
    chats::capture_stream(&storage, &mut expected, 1_000_000).unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn checkpoint_requires_a_directory_for_the_workspace_records() {
    let source = workspace();
    let root = source.path().canonicalize().unwrap();
    let store = ContentStore::open(&root).unwrap();
    let id = checkpoint(&root, &store).unwrap();
    let repo = Repository::open_bare(root.join(".situate/history.git")).unwrap();
    let tip = repo.find_commit(id).unwrap();
    let odb = repo.odb().unwrap();
    let tree = odb.read(tip.tree_id()).unwrap();
    let entries = tree.data().strip_prefix(b"40000 .situate\0").unwrap();
    let bytes = [b"100644 .situate\0".as_slice(), entries].concat();
    let malformed = odb.write(ObjectType::Tree, &bytes).unwrap();
    let author = tip.author();
    let invalid = repo
        .commit(
            None,
            &author,
            &author,
            WORKSPACE_MESSAGE,
            &repo.find_tree(malformed).unwrap(),
            &[&tip.parent(0).unwrap()],
        )
        .unwrap();
    repo.reference(LOCAL, invalid, true, "invalid marker mode")
        .unwrap();
    assert!(local_tip(&repo).is_err());
}

#[test]
fn offline_owners_share_history_without_rebinding_released_file_references() {
    let source = workspace();
    let root = source.path().canonicalize().unwrap();
    let marker = root.join(".situate");
    let history = marker.join("history.git");
    let mut store = ContentStore::open(&root).unwrap();
    let reference = store.capture_reference("sender", "notes.md", None).unwrap();
    let repo = Repository::open_bare(&history).unwrap();
    let original = repo.head().unwrap().target().unwrap();
    assert_eq!(local_tip(&repo).unwrap(), None);
    let first = checkpoint(&root, &store).unwrap();
    assert_eq!(local_tip(&repo).unwrap(), Some(first));
    assert_eq!(
        repo.find_commit(first)
            .unwrap()
            .parent_ids()
            .collect::<Vec<_>>(),
        [original]
    );
    fs::write(marker.join("layout.json"), "machine-only").unwrap();
    assert_eq!(checkpoint(&root, &store).unwrap(), first);
    appearance::Storage::open(&root)
        .unwrap()
        .update(appearance::Accent::Cobalt, None)
        .unwrap();
    let second = checkpoint(&root, &store).unwrap();
    assert_ne!(first, second);
    let staging = tempfile::tempdir().unwrap();
    let stale = WorkspaceSnapshot::capture(&root, "sender", staging.path()).unwrap();
    store
        .stage_draft(&Draft {
            path: "planning.md".into(),
            base: None,
            text: "Plant bulbs".into(),
        })
        .unwrap();
    assert!(matches!(
        store.record_workspace(&stale),
        Err(ContentError::Busy)
    ));
    assert_eq!(local_tip(&repo).unwrap(), Some(second));
    sources::create(&root, "sample").unwrap();
    sources::write(&root, "sample", "plugin.json", r#"{"description":"Garden","id":"sample","schemaVersion":3,"name":"Sample","skills":["SKILL.md"]}"#, None).unwrap();
    sources::write(&root, "sample", "SKILL.md", "Before\n", None).unwrap();
    let chat = marker.join("conversations/retained");
    fs::create_dir_all(&chat).unwrap();
    fs::write(
        chat.join("metadata.json"),
        include_bytes!("../sync_portable_conversations/fixtures/metadata.json"),
    )
    .unwrap();
    fs::write(
        chat.join("history.jsonl"),
        include_bytes!("../sync_portable_conversations/fixtures/history.jsonl"),
    )
    .unwrap();
    fs::write(chat.join("archive.json"), "false").unwrap();
    let id = "0123456789abcdef0123456789abcdef0123456789abcdef";
    let image = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x01L\x00;";
    fs::write(marker.join(format!("attachment-{id}.bin")), image).unwrap();
    fs::write(
        marker.join(format!("attachment-{id}.json")),
        format!(r#"{{"name":"pixel.gif","size":34,"mimeType":"image/gif","id":"{id}"}}"#),
    )
    .unwrap();
    let tip = checkpoint(&root, &store).unwrap();
    let commit = repo.find_commit(tip).unwrap();
    let source = Oid::from_str(&sources::head(&root, "sample").unwrap().revision).unwrap();
    assert_eq!(
        commit.parent_ids().collect::<Vec<_>>(),
        [second, source, original]
    );
    assert_eq!(checkpoint(&root, &store).unwrap(), tip);
    assert!(store.list_revision(&source.to_string()).is_err());
    assert!(
        store
            .read_revision("SKILL.md", &source.to_string())
            .is_err()
    );
    let tree = commit.tree().unwrap();
    let at = |path: &str| tree.get_path(Path::new(path)).unwrap().id();
    assert_eq!(repo.find_blob(at("notes.md")).unwrap().content(), b"Seeds");
    assert_eq!(
        repo.find_blob(at(".situate/plugins/packages/sample/code/SKILL.md"))
            .unwrap()
            .content(),
        b"Before\n"
    );
    assert_eq!(
        repo.find_blob(at(&format!(
            ".situate/conversations/attachments/{id}/content.bin"
        )))
        .unwrap()
        .content(),
        image
    );
    assert_eq!(
        settings::read_git_tree(&repo, at(".situate/settings")).unwrap(),
        settings::capture_header(&root).unwrap()
    );
    assert_eq!(
        portable_drafts::read_git_tree(&repo, at(".situate/drafts")).unwrap(),
        portable_drafts::capture(&root).unwrap()
    );
    let mut actual = Vec::new();
    chats::read_git_tree(&repo, at(".situate/conversations"), &mut actual, 65536).unwrap();
    let mut expected = Vec::new();
    chats::capture_stream(
        &Storage::open(&root, "sender").unwrap(),
        &mut expected,
        65536,
    )
    .unwrap();
    assert_eq!(actual, expected);
    assert!(
        !repo
            .odb()
            .unwrap()
            .exists(Oid::hash_object(ObjectType::Blob, b"machine-only").unwrap())
    );
    assert!(!history.join("index").exists());
    let private = tempfile::tempdir().unwrap();
    let selection = store.select_git_history(&root, private.path()).unwrap();
    assert_eq!(selection.roots().active, original);
    assert!(selection.roots().retained.is_empty());
    drop(store);
    fs::write(root.join("notes.md"), "Seeds and soil").unwrap();
    let store = ContentStore::open(&root).unwrap();
    assert_eq!(
        store.resolve_reference_path(&reference).unwrap().as_deref(),
        Some("notes.md")
    );
    let next = checkpoint(&root, &store).unwrap();
    assert_eq!(repo.find_commit(next).unwrap().parent_id(0).unwrap(), tip);
    assert_eq!(
        repo.find_commit(next).unwrap().parent_id(2).unwrap(),
        repo.refname_to_id(FILE_REF).unwrap()
    );
}

// Released v2026.11.1 through v2026.12.38 write a single-parent v1 envelope.
// Construct the wire record independently of the current content writer.
fn released_write(repo: &Repository, text: &[u8], parent: Option<Oid>) -> Oid {
    let mut tree = repo.treebuilder(None).unwrap();
    let empty = repo.treebuilder(None).unwrap().write().unwrap();
    tree.insert(".situate", empty, DIR).unwrap();
    tree.insert("notes.md", repo.blob(text).unwrap(), 0o100644)
        .unwrap();
    let tree = repo.find_tree(tree.write().unwrap()).unwrap();
    let previous = parent.map(|id| repo.find_commit(id).unwrap());
    let (summary, kind) = if previous.is_some() {
        ("externalChanges", "observation")
    } else {
        ("initialContent", "change")
    };
    let envelope = serde_json::json!({"version":1, "parent_tree":previous.as_ref().map(|p|p.tree_id().to_string()), "result_tree":tree.id().to_string(), "fact":{"kind":kind}});
    let message = format!("native.history.{summary}\n\nSituate-History: {envelope}");
    let author = Signature::now("Situate", "content@situate.invalid").unwrap();
    repo.commit(
        Some("HEAD"),
        &author,
        &author,
        &message,
        &tree,
        &previous.iter().collect::<Vec<_>>(),
    )
    .unwrap()
}

#[test]
fn migration_preserves_released_ids_and_publishes_the_complete_tree_on_main() {
    let source = workspace();
    let root = source.path().canonicalize().unwrap();
    let history = root.join(".situate/history.git");
    let mut options = RepositoryInitOptions::new();
    options
        .bare(true)
        .external_template(false)
        .initial_head("main");
    let repo = Repository::init_opts(&history, &options).unwrap();
    let original = released_write(&repo, b"Seeds", None);
    let lease = situate_migrations::prepare_with_history(
        &root,
        sources::migrate_manifest_revision,
        migrate,
    )
    .unwrap();
    let local = local_tip(&repo).unwrap().unwrap();
    assert_eq!(repo.head().unwrap().target(), Some(local));
    assert_eq!(repo.refname_to_id(FILE_REF).unwrap(), original);
    assert_eq!(
        repo.find_commit(local)
            .unwrap()
            .parent(0)
            .unwrap()
            .parent_id(0)
            .unwrap(),
        original
    );
    assert!(!history.join("index").exists());
    let metadata: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join(".situate/migrations.json")).unwrap()).unwrap();
    assert_eq!(metadata["minimumReaderEpoch"], 5);
    assert_eq!(metadata["minimumAppVersion"], "2026.12.73");
    drop(lease);
    let _lease =
        situate_migrations::prepare_with_history(&root, sources::migrate_manifest_revision, |_| {
            panic!("already migrated")
        })
        .unwrap();
    fs::write(root.join("notes.md"), "Beans").unwrap();
    let mut store = ContentStore::open(&root).unwrap();
    let appended = repo.refname_to_id(FILE_REF).unwrap();
    let next = checkpoint(&root, &store).unwrap();
    assert_eq!(repo.head().unwrap().target(), Some(next));
    assert_eq!(
        repo.find_commit(next)
            .unwrap()
            .parent_ids()
            .collect::<Vec<_>>(),
        [local, appended]
    );
    assert_eq!(
        store
            .read_revision("notes.md", &original.to_string())
            .unwrap(),
        b"Seeds"
    );
    assert_eq!(
        store.record_external_changes().unwrap(),
        appended.to_string()
    );
    fs::create_dir(root.join("empty")).unwrap();
    let added = store.record_external_changes().unwrap();
    assert_ne!(added, appended.to_string());
    fs::remove_dir(root.join("empty")).unwrap();
    let removed = store.record_external_changes().unwrap();
    assert_ne!(removed, added);
    assert_eq!(
        git_storage::file_head(&repo)
            .unwrap()
            .peel_to_commit()
            .unwrap()
            .tree_id(),
        repo.find_commit(appended).unwrap().tree_id()
    );
    assert!(!history.join("index").exists());
}

#[test]
fn a_closed_folder_copy_opens_without_the_originating_device() {
    use crate::plugins::{
        device_activation::DeviceActivation,
        runtime,
        storage::{self, Area},
    };
    use crate::{
        ai_storage::ConversationDevice,
        conversation_history::{ConversationMetadata, HistoryEntry},
    };
    use serde_json::json;

    fn copy_checked(from: &Path, to: &Path) {
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                fs::create_dir(&target).unwrap();
                copy_checked(&entry.path(), &target);
            } else {
                assert!(entry.file_type().unwrap().is_file());
                let bytes = fs::read(entry.path()).unwrap();
                assert!(!bytes.windows(8).any(|window| window == b"private-"));
                fs::write(target, bytes).unwrap();
            }
        }
    }

    let source = workspace();
    let root = source.path().canonicalize().unwrap();
    let profile = tempfile::tempdir().unwrap();
    let journal = ".situate/conversations/chat/history.jsonl";
    let entry = HistoryEntry::new(
        "answer",
        None,
        "message",
        json!({"message":{
            "role":"assistant", "timestamp":2, "usage":null, "stopReason":"stop",
            "responseId":"private-response", "content":[{"type":"text","text":"Garden","textSignature":"private-signature"}]
        }}),
    );
    let data = profile.path().canonicalize().unwrap();
    let prepare = || {
        situate_migrations::prepare_with_history(
            &root,
            sources::migrate_manifest_revision,
            |path| migrate_local(path, &data, &data, true),
        )
        .unwrap()
    };
    let storage = Storage::open(&root, "sender").unwrap();
    storage
        .create_conversation_metadata(&ConversationMetadata::new("chat", "Garden"))
        .unwrap();
    storage
        .append_conversation_entries("chat", 0, std::slice::from_ref(&entry), Some("answer"))
        .unwrap();
    drop(storage);
    assert!(
        fs::read_to_string(root.join(journal))
            .unwrap()
            .contains("private-response")
    );
    fs::write(root.join(".situate/chat-model.json"), b"private-model").unwrap();
    let (tip, pinned, draft) = {
        let _device = ConversationDevice::prepare(&root, profile.path()).unwrap();
        let lease = prepare();
        assert!(!root.join(".situate/chat-model.json").exists());
        drop(lease);
        let _reopened = prepare();
        let _activation = DeviceActivation::prepare(&root, &data).unwrap();
        sources::create(&root, "sample").unwrap();
        sources::write(&root, "sample", "plugin.json",
            r#"{"id":"sample","name":"Garden","schemaVersion":3,"description":"Seeds","skills":["SKILL.md"]}"#, None).unwrap();
        sources::write(&root, "sample", "SKILL.md", "First", None).unwrap();
        let pinned = sources::snapshot(&root, "sample").unwrap();
        let listing = runtime::list(&root).unwrap();
        runtime::set_enabled(&root, "sample", true, listing.revision.as_deref()).unwrap();
        runtime::prepare(&root).unwrap();
        runtime::check_enabled(&root, "sample").unwrap();
        let first = sources::read(&root, "sample", "SKILL.md").unwrap();
        sources::write(&root, "sample", "SKILL.md", "Draft", Some(&first.revision)).unwrap();
        let draft = sources::snapshot(&root, "sample").unwrap();
        storage::write(&root, "sample", Area::Config, "folder", "Garden", None).unwrap();
        storage::write(&root, "sample", Area::Data, "seeds", "Peas", None).unwrap();
        let content = ContentStore::open(&root).unwrap();
        checkpoint(&root, &content).unwrap();
        let storage = Storage::open(&root, "sender").unwrap();
        assert_eq!(
            storage.read_conversation_entry("chat", "answer").unwrap(),
            Some(entry)
        );
        let repo = Repository::open_bare(root.join(".situate/history.git")).unwrap();
        let tip = local_tip(&repo).unwrap().unwrap();
        let tree = repo.find_commit(tip).unwrap().tree().unwrap();
        let page = tree
            .get_path(Path::new(
                ".situate/conversations/chats/chat/history/0000.jsonl",
            ))
            .unwrap();
        assert_eq!(
            repo.find_blob(page.id()).unwrap().content(),
            fs::read(root.join(journal)).unwrap()
        );
        repo.odb()
            .unwrap()
            .foreach(|id| {
                let object = repo.odb().unwrap();
                let bytes = object.read(*id).unwrap();
                assert!(!bytes.data().windows(8).any(|window| window == b"private-"));
                true
            })
            .unwrap();
        (tip, pinned, draft)
    };
    let copy = tempfile::tempdir().unwrap();
    copy_checked(&root, copy.path());
    drop(source);
    drop(profile);
    let destination = copy.path().canonicalize().unwrap();
    let other = tempfile::tempdir().unwrap();
    let _device = ConversationDevice::prepare(&destination, other.path()).unwrap();
    let _lease = situate_migrations::prepare_with_history(
        &destination,
        sources::migrate_manifest_revision,
        |_| panic!("a complete copy needs no conversion"),
    )
    .unwrap();
    let _activation = DeviceActivation::prepare(&destination, other.path()).unwrap();
    assert_eq!(
        runtime::check_enabled(&destination, "sample").unwrap_err(),
        "native.plugins.disabled"
    );
    assert_eq!(sources::head(&destination, "sample").unwrap(), draft);
    assert_eq!(
        sources::revision(&destination, "sample", "SKILL.md", &pinned.revision).unwrap(),
        b"First"
    );
    assert_eq!(
        storage::read(&destination, "sample", Area::Config, "folder")
            .unwrap()
            .text,
        "Garden"
    );
    assert_eq!(
        storage::read(&destination, "sample", Area::Data, "seeds")
            .unwrap()
            .text,
        "Peas"
    );
    let storage = Storage::open(&destination, "receiver").unwrap();
    let read = storage
        .read_conversation_entry("chat", "answer")
        .unwrap()
        .unwrap();
    assert_eq!(
        read.data["message"]["content"],
        json!([{"type":"text","text":"Garden"}])
    );
    assert!(read.data["message"].get("responseId").is_none());
    let store = ContentStore::open(&destination).unwrap();
    assert_eq!(checkpoint(&destination, &store).unwrap(), tip);
    assert_eq!(fs::read(destination.join("notes.md")).unwrap(), b"Seeds");
}

#[test]
fn development_four_keeps_its_workspace_tip_and_does_not_repeat_the_conversion() {
    let source = workspace();
    let root = source.path().canonicalize().unwrap();
    let marker = root.join(".situate");
    let header = marker.join("migrations.json");
    fs::write(
        &header,
        include_bytes!(
            "../../../situate-migrations/tests/fixtures/m0004/development/migrations.json"
        ),
    )
    .unwrap();
    let repo_path = marker.join("history.git");
    let previous = {
        let store = ContentStore::open(&root).unwrap();
        checkpoint(&root, &store).unwrap()
    };
    let prepare = || {
        situate_migrations::prepare_with_history(&root, sources::migrate_manifest_revision, migrate)
            .unwrap()
    };
    let lease = prepare();
    let repo = Repository::open_bare(repo_path).unwrap();
    let next = local_tip(&repo).unwrap().unwrap();
    assert_eq!(
        repo.find_commit(next)
            .unwrap()
            .parent(0)
            .unwrap()
            .parent_id(0)
            .unwrap(),
        previous
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(header).unwrap()).unwrap()["minimumAppVersion"],
        "2026.12.73"
    );
    drop(lease);
    let _lease = prepare();
    assert_eq!(local_tip(&repo).unwrap(), Some(next));
}

#[test]
fn an_interrupted_first_checkpoint_cannot_strand_later_edits() {
    let source = workspace();
    let root = source.path().canonicalize().unwrap();
    let history = root.join(".situate/history.git");
    let store = ContentStore::open(&root).unwrap();
    let repo = Repository::open_bare(&history).unwrap();
    let initial = repo.refname_to_id(LOCAL).unwrap();
    repo.reference(FILE_REF, initial, false, "").unwrap();
    drop(store);
    let mut reopened = ContentStore::open(&root).unwrap();
    reopened.create_text("next.md", "After restart").unwrap();
    let files = repo.refname_to_id(LOCAL).unwrap();
    assert_ne!(files, initial);
    let tip = checkpoint(&root, &reopened).unwrap();
    assert_eq!(repo.refname_to_id(FILE_REF).unwrap(), files);
    assert_eq!(repo.refname_to_id(LOCAL).unwrap(), tip);
    assert!(repo.graph_descendant_of(tip, initial).unwrap());
}

#[test]
#[ignore = "Hashes more than 320 MiB of working files across migration and reopen"]
fn migration_streams_large_files_without_making_them_publishable() {
    for (count, size) in [(1, 65 << 20), (5, 52 << 20)] {
        let source = workspace();
        let root = source.path().canonicalize().unwrap();
        for n in 0..count {
            fs::File::create(root.join(format!("archive-{n}.bin")))
                .unwrap()
                .set_len(size)
                .unwrap();
        }
        let history = root.join(".situate/history.git");
        let store = ContentStore::open(&root).unwrap();
        let repo = Repository::open_bare(&history).unwrap();
        let original = repo.head().unwrap().target().unwrap();
        let staging = tempfile::tempdir().unwrap();
        assert!(store.select_git_history(&root, staging.path()).is_err());
        drop(store);
        let prepare = || {
            situate_migrations::prepare_with_history(
                &root,
                sources::migrate_manifest_revision,
                migrate,
            )
            .unwrap()
        };
        drop(prepare());
        let _lease = prepare();
        let store = ContentStore::open(&root).unwrap();
        assert_eq!(repo.refname_to_id(FILE_REF).unwrap(), original);
        let tip = local_tip(&repo).unwrap().unwrap();
        let commit = repo.find_commit(tip).unwrap();
        assert_eq!(commit.parent_id(0).unwrap(), original);
        let file = commit
            .tree()
            .unwrap()
            .get_name("archive-0.bin")
            .unwrap()
            .id();
        assert_eq!(
            repo.odb().unwrap().read_header(file).unwrap(),
            (size as usize, ObjectType::Blob)
        );
        assert!(store.select_git_history(&root, staging.path()).is_err());
        assert_eq!(checkpoint(&root, &store).unwrap(), tip);
    }
}

#[test]
fn corrupt_preexisting_owner_object_cannot_become_the_migrated_checkpoint() {
    let source = workspace();
    let root = source.path().canonicalize().unwrap();
    let marker = root.join(".situate");
    let metadata = fs::read(marker.join("migrations.json")).unwrap();
    drop(ContentStore::open(&root).unwrap());
    let history = marker.join("history.git");
    let bytes = fs::read(marker.join("workspace.json")).unwrap();
    let id = Oid::hash_object(ObjectType::Blob, &bytes)
        .unwrap()
        .to_string();
    let dir = history.join("objects").join(&id[..2]);
    fs::create_dir_all(&dir).unwrap();
    let object = dir.join(&id[2..]);
    fs::write(&object, b"broken").unwrap();
    let prepare = || {
        situate_migrations::prepare_with_history(&root, sources::migrate_manifest_revision, migrate)
    };
    for _ in 0..2 {
        assert!(prepare().is_err());
        assert_eq!(fs::read(marker.join("migrations.json")).unwrap(), metadata);
        assert!(!history.join(FILE_REF).exists());
        assert_eq!(fs::read(&object).unwrap(), b"broken");
        assert!(marker.join(".migrations/backup.tar").is_file());
    }
}

#[test]
fn failure_after_constructing_main_restores_the_original_repository_and_marker() {
    let source = workspace();
    let root = source.path().canonicalize().unwrap();
    let marker = root.join(".situate");
    let metadata = fs::read(marker.join("migrations.json")).unwrap();
    let history = marker.join("history.git");
    sources::create(&root, "sample").unwrap();
    sources::write(&root, "sample", "plugin.json", r#"{"description":"Garden","id":"sample","schemaVersion":3,"name":"Sample","skills":["SKILL.md"]}"#, None).unwrap();
    sources::write(&root, "sample", "SKILL.md", "Rose", None).unwrap();
    let revision = sources::snapshot(&root, "sample").unwrap();
    let package = marker.join("plugins/sample/.situate/history.git");
    let loose = package
        .join("objects")
        .join(&revision.revision[..2])
        .join(&revision.revision[2..]);
    let bytes = fs::read(&loose).unwrap();
    let mut store = ContentStore::open(&root).unwrap();
    let reference = store.capture_reference("sender", "notes.md", None).unwrap();
    drop(store);
    let original = fs::read(history.join(LOCAL)).unwrap();
    let failed = situate_migrations::prepare_with_history(
        &root,
        sources::migrate_manifest_revision,
        |root| {
            migrate(root)?;
            let repo = Repository::open_bare(root.join(".situate/history.git")).unwrap();
            assert!(local_tip(&repo).unwrap().is_some());
            assert!(
                root.join(".situate/plugins/sample/.situate/history.git/workspace-objects")
                    .exists()
            );
            Err(io::Error::other("fixture failure").into())
        },
    );
    assert!(failed.is_err());
    assert_eq!(fs::read(marker.join("migrations.json")).unwrap(), metadata);
    assert_eq!(fs::read(history.join(LOCAL)).unwrap(), original);
    assert!(!history.join(FILE_REF).exists());
    assert!(!package.join("workspace-objects").exists());
    assert_eq!(fs::read(&loose).unwrap(), bytes);
    assert_eq!(sources::snapshot(&root, "sample").unwrap(), revision);
    let _lease = situate_migrations::prepare_with_history(
        &root,
        sources::migrate_manifest_revision,
        migrate,
    )
    .unwrap();
    assert_eq!(fs::read(history.join(FILE_REF)).unwrap(), original);
    assert!(!loose.exists());
    assert_eq!(sources::snapshot(&root, "sample").unwrap(), revision);
    let store = ContentStore::open(&root).unwrap();
    assert_eq!(
        store.resolve_reference_path(&reference).unwrap().as_deref(),
        Some("notes.md")
    );
    assert_eq!(fs::read(root.join("notes.md")).unwrap(), b"Seeds");
}

#[test]
fn interrupted_checkpoint_never_resets_a_ref_or_overwrites_another_workspace() {
    let source = workspace();
    let root = source.path().canonicalize().unwrap();
    let history = root.join(".situate/history.git");
    let store = ContentStore::open(&root).unwrap();
    let repo = Repository::open_bare(&history).unwrap();
    assert!(WorkspaceSnapshot::capture(&root, "sender", &root).is_err());
    let before = checkpoint(&root, &store).unwrap();
    Storage::open(&root, "sender")
        .unwrap()
        .create_conversation("garden", "Watering")
        .unwrap();
    let lock = history.join(format!("{LOCAL}.lock"));
    fs::write(&lock, "interrupted").unwrap();
    assert!(checkpoint(&root, &store).is_err());
    assert_eq!(local_tip(&repo).unwrap(), Some(before));
    fs::remove_file(lock).unwrap();
    drop(store);
    let store = ContentStore::open(&root).unwrap();
    let after = checkpoint(&root, &store).unwrap();
    assert_ne!(after, before);
    let other = workspace();
    let other = ContentStore::open(other.path()).unwrap();
    assert!(checkpoint(&root, &other).is_err());
    fs::write(history.join(LOCAL), "broken").unwrap();
    assert!(checkpoint(&root, &store).is_err());
    assert_eq!(fs::read(history.join(LOCAL)).unwrap(), b"broken");
    assert!(repo.find_commit(after).is_ok());
}
