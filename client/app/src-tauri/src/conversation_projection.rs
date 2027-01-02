use crate::chat_attachments::PreviewTarget;
use serde::Deserialize;
use serde_json::{Value, json};
use situate_core::{
    ai_storage::Storage, conversation_history::HistoryEntry, conversation_runtime::ContentReference,
};

// Resolved messages can carry selectors until rendering or provider preparation.
const FILE_IMAGE_PREFIX: &str = "file-image:";

#[derive(Deserialize)]
struct FileImage {
    target: PreviewTarget,
    name: String,
}

fn file_image(target: PreviewTarget, name: &str) -> Option<Value> {
    let mime = match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    };
    let source = json!({"target":target,"name":name});
    Some(json!({"type":"image","mimeType":mime,"data":format!("{FILE_IMAGE_PREFIX}{source}")}))
}

pub(crate) fn reference_image(reference: &ContentReference) -> Option<Value> {
    let path = match reference {
        ContentReference::Live { path, .. } | ContentReference::Historical { path, .. } => path,
    };
    file_image(
        PreviewTarget::Reference {
            reference: reference.clone(),
        },
        path.rsplit('/').next()?,
    )
}

// Only selectors prepared from this owner's inputs can redeem a file for a model request.
#[derive(Clone)]
pub(crate) struct ModelFileImages(String);

impl ModelFileImages {
    pub(crate) fn new() -> Self {
        Self(format!("{FILE_IMAGE_PREFIX}{}:", uuid::Uuid::new_v4()))
    }

    pub(crate) fn bind(&self, blocks: &mut [Value]) {
        for block in blocks {
            if let Some(selector) = block["data"]
                .as_str()
                .and_then(|data| data.strip_prefix(FILE_IMAGE_PREFIX))
            {
                block["data"] = json!(format!("{}{selector}", self.0));
            }
        }
    }

    pub(crate) fn resolve(
        &self,
        block: &Value,
        supports_images: bool,
        read: impl FnOnce(PreviewTarget) -> Result<Vec<u8>, String>,
    ) -> Option<Value> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let selector = block["data"].as_str()?.strip_prefix(&self.0)?;
        let Ok(source) = serde_json::from_str::<FileImage>(selector) else {
            return Some(json!({"type":"text","text":"[Attached image unavailable]"}));
        };
        if supports_images
            && let Ok(bytes) = read(source.target)
            && bytes.len() <= situate_core::attachment::MAX_ATTACHMENT_BYTES
            && let Ok(mime) = crate::files::image_mime_type(&bytes)
        {
            return Some(json!({"type":"image","mimeType":mime,"data":STANDARD.encode(bytes)}));
        }
        let status = if supports_images {
            "unavailable"
        } else {
            "not sent: model does not support images"
        };
        Some(json!({"type":"text","text":format!("Attached image ({status}): {}",source.name)}))
    }
}

pub(crate) fn hydrate_event(
    storage: &Storage,
    conversation: &str,
    entry: &mut HistoryEntry,
) -> Result<(), String> {
    if entry.kind != "event" {
        return Ok(());
    }
    let Some(id) = entry.data["data"]["resultEntryId"].as_str() else {
        return Ok(());
    };
    let original = storage
        .find_conversation_entry(conversation, id)?
        .ok_or("native.ai.conversation.versionInvalid")?;
    if original.kind != "message" || original.data["message"]["role"] != "toolResult" {
        return Err("native.ai.conversation.versionInvalid".into());
    }
    let message = &original.data["message"];
    let mut result = json!({"content":message["content"],"details":message["details"]});
    if let Some(structured) = message.get("structuredContent") {
        result["structuredContent"] = structured.clone();
    }
    entry.data["data"]["result"] = result;
    Ok(())
}

fn image_block(attachment: &situate_core::attachment::AttachmentRef) -> Option<serde_json::Value> {
    matches!(attachment.mime_type.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp")
        .then(|| json!({"type":"image","mimeType":attachment.mime_type,"data":format!("attachment:{}",attachment.id)}))
}

fn attachment_content(
    attachment: &situate_core::attachment::AttachmentRef,
    bytes: Vec<u8>,
) -> Result<serde_json::Value, String> {
    if let Some(image) = image_block(attachment) {
        return Ok(image);
    }
    if attachment.mime_type != "text/plain" {
        return Err("chat.attachmentUnsupported".into());
    }
    Ok(
        json!({"type":"text","text":format!("{}\n{}",attachment.name,String::from_utf8(bytes).map_err(|_| "chat.attachmentEncoding")?)}),
    )
}

pub(crate) fn model_reference(
    store: &situate_core::content::ContentStore,
    reference: &situate_core::conversation_runtime::ContentReference,
    scope: &str,
) -> Result<serde_json::Value, String> {
    if reference.workspace_id() != scope || !reference.validate() {
        return Err("native.content.reference.invalid".into());
    }
    match reference {
        ContentReference::Live { .. } => {
            let path = store
                .resolve_reference_path(reference)
                .map_err(|error| error.to_string())?
                .ok_or("references.unavailable")?;
            Ok(json!({"kind":"live","path":path}))
        }
        ContentReference::Historical { path, revision, .. } => {
            Ok(json!({"kind":"historical","path":path,"revision":revision}))
        }
    }
}

pub(crate) fn model_attachment_block(
    storage: &Storage,
    attachment: &situate_core::attachment::AttachmentRef,
    path: impl FnOnce() -> Result<Option<std::path::PathBuf>, String>,
) -> Result<serde_json::Value, String> {
    let (retained, bytes) = storage.read_attachment(&attachment.id)?;
    if retained != *attachment {
        return Err("chat.attachmentUnsupported".into());
    }
    if situate_core::attachment::is_path_attachment(attachment, &bytes) {
        if let Some(image) = file_image(
            PreviewTarget::Attachment {
                id: attachment.id.clone(),
            },
            &attachment.name,
        ) {
            return Ok(image);
        }
        let target = match path()? {
            Some(path) => json!({"kind":"external","path":path}),
            None => json!({"kind":"external","name":attachment.name,"available":false}),
        };
        return Ok(json!({"type":"text","text":format!("Attached file (path data): {target}")}));
    }
    attachment_content(attachment, bytes)
}

pub(crate) fn hydrate_input(storage: &Storage, entry: &mut HistoryEntry) -> Result<(), String> {
    project_input(storage, entry, false)
}

pub(crate) fn present_input(storage: &Storage, entry: &mut HistoryEntry) -> Result<(), String> {
    project_input(storage, entry, true)
}

fn project_input(
    storage: &Storage,
    entry: &mut HistoryEntry,
    show_file_images: bool,
) -> Result<(), String> {
    if entry.kind != "message" || entry.data["message"]["role"] != "user" {
        return Ok(());
    }
    let Some(input) = entry.data.get("input") else {
        return Ok(());
    };
    let attachments: Vec<situate_core::attachment::AttachmentRef> =
        serde_json::from_value(input.get("attachments").cloned().unwrap_or(json!([])))
            .map_err(|_| "native.ai.conversation.versionInvalid")?;
    let reference_images = if show_file_images {
        let references: Vec<ContentReference> =
            serde_json::from_value(input.get("references").cloned().unwrap_or(json!([])))
                .map_err(|_| "native.ai.conversation.versionInvalid")?;
        references.iter().filter_map(reference_image).collect()
    } else {
        Vec::new()
    };
    if attachments.is_empty() && reference_images.is_empty() {
        return Ok(());
    }
    let content = &entry.data["message"]["content"];
    let mut blocks = if let Some(text) = content.as_str() {
        if text.is_empty() {
            vec![]
        } else {
            vec![json!({"type":"text","text":text})]
        }
    } else {
        content
            .as_array()
            .cloned()
            .ok_or("native.ai.conversation.versionInvalid")?
    };
    for attachment in attachments {
        let block = image_block(&attachment).unwrap_or_else(|| {
            storage
                .read_attachment(&attachment.id)
                .and_then(|(retained, bytes)| {
                    if retained != attachment {
                        return Err("chat.attachmentUnsupported".into());
                    }
                    if situate_core::attachment::is_path_attachment(&retained, &bytes) {
                        if show_file_images
                            && let Some(image) = file_image(
                                PreviewTarget::Attachment { id: retained.id },
                                &retained.name,
                            )
                        {
                            return Ok(image);
                        }
                        return Ok(json!({"type":"text","text":retained.name}));
                    }
                    attachment_content(&retained, bytes)
                })
                .unwrap_or_else(|_| json!({"type":"text","text":attachment.name}))
        });
        blocks.push(block);
    }
    blocks.extend(reference_images);
    entry.data["message"]["content"] = json!(blocks);
    Ok(())
}

pub(crate) async fn present_snapshot<F>(
    snapshot: situate_agent::Snapshot,
    validate: impl FnOnce() -> Result<(), String>,
    hydrate: impl FnOnce(situate_agent::Snapshot) -> F,
) -> Result<situate_agent::Snapshot, String>
where
    F: std::future::Future<Output = Result<situate_agent::Snapshot, String>>,
{
    validate()?;
    if snapshot.phase == situate_agent::Phase::PersistenceFailed {
        return Ok(snapshot);
    }
    hydrate(snapshot).await
}

pub(crate) fn snapshot_envelope(
    snapshot: &situate_agent::Snapshot,
    generation: &str,
) -> Result<serde_json::Value, String> {
    let messages = snapshot
        .record
        .messages
        .as_array()
        .ok_or("native.ai.conversation.versionInvalid")?;
    let mut value = serde_json::to_value(snapshot).map_err(|_| "native.ai.request.failed")?;
    if snapshot.phase == situate_agent::Phase::PersistenceFailed
        && snapshot.message_entry_ids.len() != messages.len()
    {
        value
            .as_object_mut()
            .ok_or("native.ai.conversation.versionInvalid")?
            .remove("messageEntryIds");
    }
    value["version"] = json!(1);
    value["generation"] = json!(generation);
    Ok(value)
}

pub(crate) fn hydrate_snapshot(
    storage: &Storage,
    snapshot: &mut situate_agent::Snapshot,
) -> Result<(), String> {
    let messages = snapshot
        .record
        .messages
        .as_array_mut()
        .ok_or("native.ai.conversation.versionInvalid")?;
    for (message, id) in messages.iter_mut().zip(&snapshot.message_entry_ids) {
        if message["role"] != "user" {
            continue;
        }
        if let Some(mut entry) = storage.find_conversation_entry(&snapshot.record.id, id)? {
            if entry.kind != "message" {
                continue;
            }
            entry.data["message"] = message.clone();
            present_input(storage, &mut entry)?;
            *message = entry.data["message"].clone();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_binary_references_supply_the_current_relative_path_without_file_contents() {
        use situate_core::content::ContentStore;
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().canonicalize().unwrap();
        std::fs::create_dir(workspace.join(".situate")).unwrap();
        let mut content = ContentStore::open(&workspace).unwrap();
        std::fs::write(workspace.join("data.bin"), [0, 255]).unwrap();
        let reference = content
            .capture_reference("scope", "data.bin", None)
            .unwrap();
        content.move_entry("data.bin", "renamed.bin").unwrap();
        assert_eq!(
            model_reference(&content, &reference, "scope").unwrap(),
            json!({"kind":"live","path":"renamed.bin"})
        );
        assert!(model_reference(&content, &reference, "different-scope").is_err());
        let situate_core::conversation_runtime::ContentReference::Live {
            anchor_revision, ..
        } = reference
        else {
            unreachable!()
        };
        let historical = situate_core::conversation_runtime::ContentReference::Historical {
            workspace_id: "scope".into(),
            path: "data.bin".into(),
            revision: anchor_revision.clone(),
        };
        assert_eq!(
            model_reference(&content, &historical, "scope").unwrap(),
            json!({"kind":"historical","path":"data.bin","revision":anchor_revision})
        );
    }

    #[test]
    fn external_attachments_supply_only_the_local_path_or_an_unavailable_reference() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let device = root.join("device");
        std::fs::create_dir_all(workspace.join(".situate")).unwrap();
        std::fs::create_dir(&device).unwrap();
        let storage = Storage::open(&workspace, "scope")
            .unwrap()
            .with_device_store(&device)
            .unwrap();
        let source = root.join("report.xlsx");
        std::fs::write(&source, b"Never sent as part of the initial request").unwrap();
        let attachment = storage.put_path_attachment(&source).unwrap();
        let block = model_attachment_block(&storage, &attachment, || {
            storage.read_attachment_path(&attachment)
        })
        .unwrap();
        let expected = format!(
            "Attached file (path data): {}",
            json!({"kind":"external","path":source})
        );
        assert_eq!(block, json!({"type":"text","text":expected}));
        let fallback = model_attachment_block(&storage, &attachment, || Ok(None)).unwrap();
        let target: serde_json::Value = serde_json::from_str(
            fallback["text"]
                .as_str()
                .unwrap()
                .strip_prefix("Attached file (path data): ")
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            target,
            json!({"available":false,"kind":"external","name":"report.xlsx"})
        );

        let old = storage
            .put_attachment("text/plain", "old.txt", b"Retained input")
            .unwrap();
        assert_eq!(
            model_attachment_block(&storage, &old, || panic!("old attachment has no path"))
                .unwrap(),
            json!({"type":"text","text":"old.txt\nRetained input"})
        );
    }

    #[test]
    fn external_image_is_prepared_as_pixels_without_exposing_its_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let device = root.join("device");
        std::fs::create_dir_all(workspace.join(".situate")).unwrap();
        std::fs::create_dir(&device).unwrap();
        let storage = Storage::open(&workspace, "scope")
            .unwrap()
            .with_device_store(&device)
            .unwrap();
        use base64::{Engine, engine::general_purpose::STANDARD};
        let source = root.join("screenshot.PNG");
        let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
        std::fs::write(&source, STANDARD.decode(pixel).unwrap()).unwrap();
        let attachment = storage.put_path_attachment(&source).unwrap();

        let mut prepared = model_attachment_block(&storage, &attachment, || {
            panic!("image inputs must not expose the absolute path")
        })
        .unwrap();
        assert!(!prepared.to_string().contains(source.to_str().unwrap()));
        let images = ModelFileImages::new();
        assert_eq!(
            images.resolve(&prepared, true, |_| panic!("unbound selector")),
            None
        );
        images.bind(std::slice::from_mut(&mut prepared));
        assert_eq!(
            ModelFileImages::new().resolve(&prepared, true, |_| panic!("different owner")),
            None
        );
        let read = |target| {
            let PreviewTarget::Attachment { id } = target else {
                panic!("expected an attachment selector");
            };
            assert_eq!(id, attachment.id);
            let (stored, _) = storage.read_attachment(&id)?;
            storage.read_path_attachment_preview(&stored)
        };
        assert_eq!(
            images.resolve(&prepared, true, read),
            Some(json!({"type":"image","mimeType":"image/png","data":pixel}))
        );
        assert_eq!(
            images.resolve(&prepared, false, |_| panic!(
                "no file read for a text-only model"
            )),
            Some(
                json!({"type":"text","text":"Attached image (not sent: model does not support images): screenshot.PNG"})
            )
        );
        std::fs::remove_file(source).unwrap();
        assert_eq!(
            images.resolve(&prepared, true, read),
            Some(json!({"type":"text","text":"Attached image (unavailable): screenshot.PNG"}))
        );
    }

    #[test]
    fn file_image_presentation_keeps_the_prompt_and_selectors_next_to_the_message() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let device = root.join("device");
        std::fs::create_dir_all(workspace.join(".situate")).unwrap();
        std::fs::create_dir(&device).unwrap();
        let storage = Storage::open(&workspace, "scope")
            .unwrap()
            .with_device_store(&device)
            .unwrap();
        let attachment = storage
            .put_path_attachment(&root.join("photo.png"))
            .unwrap();
        let reference = ContentReference::Historical {
            workspace_id: "scope".into(),
            path: "Images/map.webp".into(),
            revision: "a".repeat(40),
        };
        let original = HistoryEntry::new(
            "input",
            None,
            "message",
            json!({
                "message":{"role":"user","content":"Compare the images","timestamp":1},
                "input":{"attachments":[attachment],"references":[reference]},
            }),
        );
        let mut displayed = original.clone();
        present_input(&storage, &mut displayed).unwrap();
        let content = displayed.data["message"]["content"].as_array().unwrap();
        assert_eq!(content.len(), 3);
        assert_eq!(
            content[0],
            json!({"type":"text","text":"Compare the images"})
        );
        for (block, kind, expected) in [
            (&content[1], "attachment", json!(attachment.id)),
            (&content[2], "reference", json!(reference)),
        ] {
            assert_eq!(block["type"], "image");
            let selector: Value = serde_json::from_str(
                block["data"]
                    .as_str()
                    .unwrap()
                    .strip_prefix("file-image:")
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(selector["target"]["kind"], kind);
            assert_eq!(
                selector["target"][if kind == "attachment" {
                    "id"
                } else {
                    "reference"
                }],
                expected
            );
        }

        let mut tool = original.clone();
        hydrate_input(&storage, &mut tool).unwrap();
        assert_eq!(
            tool.data["message"]["content"],
            json!([
                {"type":"text","text":"Compare the images"},
                {"type":"text","text":"photo.png"},
            ])
        );
        assert_eq!(displayed.data["input"], original.data["input"]);
    }

    fn attachment_fixture() -> (tempfile::TempDir, Storage) {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let storage = Storage::open(&root.path().canonicalize().unwrap(), "scope").unwrap();
        storage.create_conversation("chat", "Chat").unwrap();
        let image = storage
            .put_attachment("image/png", "pixel.png", b"\x89PNG\r\n\x1a\n")
            .unwrap();
        let text = storage
            .put_attachment("text/plain", "note.txt", b"Attached text")
            .unwrap();
        let input = HistoryEntry::new(
            "input",
            None,
            "message",
            json!({"message":{"role":"user","content":"Request","timestamp":1},"input":{"id":"request","kind":"steering","state":"waiting","timestamp":1,"attachments":[image,text],"references":[]}}),
        );
        let consumed = HistoryEntry::new(
            "consumed",
            Some("input".into()),
            "inputStatus",
            json!({"inputId":"request","state":"consumed"}),
        );
        storage
            .append_conversation_entries("chat", 0, &[input, consumed], Some("consumed"))
            .unwrap();
        (root, storage)
    }
    fn snapshot(storage: &Storage) -> situate_agent::Snapshot {
        situate_agent::Snapshot {
            context_estimate: None,
            record: storage.read_conversation("chat").unwrap().unwrap(),
            draft_too_large: false,
            draft_stored: false,
            retained_run_id: None,
            reply_entry_id: None,
            message_entry_ids: vec!["input".into()],
            selected_entry_id: Some("consumed".into()),
            history_before: None,
            message_offset: 0,
            event_offset: 0,
            has_history: true,
            phase: situate_agent::Phase::Idle,
            action_id: None,
            error: None,
            task_active: false,
            position: 7,
            partial_message: None,
            activity_comment: String::new(),
            question_busy: false,
        }
    }
    #[test]
    fn snapshots_present_user_attachments_without_changing_originals_or_starting_work() {
        let (root, storage) = attachment_fixture();
        let history = root
            .path()
            .join(".situate/conversations/chat/history.jsonl");
        let before = std::fs::read(&history).unwrap();
        let mut live = snapshot(&storage);
        hydrate_snapshot(&storage, &mut live).unwrap();
        assert_eq!(live.record.messages[0]["content"][1]["type"], "image");
        assert!(
            live.record.messages[0]["content"][1]["data"]
                .as_str()
                .unwrap()
                .starts_with("attachment:")
        );
        assert_eq!(
            live.record.messages[0]["content"][2]["text"],
            "note.txt\nAttached text"
        );
        assert_eq!(live.message_entry_ids, ["input"]);
        assert_eq!(
            snapshot_envelope(&live, "owner").unwrap()["messageEntryIds"],
            json!(["input"])
        );
        assert_eq!(
            (live.message_offset, live.event_offset, live.position),
            (0, 0, 7)
        );
        assert!(!live.task_active);
        assert_eq!(
            storage.read_conversation("chat").unwrap().unwrap().messages[0]["content"],
            "Request"
        );
        assert_eq!(std::fs::read(history).unwrap(), before);
    }
    #[tokio::test]
    async fn failed_persistence_keeps_unsaved_outcomes_without_accessing_the_presentation_loader() {
        let (_root, storage) = attachment_fixture();
        let mut retained = snapshot(&storage);
        retained.phase = situate_agent::Phase::PersistenceFailed;
        retained.error = Some("native.ai.conversation.saveFailed".into());
        retained.record.messages.as_array_mut().unwrap().push(json!({"role":"toolResult","toolCallId":"unsaved","toolName":"read","content":[{"type":"text","text":"Retained outcome"}],"isError":false,"timestamp":2}));
        let expected = serde_json::to_value(&retained).unwrap();
        let loads = std::cell::Cell::new(0);
        let presented = present_snapshot(
            retained.clone(),
            || Ok(()),
            |_| {
                loads.set(loads.get() + 1);
                std::future::ready(Err("scratch-index-disk-full".into()))
            },
        )
        .await
        .unwrap();
        assert_eq!(loads.get(), 0);
        assert_eq!(serde_json::to_value(&presented).unwrap(), expected);
        let wire = snapshot_envelope(&presented, "owner").unwrap();
        assert!(wire.get("messageEntryIds").is_none());
        assert_eq!(wire["record"], expected["record"]);
        assert_eq!(presented.message_entry_ids, ["input"]);
        let mut aligned = presented.clone();
        aligned.message_entry_ids.push("planned-outcome".into());
        assert_eq!(
            snapshot_envelope(&aligned, "owner").unwrap()["messageEntryIds"],
            json!(["input", "planned-outcome"])
        );
        let mut deferred = presented.clone();
        deferred.record.messages.as_array_mut().unwrap().push(json!({"role":"toolResult","toolCallId":"later","toolName":"read","content":[{"type":"text","text":"Later observed outcome"}],"isError":false,"timestamp":3}));
        let wire = snapshot_envelope(&deferred, "owner").unwrap();
        assert!(wire.get("messageEntryIds").is_none());
        assert_eq!(wire["record"]["messages"].as_array().unwrap().len(), 3);
        let error = present_snapshot(
            retained,
            || Err("native.workspace.session.inactive".into()),
            |_| {
                loads.set(loads.get() + 1);
                std::future::ready(Err("scratch-index-disk-full".into()))
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error, "native.workspace.session.inactive");
        assert_eq!(loads.get(), 0);
    }
    #[test]
    fn reopened_snapshots_and_older_pages_share_attachment_presentation() {
        let (root, storage) = attachment_fixture();
        drop(storage);
        let reopened = Storage::open(&root.path().canonicalize().unwrap(), "scope").unwrap();
        let mut snapshot = snapshot(&reopened);
        hydrate_snapshot(&reopened, &mut snapshot).unwrap();
        let mut page = reopened
            .read_conversation_history("chat", Some("consumed"), 1)
            .unwrap();
        assert_eq!(page.entries.len(), 1);
        let original = page.entries[0].clone();
        hydrate_input(&reopened, &mut page.entries[0]).unwrap();
        assert_eq!(page.entries[0].data["message"], snapshot.record.messages[0]);
        assert_eq!(page.entries[0].id, original.id);
        assert_eq!((page.message_offset, page.event_offset), (0, 0));
        assert_eq!(
            reopened
                .find_conversation_entry("chat", "input")
                .unwrap()
                .unwrap(),
            original
        );
    }
    #[test]
    fn missing_attachments_keep_the_message_names_and_image_reference_readable() {
        let (root, storage) = attachment_fixture();
        let original = storage
            .find_conversation_entry("chat", "input")
            .unwrap()
            .unwrap();
        for attachment in original.data["input"]["attachments"].as_array().unwrap() {
            std::fs::remove_file(root.path().join(format!(
                ".situate/attachment-{}.bin",
                attachment["id"].as_str().unwrap()
            )))
            .unwrap();
        }
        let mut snapshot = snapshot(&storage);
        hydrate_snapshot(&storage, &mut snapshot).unwrap();
        assert_eq!(snapshot.record.messages[0]["content"][0]["text"], "Request");
        assert!(
            snapshot.record.messages[0]["content"][1]["data"]
                .as_str()
                .unwrap()
                .starts_with("attachment:")
        );
        assert_eq!(
            snapshot.record.messages[0]["content"][2]["text"],
            "note.txt"
        );
        assert_eq!(
            storage
                .find_conversation_entry("chat", "input")
                .unwrap()
                .unwrap(),
            original
        );
    }
    #[test]
    fn streamed_history_keeps_user_attachment_content_and_references_accessible() {
        let (_root, storage) = attachment_fixture();
        let request = crate::file_tool::parse_native(
            "read_conversation",
            json!({"conversationId":"chat","limit":32768}),
        )
        .unwrap();
        let result = crate::file_tool::conversation_history(&storage, &request).unwrap();
        let history: serde_json::Value =
            serde_json::from_str(result["text"].as_str().unwrap()).unwrap();
        assert_eq!(history["messages"][0]["content"][1]["type"], "image");
        assert_eq!(
            history["messages"][0]["content"][2]["text"],
            "note.txt\nAttached text"
        );
        assert!(
            history["messages"][0]["content"][1]["data"]
                .as_str()
                .unwrap()
                .starts_with("attachment:")
        );
    }
    #[test]
    fn original_tool_details_are_loaded_without_replacing_the_transcript_window() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let storage = Storage::open(&root.path().canonicalize().unwrap(), "scope").unwrap();
        storage.create_conversation("chat", "Chat").unwrap();
        let original = HistoryEntry::new(
            "original",
            None,
            "message",
            json!({"message":{"role":"toolResult","toolCallId":"call","toolName":"read","content":[{"type":"text","text":"Original"}],"details":{"opaque":[7]},"isError":false,"timestamp":1}}),
        );
        let mut event = HistoryEntry::new(
            "event",
            Some("original".into()),
            "event",
            json!({"id":"end","runId":"run","sequence":1,"type":"tool_execution_end","data":{"toolCallId":"call","resultEntryId":"original"}}),
        );
        storage
            .append_conversation_entries("chat", 0, &[original, event.clone()], Some("event"))
            .unwrap();
        hydrate_event(&storage, "chat", &mut event).unwrap();
        assert_eq!(
            event.data["data"]["result"]["details"],
            json!({"opaque":[7]})
        );
        assert!(
            storage
                .find_conversation_entry("chat", "event")
                .unwrap()
                .unwrap()
                .data["data"]
                .get("result")
                .is_none()
        );
    }
}
