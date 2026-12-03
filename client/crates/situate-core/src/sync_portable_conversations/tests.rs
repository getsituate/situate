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
fn deleting_the_last_conversation_keeps_its_retained_attachment_portable() {
    let source = Fixture::new();
    let storage = source.storage();
    storage.delete_conversation("retained").unwrap();
    assert!(storage.read_conversation("retained").unwrap().is_none());
    assert_eq!(storage.read_attachment(ID).unwrap().1, IMAGE);

    let parent = tempfile::tempdir().unwrap();
    let staged = reconstruct(&capture(&storage).unwrap(), parent.path()).unwrap();
    let reopened = Storage::open(staged.path(), "recipient").unwrap();
    assert!(reopened.read_conversation("retained").unwrap().is_none());
    assert_eq!(
        reopened.read_attachment(ID).unwrap(),
        storage.read_attachment(ID).unwrap()
    );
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
    let marker = staged_path.join(".situate");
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
    assert_eq!(fs::read_dir(&marker).unwrap().count(), 3);
    let reopened = Storage::open(&staged_path, "recipient").unwrap();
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
    let reopened = Storage::open(stage.path(), "recipient").unwrap();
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
    let chat = stage.path().join(".situate/conversations/one");
    assert_eq!(
        fs::read(chat.join("metadata.json")).unwrap(),
        OLD_METADATA.as_bytes()
    );
    assert_eq!(
        fs::read(chat.join("history.jsonl")).unwrap(),
        OLD_HISTORY.as_bytes()
    );
    assert!(!chat.join("archive.json").exists());
    let record = Storage::open(stage.path(), "recipient")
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
