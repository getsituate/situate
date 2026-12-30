use super::*;
use serde_json::json;
use std::fs;
use tempfile::{TempDir, tempdir};

const CHAT: &str = ".situate/conversations/chat";
const HISTORY: &str = ".situate/conversations/chat/history.jsonl";

fn workspace() -> (TempDir, Storage) {
    let root = tempdir().unwrap();
    fs::create_dir(root.path().join(".situate")).unwrap();
    let storage = open(&root);
    storage
        .create_conversation_metadata(&ConversationMetadata::new("chat", "Garden"))
        .unwrap();
    (root, storage)
}

fn open(root: &TempDir) -> Storage {
    Storage::open(&root.path().canonicalize().unwrap(), "scope").unwrap()
}

fn call() -> HistoryEntry {
    HistoryEntry::new(
        "call",
        None,
        "message",
        json!({"message":{
            "role":"assistant", "timestamp":2, "usage":null, "stopReason":"toolUse",
            "responseId":"private-response", "content":[
                {"type":"text","text":"Check garden","textSignature":"private-signature"},
                {"type":"toolCall","id":"request","name":"list","arguments":{"key":"private-arg"},
                 "continuation":{"format":"openai-responses","data":{"opaque":"private-provider"}}}
            ]
        }}),
    )
}

fn append(storage: &Storage, entry: HistoryEntry) -> Result<ConversationMetadata, String> {
    storage.append_conversation_entries("chat", 0, &[entry], Some("call"))
}

fn read(storage: &Storage) -> HistoryEntry {
    storage
        .read_conversation_entry("chat", "call")
        .unwrap()
        .unwrap()
}

fn copy_chat(from: &TempDir, to: &TempDir) {
    for name in ["metadata.json", "history.jsonl"] {
        fs::copy(
            from.path().join(CHAT).join(name),
            to.path().join(CHAT).join(name),
        )
        .unwrap();
    }
}

#[test]
fn stores_portable_lines_and_restores_only_the_matching_local_chat() {
    let (root, storage) = workspace();
    let profile = tempdir().unwrap();
    let guard = ConversationDevice::prepare(root.path(), profile.path()).unwrap();
    let entries = [
        call(),
        HistoryEntry::new(
            "intent",
            Some("call".into()),
            "event",
            json!({
                "id":"intent","runId":"run","sequence":1,"type":"tool_intent",
                "data":{"toolCallId":"request","name":"list","messageIndex":0,"args":{"key":"private-args"},"definition":"private-definition"}
            }),
        ),
    ];
    storage
        .append_conversation_entries("chat", 0, &entries, Some("intent"))
        .unwrap();
    let line = fs::read_to_string(root.path().join(HISTORY)).unwrap();
    assert!(!line.contains("private-"));
    assert!(line.contains("Check garden"));
    drop(guard);
    let separate = tempdir().unwrap();
    let other_profile = ConversationDevice::prepare(root.path(), separate.path()).unwrap();
    assert!(read(&storage).data["message"].get("responseId").is_none());
    drop(other_profile);
    let _guard = ConversationDevice::prepare(root.path(), profile.path()).unwrap();
    let reopened = open(&root);
    assert_eq!(read(&reopened), call());
    assert_eq!(
        reopened
            .read_conversation_history("chat", None, 2)
            .unwrap()
            .entries,
        entries
    );
    assert_eq!(
        reopened
            .read_conversation_context("chat")
            .unwrap()
            .unwrap()
            .entries,
        entries
    );
    let mut reader = reopened.conversation_history_reader("chat", None).unwrap();
    for expected in entries {
        assert_eq!(reader.next_entry().unwrap().unwrap().entry, expected);
    }
    reader.validate().unwrap();
    let (other, copy) = workspace();
    copy_chat(&root, &other);
    let _copy_guard = ConversationDevice::prepare(other.path(), profile.path()).unwrap();
    let portable = read(&copy);
    assert_eq!(
        portable.data["message"]["content"][1]["arguments"],
        json!({})
    );
    assert!(portable.data["message"].get("responseId").is_none());
    storage
        .create_conversation_metadata(&ConversationMetadata::new("other", "Other"))
        .unwrap();
    append_other(&storage, &portable);
    fs::write(root.path().join(HISTORY), format!(" {line}")).unwrap();
    assert_eq!(read(&storage), portable);
    fs::write(
        root.path().join(HISTORY),
        line.replace("Check garden", "Check lights"),
    )
    .unwrap();
    let changed = read(&storage);
    assert_eq!(
        changed.data["message"]["content"][0]["text"],
        "Check lights"
    );
    assert!(changed.data["message"].get("responseId").is_none());
}

fn append_other(storage: &Storage, portable: &HistoryEntry) {
    storage
        .append_conversation_entries("other", 0, std::slice::from_ref(portable), Some("call"))
        .unwrap();
    assert_eq!(
        storage
            .read_conversation_entry("other", "call")
            .unwrap()
            .unwrap(),
        *portable
    );
}

#[test]
fn copied_tool_results_keep_the_output_without_private_details() {
    let (root, storage) = workspace();
    let profile = tempdir().unwrap();
    let guard = ConversationDevice::prepare(root.path(), profile.path()).unwrap();
    let result = HistoryEntry::new(
        "result",
        Some("call".into()),
        "message",
        json!({"message":{
            "role":"toolResult","toolCallId":"request","toolName":"list","timestamp":3,"isError":false,
            "details":{"key":"private-detail"},"structuredContent":{"token":"private-value"},
            "content":[{"type":"text","text":"Two seedlings","textSignature":"private-signature"}]
        }}),
    );
    storage
        .append_conversation_entries("chat", 0, &[call(), result.clone()], Some("result"))
        .unwrap();
    assert_eq!(
        storage
            .read_conversation_entry("chat", "result")
            .unwrap()
            .unwrap(),
        result
    );
    drop(guard);
    let portable = storage
        .read_conversation_entry("chat", "result")
        .unwrap()
        .unwrap();
    assert_eq!(
        portable.data["message"]["content"],
        json!([{"type":"text","text":"Two seedlings"}])
    );
    assert!(
        !fs::read_to_string(root.path().join(HISTORY))
            .unwrap()
            .contains("private-")
    );
}

#[test]
fn current_workspaces_refuse_to_write_private_fields_without_a_device() {
    let (root, storage) = workspace();
    fs::write(
        root.path().join(".situate/migrations.json"),
        br#"{"lastAppliedMigration":4,"minimumReaderEpoch":4,"minimumAppVersion":"2026.12.42"}"#,
    )
    .unwrap();
    assert!(append(&storage, call()).is_err());
    assert!(storage.save_model(b"private-model").is_err());
    assert!(storage.save_settings(b"private-settings").is_err());
    assert!(!root.path().join(".situate/chat-model.json").exists());
    assert!(!root.path().join(".situate/ai-settings.json").exists());
    assert!(fs::read(root.path().join(HISTORY)).unwrap().is_empty());
    assert_eq!(
        storage
            .read_conversation_metadata("chat")
            .unwrap()
            .unwrap()
            .revision,
        0
    );
}

#[test]
fn interrupted_append_accepts_only_the_same_private_payload() {
    let (root, storage) = workspace();
    let profile = tempdir().unwrap();
    let _guard = ConversationDevice::prepare(root.path(), profile.path()).unwrap();
    let mut different = call();
    different.data["message"]["responseId"] = json!("other");
    FAULT.set(Some(Fault::WriteAfter(12)));
    assert!(append(&storage, call()).is_err());
    assert_eq!(append(&storage, different.clone()).unwrap_err(), CONFLICT);
    FAULT.set(Some(Fault::MetadataRename));
    assert!(append(&storage, call()).is_err());
    assert_eq!(append(&storage, different.clone()).unwrap_err(), CONFLICT);
    assert_eq!(append(&storage, call()).unwrap().revision, 1);
    assert_eq!(append(&storage, call()).unwrap().revision, 1);
    assert_eq!(append(&storage, different).unwrap_err(), CONFLICT);
    assert_eq!(
        fs::read_to_string(root.path().join(HISTORY))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_eq!(fs::read_dir(root.path().join(CHAT)).unwrap().count(), 2);
}

#[test]
fn upgrading_an_unregistered_copy_archives_private_entries_without_restoring_them() {
    let (source, original) = workspace();
    append(&original, call()).unwrap();
    let (copy, storage) = workspace();
    drop(storage);
    copy_chat(&source, &copy);
    let root = copy.path().canonicalize().unwrap();
    let marker = root.join(".situate");
    fs::write(
        marker.join("migrations.json"),
        include_bytes!("sync_portable_inventory/fixtures/migrations-2026.11.27.fixture"),
    )
    .unwrap();
    let profile = tempdir().unwrap();
    let data = profile.path().canonicalize().unwrap();
    let prepare = |interrupt: bool| {
        situate_migrations::prepare_with_history(
            &root,
            crate::plugins::sources::migrate_manifest_revision,
            |path| {
                crate::workspace_history::migrate_local(path, &data, &data, false)?;
                if interrupt {
                    return Err(std::io::Error::other("interrupted upgrade").into());
                }
                Ok(())
            },
        )
    };
    let before = fs::read(root.join(HISTORY)).unwrap();
    {
        let _device = ConversationDevice::prepare(&root, &data).unwrap();
        assert!(prepare(true).is_err());
        assert_eq!(fs::read(root.join(HISTORY)).unwrap(), before);
    }
    for _ in 0..2 {
        let _device = ConversationDevice::prepare(&root, &data).unwrap();
        let _lease = prepare(false).unwrap();
        let storage = open(&copy);
        let message = read(&storage);
        assert!(message.data["message"].get("responseId").is_none());
        assert_eq!(
            message.data["message"]["content"][1]["arguments"],
            json!({})
        );
        assert_eq!(
            message.data["message"]["content"][0]["text"],
            "Check garden"
        );
        let active = storage.runtime("chat").unwrap().unwrap();
        let archive = Runtime {
            dir: Arc::new(open_dir(&active.dir, "detached", false).unwrap().unwrap()),
            chat: "chat".into(),
        };
        let portable = fs::read(root.join(HISTORY)).unwrap();
        assert_eq!(archive.load(&portable).unwrap().unwrap(), before);
    }
    assert_eq!(read(&original), call());
}

#[test]
fn migration_preserves_opaque_legacy_payloads_and_partial_backups_on_retry() {
    let (root, storage) = workspace();
    let path = root.path().canonicalize().unwrap();
    let legacy = HistoryEntry::new(
        "migration-1",
        Some("call".into()),
        "legacy",
        json!({"scope":"runtime","field":"future","value":"private-opaque"}),
    );
    let pending = HistoryEntry::new(
        "migration-2",
        Some("migration-1".into()),
        "legacy",
        json!({"scope":"runtime","field":"pending","value":{
            "id":"input","kind":"steering","state":"recalled","text":"Keep this","timestamp":3,
            "opaque":"private-input"
        }}),
    );
    let entries = [call(), legacy, pending];
    storage
        .append_conversation_entries("chat", 0, &entries, Some("migration-2"))
        .unwrap();
    let original = fs::read(path.join(HISTORY)).unwrap();
    assert!(migrate_conversations(&path).is_err());
    assert_eq!(fs::read(path.join(HISTORY)).unwrap(), original);
    let profile = tempdir().unwrap();
    let _guard = ConversationDevice::prepare(&path, profile.path()).unwrap();
    let partial = path
        .join(CHAT)
        .join(format!("partial-{}.bin", uuid::Uuid::new_v4()));
    fs::write(&partial, b"private-backup").unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(path.join(HISTORY))
        .unwrap()
        .write_all(b"private-tail")
        .unwrap();
    migrate_conversations(&path).unwrap();
    let portable = fs::read_to_string(path.join(HISTORY)).unwrap();
    assert!(!portable.contains("private-"));
    assert!(portable.contains("Keep this"));
    assert!(!partial.exists());
    let directory = fs::read_dir(profile.path().join(DIRECTORY))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let backups: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| fs::read(entry.unwrap().path()).unwrap())
        .collect();
    assert!(backups.contains(&b"private-tail".to_vec()));
    assert!(backups.contains(&b"private-backup".to_vec()));
    migrate_conversations(&path).unwrap();
    fs::write(path.join(HISTORY), original).unwrap();
    migrate_conversations(&path).unwrap();
    assert_eq!(fs::read_to_string(path.join(HISTORY)).unwrap(), portable);
    assert_eq!(
        open(&root)
            .read_conversation_history("chat", None, 3)
            .unwrap()
            .entries,
        entries
    );
}

#[test]
fn corrupt_sidecar_cannot_replace_or_rewrite_history() {
    let (root, storage) = workspace();
    append(&storage, call()).unwrap();
    let path = root.path().canonicalize().unwrap();
    let original = fs::read(path.join(HISTORY)).unwrap();
    let profile = tempdir().unwrap();
    let _guard = ConversationDevice::prepare(&path, profile.path()).unwrap();
    migrate_conversations(&path).unwrap();
    let runtime = storage.runtime("chat").unwrap().unwrap();
    let name = runtime.name(&fs::read(path.join(HISTORY)).unwrap());
    runtime.dir.write(name, b"broken").unwrap();
    assert!(storage.read_conversation_entry("chat", "call").is_err());
    assert!(append(&storage, call()).is_err());
    fs::write(path.join(HISTORY), &original).unwrap();
    assert!(migrate_conversations(&path).is_err());
    assert_eq!(fs::read(path.join(HISTORY)).unwrap(), original);
}

#[test]
fn binds_a_new_marker_once_and_refuses_its_replacement() {
    let root = tempdir().unwrap();
    let profile = tempdir().unwrap();
    let guard = ConversationDevice::prepare(root.path(), profile.path()).unwrap();
    assert_eq!(
        ConversationDevice::prepare(root.path(), profile.path())
            .err()
            .as_deref(),
        Some("native.workspace.open.inUse")
    );
    let marker = root.path().join(".situate");
    fs::create_dir(&marker).unwrap();
    let storage = open(&root);
    storage
        .create_conversation_metadata(&ConversationMetadata::new("chat", "Garden"))
        .unwrap();
    append(&storage, call()).unwrap();
    drop(storage);
    fs::rename(&marker, root.path().join("old")).unwrap();
    fs::create_dir_all(root.path().join(CHAT)).unwrap();
    for name in ["history.jsonl", "metadata.json"] {
        fs::copy(
            root.path().join("old/conversations/chat").join(name),
            root.path().join(CHAT).join(name),
        )
        .unwrap();
    }
    assert!(open(&root).read_conversation_entry("chat", "call").is_err());
    drop(guard);
    let _new_guard = ConversationDevice::prepare(root.path(), profile.path()).unwrap();
    assert!(
        read(&open(&root)).data["message"]
            .get("responseId")
            .is_none()
    );
}
