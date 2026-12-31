use super::*;
use git2::{Oid, Repository};

#[cfg(any(target_vendor = "apple", windows))]
#[path = "receive_tests.rs"]
mod receive_tests;

pub(super) fn roundtrip(bytes: &[u8]) -> Vec<u8> {
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    let limit = bytes.len() as u64;
    let tree = write_git_tree(&repo, bytes, limit).unwrap();
    let mut pack = repo.packbuilder().unwrap();
    pack.insert_tree(tree).unwrap();
    let mut buf = git2::Buf::new();
    pack.write_buf(&mut buf).unwrap();
    let target = tempfile::tempdir().unwrap();
    let imported = Repository::init_bare(target.path()).unwrap();
    let odb = imported.odb().unwrap();
    let mut writer = odb.packwriter().unwrap();
    writer.write_all(&buf).unwrap();
    writer.commit().unwrap();
    let mut output = Vec::new();
    read_git_tree(&imported, tree, &mut output, limit).unwrap();
    assert_eq!(output, bytes);
    output
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn check_history_append(before: &[u8], after: &[u8]) {
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    let root = |bytes: &[u8]| write_git_tree(&repo, bytes, bytes.len() as u64).unwrap();
    let old = root(before);
    let new = root(after);
    let path = "chats/garden-log/history";
    assert_ne!(at(&repo, old, path), at(&repo, new, path));
    let first = "chats/garden-log/history/0000.jsonl";
    let second = "chats/garden-log/history/0001.jsonl";
    assert_eq!(at(&repo, old, first), at(&repo, new, first));

    // Move one whole line between pages without changing the reconstructed JSONL.
    let a = repo.find_blob(at(&repo, new, first)).unwrap();
    let b = repo.find_blob(at(&repo, new, second)).unwrap();
    let split = a.content()[..a.size() - 1]
        .iter()
        .rposition(|b| *b == b'\n')
        .unwrap()
        + 1;
    let left = repo.blob(&a.content()[..split]).unwrap();
    let right = repo
        .blob(&[&a.content()[split..], b.content()].concat())
        .unwrap();
    let altered = replace(&repo, new, first, left, 0o100644);
    let altered = replace(&repo, altered, second, right, 0o100644);
    assert!(read_git_tree(&repo, altered, io::sink(), after.len() as u64).is_err());
}

pub(super) fn reject_stream(bytes: &[u8]) {
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    assert!(write_git_tree(&repo, bytes, bytes.len() as u64).is_err());
}

#[cfg(any(target_os = "macos", windows))]
#[test]
#[ignore = "Creates more than 16,384 chat directories and verifies the complete portable stream"]
fn wide_chat_tree_reuses_verified_records_after_a_single_addition() {
    let source = Fixture::new();
    let storage = source.storage();
    let root = source.chat.parent().unwrap();
    for index in 0..16_384 {
        let id = format!("archive-{index}");
        let chat = root.join(&id);
        fs::create_dir(&chat).unwrap();
        let data = json!({
            "version":3,"id":id,"title":"Test","revision":2,
            "selectedEntryId":"m0","messageCount":1,"eventCount":0
        });
        let line = json!({
            "version":1,"id":"m0","parentId":null,"type":"message",
            "data":{"message":{"role":"user","timestamp":index+1,"content":id}}
        });
        fs::write(chat.join("metadata.json"), data.to_string()).unwrap();
        fs::write(chat.join("history.jsonl"), format!("{line}\n")).unwrap();
    }
    let limit = crate::sync_pack::WORKSPACE_STORAGE_BYTES;
    let trees = ChatTrees::default();
    let start = std::time::Instant::now();
    let before = trees.git_snapshot(&storage, limit).unwrap();
    let cold = start.elapsed();
    storage.create_conversation("another", "Next").unwrap();
    let start = std::time::Instant::now();
    let after = trees.git_snapshot(&storage, limit).unwrap();
    let changed = start.elapsed();
    assert_ne!(before.digest(), after.digest());
    assert!(before.shares_chat(&after, "archive-16383"));
    let start = std::time::Instant::now();
    assert_eq!(
        after.digest(),
        trees.git_snapshot(&storage, limit).unwrap().digest()
    );
    eprintln!(
        "16,385 chats: cold={cold:?}, addition={changed:?}, unchanged={:?}",
        start.elapsed()
    );
    let mut expected = Vec::new();
    capture_stream(&storage, &mut expected, limit).unwrap();
    let mut actual = Vec::new();
    after.write_stream(&mut actual).unwrap();
    assert_eq!(actual, expected);
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn registered_checkpoints_follow_writers_without_discovering_unrelated_changes() {
    use crate::{ai_storage::ConversationDevice, conversation_history::HistoryEntry};
    let source = Fixture::new();
    let profile = tempfile::tempdir().unwrap();
    let _device = ConversationDevice::prepare(source.root.path(), profile.path()).unwrap();
    let storage = source.storage();
    let writer = source.storage();
    let trees = ChatTrees::default();
    let background = ChatTrees::default();
    let capture = || trees.known_snapshot(&storage, STREAM_LIMIT).unwrap();
    let original = capture();
    background.git_snapshot(&storage, STREAM_LIMIT).unwrap();
    let archive = source.chat.join("archive.json");
    fs::write(&archive, "true").unwrap();
    let partial = source.chat.with_file_name("partial");
    fs::create_dir(&partial).unwrap();
    let binary = source.marker.join(format!("attachment-{ID}.bin"));
    fs::remove_file(&binary).unwrap();
    assert_eq!(capture().tree, original.tree);
    writer.create_conversation("other", "Other").unwrap();
    let created = capture();
    assert_ne!(original.tree, created.tree);
    assert_eq!(
        background
            .known_snapshot(&storage, STREAM_LIMIT)
            .unwrap()
            .tree,
        created.tree
    );
    let entry = HistoryEntry::new(
        "one",
        None,
        "message",
        json!({"message":{"role":"user","content":"Hello","timestamp":1}}),
    );
    let mut meta = writer
        .append_conversation_entries("other", 0, &[entry], Some("one"))
        .unwrap();
    let appended = capture();
    assert_ne!(appended.tree, created.tree);
    meta.title = "Renamed".into();
    writer.update_conversation_metadata(&meta, 1).unwrap();
    let edited = capture();
    assert_ne!(edited.tree, appended.tree);
    writer.set_conversation_archived("other", true).unwrap();
    let archived = capture();
    assert_ne!(archived.tree, edited.tree);
    assert!(archived.shares_chat(&original, "retained"));
    writer.delete_conversation("other").unwrap();
    assert_eq!(capture().tree, original.tree);
    fs::write(&binary, IMAGE).unwrap();
    assert!(trees.git_snapshot(&storage, STREAM_LIMIT).is_err());
    fs::remove_dir(partial).unwrap();
    let observed = trees.git_snapshot(&storage, STREAM_LIMIT).unwrap();
    assert_ne!(observed.tree, original.tree);
    assert_eq!(observed.stream_digest().unwrap(), snapshot(&storage).1);
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_new_chat_only_brings_its_own_attachments_during_a_partial_receive() {
    let receiver = Fixture::new();
    let sender = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let local = receiver.storage();
    let remote = sender.storage();
    let trees = ChatTrees::default();
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let image = add_transcript(&remote, true);
    remote.create_conversation("other", "Other").unwrap();
    let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let file = receiver.marker.join(format!("attachment-{image}.bin"));
    for last in [false, true] {
        let here = trees.git_snapshot(&local, STREAM_LIMIT).unwrap();
        let change = here
            .plan_independent_tree(
                target.open().unwrap().path(),
                base.tree,
                (target.tree, &target.verified),
                scratch.path(),
                STREAM_LIMIT,
            )
            .unwrap()
            .unwrap();
        assert_eq!(change.complete, last);
        change.install(&local, &trees).unwrap();
        assert_eq!(
            file.exists(),
            local.read_conversation("new-garden").unwrap().is_some()
        );
    }
    assert_eq!(fs::read(file).unwrap(), IMAGE);
    assert_eq!(
        trees.git_snapshot(&local, STREAM_LIMIT).unwrap().digest(),
        target.digest()
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_remote_continuation_keeps_local_chats_but_cannot_replace_a_local_edit() {
    use crate::{ai_storage::ConversationDevice, conversation_history::HistoryEntry};
    let receiver = Fixture::new();
    let sender = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let _guard = ConversationDevice::prepare(receiver.root.path(), scratch.path()).unwrap();
    let local = receiver.storage();
    let remote = sender.storage();
    let trees = ChatTrees::default();
    let peer = ChatTrees::default();
    add_transcript(&remote, true);
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let before = trees.git_snapshot(&local, STREAM_LIMIT).unwrap();
    before
        .plan_tree_change(
            base.open().unwrap().path(),
            (base.tree, &base.verified),
            base.digest(),
            scratch.path(),
            STREAM_LIMIT,
        )
        .unwrap()
        .unwrap()
        .install(&local, &trees)
        .unwrap();
    local.create_conversation("local-only", "Local").unwrap();
    let current = trees.git_snapshot(&local, STREAM_LIMIT).unwrap();
    remote
        .append_conversation_entries(
            "new-garden",
            1,
            &[HistoryEntry::new(
                "next",
                Some("assistant-1".into()),
                "message",
                json!({"message":{"role":"user","content":"More","timestamp":3}}),
            )],
            Some("next"),
        )
        .unwrap();
    let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let plan = |snapshot: &ChatSnapshot| {
        snapshot
            .plan_independent_tree(
                target.open().unwrap().path(),
                base.tree,
                (target.tree, &target.verified),
                scratch.path(),
                STREAM_LIMIT,
            )
            .unwrap()
    };
    let change = plan(&current).unwrap();
    let expected = change.after;
    assert!(change.complete);
    change.install(&local, &trees).unwrap();
    assert!(
        local
            .read_conversation_metadata("local-only")
            .unwrap()
            .is_some()
    );
    assert_eq!(
        local
            .read_conversation_metadata("new-garden")
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    let reopened = ChatTrees::default()
        .git_snapshot(&local, STREAM_LIMIT)
        .unwrap();
    assert_eq!(reopened.digest(), expected);
    assert_ne!(expected, target.digest());
    let receipt = plan(&reopened).unwrap();
    assert!(receipt.complete && receipt.copy_details().is_none());
    assert_eq!(receipt.after, reopened.digest());
}

#[cfg(any(target_vendor = "apple", windows))]
const DEVELOPMENT: &str = "11111111-2222-4333-8444-555555555555";

#[cfg(any(target_vendor = "apple", windows))]
fn development_chat(storage: &Storage) {
    storage
        .create_development_conversation(DEVELOPMENT, "garden", Some("retained"), "Garden", "", "")
        .unwrap();
}

#[cfg(any(target_vendor = "apple", windows))]
fn append_messages(storage: &Storage, ids: impl IntoIterator<Item = String>) {
    let chat = storage
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    let mut parent = chat.selected_entry_id;
    let entries = ids
        .into_iter()
        .map(|id| {
            let entry = crate::conversation_history::HistoryEntry::new(
                &id,
                parent.take(),
                "message",
                json!({"message":{"role":"user","timestamp":1,"content":id}}),
            );
            parent = Some(id);
            entry
        })
        .collect::<Vec<_>>();
    storage
        .append_conversation_entries(DEVELOPMENT, chat.revision, &entries, parent.as_deref())
        .unwrap();
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_shared_development_prefix_advances_in_place_even_when_both_sides_changed() {
    let receiver = Fixture::new();
    let sender = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let local = receiver.storage();
    let remote = sender.storage();
    let trees = ChatTrees::default();
    let peer = ChatTrees::default();
    for storage in [&local, &remote] {
        development_chat(storage);
        append_messages(storage, ["start".into()]);
    }
    let limit = 1 << 20;
    let base = peer.git_snapshot(&remote, limit).unwrap();
    for storage in [&local, &remote] {
        append_messages(storage, (1..361).map(|i| format!("entry-{i}")));
    }
    let current = trees.git_snapshot(&local, limit).unwrap();
    append_messages(&remote, (361..454).map(|i| format!("entry-{i}")));
    let target = peer.git_snapshot(&remote, limit).unwrap();
    let plan = |target: &ChatSnapshot| {
        current
            .plan_independent_tree(
                target.open().unwrap().path(),
                base.tree,
                (target.tree, &target.verified),
                scratch.path(),
                limit,
            )
            .unwrap()
    };
    let path = sender
        .chat
        .with_file_name(DEVELOPMENT)
        .join("metadata.json");
    let metadata: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for field in ["pluginId", "originConversationId"] {
        let mut changed = metadata.clone();
        changed["development"][field] = json!("other");
        fs::write(&path, changed.to_string()).unwrap();
        assert!(plan(&peer.git_snapshot(&remote, limit).unwrap()).is_none());
    }
    let mut paused = metadata;
    paused["pluginDevelopmentPaused"] = json!(true);
    fs::write(&path, paused.to_string()).unwrap();
    assert!(plan(&peer.git_snapshot(&remote, limit).unwrap()).is_none());
    let step = plan(&target).unwrap();
    assert!(step.complete);
    assert!(step.copy_details().is_none());
    step.install(&local, &trees).unwrap();
    let chat = local
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    assert_eq!(chat.message_count, 454);
    assert_eq!(chat.selected_entry_id.as_deref(), Some("entry-453"));
    assert_eq!(
        chat.development.unwrap().origin_conversation_id.as_deref(),
        Some("retained")
    );
    assert_eq!(
        ChatTrees::default()
            .git_snapshot(&local, limit)
            .unwrap()
            .digest(),
        target.digest()
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn archive_and_continuation_cross_in_both_directions_without_a_second_chat() {
    let a = Fixture::new();
    let b = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let local = a.storage();
    let remote = b.storage();
    let left = ChatTrees::default();
    let right = ChatTrees::default();
    for storage in [&local, &remote] {
        development_chat(storage);
        append_messages(storage, ["first".into()]);
    }
    let base = right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    local.set_conversation_archived(DEVELOPMENT, true).unwrap();
    let archived = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    append_messages(&remote, ["next".into()]);
    let continued = right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for (trees, storage, here, there) in [
        (&left, &local, &archived, &continued),
        (&right, &remote, &continued, &archived),
    ] {
        let step = here
            .plan_independent_tree(
                there.open().unwrap().path(),
                base.tree,
                (there.tree, &there.verified),
                scratch.path(),
                STREAM_LIMIT,
            )
            .unwrap()
            .unwrap();
        assert!(step.complete && step.copy_details().is_none());
        step.install(storage, trees).unwrap();
        assert!(storage.conversation_archived_unlocked(DEVELOPMENT).unwrap());
        assert_eq!(
            storage
                .read_conversation_metadata(DEVELOPMENT)
                .unwrap()
                .unwrap()
                .selected_entry_id
                .as_deref(),
            Some("next")
        );
    }
    let merged = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    assert_eq!(
        merged.digest(),
        right.git_snapshot(&remote, STREAM_LIMIT).unwrap().digest()
    );
    let receipt = merged
        .plan_independent_tree(
            continued.open().unwrap().path(),
            base.tree,
            (continued.tree, &continued.verified),
            scratch.path(),
            STREAM_LIMIT,
        )
        .unwrap()
        .unwrap();
    assert!(receipt.complete && receipt.copy_details().is_none());
    assert_eq!(receipt.after, merged.digest());
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_development_continuation_cannot_consume_a_local_queue() {
    use crate::conversation_history::HistoryEntry;
    let receiver = Fixture::new();
    let sender = Fixture::new();
    let local = receiver.storage();
    let remote = sender.storage();
    for storage in [&local, &remote] {
        development_chat(storage);
        let queued = HistoryEntry::new(
            "queued",
            None,
            "message",
            json!({
                "message":{"role":"user","timestamp":1,"content":"Wait"},
                "input":{"id":"input","kind":"followUp","state":"waiting","timestamp":1,
                         "attachments":[],"references":[]}
            }),
        );
        storage
            .append_conversation_entries(DEVELOPMENT, 0, &[queued], Some("queued"))
            .unwrap();
    }
    let pending = local
        .read_conversation(DEVELOPMENT)
        .unwrap()
        .unwrap()
        .runtime
        .unwrap()
        .pending;
    assert_eq!(pending.len(), 1);
    let consumed = HistoryEntry::new(
        "status",
        Some("queued".into()),
        "inputStatus",
        json!({"inputId":"input","state":"consumed"}),
    );
    remote
        .append_conversation_entries(DEVELOPMENT, 1, &[consumed], Some("status"))
        .unwrap();
    let parent = tempfile::tempdir().unwrap();
    let (a, before) = snapshot(&local);
    let (b, after) = snapshot(&remote);
    let stage = |bytes: &[u8]| reconstruct_stream(bytes, parent.path(), STREAM_LIMIT).unwrap();
    assert!(
        stage(&b)
            .plan_live_change(&stage(&a), before, after, STREAM_LIMIT)
            .unwrap()
            .is_none()
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn divergent_development_branches_keep_their_origin_and_local_identity() {
    let receiver = Fixture::new();
    let sender = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let local = receiver.storage();
    let remote = sender.storage();
    for (storage, end) in [(&local, "here"), (&remote, "there")] {
        development_chat(storage);
        append_messages(storage, ["start".into(), end.into()]);
    }
    let plan = || {
        let (a, before) = snapshot(&local);
        let (b, after) = snapshot(&remote);
        let stage = |bytes: &[u8]| reconstruct_stream(bytes, scratch.path(), STREAM_LIMIT).unwrap();
        stage(&b)
            .plan_fork(stage(&a), before, after, STREAM_LIMIT)
            .unwrap()
    };
    let fork = plan().unwrap();
    let copy = fork.copy_details().0.to_owned();
    assert!(crate::conversation_store::Development::supports_conversation_id(&copy));
    for storage in [&local, &remote] {
        storage
            .create_development_conversation(
                "22222222-2222-4333-8444-555555555555",
                "garden",
                Some(DEVELOPMENT),
                "Child",
                "",
                "",
            )
            .unwrap();
    }
    assert!(plan().is_none());
    for storage in [&local, &remote] {
        storage
            .delete_conversation("22222222-2222-4333-8444-555555555555")
            .unwrap();
    }
    fork.install(&local).unwrap();
    for (id, end) in [(DEVELOPMENT, "here"), (&copy, "there")] {
        let chat = local.read_conversation_metadata(id).unwrap().unwrap();
        assert_eq!(chat.id, id);
        assert_eq!(chat.selected_entry_id.as_deref(), Some(end));
        assert_eq!(
            chat.development.unwrap().origin_conversation_id.as_deref(),
            Some("retained")
        );
    }
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn unrelated_chats_and_two_concurrent_branches_are_integrated_once_each() {
    use crate::{ai_storage::ConversationDevice, conversation_history::HistoryEntry};
    let receiver = Fixture::new();
    let sender = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let _guard = ConversationDevice::prepare(receiver.root.path(), scratch.path()).unwrap();
    let local = receiver.storage();
    let remote = sender.storage();
    let trees = ChatTrees::default();
    let peer = ChatTrees::default();
    let append = |storage: &Storage, chat: &str, prior: Option<&str>, id: &str| {
        let version = storage
            .read_conversation_metadata(chat)
            .unwrap()
            .unwrap()
            .revision;
        let entry = HistoryEntry::new(
            id,
            prior.map(str::to_owned),
            "message",
            json!({"message":{"role":"user","timestamp":1,"content":id}}),
        );
        storage
            .append_conversation_entries(chat, version, &[entry], Some(id))
            .unwrap();
    };
    for id in ["garden", "travel"] {
        remote.create_conversation(id, id).unwrap();
        append(&remote, id, None, "start");
        let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        trees
            .git_snapshot(&local, STREAM_LIMIT)
            .unwrap()
            .plan_tree_change(
                target.open().unwrap().path(),
                (target.tree, &target.verified),
                target.digest(),
                scratch.path(),
                STREAM_LIMIT,
            )
            .unwrap()
            .unwrap()
            .install(&local, &trees)
            .unwrap();
    }
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    local.create_conversation("mine", "Mine").unwrap();
    remote.create_conversation("theirs", "Theirs").unwrap();
    for id in ["garden", "travel"] {
        append(&local, id, Some("start"), "local");
        append(&remote, id, Some("start"), "remote");
    }
    let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let plan = |snapshot: &ChatSnapshot| {
        snapshot
            .plan_independent_tree(
                target.open().unwrap().path(),
                base.tree,
                (target.tree, &target.verified),
                scratch.path(),
                STREAM_LIMIT,
            )
            .unwrap()
    };
    for (index, title) in [None, Some("garden"), Some("travel")]
        .into_iter()
        .enumerate()
    {
        let current = trees.git_snapshot(&local, STREAM_LIMIT).unwrap();
        let change = plan(&current).unwrap();
        assert_eq!(change.complete, index == 2);
        assert_eq!(change.copy_details().map(|(_, title)| title), title);
        let expected = change.after;
        change.install(&local, &trees).unwrap();
        assert_eq!(
            ChatTrees::default()
                .git_snapshot(&local, STREAM_LIMIT)
                .unwrap()
                .digest(),
            expected
        );
    }
    let reopened = ChatTrees::default()
        .git_snapshot(&local, STREAM_LIMIT)
        .unwrap();
    let receipt = plan(&reopened).unwrap();
    assert!(receipt.complete && receipt.copy_details().is_none());
    assert_eq!(receipt.after, reopened.digest());
    assert_eq!(local.list_conversations_for_navigation().unwrap().len(), 7);
    for id in ["garden", "travel", "mine", "theirs"] {
        assert!(local.read_conversation_metadata(id).unwrap().is_some());
    }
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn git_receive_rechecks_the_destination_but_defers_unrelated_edits() {
    use crate::{ai_storage::ConversationDevice, conversation_history::HistoryEntry};
    let receiver = Fixture::new();
    let sender = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let _guard = ConversationDevice::prepare(receiver.root.path(), scratch.path()).unwrap();
    let local = receiver.storage();
    let remote = sender.storage();
    let trees = ChatTrees::default();
    let before = trees.git_snapshot(&local, STREAM_LIMIT).unwrap();
    let plan = |base: &ChatSnapshot, target: &ChatSnapshot| {
        base.plan_tree_change(
            target.open().unwrap().path(),
            (target.tree, &target.verified),
            target.digest(),
            scratch.path(),
            STREAM_LIMIT,
        )
        .unwrap()
        .unwrap()
    };
    let attachment = add_transcript(&remote, true);
    let added = ChatTrees::default()
        .git_snapshot(&remote, STREAM_LIMIT)
        .unwrap();
    fs::write(receiver.chat.join("archive.json"), "true").unwrap();
    plan(&before, &added).install(&local, &trees).unwrap();
    assert_eq!(
        trees.known_snapshot(&local, STREAM_LIMIT).unwrap().tree,
        added.tree
    );

    let entry = HistoryEntry::new(
        "next",
        Some("assistant-1".into()),
        "message",
        json!({"message":{"role":"user","content":"More","timestamp":3}}),
    );
    remote
        .append_conversation_entries("new-garden", 1, &[entry], Some("next"))
        .unwrap();
    let after = ChatTrees::default()
        .git_snapshot(&remote, STREAM_LIMIT)
        .unwrap();
    let archive = receiver
        .chat
        .with_file_name("new-garden")
        .join("archive.json");
    let pending = plan(&added, &after);
    fs::write(&archive, "true").unwrap();
    assert_eq!(
        pending.install(&local, &trees).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(fs::read(&archive).unwrap(), b"true");
    assert_eq!(
        local
            .read_conversation_metadata("new-garden")
            .unwrap()
            .unwrap()
            .revision,
        1
    );
    fs::remove_file(archive).unwrap();
    let binary = receiver.marker.join(format!("attachment-{attachment}.bin"));
    let pending = plan(&added, &after);
    let mut competing = IMAGE.to_vec();
    competing[14] ^= 1;
    fs::write(&binary, &competing).unwrap();
    assert!(pending.install(&local, &trees).is_err());
    assert_eq!(fs::read(&binary).unwrap(), competing);
    fs::write(binary, IMAGE).unwrap();
    plan(&added, &after).install(&local, &trees).unwrap();
    assert_eq!(
        trees.known_snapshot(&local, STREAM_LIMIT).unwrap().tree,
        after.tree
    );
    assert_ne!(
        trees.git_snapshot(&local, STREAM_LIMIT).unwrap().tree,
        after.tree
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn missing_or_reopened_registration_requires_discovery() {
    use crate::ai_storage::ConversationDevice;
    let source = Fixture::new();
    let profile = tempfile::tempdir().unwrap();
    let open = || ConversationDevice::prepare(source.root.path(), profile.path()).unwrap();
    let storage = source.storage();
    let trees = ChatTrees::default();
    let capture = || trees.known_snapshot(&storage, STREAM_LIMIT).unwrap();
    let archive = source.chat.join("archive.json");
    let original = capture();
    fs::write(&archive, "true").unwrap();
    assert_ne!(capture().tree, original.tree);
    let device = open();
    let registered = capture();
    drop(device);
    fs::write(&archive, "false").unwrap();
    let _reopened = open();
    let current = capture();
    assert_ne!(current.tree, registered.tree);
    assert_eq!(current.tree, original.tree);
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn git_status_tracks_the_bound_folder_without_inheriting_workspace_rules() {
    let source = Fixture::new();
    let storage = source.storage();
    let chats = source.chat.parent().unwrap();
    let trees = ChatTrees::default();
    let capture = || trees.git_snapshot(&storage, STREAM_LIMIT);
    let status = |expected: &[&str]| assert_eq!(trees.tracked_files(), expected);
    let original = capture().unwrap();
    status(&[
        "retained/archive.json",
        "retained/history.jsonl",
        "retained/metadata.json",
    ]);
    fs::write(chats.join(".gitignore"), "*\n").unwrap();
    fs::write(chats.join(".gitattributes"), "* text eol=lf\n").unwrap();
    storage.create_conversation("another", "Another").unwrap();
    let added = capture().unwrap();
    assert_ne!(original.tree, added.tree);
    assert!(added.shares_chat(&original, "retained"));
    assert_eq!(added.stream_digest().unwrap(), snapshot(&storage).1);
    fs::remove_file(source.chat.join("archive.json")).unwrap();
    let archived = capture().unwrap();
    assert_ne!(archived.tree, added.tree);
    assert_eq!(archived.stream_digest().unwrap(), snapshot(&storage).1);
    storage.set_conversation_archived("retained", true).unwrap();
    let changed = capture().unwrap();
    assert_ne!(changed.tree, archived.tree);
    assert_eq!(changed.stream_digest().unwrap(), snapshot(&storage).1);
    fs::remove_file(source.chat.join("archive.json")).unwrap();
    storage.delete_conversation("another").unwrap();
    let deleted = capture().unwrap();
    assert_eq!(deleted.stream_digest().unwrap(), snapshot(&storage).1);
    status(&["retained/history.jsonl", "retained/metadata.json"]);
    let index = deleted.open().unwrap().path().join("index");
    assert!(!index.exists());
    fs::write(&index, b"broken index").unwrap();
    let retained = capture().unwrap();
    assert!(retained.shares_chat(&deleted, "retained"));
    storage.set_conversation_archived("retained", true).unwrap();
    assert_ne!(capture().unwrap().tree, deleted.tree);
    assert_eq!(fs::read(index).unwrap(), b"broken index");
    assert!(!chats.join(".git").exists());
    assert!(!source.root.path().join(".git").exists());
    let other = Fixture::new();
    let switched = trees.git_snapshot(&other.storage(), STREAM_LIMIT).unwrap();
    assert_eq!(switched.tree, original.tree);
    assert!(!switched.shares_chat(&original, "retained"));
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn status_rejects_replaced_records_and_rebuilds_after_repair() {
    let source = Fixture::new();
    let storage = source.storage();
    let trees = ChatTrees::default();
    let capture = || trees.git_snapshot(&storage, STREAM_LIMIT);
    let original = capture().unwrap();
    let journal = source.chat.join("history.jsonl");
    let other = source.root.path().join("outside");
    fs::rename(&journal, &other).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&other, &journal).unwrap();
    #[cfg(windows)]
    fs::hard_link(&other, &journal).unwrap();
    assert!(capture().is_err());
    fs::remove_file(&journal).unwrap();
    fs::rename(&other, &journal).unwrap();
    assert_eq!(capture().unwrap().tree, original.tree);
    let modified = journal.metadata().unwrap().modified().unwrap();
    fs::write(&journal, vec![b'x'; HISTORY.len()]).unwrap();
    fs::File::options()
        .write(true)
        .open(&journal)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert!(capture().is_err());
    fs::write(&journal, HISTORY).unwrap();
    assert_eq!(capture().unwrap().tree, original.tree);
    fs::create_dir(source.chat.with_file_name("partial")).unwrap();
    assert!(capture().is_err());
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn projecting_one_chat_reuses_the_other_verified_git_subtrees() {
    let source = Fixture::new();
    let storage = source.storage();
    add_transcript(&storage, true);
    let trees = ChatTrees::default();
    let collect = || {
        let mut out = Vec::new();
        let projected = trees.git_snapshot(&storage, STREAM_LIMIT).unwrap();
        projected.write_stream(&mut out).unwrap();
        let (expected, digest) = snapshot(&storage);
        assert_eq!(out, expected);
        assert_eq!(projected.stream_digest().unwrap(), digest);
        let private = tempfile::tempdir().unwrap();
        let repo = Repository::init_bare(private.path()).unwrap();
        assert_eq!(
            projected.install(&repo).unwrap(),
            write_git_tree(&repo, expected.as_slice(), STREAM_LIMIT).unwrap()
        );
        projected
    };
    let first = collect();
    storage.create_conversation("another", "Another").unwrap();
    let next = collect();
    assert!(first.shares_chat(&next, "retained"));
    assert!(first.shares_chat(&next, "new-garden"));
    storage.set_conversation_archived("retained", true).unwrap();
    let archived = collect();
    assert!(!next.shares_chat(&archived, "retained"));
    assert!(next.shares_chat(&archived, "another"));
    assert!(trees.git_snapshot(&storage, 10).is_err());
    collect();
    let history = source.chat.join("history.jsonl");
    let time = history.metadata().unwrap().modified().unwrap();
    fs::write(&history, vec![b'x'; HISTORY.len()]).unwrap();
    fs::File::options()
        .write(true)
        .open(&history)
        .unwrap()
        .set_modified(time)
        .unwrap();
    assert!(trees.git_snapshot(&storage, STREAM_LIMIT).is_err());
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn rechecks_attachment_bytes_and_rejects_a_damaged_cached_chat() {
    let source = Fixture::new();
    let storage = source.storage();
    let trees = ChatTrees::default();
    let first = trees.git_snapshot(&storage, STREAM_LIMIT).unwrap();
    let image = source.marker.join(format!("attachment-{ID}.bin"));
    let mut bytes = IMAGE.to_vec();
    bytes[20] ^= 1;
    fs::write(&image, bytes).unwrap();
    let changed = trees.git_snapshot(&storage, STREAM_LIMIT).unwrap();
    assert!(first.shares_chat(&changed, "retained"));
    assert_ne!(first.digest(), changed.digest());
    assert_eq!(changed.stream_digest().unwrap(), snapshot(&storage).1);
    let repo = changed.open().unwrap();
    let blob = at(&repo, changed.tree, "chats/retained/history/0000.jsonl").to_string();
    let path = repo
        .path()
        .join("objects")
        .join(&blob[..2])
        .join(&blob[2..]);
    fs::remove_file(&path).unwrap();
    fs::write(path, b"damaged").unwrap();
    storage.create_conversation("another", "Another").unwrap();
    let damaged = trees.git_snapshot(&storage, STREAM_LIMIT).unwrap();
    assert!(damaged.write_stream(io::sink()).is_err());
    let trees = ChatTrees::default();
    let rebuilt = trees.git_snapshot(&storage, STREAM_LIMIT).unwrap();
    assert_eq!(rebuilt.stream_digest().unwrap(), snapshot(&storage).1);
    storage.delete_conversation("retained").unwrap();
    assert_eq!(
        trees
            .git_snapshot(&storage, STREAM_LIMIT)
            .unwrap()
            .stream_digest()
            .unwrap(),
        snapshot(&storage).1
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_fresh_chat_projection_does_not_depend_on_file_history() {
    let source = Fixture::new();
    let storage = source.storage();
    let root = source.root.path().canonicalize().unwrap();
    let _store = crate::content::ContentStore::open(&root).unwrap();
    let repo = Repository::open_bare(source.marker.join("history.git")).unwrap();
    let unrelated = repo.blob(b"Unrelated file").unwrap();
    let trees = ChatTrees::default();
    let first = trees.git_snapshot(&storage, STREAM_LIMIT).unwrap();
    assert!(!first.open().unwrap().odb().unwrap().exists(unrelated));
    storage.create_conversation("another", "Another").unwrap();
    let next = trees.known_snapshot(&storage, STREAM_LIMIT).unwrap();
    assert_ne!(first.tree, next.tree);
    assert_eq!(next.stream_digest().unwrap(), snapshot(&storage).1);
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn reopened_chat_projection_reads_checked_objects_without_copying_or_freshening_them() {
    let source = Fixture::new();
    let storage = source.storage();
    let root = source.root.path().canonicalize().unwrap();
    let store = crate::content::ContentStore::open(&root).unwrap();
    let repo = Repository::open_bare(source.marker.join("history.git")).unwrap();
    let initial = ChatTrees::default()
        .git_snapshot(&storage, STREAM_LIMIT)
        .unwrap();
    let tree = initial.install(&repo).unwrap();
    let path = "chats/retained/history/0000.jsonl";
    let blob = at(&repo, tree, path).to_string();
    let relative = format!("objects/{}/{}", &blob[..2], &blob[2..]);
    let original = repo.path().join(&relative);
    let stamp = || fs::metadata(&original).unwrap().modified().unwrap();
    let before = stamp();
    drop((repo, initial, store));

    let reopened = ChatTrees::default();
    let next = reopened.git_snapshot(&storage, STREAM_LIMIT).unwrap();
    assert_eq!(next.tree, tree);
    let stage = next.open().unwrap();
    assert!(!stage.path().join(&relative).exists());
    assert!(!stage.path().join("objects/info/alternates").exists());
    assert_eq!(at(&stage, tree, path).to_string(), blob);
    assert_eq!(before, stamp());
    let mut actual = Vec::new();
    next.write_stream(&mut actual).unwrap();
    assert_eq!(actual, snapshot(&storage).0);
    storage.set_conversation_archived("retained", true).unwrap();
    assert_ne!(
        reopened.git_snapshot(&storage, STREAM_LIMIT).unwrap().tree,
        tree
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn an_interrupted_checkpoint_with_an_existing_tree_still_needs_its_blobs() {
    let source = Fixture::new();
    let storage = source.storage();
    let snapshot = ChatTrees::default()
        .git_snapshot(&storage, STREAM_LIMIT)
        .unwrap();
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    let root = snapshot.install(&repo).unwrap();
    let blob = at(&repo, root, "chats/retained/history/0000.jsonl").to_string();
    fs::remove_file(
        private
            .path()
            .join("objects")
            .join(&blob[..2])
            .join(&blob[2..]),
    )
    .unwrap();
    drop(repo);
    let repo = Repository::open_bare(private.path()).unwrap();
    assert!(read_git_tree(&repo, root, io::sink(), STREAM_LIMIT).is_err());
    snapshot.install(&repo).unwrap();
    read_git_tree(&repo, root, io::sink(), STREAM_LIMIT).unwrap();
}

fn at(repo: &Repository, tree: Oid, path: &str) -> Oid {
    repo.find_tree(tree)
        .unwrap()
        .get_path(Path::new(path))
        .unwrap()
        .id()
}

#[test]
fn preserves_initialization_without_inventing_a_conversation() {
    for input in [b"SITUCNV2\x00E", b"SITUCNV2\x01E"] {
        roundtrip(input);
    }
    for input in [
        b"SITUCNV2\x02E".as_slice(),
        b"SITUCNV2\x01",
        b"SITUCNV2\x01EE",
    ] {
        reject_stream(input);
    }
}

#[test]
fn changing_one_archive_reuses_other_chats_histories_and_attachments() {
    let source = Fixture::new();
    let storage = source.storage();
    add_transcript(&storage, true);
    // Git sorts new-garden/ before new/, but the capture stream orders plain IDs.
    storage.create_conversation("new", "New").unwrap();
    fs::write(source.marker.join("ai-settings.json"), "not portable").unwrap();
    fs::write(source.chat.join("local.json"), "not portable").unwrap();
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    let capture = || {
        let bytes = snapshot(&storage).0;
        let tree = write_git_tree(&repo, bytes.as_slice(), STREAM_LIMIT).unwrap();
        let mut output = Vec::new();
        read_git_tree(&repo, tree, &mut output, STREAM_LIMIT).unwrap();
        assert_eq!(output, bytes);
        assert!(!output.windows(12).any(|s| s == b"not portable"));
        tree
    };
    let before = capture();
    assert_eq!(capture(), before);
    storage.set_conversation_archived("retained", true).unwrap();
    let after = capture();
    assert_ne!(
        at(&repo, before, "chats/retained"),
        at(&repo, after, "chats/retained")
    );
    for path in [
        "chats/new",
        "chats/new-garden",
        "chats/retained/history",
        "attachments",
    ] {
        assert_eq!(at(&repo, before, path), at(&repo, after, path));
    }
    for (path, expected) in [
        ("chats/retained/metadata.json", METADATA.as_bytes()),
        ("chats/retained/history/0000.jsonl", HISTORY.as_bytes()),
        ("chats/retained/archive.json", b"true"),
        (format!("attachments/{ID}/content.bin").as_str(), IMAGE),
    ] {
        let blob = repo.find_blob(at(&repo, after, path)).unwrap();
        assert_eq!(blob.content(), expected);
    }
    assert!(repo.head().is_err());
}

fn replace(repo: &Repository, tree: Oid, path: &str, id: Oid, mode: i32) -> Oid {
    let tree = repo.find_tree(tree).unwrap();
    let mut builder = repo.treebuilder(Some(&tree)).unwrap();
    if let Some((dir, rest)) = path.split_once('/') {
        let subtree = replace(repo, tree.get_name(dir).unwrap().id(), rest, id, mode);
        builder.insert(dir, subtree, 0o040000).unwrap();
    } else {
        builder.insert(path, id, mode).unwrap();
    }
    builder.write().unwrap()
}

#[test]
fn only_canonical_payload_free_markers_are_allowed_in_ancestors() {
    let source = Fixture::new();
    let bytes = snapshot(&source.storage()).0;
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    let tree = write_git_tree(&repo, bytes.as_slice(), STREAM_LIMIT).unwrap();
    let path = "chats/retained/history/0000.jsonl";
    let tail = HISTORY.replacen(r#""parentId":null"#, r#""parentId":"migration-1""#, 1);
    for (id, data, allowed) in [
        ("migration-1", json!({"scope":"local"}), true),
        (
            "migration-1",
            json!({"scope":"local","value":"private"}),
            false,
        ),
        (
            "migration-1",
            json!({"scope":"runtime","field":"extension","value":"private"}),
            false,
        ),
        ("migration-01", json!({"scope":"local"}), false),
        ("user", json!({"scope":"local"}), false),
    ] {
        let entry = json!({"version":1,"id":id,"type":"legacy","parentId":null,"data":data});
        let history = format!("{entry}\n{}", tail.replace("migration-1", id));
        let blob = repo.blob(history.as_bytes()).unwrap();
        let candidate = replace(&repo, tree, path, blob, 0o100644);
        assert!(read_git_tree(&repo, candidate, io::sink(), STREAM_LIMIT).is_err());
        assert_eq!(
            stream::git_tree::validate_ancestor(&repo, candidate, STREAM_LIMIT).is_ok(),
            allowed,
            "{entry}"
        );
    }
}

#[test]
fn rejects_noncanonical_trees_invalid_ownership_and_insufficient_budgets() {
    let source = Fixture::new();
    let bytes = snapshot(&source.storage()).0;
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    let limit = bytes.len() as u64;
    let tree = write_git_tree(&repo, bytes.as_slice(), limit).unwrap();
    assert!(write_git_tree(&repo, bytes.as_slice(), limit - 1).is_err());
    assert!(read_git_tree(&repo, tree, io::sink(), limit - 1).is_err());
    let metadata = at(&repo, tree, "chats/retained/metadata.json");
    let chat = at(&repo, tree, "chats/retained");
    let bad_metadata = repo
        .blob(
            METADATA
                .replacen('{', "{\"provider\":\"local\",", 1)
                .as_bytes(),
        )
        .unwrap();
    for (path, id, mode) in [
        ("ai-connection.json", metadata, 0o100644),
        ("chats/retained/metadata.json", metadata, 0o100755),
        ("chats/retained/metadata.json", metadata, 0o120000),
        ("chats/retained/metadata.json", bad_metadata, 0o100644),
        ("chats/retained/history/0001.jsonl", metadata, 0o100644),
        (
            "chats/retained/history/0000.jsonl",
            repo.blob(b"{}\n").unwrap(),
            0o100644,
        ),
        (
            "chats/retained/archive.json",
            repo.blob(b"true\n").unwrap(),
            0o100644,
        ),
        ("chats/Retained", chat, 0o040000),
        ("chats/con", chat, 0o040000),
        ("chats/other", chat, 0o040000),
        ("attachments/unowned", chat, 0o040000),
        (
            format!("attachments/{ID}/content.bin").as_str(),
            metadata,
            0o100644,
        ),
    ] {
        let bad = replace(&repo, tree, path, id, mode);
        assert!(
            read_git_tree(&repo, bad, io::sink(), STREAM_LIMIT).is_err(),
            "{path}"
        );
    }
}
