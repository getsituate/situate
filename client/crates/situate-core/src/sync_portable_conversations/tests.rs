use super::*;
use crate::conversation_runtime::ContentReference;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

#[path = "git_tests.rs"]
mod git_tests;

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

fn add_transcript(storage: &Storage, completed: bool) -> String {
    use crate::conversation_history::HistoryEntry;

    let chat = storage
        .create_conversation("new-garden", "Garden notes")
        .unwrap();
    let attachment = storage
        .put_attachment("image/gif", "beds.gif", IMAGE)
        .unwrap();
    let user = HistoryEntry::new(
        "user-1",
        None,
        "message",
        json!({"message": {
            "role": "user", "timestamp": 1, "content": [{"type": "image", "mimeType": "image/gif",
            "data": format!("attachment:{}", attachment.id)}]
        }}),
    );
    let reply = HistoryEntry::new(
        "assistant-1",
        Some("user-1".into()),
        "message",
        json!({"message": {
            "role": "assistant", "timestamp": 2, "usage": null, "stopReason": "stop",
            "content": [{"type": "text", "text": "Check the soil."}]
        }}),
    );
    let entries = [user, reply];
    let (entries, tip) = if completed {
        (&entries[..], "assistant-1")
    } else {
        (&entries[..1], "user-1")
    };
    storage
        .append_conversation_entries("new-garden", chat.revision, entries, Some(tip))
        .unwrap();
    attachment.id
}

const STREAM_LIMIT: u64 = 64 << 10;

fn snapshot(storage: &Storage) -> (Vec<u8>, [u8; 32]) {
    let mut bytes = vec![];
    capture_stream(storage, &mut bytes, STREAM_LIMIT).unwrap();
    let digest = ring::digest::digest(&ring::digest::SHA256, &bytes)
        .as_ref()
        .try_into()
        .unwrap();
    (bytes, digest)
}

#[test]
fn completed_addition_reuses_only_exact_unreferenced_attachment_bytes() {
    let source = Fixture::new();
    let destination = Fixture::new();
    let storage = destination.storage();
    let (before, before_digest) = snapshot(&storage);
    let attachment = add_transcript(&source.storage(), true);
    let (incoming, expected) = snapshot(&source.storage());
    let stage = tempfile::tempdir().unwrap();
    let base = reconstruct_stream(before.as_slice(), stage.path(), STREAM_LIMIT).unwrap();
    let staged = reconstruct_stream(incoming.as_slice(), stage.path(), STREAM_LIMIT).unwrap();
    let binary = destination
        .marker
        .join(format!("attachment-{attachment}.bin"));
    fs::write(&binary, b"Retained local bytes").unwrap();
    let plan = staged
        .plan_addition(&base, before_digest, expected, STREAM_LIMIT)
        .unwrap()
        .unwrap();
    assert_eq!(
        plan.install(&storage).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&binary).unwrap(), b"Retained local bytes");
    assert_eq!(snapshot(&storage).0, before);

    fs::write(&binary, IMAGE).unwrap();
    staged
        .plan_addition(&base, before_digest, expected, STREAM_LIMIT)
        .unwrap()
        .unwrap()
        .install(&storage)
        .unwrap();
    assert_eq!(snapshot(&storage).0, incoming);
    assert_eq!(
        fs::read(destination.chat.join("history.jsonl")).unwrap(),
        HISTORY.as_bytes()
    );
    assert_eq!(storage.read_attachment(&attachment).unwrap().1, IMAGE);
    confirm_conversation_addition(&destination.storage(), expected, STREAM_LIMIT).unwrap();
}

#[test]
fn process_exit_keeps_the_old_snapshot_or_the_complete_transcript() {
    use std::process::{self, Command};

    const CHILD: &str = "SITUATE_PORTABLE_CHAT_TEST_CHILD";
    const DESTINATION: &str = "SITUATE_PORTABLE_CHAT_TEST_DESTINATION";
    const ATTACHMENTS_ONLY: i32 = 81;
    const TRANSCRIPT_INSTALLED: i32 = 82;
    let digest = |bytes: &[u8]| -> [u8; 32] {
        ring::digest::digest(&ring::digest::SHA256, bytes)
            .as_ref()
            .try_into()
            .unwrap()
    };
    if let Some(input) = std::env::var_os(CHILD) {
        let input = PathBuf::from(input);
        let target = PathBuf::from(std::env::var_os(DESTINATION).unwrap());
        let storage = Storage::open(&target, "sender").unwrap();
        let before = fs::read(input.join("before")).unwrap();
        let after = fs::read(input.join("after")).unwrap();
        let base = reconstruct_stream(before.as_slice(), &input, STREAM_LIMIT).unwrap();
        let incoming = reconstruct_stream(after.as_slice(), &input, STREAM_LIMIT).unwrap();
        let plan = incoming
            .plan_addition(&base, digest(&before), digest(&after), STREAM_LIMIT)
            .unwrap()
            .unwrap();
        plan.install_after_attachments(&storage, || {
            if !input.join("finish").exists() {
                process::exit(ATTACHMENTS_ONLY);
            }
            Ok(())
        })
        .unwrap();
        process::exit(TRANSCRIPT_INSTALLED);
    }

    let source = Fixture::new();
    let target = Fixture::new();
    let before = snapshot(&target.storage()).0;
    let attachment = add_transcript(&source.storage(), true);
    let (after, after_digest) = snapshot(&source.storage());
    let scratch = tempfile::tempdir().unwrap();
    let input = scratch.path();
    fs::write(input.join("before"), &before).unwrap();
    fs::write(input.join("after"), &after).unwrap();
    let run_child = || {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "sync_portable_conversations::tests::process_exit_keeps_the_old_snapshot_or_the_complete_transcript"])
            .env(CHILD, input)
            .env(DESTINATION, target.root.path().canonicalize().unwrap())
            .output().unwrap()
    };
    assert_eq!(run_child().status.code(), Some(ATTACHMENTS_ONLY));
    assert_eq!(snapshot(&target.storage()).0, before);
    assert_eq!(
        target.storage().read_attachment(&attachment).unwrap().1,
        IMAGE
    );
    assert!(confirm_conversation_addition(&target.storage(), after_digest, STREAM_LIMIT).is_err());

    fs::write(input.join("finish"), []).unwrap();
    assert_eq!(run_child().status.code(), Some(TRANSCRIPT_INSTALLED));
    let reopened = target.storage();
    confirm_conversation_addition(&reopened, after_digest, STREAM_LIMIT).unwrap();
    assert_eq!(snapshot(&reopened).0, after);
    assert_eq!(reopened.read_attachment(&attachment).unwrap().1, IMAGE);
}

#[test]
fn live_addition_accepts_a_saved_partial_turn_but_requires_an_unchanged_destination() {
    let destination = Fixture::new();
    let storage = destination.storage();
    let (before, before_digest) = snapshot(&storage);
    let stage = tempfile::tempdir().unwrap();
    let base = reconstruct_stream(before.as_slice(), stage.path(), STREAM_LIMIT).unwrap();
    let source = Fixture::new();
    add_transcript(&source.storage(), false);
    let (incoming, expected) = snapshot(&source.storage());
    let staged = reconstruct_stream(incoming.as_slice(), stage.path(), STREAM_LIMIT).unwrap();
    staged
        .plan_addition(&base, before_digest, expected, STREAM_LIMIT)
        .unwrap()
        .expect("a saved partial turn is readable on another device")
        .install(&storage)
        .unwrap();
    assert_eq!(snapshot(&storage).0, incoming);

    let other = Fixture::new();
    let changed = other.storage();
    changed
        .create_conversation("different-chat", "Local conversation")
        .unwrap();
    let staged = reconstruct_stream(incoming.as_slice(), stage.path(), STREAM_LIMIT).unwrap();
    let plan = staged
        .plan_addition(&base, before_digest, expected, STREAM_LIMIT)
        .unwrap()
        .unwrap();
    assert_eq!(
        plan.install(&changed).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(!other.marker.join("conversations/new-garden").exists());
}

#[test]
fn a_stream_addition_must_preserve_existing_conversations() {
    let source = Fixture::new();
    let storage = source.storage();
    let (before, before_digest) = snapshot(&storage);
    add_transcript(&storage, true);
    let mut existing = storage
        .read_conversation_metadata("retained")
        .unwrap()
        .unwrap();
    existing.title = "Renamed on the source".into();
    storage
        .update_conversation_metadata(&existing, existing.revision)
        .unwrap();
    let (incoming, expected) = snapshot(&storage);
    let stage = tempfile::tempdir().unwrap();
    let base = reconstruct_stream(before.as_slice(), stage.path(), STREAM_LIMIT).unwrap();
    let staged = reconstruct_stream(incoming.as_slice(), stage.path(), STREAM_LIMIT).unwrap();
    assert!(
        staged
            .plan_addition(&base, before_digest, expected, STREAM_LIMIT)
            .unwrap()
            .is_none()
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn installs_a_completed_continuation_without_removing_local_provider_details() {
    use crate::conversation_history::HistoryEntry;
    let receiver = Fixture::new();
    let source = Fixture::new();
    let original = concat!(
        r#"{"version":1,"id":"question","parentId":null,"type":"message","data":{"message":{"role":"user","content":"Check the garden","timestamp":1}}}"#,
        "\n",
        r#"{"version":1,"id":"answer","parentId":"question","type":"message","data":{"message":{"role":"assistant","content":[],"timestamp":2,"stopReason":"stop","usage":null,"responseId":"SOURCE_DETAILS"}}}"#,
        "\n",
    );
    let local = original.replace("SOURCE_DETAILS", "LOCAL_DETAILS");
    let metadata = br#"{"version":3,"id":"retained","title":"Garden","revision":4,"selectedEntryId":"answer","messageCount":2,"eventCount":0}"#;
    for (workspace, history) in [(&receiver, local.as_str()), (&source, original)] {
        fs::write(workspace.chat.join("metadata.json"), metadata).unwrap();
        fs::write(workspace.chat.join("history.jsonl"), history).unwrap();
    }
    let profile = tempfile::tempdir().unwrap();
    let mut devices = Vec::new();
    for workspace in [&receiver, &source] {
        devices.push(
            crate::ai_storage::ConversationDevice::prepare(workspace.root.path(), profile.path())
                .unwrap(),
        );
        crate::ai_storage::migrate_conversations(workspace.root.path()).unwrap();
    }
    let (base, before) = snapshot(&receiver.storage());
    assert_eq!(snapshot(&source.storage()).0, base);
    let response = HistoryEntry::new(
        "lighting",
        Some("answer".into()),
        "message",
        json!({"message":{"role":"assistant","content":[{"type":"text","text":"Move the seedlings into the sun."}],"timestamp":3,"stopReason":"stop","usage":null}}),
    );
    source
        .storage()
        .append_conversation_entries("retained", 4, &[response], Some("lighting"))
        .unwrap();
    let (next, after) = snapshot(&source.storage());
    let scratch = tempfile::tempdir().unwrap();
    let left = reconstruct_stream(base.as_slice(), scratch.path(), STREAM_LIMIT).unwrap();
    let right = reconstruct_stream(next.as_slice(), scratch.path(), STREAM_LIMIT).unwrap();

    let continuation::ConversationChange::Continuation(pending) = right
        .plan_live_change(&left, before, after, STREAM_LIMIT)
        .unwrap()
        .unwrap()
    else {
        panic!("Expected an append");
    };
    let archive = receiver.chat.join("archive.json");
    let error = pending
        .install_checked(&receiver.storage(), |storage, limit| {
            let digest = stream::digest(storage, limit)?;
            fs::write(&archive, "true")?;
            Ok(digest)
        })
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(fs::read(&archive).unwrap(), b"true");
    fs::write(archive, "false").unwrap();
    assert_eq!(snapshot(&receiver.storage()).0, base);

    let local_file = receiver.chat.join("keep-me");
    fs::write(&local_file, b"unclassified local data").unwrap();
    let error = right
        .plan_live_change(&left, before, after, STREAM_LIMIT)
        .unwrap()
        .unwrap()
        .install(&receiver.storage())
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(fs::read(&local_file).unwrap(), b"unclassified local data");
    assert_eq!(snapshot(&receiver.storage()).0, base);
    fs::remove_file(local_file).unwrap();
    let artifact = receiver.chat.join(".history.jsonl.swp");
    fs::write(&artifact, b"local only").unwrap();
    let mut editor = fs::OpenOptions::new().append(true).open(&artifact).unwrap();
    #[cfg(windows)]
    let right = {
        let error = right
            .plan_live_change(&left, before, after, STREAM_LIMIT)
            .unwrap()
            .unwrap()
            .install(&receiver.storage())
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(snapshot(&receiver.storage()).0, base);
        std::io::Write::write_all(&mut editor, b" later").unwrap();
        drop(editor);
        drop(right);
        reconstruct_stream(next.as_slice(), scratch.path(), STREAM_LIMIT).unwrap()
    };

    right
        .plan_live_change(&left, before, after, STREAM_LIMIT)
        .unwrap()
        .unwrap()
        .install(&receiver.storage())
        .unwrap();
    let reopened = receiver.storage();
    confirm_conversation_addition(&reopened, after, STREAM_LIMIT).unwrap();
    assert_eq!(snapshot(&reopened).0, next);
    #[cfg(target_os = "macos")]
    std::io::Write::write_all(&mut editor, b" later").unwrap();
    assert_eq!(fs::read(artifact).unwrap(), b"local only later");
    let installed = fs::read_to_string(receiver.chat.join("history.jsonl")).unwrap();
    assert!(!installed.contains("LOCAL_DETAILS"));
    let answer = reopened
        .read_conversation_entry("retained", "answer")
        .unwrap()
        .unwrap();
    assert_eq!(answer.data["message"]["responseId"], "LOCAL_DETAILS");
    assert!(!installed.contains("SOURCE_DETAILS"));
    let record = reopened.read_conversation("retained").unwrap().unwrap();
    assert_eq!(
        record.messages[2]["content"][0]["text"],
        "Move the seedlings into the sun."
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn forks_divergent_turns_without_retargeting_local_conversations() {
    use crate::conversation_history::HistoryEntry;

    let publisher = Fixture::new();
    let receiver = Fixture::new();
    let p = publisher.storage();
    let r = receiver.storage();
    let parent = tempfile::tempdir().unwrap();
    let create = |storage: &Storage| {
        let chat = storage.create_conversation("trip", "Trip plans").unwrap();
        let start = HistoryEntry::new(
            "start",
            None,
            "message",
            json!({
                "message": {"role":"user", "timestamp":1, "content":"Plan a trip"}
            }),
        );
        storage
            .append_conversation_entries("trip", chat.revision, &[start], Some("start"))
            .unwrap();
    };
    create(&p);
    create(&r);
    let append = |storage: &Storage, chat: &str, parent: &str, id: &str, text: &str| {
        let metadata = storage.read_conversation_metadata(chat).unwrap().unwrap();
        let entry = HistoryEntry::new(
            id,
            Some(parent.into()),
            "message",
            json!({
                "message": {"role":"user", "timestamp":2, "content":text}
            }),
        );
        storage
            .append_conversation_entries(chat, metadata.revision, &[entry], Some(id))
            .unwrap();
    };
    append(&p, "trip", "start", "trains", "Compare trains");
    append(&r, "trip", "start", "hotels", "Compare hotels");
    let file = receiver.marker.join("conversations/trip/history.jsonl");
    let original_history = fs::read(&file).unwrap();
    let (a, a_digest) = snapshot(&p);
    let (b, b_digest) = snapshot(&r);
    let stage = |bytes: &[u8]| reconstruct_stream(bytes, parent.path(), STREAM_LIMIT).unwrap();
    let plan = || {
        stage(&a)
            .plan_fork(stage(&b), b_digest, a_digest, STREAM_LIMIT)
            .unwrap()
            .unwrap()
    };
    let fork = plan();
    let expected = fork.digest();
    let interruption = fork.install_after_prepare(&r, || Err(io::ErrorKind::Interrupted.into()));
    assert_eq!(interruption.unwrap_err().kind(), io::ErrorKind::Interrupted);
    assert_eq!(snapshot(&receiver.storage()).0, b);
    assert!(confirm_conversation_addition(&r, expected, STREAM_LIMIT).is_err());
    plan().install(&r).unwrap();
    assert_eq!(fs::read(&file).unwrap(), original_history);
    let (combined, combined_digest) = snapshot(&r);
    let combined = git_tests::roundtrip(&combined);
    assert_eq!(expected, combined_digest);
    confirm_conversation_addition(&r, expected, STREAM_LIMIT).unwrap();
    stage(&combined)
        .plan_addition(&stage(&a), a_digest, combined_digest, STREAM_LIMIT)
        .unwrap()
        .unwrap()
        .install(&p)
        .unwrap();
    assert_eq!(snapshot(&p).0, combined);

    let alternate = p
        .list_conversations_for_navigation()
        .unwrap()
        .into_iter()
        .find(|row| row.id != "retained" && row.id != "trip")
        .unwrap()
        .id;
    let read = |s: &Storage, id: &str| s.read_conversation(id).unwrap().unwrap().messages;
    for (storage, trains, hotels) in [
        (&p, "trip", alternate.as_str()),
        (&r, alternate.as_str(), "trip"),
    ] {
        for (id, text) in [(trains, "Compare trains"), (hotels, "Compare hotels")] {
            let messages = read(storage, id);
            assert_eq!(messages.as_array().unwrap().len(), 2);
            assert_eq!(messages[0]["content"], "Plan a trip");
            assert_eq!(messages[1]["content"], text);
        }
        assert_eq!(
            storage.list_conversations_for_navigation().unwrap().len(),
            3
        );
    }

    append(&r, "trip", "hotels", "book", "Book near the station");
    let (continued, continued_digest) = snapshot(&r);
    stage(&continued)
        .plan_live_change(
            &stage(&combined),
            combined_digest,
            continued_digest,
            STREAM_LIMIT,
        )
        .unwrap()
        .unwrap()
        .install(&p)
        .unwrap();
    assert_eq!(read(&p, &alternate)[2]["content"], "Book near the station");
    assert_eq!(snapshot(&p).0, continued);

    append(&p, &alternate, "book", "budget", "Check the price");
    let (continued_again, final_digest) = snapshot(&p);
    stage(&continued_again)
        .plan_live_change(
            &stage(&continued),
            continued_digest,
            final_digest,
            STREAM_LIMIT,
        )
        .unwrap()
        .unwrap()
        .install(&r)
        .unwrap();
    assert_eq!(read(&r, "trip")[3]["content"], "Check the price");
    assert_eq!(snapshot(&r).0, continued_again);

    let restored = stage(&continued_again);
    let third = open_records(&restored, "third").unwrap();
    assert_eq!(read(&third, "trip")[1]["content"], "Compare trains");
    assert_eq!(read(&third, &alternate)[3]["content"], "Check the price");
    r.delete_conversation(&alternate).unwrap();
    let (remaining, _) = snapshot(&r);
    let remaining_stage = stage(&remaining);
    let remaining = open_records(&remaining_stage, "third").unwrap();
    assert!(remaining.read_conversation("trip").unwrap().is_none());
    assert_eq!(
        read(&remaining, &alternate)[3]["content"],
        "Check the price"
    );
}

#[test]
fn receives_tool_history_with_links_and_visible_results_but_no_provider_or_tool_payloads() {
    let source = Fixture::new();
    let secret = "keep-local-synthetic-value";
    let append = |id, parent, kind, data| {
        serde_json::to_string(
            &json!({"version":1,"id":id,"parentId":parent,"type":kind,"data":data}),
        )
        .unwrap()
    };
    let event = |id, sequence, kind, data| json!({"id": id,"runId":"run","sequence":sequence,"type":kind,"data":data});
    let history = [
        append("first", None, "message", json!({"message":{"role":"user","timestamp":1,"content":"Describe the garden"}})),
        append("tool-call", Some("first"), "message", json!({"message":{"role":"assistant","timestamp":2,"stopReason":"toolUse","usage":null,"responseId":secret,"content":[{"type":"toolCall","id":"garden-call","name":"list_garden","arguments":{"token":secret},"continuation":{"format":"openai-responses","data":{"opaque":secret}}}]}})),
        append("result", Some("tool-call"), "message", json!({"message":{"role":"toolResult","toolCallId":"garden-call","toolName":"list_garden","timestamp":3,"isError":false,"content":[{"type":"text","text":"There are two seedlings."}],"details":{"token":secret},"structuredContent":{"connection":secret}}})),
        append("intent", Some("result"), "event", event("intent", 1, "tool_intent", json!({"toolCallId":"garden-call","name":"list_garden","messageIndex":1,"args":{"token":secret},"definition":{"endpoint":secret}}))),
        append("completed", Some("intent"), "event", event("done", 2, "tool_execution_end", json!({"toolCallId":"garden-call","resultEntryId":"result","isError":false,"durationMs":2,"outcome":"observed"}))),
    ].join("\n") + "\n";
    let mut metadata: Value = serde_json::from_str(METADATA).unwrap();
    metadata["selectedEntryId"] = json!("completed");
    metadata["eventCount"] = json!(2);
    fs::write(
        source.chat.join("metadata.json"),
        serde_json::to_vec(&metadata).unwrap(),
    )
    .unwrap();
    fs::write(source.chat.join("history.jsonl"), &history).unwrap();
    assert!(capture(&source.storage()).is_err());
    assert!(capture_stream(&source.storage(), io::sink(), STREAM_LIMIT).is_err());
    let profile = tempfile::tempdir().unwrap();
    let _device =
        crate::ai_storage::ConversationDevice::prepare(source.root.path(), profile.path()).unwrap();
    crate::ai_storage::migrate_conversations(source.root.path()).unwrap();
    let parent = tempfile::tempdir().unwrap();
    let mut wire = vec![];
    capture_stream(&source.storage(), &mut wire, 64 << 10).unwrap();
    assert!(
        !wire
            .windows(secret.len())
            .any(|bytes| bytes == secret.as_bytes())
    );
    let wire = git_tests::roundtrip(&wire);
    let staged = reconstruct_stream(wire.as_slice(), parent.path(), STREAM_LIMIT).unwrap();
    let target = tempfile::tempdir().unwrap();
    fs::create_dir(target.path().join(".situate")).unwrap();
    let storage = Storage::open(&target.path().canonicalize().unwrap(), "recipient").unwrap();
    let (before, before_digest) = snapshot(&storage);
    let base = reconstruct_stream(before.as_slice(), parent.path(), STREAM_LIMIT).unwrap();
    let incoming_digest = ring::digest::digest(&ring::digest::SHA256, &wire)
        .as_ref()
        .try_into()
        .unwrap();
    staged
        .plan_addition(&base, before_digest, incoming_digest, STREAM_LIMIT)
        .unwrap()
        .expect("historical tool results do not require the tool on the receiver")
        .install(&storage)
        .unwrap();
    let context = storage
        .read_conversation_context("retained")
        .unwrap()
        .unwrap();
    let restored = storage.project_conversation_context(&context).unwrap();
    assert_eq!(restored.messages[1]["content"][0]["arguments"], json!({}));
    assert_eq!(
        restored.messages[2]["content"][0]["text"],
        "There are two seedlings."
    );
    let runtime = restored.runtime.unwrap();
    let receipt = runtime
        .events
        .iter()
        .find(|event| event.kind == "tool_execution_end")
        .unwrap();
    assert_eq!(
        receipt.data["result"]["content"][0]["text"],
        "There are two seedlings."
    );
    assert!(runtime.pending.is_empty());
    let mut second = vec![];
    capture_stream(&storage, &mut second, 64 << 10).unwrap();
    assert_eq!(second, wire);
    let stored = fs::read(source.chat.join("history.jsonl")).unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains(secret));
    assert!(wire.windows(stored.len()).any(|bytes| bytes == stored));

    let mut forged = b"SITUCNV2\x01C\x00".to_vec();
    for value in [
        b"retained".as_slice(),
        &fs::read(source.chat.join("metadata.json")).unwrap(),
        history.as_bytes(),
    ] {
        forged.extend_from_slice(&(value.len() as u32).to_be_bytes());
        forged.extend_from_slice(value);
    }
    forged.push(b'E');
    git_tests::reject_stream(&forged);
    assert!(reconstruct_stream(forged.as_slice(), parent.path(), 64 << 10).is_err());
    assert_eq!(parent.path().read_dir().unwrap().count(), 2);
}

#[test]
fn stream_and_git_keep_distinct_images_beyond_the_inline_bundle_limit() {
    let source = Fixture::new();
    let storage = source.storage();
    let mut ids = Vec::new();
    for index in 0..65 {
        let id = format!("sample-{index}");
        let mut bytes = IMAGE.to_vec();
        bytes[16] = index;
        let reference = storage
            .put_attachment("image/gif", "sample.gif", &bytes)
            .unwrap();
        let chat = source.marker.join("conversations").join(&id);
        fs::create_dir(&chat).unwrap();
        let line = json!({
            "version":1,"id":"m0","parentId":null,"type":"message",
            "data":{"message":{"role":"user","timestamp":1,"content":[
                {"type":"image","data":format!("attachment:{}",reference.id),"mimeType":"image/gif"}
            ]}}
        });
        fs::write(chat.join("history.jsonl"), format!("{line}\n")).unwrap();
        fs::write(
            chat.join("metadata.json"),
            json!({
                "version":3,"id":id,"title":"Image","revision":2,
                "selectedEntryId":"m0","messageCount":1,"eventCount":0
            })
            .to_string(),
        )
        .unwrap();
        ids.push((reference.id, bytes));
    }
    assert!(capture(&storage).is_err());
    let mut bytes = Vec::new();
    capture_stream(&storage, &mut bytes, 1 << 20).unwrap();
    let stream = git_tests::roundtrip(&bytes);
    let parent = tempfile::tempdir().unwrap();
    let stage = reconstruct_stream(stream.as_slice(), parent.path(), stream.len() as u64).unwrap();
    let restored = open_records(&stage, "recipient").unwrap();
    for (id, image) in &ids {
        assert_eq!(&restored.read_attachment(id).unwrap().1, image);
    }
    #[cfg(any(target_os = "macos", windows))]
    let trees = ChatTrees::default();
    #[cfg(any(target_os = "macos", windows))]
    trees.git_snapshot(&storage, 1 << 20).unwrap();
    fs::remove_file(
        source
            .marker
            .join(format!("attachment-{}.bin", ids.last().unwrap().0)),
    )
    .unwrap();
    assert!(capture_stream(&storage, io::sink(), 1 << 20).is_err());
    #[cfg(any(target_os = "macos", windows))]
    assert!(trees.git_snapshot(&storage, 1 << 20).is_err());
}

#[test]
fn streams_an_existing_large_store_and_restores_exact_records() {
    let source = Fixture::new();
    let data = tempfile::tempdir().unwrap();
    let sample = "A".repeat(640 * 1024);
    let line = serde_json::to_string(&json!({
        "version": 1, "id": "first", "parentId": null, "type": "message",
        "data": { "message": { "role": "user", "timestamp": 1, "content": sample } }
    }))
    .unwrap()
        + "\n";
    for number in 0..96 {
        let id = format!("conversation-{number:03}");
        let chat = source.marker.join("conversations").join(&id);
        fs::create_dir(&chat).unwrap();
        fs::write(chat.join("history.jsonl"), &line).unwrap();
        fs::write(
            chat.join("metadata.json"),
            serde_json::to_vec(&json!({
                "version": 3, "id": id, "title": "Garden plan", "titleInput": "Garden plan",
                "revision": 1, "selectedEntryId": "first", "messageCount": 1, "eventCount": 0
            }))
            .unwrap(),
        )
        .unwrap();
    }
    fs::write(
        source.marker.join("ai-connection.json"),
        b"device-local sentinel",
    )
    .unwrap();
    let path = data.path().join("stream.bin");
    let storage = source.storage();
    assert!(capture(&storage).is_err());
    capture_stream(&storage, fs::File::create(&path).unwrap(), 70 << 20).unwrap();
    let bytes = fs::metadata(&path).unwrap().len();
    assert!(bytes > 56 << 20);
    let destination = tempfile::tempdir().unwrap();
    let restored =
        reconstruct_stream(fs::File::open(&path).unwrap(), destination.path(), bytes).unwrap();
    let original = source.marker.join("conversations");
    let installed = restored.path().join("conversations");
    assert_eq!(fs::read_dir(&installed).unwrap().count(), 97);
    for chat in fs::read_dir(&original).unwrap() {
        let chat = chat.unwrap();
        for record in fs::read_dir(chat.path()).unwrap() {
            let record = record.unwrap();
            assert_eq!(
                fs::read(record.path()).unwrap(),
                fs::read(installed.join(chat.file_name()).join(record.file_name())).unwrap()
            );
        }
    }
    assert!(!restored.path().join("ai-connection.json").exists());
    assert_eq!(
        open_records(&restored, "recipient")
            .unwrap()
            .read_attachment(ID)
            .unwrap()
            .1,
        IMAGE
    );
    assert_eq!(
        fs::read(source.marker.join("ai-connection.json")).unwrap(),
        b"device-local sentinel"
    );
}

#[test]
fn streams_and_restores_long_conversation_history_without_truncating_it() {
    use crate::conversation_history::HistoryEntry;

    let source = Fixture::new();
    let storage = source.storage();
    let chat = storage
        .create_conversation("garden-log", "Garden log")
        .unwrap();
    let note = "Watered the seedlings.\n".repeat(50);
    let mut entries: Vec<_> = (1..=5000)
        .map(|day| {
            HistoryEntry::new(
                format!("log-{day}"),
                (day > 1).then(|| format!("log-{}", day - 1)),
                "message",
                json!({"message": {"role": "user", "timestamp": day, "content": note}}),
            )
        })
        .collect();
    entries[0].data["input"] = json!({
        "id": "water", "kind": "steering", "timestamp": 1, "state": "waiting", "attachments": []
    });
    entries.push(HistoryEntry::new(
        "done",
        Some("log-5000".into()),
        "inputStatus",
        json!({"inputId":"water", "state":"consumed"}),
    ));
    let saved = storage
        .append_conversation_entries("garden-log", chat.revision, &entries, Some("done"))
        .unwrap();
    assert_eq!(saved.message_count, 5000);
    assert!(
        fs::metadata(source.marker.join("conversations/garden-log/history.jsonl"))
            .unwrap()
            .len()
            > 4 * 1024 * 1024
    );

    let mut stream = Vec::new();
    let limit = 8 * 1024 * 1024;
    capture_stream(&storage, &mut stream, limit).unwrap();
    let parent = tempfile::tempdir().unwrap();
    let stream = git_tests::roundtrip(&stream);
    let restored = reconstruct_stream(stream.as_slice(), parent.path(), limit).unwrap();
    for record in ["metadata.json", "history.jsonl"] {
        let path = PathBuf::from("conversations/garden-log").join(record);
        assert_eq!(
            fs::read(restored.path().join(&path)).unwrap(),
            fs::read(source.marker.join(&path)).unwrap(),
        );
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        let digest = |bytes| {
            ring::digest::digest(&ring::digest::SHA256, bytes)
                .as_ref()
                .try_into()
                .unwrap()
        };
        let trees = ChatTrees::default();
        let git_limit = crate::sync_pack::WORKSPACE_STORAGE_BYTES;
        let initial = trees.git_snapshot(&storage, git_limit).unwrap();
        assert_eq!(initial.stream_digest().unwrap(), digest(&stream));
        let next = HistoryEntry::new(
            "follow-up",
            Some("done".into()),
            "message",
            json!({"message":{"role":"user","timestamp":5001,"content":"Check the soil tomorrow."}}),
        );
        storage
            .append_conversation_entries("garden-log", saved.revision, &[next], Some("follow-up"))
            .unwrap();
        let mut continued = Vec::new();
        capture_stream(&storage, &mut continued, limit).unwrap();
        let changed = trees.git_snapshot(&storage, git_limit).unwrap();
        assert_eq!(changed.stream_digest().unwrap(), digest(&continued));
        assert!(
            trees
                .git_snapshot(&storage, git_limit)
                .unwrap()
                .shares_chat(&changed, "garden-log")
        );
        let rebuilt = trees.git_snapshot(&storage, limit).unwrap();
        assert_eq!(rebuilt.digest(), changed.digest());
        assert!(!rebuilt.shares_chat(&changed, "garden-log"));
        git_tests::check_history_append(&stream, &continued);
        let next = reconstruct_stream(continued.as_slice(), parent.path(), limit).unwrap();
        let receiver = open_records(&restored, "receiver").unwrap();
        next.plan_live_change(&restored, digest(&stream), digest(&continued), limit)
            .unwrap()
            .expect("a long history can receive a continuation")
            .install(&receiver)
            .unwrap();
        let path = "conversations/garden-log/history.jsonl";
        assert_eq!(
            fs::read(restored.path().join(path)).unwrap(),
            fs::read(source.marker.join(path)).unwrap()
        );
    }
}

#[test]
fn historical_v2_stream_keeps_branch_links_local_to_their_own_ancestry() {
    let metadata = br#"{"version":3,"id":"garden","title":"Garden","revision":4,"selectedEntryId":"receipt","messageCount":2,"eventCount":0}"#;
    let history = concat!(
        "{\"version\":1,\"id\":\"root\",\"parentId\":null,\"type\":\"message\",\"data\":{\"message\":{\"role\":\"user\",\"timestamp\":1,\"content\":\"Plan a garden\"}}}\n",
        "{\"version\":1,\"id\":\"left\",\"parentId\":\"root\",\"type\":\"message\",\"data\":{\"message\":{\"role\":\"user\",\"timestamp\":2,\"content\":\"Peas\"},\"input\":{\"id\":\"plant\",\"kind\":\"steering\",\"state\":\"waiting\",\"timestamp\":2,\"attachments\":[]}}}\n",
        "{\"version\":1,\"id\":\"right\",\"parentId\":\"root\",\"type\":\"message\",\"data\":{\"message\":{\"role\":\"user\",\"timestamp\":2,\"content\":\"Beans\"},\"input\":{\"id\":\"plant\",\"kind\":\"steering\",\"state\":\"waiting\",\"timestamp\":2,\"attachments\":[]}}}\n",
        "{\"version\":1,\"id\":\"receipt\",\"parentId\":\"right\",\"type\":\"action\",\"data\":{\"actionId\":\"plant\",\"action\":{\"type\":\"submit\",\"timestamp\":2},\"inputEntryId\":\"right\"}}\n",
    );
    let wire = |history: &str| {
        let mut wire = b"SITUCNV2\x01C\x00".to_vec();
        for field in [b"garden".as_slice(), metadata, history.as_bytes()] {
            wire.extend((field.len() as u32).to_be_bytes());
            wire.extend(field);
        }
        wire.push(b'E');
        wire
    };
    let parent = tempfile::tempdir().unwrap();
    let valid = git_tests::roundtrip(&wire(history));
    let restored = reconstruct_stream(valid.as_slice(), parent.path(), STREAM_LIMIT).unwrap();
    assert_eq!(
        snapshot(&open_records(&restored, "fixture").unwrap()).0,
        valid
    );
    drop(restored);
    let foreign = wire(&history.replace("\"inputEntryId\":\"right\"", "\"inputEntryId\":\"left\""));
    git_tests::reject_stream(&foreign);
    assert!(reconstruct_stream(foreign.as_slice(), parent.path(), STREAM_LIMIT).is_err());
    assert_eq!(parent.path().read_dir().unwrap().count(), 0);
}

#[test]
fn a_single_oversized_history_record_is_rejected_without_leaving_a_stage() {
    let source = Fixture::new();
    let metadata = fs::read(source.chat.join("metadata.json")).unwrap();
    let history = [
        HISTORY.trim_end_matches('\n').as_bytes(),
        &vec![b' '; 4 * 1024 * 1024],
        b"\n",
    ]
    .concat();
    fs::write(source.chat.join("history.jsonl"), &history).unwrap();
    let limit = 8 * 1024 * 1024;
    assert!(is_stream_limit_error(
        &capture_stream(&source.storage(), io::sink(), limit).unwrap_err()
    ));

    let parent = tempfile::tempdir().unwrap();
    let mut wire = b"SITUCNV2\x01C\x01".to_vec();
    for value in [b"retained".as_slice(), &metadata, &history] {
        wire.extend((value.len() as u32).to_be_bytes());
        wire.extend(value);
    }
    wire.push(b'E');
    assert!(is_stream_limit_error(
        &reconstruct_stream(wire.as_slice(), parent.path(), limit).unwrap_err()
    ));
    assert_eq!(parent.path().read_dir().unwrap().count(), 0);
}

#[test]
fn interrupted_and_noncanonical_streams_never_leave_restored_records() {
    let source = Fixture::new();
    let mut bytes = vec![];
    capture_stream(&source.storage(), &mut bytes, 8192).unwrap();
    let limit = bytes.len() as u64;
    let parent = tempfile::tempdir().unwrap();
    let interrupted = &bytes[..bytes.len() - 3];
    let mut trailing = bytes.clone();
    trailing.push(1);
    for (input, budget) in [
        (interrupted, limit),
        (trailing.as_slice(), limit + 1),
        (&bytes[..], limit - 1),
    ] {
        assert!(reconstruct_stream(input, parent.path(), budget).is_err());
        assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 0);
    }
    assert!(capture_stream(&source.storage(), io::sink(), limit - 1).is_err());
    assert!(reconstruct_stream(&bytes[..], parent.path(), limit).is_ok());
}

#[test]
fn stream_refuses_duplicate_chats_and_wrong_attachment_ownership() {
    let source = Fixture::new();
    let mut bytes = vec![];
    capture_stream(&source.storage(), &mut bytes, 8192).unwrap();
    let mut attachment = b"A\0\0\0\x30".to_vec();
    attachment.extend_from_slice(ID.as_bytes());
    let boundary = bytes
        .windows(attachment.len())
        .position(|field| field == attachment)
        .unwrap();
    let duplicated = [&bytes[..boundary], &bytes[9..boundary], &bytes[boundary..]].concat();
    let mut wrong_owner = bytes;
    wrong_owner[boundary + 5] = b'f';
    let parent = tempfile::tempdir().unwrap();
    for input in [duplicated, wrong_owner] {
        git_tests::reject_stream(&input);
        assert!(reconstruct_stream(input.as_slice(), parent.path(), 8192).is_err());
        assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 0);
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
    let storage = Storage::open(&source.path().canonicalize().unwrap(), "sender").unwrap();
    let bytes = capture(&storage).unwrap();
    git_tests::roundtrip(&snapshot(&storage).0);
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

#[cfg(any(target_os = "macos", windows))]
#[test]
fn an_already_received_running_prefix_can_finish_only_the_same_turn() {
    let (_source, source, remote) = completed_run();
    let (_copy, chat, local) = completed_run();
    let mut metadata: Value = serde_json::from_str(RUN_METADATA).unwrap();
    metadata["selectedEntryId"] = json!("entry-a-1-8");
    metadata["revision"] = json!(3);
    metadata["eventCount"] = json!(3);
    metadata["messageCount"] = json!(1);
    fs::write(
        chat.join("metadata.json"),
        serde_json::to_vec(&metadata).unwrap(),
    )
    .unwrap();
    fs::write(
        chat.join("history.jsonl"),
        RUN_HISTORY.lines().take(7).collect::<Vec<_>>().join("\n") + "\n",
    )
    .unwrap();
    let (a, before) = snapshot(&local);
    let (b, after) = snapshot(&remote);
    let parent = tempfile::tempdir().unwrap();
    let stage = |bytes: &[u8]| reconstruct_stream(bytes, parent.path(), STREAM_LIMIT).unwrap();
    let (prefix, last) = RUN_HISTORY.trim_end().rsplit_once('\n').unwrap();
    let mut unrelated: Value = serde_json::from_str(last).unwrap();
    unrelated["data"]["startedAt"] = json!(2);
    fs::write(
        source.join("history.jsonl"),
        format!("{prefix}\n{unrelated}\n"),
    )
    .unwrap();
    let (wrong, wrong_digest) = snapshot(&remote);
    assert!(
        stage(&wrong)
            .plan_live_change(&stage(&a), before, wrong_digest, STREAM_LIMIT)
            .unwrap()
            .is_none()
    );
    stage(&b)
        .plan_live_change(&stage(&a), before, after, STREAM_LIMIT)
        .unwrap()
        .expect("the peer completed the same run")
        .install(&local)
        .unwrap();
    assert_eq!(snapshot(&local).0, b);
    assert_eq!(
        local
            .read_conversation("completed-run")
            .unwrap()
            .unwrap()
            .runtime
            .unwrap()
            .runs[0]
            .state,
        "completed"
    );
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
fn retains_numeric_legacy_model_request_ids_in_events_and_run_usage() {
    let (_source, chat, storage) = completed_run();
    let history = RUN_HISTORY.replace(
        "\"requestId\":\"entry-a-1-7\"",
        "\"requestId\":\"request-12\"",
    );
    fs::write(chat.join("history.jsonl"), &history).unwrap();
    let parent = tempfile::tempdir().unwrap();
    let mut bytes = vec![];
    capture_stream(&storage, &mut bytes, 8192).unwrap();
    let staged = reconstruct_stream(bytes.as_slice(), parent.path(), 8192).unwrap();
    assert_eq!(
        fs::read_to_string(
            staged
                .path()
                .join("conversations/completed-run/history.jsonl")
        )
        .unwrap(),
        history
    );
    let reopened = open_records(&staged, "recipient").unwrap();
    let record = reopened
        .read_conversation("completed-run")
        .unwrap()
        .unwrap();
    let runtime = record.runtime.unwrap();
    assert_eq!(runtime.events[2].data["requestId"], "request-12");
    assert_eq!(runtime.events[3].data["requestId"], "request-12");
    assert_eq!(
        runtime.runs[0].usage.as_ref().unwrap()[0]["requestId"],
        "request-12"
    );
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
    let mut metadata: Value = serde_json::from_str(RUN_METADATA).unwrap();
    metadata["eventCount"] = json!(5);
    let metadata = metadata.to_string();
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
    let fixture = Fixture::new();
    fs::write(
        fixture.marker.join("native-conversation-old.json"),
        "retained bytes",
    )
    .unwrap();
    assert!(capture(&fixture.storage()).is_err());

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
fn leaves_unselected_files_in_the_workspace_and_conversation() {
    let fixture = Fixture::new();
    let storage = fixture.storage();
    let expected = capture(&storage).unwrap();
    let foreign = [
        "attachment-broken.tmp",
        "conversation-notes.txt",
        "conversations/.DS_Store",
        "conversations/README",
        "conversations/retained/partial-save.bin",
    ];
    for name in foreign {
        fs::write(fixture.marker.join(name), "retained bytes").unwrap();
    }
    assert_eq!(capture(&storage).unwrap(), expected);
    for name in foreign {
        assert_eq!(
            fs::read(fixture.marker.join(name)).unwrap(),
            b"retained bytes"
        );
    }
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
