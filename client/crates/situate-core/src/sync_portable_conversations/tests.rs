use super::*;
use crate::conversation_runtime::ContentReference;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

const ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";
const IMAGE: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x01L\x00;";
const METADATA: &str = include_str!("fixtures/metadata.json");
const HISTORY: &str = include_str!("fixtures/history.jsonl");

struct Fixture {
    root: tempfile::TempDir,
    marker: PathBuf,
    chat: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join(".situate");
        let chat = marker.join("conversations/retained");
        fs::create_dir_all(&chat).unwrap();
        fs::write(chat.join("metadata.json"), METADATA).unwrap();
        fs::write(chat.join("history.jsonl"), HISTORY).unwrap();
        fs::write(chat.join("archive.json"), "false").unwrap();
        fs::write(marker.join(format!("attachment-{ID}.bin")), IMAGE).unwrap();
        fs::write(marker.join(format!("attachment-{ID}.json")), format!(
            "{{\n  \"name\": \"pixel.gif\", \"size\": 34, \"mimeType\": \"image/gif\", \"id\": \"{ID}\"\n}}\n"
        )).unwrap();
        Self { root, marker, chat }
    }

    fn storage(&self) -> Storage {
        Storage::open(&self.root.path().canonicalize().unwrap(), "sender").unwrap()
    }
}

#[test]
fn deleting_the_last_conversation_keeps_its_unreferenced_attachment_local() {
    let source = Fixture::new();
    let storage = source.storage();
    storage.delete_conversation("retained").unwrap();
    assert!(storage.read_conversation("retained").unwrap().is_none());
    assert_eq!(storage.read_attachment(ID).unwrap().1, IMAGE);

    let parent = tempfile::tempdir().unwrap();
    let staged = reconstruct(&capture(&storage).unwrap(), parent.path()).unwrap();
    let reopened = open_records(&staged, "recipient").unwrap();
    assert!(reopened.read_conversation("retained").unwrap().is_none());
    assert!(reopened.read_attachment(ID).is_err());
    assert_eq!(storage.read_attachment(ID).unwrap().1, IMAGE);
}

#[test]
fn reconstruction_refuses_attachment_bytes_without_a_portable_reference() {
    let source = Fixture::new();
    let bytes = capture(&source.storage()).unwrap();
    let mut exported: Value = serde_json::from_slice(&bytes).unwrap();
    exported["records"]["conversations"] = json!([]);
    let parent = tempfile::tempdir().unwrap();
    assert!(reconstruct(&serde_json::to_vec(&exported).unwrap(), parent.path()).is_err());
    assert_eq!(parent.path().read_dir().unwrap().count(), 0);
}

#[test]
fn exact_stage_reopens_retained_inputs_archive_and_attachment() {
    let source = Fixture::new();
    let storage = source.storage();
    assert_eq!(
        storage
            .read_conversation("retained")
            .unwrap()
            .unwrap()
            .revision,
        17
    );
    storage.set_conversation_archived("retained", true).unwrap();
    for name in ["ai-settings.json", "ai-connection.json", "chat-model.json"] {
        fs::write(source.marker.join(name), "device-local sentinel").unwrap();
    }
    let bytes = capture(&storage).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("device-local sentinel"));
    let parent = tempfile::tempdir().unwrap();
    let staged = reconstruct(&bytes, parent.path()).unwrap();
    let staged_path = staged.path().to_owned();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&staged_path).unwrap().permissions().mode() & 0o077,
            0
        );
    }
    assert!(crate::workspaces::inspect(&staged_path).is_err());
    let marker = staged.path();
    let chat = marker.join("conversations/retained");
    assert_eq!(
        fs::read(chat.join("metadata.json")).unwrap(),
        METADATA.as_bytes()
    );
    assert_eq!(
        fs::read(chat.join("history.jsonl")).unwrap(),
        HISTORY.as_bytes()
    );
    assert_eq!(fs::read(chat.join("archive.json")).unwrap(), b"true");
    assert_eq!(
        fs::read(marker.join(format!("attachment-{ID}.json"))).unwrap(),
        fs::read(source.marker.join(format!("attachment-{ID}.json"))).unwrap()
    );
    assert_eq!(
        fs::read(marker.join(format!("attachment-{ID}.bin"))).unwrap(),
        IMAGE
    );
    assert_eq!(fs::read_dir(marker).unwrap().count(), 3);
    let reopened = open_records(&staged, "recipient").unwrap();
    assert_eq!(capture(&reopened).unwrap(), bytes);
    let record = reopened.read_conversation("retained").unwrap().unwrap();
    assert_eq!(record.revision, 17);
    assert_eq!(record.draft, "Draft after reopening");
    let pending = record.runtime.unwrap().pending;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].text, "Keep this image.");
    assert_eq!(pending[0].attachments[0].id, ID);
    assert!(
        matches!(&pending[0].references[..], [ContentReference::Live { workspace_id, path, .. }]
        if workspace_id == "recipient" && path == "notes.md")
    );
    assert_eq!(
        reopened
            .find_conversation_action("retained", "queued")
            .unwrap()
            .unwrap()
            .id,
        "queued-receipt"
    );
    assert!(
        reopened
            .read_conversation_entry("retained", "recall-receipt")
            .unwrap()
            .is_some()
    );
    assert!(reopened.list_conversations_for_navigation().unwrap()[0].archived);
    drop(reopened);
    drop(staged);
    assert!(!staged_path.exists());
    assert_eq!(
        fs::read(source.chat.join("history.jsonl")).unwrap(),
        HISTORY.as_bytes()
    );
}

#[test]
fn captures_owner_written_draft_attachment_and_unselected_branch() {
    use crate::conversation_history::{ConversationMetadata, HistoryEntry};

    let source = tempfile::tempdir().unwrap();
    let root = source.path().canonicalize().unwrap();
    fs::create_dir(root.join(".situate")).unwrap();
    let storage = Storage::open(&root, "sender").unwrap();
    let attachment = storage
        .put_attachment("text/plain", "note.txt", b"Keep me")
        .unwrap();
    let mut metadata = ConversationMetadata::new("chat", "Notes");
    metadata.legacy_draft =
        Some(json!({"text":"Draft","attachments":[attachment],"references":[]}));
    storage.create_conversation_metadata(&metadata).unwrap();
    let original = |id, parent| {
        HistoryEntry::new(
            id,
            parent,
            "message",
            json!({
                "message":{"role":"user","content":id,"timestamp":1}
            }),
        )
    };
    storage
        .append_conversation_entries(
            "chat",
            0,
            &[
                original("root", None),
                original("selected", Some("root".into())),
            ],
            Some("selected"),
        )
        .unwrap();
    storage
        .append_conversation_entries(
            "chat",
            1,
            &[original("other", Some("root".into()))],
            Some("selected"),
        )
        .unwrap();

    let parent = tempfile::tempdir().unwrap();
    let stage = reconstruct(&capture(&storage).unwrap(), parent.path()).unwrap();
    let reopened = open_records(&stage, "recipient").unwrap();
    let record = reopened.read_conversation("chat").unwrap().unwrap();
    assert_eq!(record.draft, "Draft");
    assert_eq!(
        record.runtime.unwrap().draft_attachments,
        vec![attachment.clone()]
    );
    assert_eq!(record.messages[1]["content"], "selected");
    assert_eq!(
        reopened
            .read_conversation_entry("chat", "other")
            .unwrap()
            .unwrap()
            .parent_id
            .as_deref(),
        Some("root")
    );
    assert_eq!(
        reopened.read_attachment(&attachment.id).unwrap(),
        (attachment, b"Keep me".to_vec())
    );
}

#[test]
fn reopens_migration_two_sample_without_rewriting_originals() {
    const OLD_METADATA: &str = include_str!(
        "../../../situate-migrations/tests/fixtures/m0002/after/conversations/one/metadata.json"
    );
    const OLD_HISTORY: &str = include_str!(
        "../../../situate-migrations/tests/fixtures/m0002/after/conversations/one/history.jsonl"
    );
    let source = tempfile::tempdir().unwrap();
    let chat = source.path().join(".situate/conversations/one");
    fs::create_dir_all(&chat).unwrap();
    fs::write(chat.join("metadata.json"), OLD_METADATA).unwrap();
    fs::write(chat.join("history.jsonl"), OLD_HISTORY).unwrap();
    let bytes =
        capture(&Storage::open(&source.path().canonicalize().unwrap(), "sender").unwrap()).unwrap();
    assert!(!source.path().join(".situate/conversations.lock").exists());
    let parent = tempfile::tempdir().unwrap();
    let stage = reconstruct(&bytes, parent.path()).unwrap();
    let chat = stage.path().join("conversations/one");
    assert_eq!(
        fs::read(chat.join("metadata.json")).unwrap(),
        OLD_METADATA.as_bytes()
    );
    assert_eq!(
        fs::read(chat.join("history.jsonl")).unwrap(),
        OLD_HISTORY.as_bytes()
    );
    assert!(!chat.join("archive.json").exists());
    let record = open_records(&stage, "recipient")
        .unwrap()
        .read_conversation("one")
        .unwrap()
        .unwrap();
    assert_eq!(record.messages[0]["content"], "Original request");
    assert_eq!(record.draft, "Retained draft");
}

#[test]
fn refuses_unclassified_fields_without_editing_them() {
    for history in [
        HISTORY.replace("\"usage\":null", "\"usage\":null,\"model\":\"sentinel\""),
        HISTORY.replace(
            "\"usage\":null",
            "\"usage\":null,\"continuation\":{\"format\":\"openai-responses\",\"data\":{}}",
        ),
        HISTORY.replace("\"usage\":null", "\"usage\":null,\"usage\":null"),
        HISTORY.replace("\"type\":\"inputStatus\"", "\"type\":\"future\""),
        HISTORY.replace(
            "\"type\":\"inputStatus\"",
            "\"future\":true,\"type\":\"inputStatus\"",
        ),
    ] {
        let fixture = Fixture::new();
        fs::write(fixture.chat.join("history.jsonl"), &history).unwrap();
        assert!(capture(&fixture.storage()).is_err());
        assert_eq!(
            fs::read_to_string(fixture.chat.join("history.jsonl")).unwrap(),
            history
        );
    }
    let fixture = Fixture::new();
    let metadata = METADATA.replace(
        "\"revision\": 17",
        "\"revision\": 17, \"futureMetadata\": {\"apiKey\": \"sentinel\"}",
    );
    fs::write(fixture.chat.join("metadata.json"), &metadata).unwrap();
    assert!(capture(&fixture.storage()).is_err());
    assert_eq!(
        fs::read_to_string(fixture.chat.join("metadata.json")).unwrap(),
        metadata
    );
}

const RUN_METADATA: &str = include_str!("fixtures/completed-run.metadata.json");
const RUN_HISTORY: &str = include_str!("fixtures/completed-run.history.jsonl");

fn completed_run() -> (tempfile::TempDir, PathBuf, Storage) {
    let source = tempfile::tempdir().unwrap();
    let root = source.path().canonicalize().unwrap();
    let chat = root.join(".situate/conversations/completed-run");
    fs::create_dir_all(&chat).unwrap();
    fs::write(chat.join("metadata.json"), RUN_METADATA).unwrap();
    fs::write(chat.join("history.jsonl"), RUN_HISTORY).unwrap();
    let storage = Storage::open(&root, "sender").unwrap();
    (source, chat, storage)
}

#[test]
fn published_run_shape_reopens_with_exact_history_and_local_reference_binding() {
    let (_source, chat, storage) = completed_run();
    let bytes = capture(&storage).unwrap();
    let parent = tempfile::tempdir().unwrap();
    let stage = reconstruct(&bytes, parent.path()).unwrap();
    let destination = stage.path().join("conversations/completed-run");
    for (name, original) in [
        ("metadata.json", RUN_METADATA),
        ("history.jsonl", RUN_HISTORY),
    ] {
        assert_eq!(fs::read_to_string(chat.join(name)).unwrap(), original);
        assert_eq!(
            fs::read_to_string(destination.join(name)).unwrap(),
            original
        );
    }
    let reopened = open_records(&stage, "recipient").unwrap();
    let record = reopened
        .read_conversation("completed-run")
        .unwrap()
        .unwrap();
    assert_eq!(
        record.messages[1]["content"][0]["text"],
        "The note lists two ideas."
    );
    let runtime = record.runtime.unwrap();
    assert!(runtime.pending.is_empty());
    assert_eq!(runtime.events.len(), 6);
    assert_eq!(runtime.events[5].kind, "execution_finished");
    assert_eq!(runtime.runs.len(), 1);
    assert_eq!(runtime.runs[0].state, "completed");
    assert_eq!(
        runtime.runs[0].usage.as_ref().unwrap()[0]["usage"]["totalTokens"],
        5
    );
    assert_eq!(
        reopened
            .find_conversation_action("completed-run", "run-1")
            .unwrap()
            .unwrap()
            .data["inputEntryId"],
        "input-run-1"
    );
    assert!(
        matches!(&runtime.runs[0].references[..], [ContentReference::Historical { workspace_id, path, revision }]
        if workspace_id == "recipient" && path == "notes.md" && revision == "1234567890123456789012345678901234567890")
    );
    assert_eq!(capture(&reopened).unwrap(), bytes);
}

#[test]
fn captures_run_snapshots_from_the_history_writer() {
    use crate::conversation_history::{ConversationMetadata, HistoryEntry};

    let source = tempfile::tempdir().unwrap();
    let root = source.path().canonicalize().unwrap();
    fs::create_dir(root.join(".situate")).unwrap();
    let storage = Storage::open(&root, "sender").unwrap();
    storage
        .create_conversation_metadata(&ConversationMetadata::new("chat", "Notes"))
        .unwrap();
    let references = json!([{"kind":"live","workspaceId":"sender","path":"note.md",
        "anchorRevision":"1234567890123456789012345678901234567890"}]);
    let entries = [
        HistoryEntry::new(
            "start",
            None,
            "run",
            json!({
                "id":"run", "state":"running", "startedAt":1, "references":references
            }),
        ),
        HistoryEntry::new(
            "finish",
            Some("start".into()),
            "run",
            json!({
                "id":"run", "state":"interrupted", "startedAt":1, "endedAt":2, "references":references
            }),
        ),
    ];
    storage
        .append_conversation_entries("chat", 0, &entries, Some("finish"))
        .unwrap();
    let alternate = HistoryEntry::new(
        "alternate",
        Some("start".into()),
        "event",
        json!({"id":"work", "runId":"run", "sequence":1, "type":"work_block_end",
            "data":{"messageCount":0, "durationMs":1, "outcome":"complete"}}),
    );
    let metadata = storage
        .append_conversation_entries("chat", 1, &[alternate], Some("finish"))
        .unwrap();
    assert_eq!(metadata.event_count, 0);
    let parent = tempfile::tempdir().unwrap();
    let stage = reconstruct(&capture(&storage).unwrap(), parent.path()).unwrap();
    let relative = "conversations/chat/history.jsonl";
    assert_eq!(
        fs::read(root.join(".situate").join(relative)).unwrap(),
        fs::read(stage.path().join(relative)).unwrap()
    );
    let reopened = open_records(&stage, "recipient").unwrap();
    let runs = reopened
        .read_conversation("chat")
        .unwrap()
        .unwrap()
        .runtime
        .unwrap()
        .runs;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].state, "interrupted");
    assert_eq!(runs[0].references[0].workspace_id(), "recipient");
}

#[test]
fn refuses_incomplete_or_unclassified_run_data_at_both_boundaries() {
    let (_source, chat, storage) = completed_run();
    let good: Value = serde_json::from_slice(&capture(&storage).unwrap()).unwrap();
    let parent = tempfile::tempdir().unwrap();
    for (original, replacement) in [
        (
            "\"kind\":\"main\",\"usage\":{",
            "\"kind\":\"main\",\"provider\":\"sentinel\",\"usage\":{",
        ),
        (
            "\"state\":\"completed\",\"startedAt\"",
            "\"state\":\"completed\",\"model\":\"sentinel\",\"startedAt\"",
        ),
        (
            "\"error\":null",
            "\"error\":\"endpoint or credential diagnostic\"",
        ),
        (
            r#""type":"model_intent","data":{"requestId":"entry-a-1-7","kind":"main"}"#,
            r#""type":"tool_intent","data":{"toolCallId":"call","name":"read","args":{"path":"notes.md"},"messageIndex":0,"definition":null,"provenance":null}"#,
        ),
        (
            "\"role\":\"assistant\",\"content\"",
            "\"role\":\"assistant\",\"responseId\":\"provider-response-id\",\"content\"",
        ),
        (
            "\"inputEntryId\":\"input-run-1\"",
            "\"inputEntryId\":\"entry-a-1-9\"",
        ),
        (
            "\"type\":\"input_accepted\",\"data\":{\"inputId\":\"run-1\"",
            "\"type\":\"input_accepted\",\"data\":{\"inputId\":\"missing\"",
        ),
        (
            "\"kind\":\"historical\",\"path\"",
            "\"kind\":\"historical\",\"workspaceId\":\"sender\",\"path\"",
        ),
        (
            "\"requestId\":\"entry-a-1-7\"",
            "\"requestId\":\"provider-response-id\"",
        ),
    ] {
        let history = RUN_HISTORY.replace(original, replacement);
        assert!(RUN_HISTORY.contains(original), "{original}");
        fs::write(chat.join("history.jsonl"), &history).unwrap();
        assert!(capture(&storage).is_err(), "{replacement}");
        assert_eq!(
            fs::read_to_string(chat.join("history.jsonl")).unwrap(),
            history
        );
        let mut bad = good.clone();
        bad["records"]["conversations"][0]["history"] = json!(history);
        assert!(
            reconstruct(&serde_json::to_vec(&bad).unwrap(), parent.path()).is_err(),
            "{replacement}"
        );
    }
    fs::write(chat.join("history.jsonl"), RUN_HISTORY).unwrap();
    let metadata = RUN_METADATA.replace("\"eventCount\":6", "\"eventCount\":5");
    fs::write(chat.join("metadata.json"), &metadata).unwrap();
    assert!(capture(&storage).is_err());
    let mut bad = good;
    bad["records"]["conversations"][0]["metadata"] = json!(metadata);
    assert!(reconstruct(&serde_json::to_vec(&bad).unwrap(), parent.path()).is_err());
    assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 0);
}

#[test]
fn refuses_incomplete_source_records() {
    for file in ["history.jsonl", "metadata.json"] {
        let fixture = Fixture::new();
        fs::remove_file(fixture.chat.join(file)).unwrap();
        assert!(capture(&fixture.storage()).is_err());
    }
    for file in [
        "conversations/retained/partial-save.bin",
        "native-conversation-old.json",
        "attachment-broken.tmp",
    ] {
        let fixture = Fixture::new();
        fs::write(fixture.marker.join(file), "retained bytes").unwrap();
        assert!(capture(&fixture.storage()).is_err());
    }
    let fixture = Fixture::new();
    fs::remove_file(fixture.marker.join(format!("attachment-{ID}.bin"))).unwrap();
    assert!(capture(&fixture.storage()).is_err());

    let fixture = Fixture::new();
    let mut metadata: Value = serde_json::from_str(METADATA).unwrap();
    metadata["title"] = json!(" ".repeat(64 * 1024));
    fs::write(fixture.chat.join("metadata.json"), metadata.to_string()).unwrap();
    assert!(capture(&fixture.storage()).is_err());
}

#[test]
fn refuses_partial_or_inconsistent_bundles_without_leaving_a_stage() {
    let source = Fixture::new();
    let good: Value = serde_json::from_slice(&capture(&source.storage()).unwrap()).unwrap();
    let parent = tempfile::tempdir().unwrap();
    for (field, replacement) in [
        ("history", json!(HISTORY.trim_end_matches('\n'))),
        (
            "history",
            json!(HISTORY.replace("\"parentId\":\"reply\"", "\"parentId\":\"forward\"")),
        ),
        (
            "metadata",
            json!(METADATA.replace("\"messageCount\": 3", "\"messageCount\": 2")),
        ),
        ("id", json!("../outside")),
    ] {
        let mut bad = good.clone();
        bad["records"]["conversations"][0][field] = replacement;
        assert!(
            reconstruct(&serde_json::to_vec(&bad).unwrap(), parent.path()).is_err(),
            "{field}"
        );
    }
    let mut bad = good.clone();
    bad["records"]["conversations"][0]
        .as_object_mut()
        .unwrap()
        .remove("archive");
    assert!(reconstruct(&serde_json::to_vec(&bad).unwrap(), parent.path()).is_err());
    for replacement in [
        json!([]),
        json!([
            good["records"]["attachments"][0].clone(),
            good["records"]["attachments"][0].clone()
        ]),
    ] {
        let mut bad = good.clone();
        bad["records"]["attachments"] = replacement;
        assert!(reconstruct(&serde_json::to_vec(&bad).unwrap(), parent.path()).is_err());
    }
    let mut bad = good.clone();
    bad["records"]["attachments"][0]["bytes"][0] = json!(0);
    assert!(reconstruct(&serde_json::to_vec(&bad).unwrap(), parent.path()).is_err());
    assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 0);
    assert!(reconstruct(&serde_json::to_vec(&good).unwrap(), &source.chat).is_err());
}

#[cfg(unix)]
#[test]
fn capture_does_not_follow_links_to_conversation_records() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    let elsewhere = tempfile::tempdir().unwrap();
    let original = elsewhere.path().join("outside.json");
    fs::write(&original, METADATA).unwrap();
    let local = fixture.chat.join("metadata.json");
    fs::remove_file(&local).unwrap();
    symlink(original, local).unwrap();
    assert!(capture(&fixture.storage()).is_err());
}
