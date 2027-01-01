use crate::{
    ai_storage::Storage,
    conversation_history::{ConversationContext, ConversationMetadata, validate_id},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const INVALID: &str = "native.ai.conversation.versionInvalid";
const CONFLICT: &str = "native.ai.conversation.conflict";
const STORAGE: &str = crate::ai_storage::CONVERSATION_STORAGE_UNAVAILABLE;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[serde(bound(deserialize = "R: Deserialize<'de>"))]
pub struct ConversationRecord<R = crate::conversation_runtime::ContentReference> {
    pub version: u8,
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_input: Option<String>,
    pub revision: u64,
    pub messages: Value,
    pub draft: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub development: Option<Development>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<crate::conversation_runtime::Runtime<R>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_user_message_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub development: Option<Development>,
    pub id: String,
    pub title: String,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_entry_id: Option<String>,
}

pub(crate) const CONVERSATION_PAGE_SIZE: usize = 30;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationCursor {
    pub id: String,
    pub last_user_message_at: Option<f64>,
}

impl ConversationSummary {
    pub(crate) fn from_metadata(metadata: ConversationMetadata, archived: bool) -> Option<Self> {
        if metadata.development.as_ref().is_some_and(|d| {
            d.origin_conversation_id.is_none()
                && metadata.title_input.as_deref() == Some("")
                && metadata.message_count == 0
                && metadata.event_count == 0
        }) {
            return None;
        }
        Some(Self {
            reply_entry_id: metadata.reply_entry_id().map(str::to_owned),
            last_user_message_at: metadata.last_user_message_at,
            development: metadata.development,
            id: metadata.id,
            title: metadata.title,
            revision: metadata.revision,
            archived,
        })
    }
}

#[derive(Clone, Copy)]
enum SummarySource {
    History,
    Navigation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Development {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u8>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plugin_id: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_origin"
    )]
    pub origin_conversation_id: Option<String>,
}
impl Development {
    pub fn supports_conversation_id(id: &str) -> bool {
        uuid::Uuid::parse_str(id).is_ok_and(|value| value.to_string() == id)
    }
}

fn present_origin<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

impl ConversationContext {
    pub fn project_record(&self) -> Result<ConversationRecord, String> {
        let metadata = &self.metadata;
        let mut runtime = crate::conversation_runtime::Runtime::default();
        let mut messages = Vec::new();
        let mut selected: Vec<_> = self
            .active_entries
            .iter()
            .filter(|entry| !self.entries.iter().any(|e| e.id == entry.id))
            .cloned()
            .collect();
        selected.extend(self.entries.iter().cloned());
        for entry in &self.entries {
            if entry.kind == "message" {
                messages.push(entry.data["message"].clone());
            }
        }
        for entry in &selected {
            match entry.kind.as_str() {
                "message" => {
                    if let Some(input) = entry.data.get("input") {
                        let mut input = input.clone();
                        let content = &entry.data["message"]["content"];
                        input["text"] =
                            json!(content.as_str().map(str::to_owned).unwrap_or_else(|| {
                                content
                                    .as_array()
                                    .map(|blocks| {
                                        blocks
                                            .iter()
                                            .filter(|b| b["type"] == "text")
                                            .filter_map(|b| b["text"].as_str())
                                            .collect::<Vec<_>>()
                                            .join("")
                                    })
                                    .unwrap_or_default()
                            }));
                        if matches!(input["state"].as_str(), Some("waiting" | "pending")) {
                            input["state"] = json!("pending");
                        }
                        runtime.pending.push(
                            serde_json::from_value(project_fields(
                                &input,
                                &[
                                    "id",
                                    "kind",
                                    "state",
                                    "text",
                                    "attachments",
                                    "references",
                                    "timestamp",
                                ],
                            ))
                            .map_err(|_| INVALID)?,
                        );
                    }
                }
                "inputStatus" => {
                    if let Some(input) = runtime
                        .pending
                        .iter_mut()
                        .find(|p| Some(p.id.as_str()) == entry.data["inputId"].as_str())
                    {
                        input.state = entry.data["state"].as_str().ok_or(INVALID)?.into();
                    }
                }
                "event" => {
                    let event: crate::conversation_runtime::Event = serde_json::from_value(
                        project_fields(&entry.data, &["id", "runId", "sequence", "type", "data"]),
                    )
                    .map_err(|_| INVALID)?;
                    if let Some(old) = runtime
                        .events
                        .iter_mut()
                        .find(|e| e.id == event.id && e.run_id == event.run_id)
                    {
                        *old = event;
                    } else {
                        runtime.events.push(event);
                    }
                }
                "run" => {
                    let run: crate::conversation_runtime::Run =
                        serde_json::from_value(project_fields(
                            &entry.data,
                            &["id", "state", "startedAt", "endedAt", "usage", "references"],
                        ))
                        .map_err(|_| INVALID)?;
                    if let Some(old) = runtime.runs.iter_mut().find(|r| r.id == run.id) {
                        *old = run;
                    } else {
                        runtime.runs.push(run);
                    }
                }
                _ => (),
            }
        }
        runtime
            .pending
            .retain(|p| matches!(p.state.as_str(), "waiting" | "pending"));
        for event in &mut runtime.events {
            if let Some(result) = event.data["resultEntryId"]
                .as_str()
                .and_then(|id| self.entries.iter().find(|e| e.id == id))
            {
                event.data["result"] = tool_result(&result.data["message"]);
            }
        }
        let draft = metadata
            .legacy_draft
            .as_ref()
            .and_then(|v| v["text"].as_str())
            .unwrap_or("")
            .to_owned();
        if let Some(legacy) = &metadata.legacy_draft {
            runtime.draft_attachments =
                serde_json::from_value(legacy.get("attachments").cloned().unwrap_or(json!([])))
                    .map_err(|_| INVALID)?;
            runtime.draft_references =
                serde_json::from_value(legacy.get("references").cloned().unwrap_or(json!([])))
                    .map_err(|_| INVALID)?;
        }
        if let Some(compaction) = &self.compaction {
            runtime.checkpoint = Some(crate::conversation_runtime::Checkpoint {
                source_count: 0,
                summary: compaction.data["summary"].as_str().ok_or(INVALID)?.into(),
                run_id: compaction.data["runId"]
                    .as_str()
                    .unwrap_or("compaction")
                    .into(),
            });
        }
        let has_runtime = !runtime.pending.is_empty()
            || !runtime.events.is_empty()
            || !runtime.runs.is_empty()
            || !runtime.draft_attachments.is_empty()
            || !runtime.draft_references.is_empty()
            || runtime.checkpoint.is_some();
        Ok(ConversationRecord {
            version: 2,
            id: metadata.id.clone(),
            title: metadata.title.clone(),
            title_input: metadata.title_input.clone(),
            revision: metadata.revision,
            messages: Value::Array(messages),
            draft,
            development: metadata.development.clone(),
            runtime: has_runtime.then_some(runtime),
        })
    }
}
fn project_fields(value: &Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .filter_map(|field| {
                value
                    .get(*field)
                    .map(|value| ((*field).to_owned(), value.clone()))
            })
            .collect(),
    )
}
fn tool_result(message: &Value) -> Value {
    let mut result = json!({"content":message["content"],"details":message["details"]});
    if let Some(structured) = message.get("structuredContent") {
        result["structuredContent"] = structured.clone();
    }
    result
}
impl Storage {
    pub fn project_conversation_context(
        &self,
        context: &ConversationContext,
    ) -> Result<ConversationRecord, String> {
        let mut record = context.project_record()?;
        if let Some(runtime) = &mut record.runtime {
            for event in &mut runtime.events {
                if event.data.get("result").is_none()
                    && let Some(id) = event.data["resultEntryId"].as_str()
                {
                    let entry = self
                        .read_conversation_entry(&context.metadata.id, id)?
                        .ok_or(INVALID)?;
                    if entry.kind != "message" || entry.data["message"]["role"] != "toolResult" {
                        return Err(INVALID.into());
                    }
                    event.data["result"] = tool_result(&entry.data["message"]);
                }
            }
        }
        Ok(record)
    }
    pub fn list_conversations(&self) -> Result<Vec<ConversationSummary>, String> {
        self.list_conversation_summaries(SummarySource::History)
    }

    pub fn list_conversations_for_navigation(&self) -> Result<Vec<ConversationSummary>, String> {
        self.list_conversation_summaries(SummarySource::Navigation)
    }

    pub fn list_conversation_navigation_page(
        &self,
        archived: bool,
        after: Option<ConversationCursor>,
    ) -> Result<Vec<ConversationSummary>, String> {
        if let Some(cursor) = &after {
            validate_id(&cursor.id)?;
        }
        self.navigation_page(archived, after)
    }

    fn list_conversation_summaries(
        &self,
        source: SummarySource,
    ) -> Result<Vec<ConversationSummary>, String> {
        let Some(root) = self.conversations_directory(false)? else {
            return Ok(Vec::new());
        };
        let mut summaries = Vec::new();
        for entry in root.entries().map_err(|_| STORAGE)? {
            let entry = entry.map_err(|_| STORAGE)?;
            let name = entry.file_name();
            let Some(id) = name.to_str().filter(|id| validate_id(id).is_ok()) else {
                continue;
            };
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => (),
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(STORAGE.into()),
            }
            let (metadata, archived) = match source {
                SummarySource::Navigation => {
                    let _lock = self.lock_conversation(false)?;
                    let archived = self.conversation_archived_unlocked(id);
                    let Ok(Some(metadata)) = self.read_conversation_metadata_unlocked(id) else {
                        continue;
                    };
                    (metadata, archived?)
                }
                SummarySource::History => {
                    let context = {
                        let _lock = self.lock_conversation(false)?;
                        let Ok(Some(context)) = self.read_conversation_context_unlocked(id) else {
                            continue;
                        };
                        context
                    };
                    if context.project_record().is_err() {
                        continue;
                    }
                    (context.metadata, false)
                }
            };
            summaries.extend(ConversationSummary::from_metadata(metadata, archived));
        }
        summaries.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(summaries)
    }
    pub fn create_conversation(&self, id: &str, title: &str) -> Result<ConversationRecord, String> {
        self.create_prepared_conversation(id, title, None, String::new(), None, None)
    }
    pub fn create_conversation_with_draft(
        &self,
        id: &str,
        title: &str,
        draft: String,
        runtime: crate::conversation_runtime::Runtime,
        development: Option<Development>,
        development_paused: bool,
    ) -> Result<ConversationRecord, String> {
        if (development_paused && development.is_none())
            || development
                .as_ref()
                .is_some_and(|d| d.version != Some(2) || d.origin_conversation_id.is_some())
        {
            return Err(INVALID.into());
        }
        self.create_prepared_conversation(
            id,
            title,
            None,
            draft,
            development.map(|assignment| (assignment, development_paused)),
            Some(runtime),
        )
    }
    pub fn create_development_conversation(
        &self,
        id: &str,
        plugin_id: &str,
        origin_conversation_id: Option<&str>,
        title: &str,
        assignment: &str,
        context: &str,
    ) -> Result<ConversationRecord, String> {
        if let Some(origin) = origin_conversation_id {
            self.read_conversation_metadata(origin)?.ok_or(CONFLICT)?;
        }
        self.create_prepared_conversation(
            id,
            title,
            None,
            if context.is_empty() {
                assignment.into()
            } else {
                format!("{assignment}\n\n{context}")
            },
            Some((
                Development {
                    version: Some(2),
                    plugin_id: plugin_id.into(),
                    origin_conversation_id: origin_conversation_id.map(str::to_owned),
                },
                false,
            )),
            None,
        )
    }
    pub fn create_assignment_conversation(
        &self,
        id: &str,
        initial_plugin_id: Option<&str>,
        origin_conversation_id: Option<&str>,
        title: &str,
        assignment: &str,
        context: &str,
    ) -> Result<ConversationRecord, String> {
        if let Some(origin) = origin_conversation_id {
            self.read_conversation_metadata(origin)?.ok_or(CONFLICT)?;
        }
        self.create_prepared_conversation(
            id,
            title,
            Some(assignment.into()),
            if context.is_empty() {
                assignment.into()
            } else {
                format!("{assignment}\n\n{context}")
            },
            Some((
                Development {
                    version: Some(2),
                    plugin_id: initial_plugin_id.unwrap_or_default().into(),
                    origin_conversation_id: origin_conversation_id.map(str::to_owned),
                },
                false,
            )),
            None,
        )
    }
    fn create_prepared_conversation(
        &self,
        id: &str,
        title: &str,
        title_input: Option<String>,
        draft: String,
        development: Option<(Development, bool)>,
        runtime: Option<crate::conversation_runtime::Runtime>,
    ) -> Result<ConversationRecord, String> {
        validate_id(id)?;
        let mut metadata = ConversationMetadata::new(id, title);
        metadata.title_input = title_input;
        if let Some((d, paused)) = development {
            if d.version != Some(2)
                || (!d.plugin_id.is_empty() && !crate::plugins::valid_id(&d.plugin_id))
                || !Development::supports_conversation_id(id)
                || d.origin_conversation_id.as_deref() == Some(id)
            {
                return Err(INVALID.into());
            }
            if let Some(origin) = &d.origin_conversation_id {
                validate_id(origin)?;
            }
            metadata.development = Some(d);
            if paused {
                metadata.set_active_development(None);
            }
        }
        let runtime = runtime.unwrap_or_default();
        if !runtime.pending.is_empty()
            || !runtime.events.is_empty()
            || !runtime.runs.is_empty()
            || runtime.checkpoint.is_some()
        {
            return Err(INVALID.into());
        }
        if !draft.is_empty()
            || !runtime.draft_attachments.is_empty()
            || !runtime.draft_references.is_empty()
        {
            metadata.legacy_draft = Some(
                json!({"text":draft,"attachments":runtime.draft_attachments,"references":runtime.draft_references}),
            );
        }
        self.create_conversation_metadata(&metadata)?;
        self.read_conversation(id)?.ok_or_else(|| STORAGE.into())
    }
    pub fn read_conversation(&self, id: &str) -> Result<Option<ConversationRecord>, String> {
        self.read_conversation_context(id)?
            .map(|context| self.project_conversation_context(&context))
            .transpose()
    }
    pub fn recover_conversation(&self, id: &str) -> Result<Option<ConversationRecord>, String> {
        self.read_conversation(id)
    }
}

#[cfg(test)]
impl Storage {
    pub(crate) fn persist_runtime_fixture(
        &self,
        record: &ConversationRecord,
        expected_revision: u64,
    ) -> Result<ConversationRecord, String> {
        use crate::conversation_history::HistoryEntry;
        let mut metadata = self
            .read_conversation_metadata(&record.id)?
            .ok_or(CONFLICT)?;
        if metadata.revision != expected_revision {
            return Err(CONFLICT.into());
        }
        metadata.legacy_draft = Some(
            json!({"text":record.draft,"attachments":record.runtime.as_ref().map(|r|r.draft_attachments.clone()).unwrap_or_default(),"references":record.runtime.as_ref().map(|r|r.draft_references.clone()).unwrap_or_default()}),
        );
        metadata = self.update_conversation_metadata(&metadata, expected_revision)?;
        let mut entries = Vec::new();
        let mut parent = None;
        if let Some(runtime) = &record.runtime {
            for pending in &runtime.pending {
                let id = format!("input-{}", pending.id);
                let mut input = serde_json::to_value(pending).map_err(|_| INVALID)?;
                input.as_object_mut().unwrap().remove("text");
                input["state"] = json!("waiting");
                entries.push(HistoryEntry::new(&id,parent,"message",json!({"message":{"role":"user","content":pending.text,"timestamp":pending.timestamp},"input":input})));
                parent = Some(id);
            }
            for run in &runtime.runs {
                let id = format!("run-{}", run.id);
                entries.push(HistoryEntry::new(
                    &id,
                    parent,
                    "run",
                    serde_json::to_value(run).map_err(|_| INVALID)?,
                ));
                parent = Some(id);
            }
            for event in &runtime.events {
                let id = format!("event-{}", event.id);
                entries.push(HistoryEntry::new(
                    &id,
                    parent,
                    "event",
                    serde_json::to_value(event).map_err(|_| INVALID)?,
                ));
                parent = Some(id);
            }
        }
        self.append_conversation_entries(
            &record.id,
            metadata.revision,
            &entries,
            parent.as_deref(),
        )?;
        self.read_conversation(&record.id)?
            .ok_or_else(|| STORAGE.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation_history::HistoryEntry;
    use std::fs;
    fn workspace() -> (tempfile::TempDir, Storage) {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join(".situate")).unwrap();
        let storage = Storage::open(&temp.path().canonicalize().unwrap(), "test").unwrap();
        (temp, storage)
    }
    #[test]
    fn an_oversized_initial_draft_does_not_leave_an_unreadable_directory() {
        let (_root, storage) = workspace();
        let result = storage.create_conversation_with_draft(
            "large",
            "",
            "\n".repeat(34 * 1024),
            Default::default(),
            None,
            false,
        );
        assert_eq!(result.unwrap_err(), "native.ai.conversation.tooLargeToSave");
        assert!(
            storage
                .list_conversations_for_navigation()
                .unwrap()
                .is_empty()
        );
        storage.create_conversation("large", "Notes").unwrap();
    }

    #[test]
    fn creation_listing_drafts_and_metadata_updates_reopen() {
        let (temp, storage) = workspace();
        let record = storage
            .create_conversation_with_draft(
                "one",
                "First",
                "Unsent".into(),
                Default::default(),
                None,
                false,
            )
            .unwrap();
        assert_eq!(record.draft, "Unsent");
        assert_eq!(record.messages, json!([]));
        let mut metadata = storage.read_conversation_metadata("one").unwrap().unwrap();
        metadata.title = "Renamed".into();
        let saved = storage.update_conversation_metadata(&metadata, 0).unwrap();
        assert_eq!(saved.revision, 1);
        assert_eq!(
            storage.update_conversation_metadata(&metadata, 0).unwrap(),
            saved
        );
        let reopened = Storage::open(&temp.path().canonicalize().unwrap(), "test").unwrap();
        assert_eq!(
            reopened.read_conversation("one").unwrap().unwrap().title,
            "Renamed"
        );
        assert_eq!(reopened.list_conversations().unwrap().len(), 1);
        assert!(
            !temp
                .path()
                .join(".situate/native-conversation-one.json")
                .exists()
        );
    }
    #[test]
    fn listing_selects_readable_conversations_without_changing_unrelated_entries() {
        let (temp, storage) = workspace();
        storage.create_conversation("good", "Readable").unwrap();
        storage
            .create_conversation("bad-metadata", "Broken")
            .unwrap();
        storage
            .create_conversation("bad-history", "Broken")
            .unwrap();
        let root = temp.path().join(".situate/conversations");
        let bad_metadata = b"not conversation metadata";
        let bad_history = b"not conversation history\n";
        fs::write(root.join("bad-metadata/metadata.json"), bad_metadata).unwrap();
        fs::write(root.join("bad-history/history.jsonl"), bad_history).unwrap();
        for name in [".DS_Store", "notes.txt", "valid-id"] {
            fs::write(root.join(name), b"unrelated").unwrap();
        }
        fs::create_dir(root.join("empty")).unwrap();
        fs::create_dir(root.join("UPPERCASE")).unwrap();

        let summaries = storage.list_conversations().unwrap();
        assert_eq!(
            summaries
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["good"]
        );
        assert_eq!(
            fs::read(root.join("bad-metadata/metadata.json")).unwrap(),
            bad_metadata
        );
        assert_eq!(
            fs::read(root.join("bad-history/history.jsonl")).unwrap(),
            bad_history
        );
        for name in [".DS_Store", "notes.txt", "valid-id"] {
            assert_eq!(fs::read(root.join(name)).unwrap(), b"unrelated");
        }
        assert!(storage.read_conversation("bad-metadata").is_err());
        assert!(storage.read_conversation("bad-history").is_err());
        storage
            .create_conversation("new", "New conversation")
            .unwrap();
        assert_eq!(storage.list_conversations().unwrap().len(), 2);
    }

    #[test]
    fn identical_first_messages_and_titles_reopen_as_independent_chats() {
        let (temp, storage) = workspace();
        let prompt = "Review the garden plan";
        for id in ["one", "two"] {
            storage.create_conversation(id, prompt).unwrap();
            let entry = HistoryEntry::new(
                "input",
                None,
                "message",
                json!({"message":{"role":"user","content":prompt,"timestamp":1}}),
            );
            storage
                .append_conversation_entries(id, 0, &[entry], Some("input"))
                .unwrap();
        }
        drop(storage);
        let reopened = Storage::open(&temp.path().canonicalize().unwrap(), "test").unwrap();
        let rows = reopened
            .list_conversation_navigation_page(false, None)
            .unwrap();
        assert_eq!(
            rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            ["one", "two"]
        );
        assert!(rows.iter().all(|row| row.title == prompt));
        reopened.delete_conversation("two").unwrap();
        let original = reopened.read_conversation("one").unwrap().unwrap();
        assert_eq!(original.messages[0]["content"], prompt);
    }

    #[test]
    fn navigation_pages_use_metadata_and_keep_archive_separate() {
        let (temp, storage) = workspace();
        for number in 0..32 {
            let id = format!("chat-{number:02}");
            storage.create_conversation(&id, &id).unwrap();
        }
        storage
            .create_conversation("archived", "Saved chat")
            .unwrap();
        storage.set_conversation_archived("archived", true).unwrap();
        let mut recent = storage
            .read_conversation_metadata("chat-31")
            .unwrap()
            .unwrap();
        recent.last_user_message_at = Some(42.0);
        storage.update_conversation_metadata(&recent, 0).unwrap();
        for id in ["chat-31", "archived"] {
            fs::write(
                temp.path()
                    .join(format!(".situate/conversations/{id}/history.jsonl")),
                b"broken\n",
            )
            .unwrap();
        }

        let first = storage
            .list_conversation_navigation_page(false, None)
            .unwrap();
        assert_eq!(first.len(), 31);
        assert_eq!(first[0].id, "chat-31");
        assert_eq!(first[29].id, "chat-28");
        assert_eq!(first[30].id, "chat-29");
        storage.delete_conversation("chat-28").unwrap();
        let second = storage
            .list_conversation_navigation_page(
                false,
                Some(ConversationCursor {
                    id: "chat-28".into(),
                    last_user_message_at: None,
                }),
            )
            .unwrap();
        assert_eq!(
            second.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
            ["chat-29", "chat-30"]
        );
        let archived = storage
            .list_conversation_navigation_page(true, None)
            .unwrap();
        assert_eq!(archived.len(), 1);
        assert_eq!(archived[0].title, "Saved chat");
        assert!(storage.read_conversation("archived").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn listing_does_not_follow_conversation_symlinks() {
        use situate_host::unix_test_support::symlink;
        let (temp, storage) = workspace();
        storage.create_conversation("good", "Readable").unwrap();
        let root = temp.path().join(".situate/conversations");
        symlink(root.join("good"), root.join("linked")).unwrap();
        assert_eq!(storage.list_conversations().unwrap().len(), 1);
        assert!(root.join("linked").is_symlink());
    }

    #[test]
    fn listing_reports_failure_to_open_the_conversations_directory() {
        let (temp, storage) = workspace();
        fs::write(
            temp.path().join(".situate/conversations"),
            b"not a directory",
        )
        .unwrap();
        assert_eq!(storage.list_conversations(), Err(STORAGE.into()));
    }

    #[test]
    fn development_identity_is_immutable_and_unsubmitted_assignments_are_hidden() {
        let (_temp, storage) = workspace();
        let id = "00000000-0000-4000-8000-000000000001";
        let record = storage
            .create_assignment_conversation(id, Some("sample"), None, "New", "", "")
            .unwrap();
        assert!(storage.list_conversations().unwrap().is_empty());
        let mut metadata = storage.read_conversation_metadata(id).unwrap().unwrap();
        metadata.development = None;
        assert_eq!(
            storage.update_conversation_metadata(&metadata, 0),
            Err(CONFLICT.into())
        );
        let entry = HistoryEntry::new(
            "input",
            None,
            "message",
            json!({"message":{"role":"user","content":"Build it","timestamp":1}}),
        );
        storage
            .append_conversation_entries(id, 0, &[entry], Some("input"))
            .unwrap();
        assert_eq!(storage.list_conversations().unwrap().len(), 1);
        assert_eq!(
            record.development,
            storage.read_conversation(id).unwrap().unwrap().development
        );
    }
    #[test]
    fn entering_development_preserves_history_and_rejects_stale_metadata_writes() {
        let (_temp, storage) = workspace();
        let id = "00000000-0000-4000-8000-000000000001";
        storage.create_conversation(id, "Garden").unwrap();
        let metadata = storage.read_conversation_metadata(id).unwrap().unwrap();
        let mut entering = metadata.clone();
        entering.development = Some(Development {
            version: Some(2),
            plugin_id: "sample".into(),
            origin_conversation_id: None,
        });
        assert_eq!(
            storage.update_conversation_metadata(&entering, metadata.revision),
            Err(CONFLICT.into())
        );
        let entry = HistoryEntry::new(
            "input",
            None,
            "message",
            json!({"message":{"role":"user","content":"Build it","timestamp":1}}),
        );
        let mut stale = storage
            .append_conversation_entries(id, metadata.revision, &[entry], Some("input"))
            .unwrap();
        let mut entering = stale.clone();
        entering.development = Some(Development {
            version: Some(2),
            plugin_id: String::new(),
            origin_conversation_id: None,
        });
        storage
            .update_conversation_metadata(&entering, entering.revision)
            .unwrap();
        stale.title = "A stale title".into();
        assert_eq!(
            storage.update_conversation_metadata(&stale, stale.revision),
            Err(CONFLICT.into())
        );
        let record = storage.read_conversation(id).unwrap().unwrap();
        assert_eq!(record.title, "Garden");
        assert_eq!(record.development, entering.development);
        assert_eq!(record.messages[0]["content"], "Build it");
    }
    #[test]
    fn creating_a_chat_with_a_paused_assignment_retains_its_named_plugin() {
        let (_temp, storage) = workspace();
        let id = "00000000-0000-4000-8000-000000000001";
        let assignment = Development {
            version: Some(2),
            plugin_id: "sample".into(),
            origin_conversation_id: None,
        };
        let record = storage
            .create_conversation_with_draft(
                id,
                "Review",
                "What does this plugin do?".into(),
                Default::default(),
                Some(assignment.clone()),
                true,
            )
            .unwrap();
        assert_eq!(record.development.as_ref(), Some(&assignment));
        assert_eq!(record.draft, "What does this plugin do?");
        let metadata = storage.read_conversation_metadata(id).unwrap().unwrap();
        assert_eq!(metadata.development.as_ref(), Some(&assignment));
        assert!(metadata.active_development().is_none());
    }
    #[test]
    fn pausing_an_assignment_preserves_its_origin_and_plugin_through_reopen() {
        let (_temp, storage) = workspace();
        let id = "00000000-0000-4000-8000-000000000001";
        storage.create_conversation("origin", "Garden").unwrap();
        storage
            .create_assignment_conversation(
                id,
                Some("sample"),
                Some("origin"),
                "Review",
                "Make a view",
                "",
            )
            .unwrap();
        let mut metadata = storage.read_conversation_metadata(id).unwrap().unwrap();
        metadata.set_active_development(None);
        storage
            .update_conversation_metadata(&metadata, metadata.revision)
            .unwrap();

        let mut reopened = storage.read_conversation_metadata(id).unwrap().unwrap();
        assert!(reopened.active_development().is_none());
        assert_eq!(
            reopened.extra.get("pluginDevelopmentPaused"),
            Some(&json!(true))
        );
        let assignment = storage
            .read_conversation(id)
            .unwrap()
            .unwrap()
            .development
            .unwrap();
        assert_eq!(assignment.plugin_id, "sample");
        assert_eq!(assignment.origin_conversation_id.as_deref(), Some("origin"));

        reopened.set_active_development(Some(assignment.clone()));
        storage
            .update_conversation_metadata(&reopened, reopened.revision)
            .unwrap();
        let resumed = storage.read_conversation_metadata(id).unwrap().unwrap();
        assert_eq!(resumed.active_development(), Some(&assignment));
        assert!(!resumed.extra.contains_key("pluginDevelopmentPaused"));
    }
    #[test]
    fn invalid_ids_and_development_metadata_do_not_create_paths() {
        let (_temp, storage) = workspace();
        for id in [
            "",
            ".",
            "..",
            "../outside",
            "UPPER",
            "a/b",
            "a\\b",
            "ümlaut",
        ] {
            assert!(storage.create_conversation(id, "Title").is_err());
            assert!(storage.read_conversation(id).is_err());
        }
        assert!(
            storage
                .create_development_conversation("not-a-uuid", "sample", None, "Title", "", "")
                .is_err()
        );
        assert!(
            storage
                .create_development_conversation(
                    "00000000-0000-4000-8000-000000000001",
                    "../outside",
                    None,
                    "Title",
                    "",
                    ""
                )
                .is_err()
        );
    }
    #[test]
    fn recovery_preserves_original_run_state_without_mutating_or_replaying() {
        let (temp, storage) = workspace();
        storage.create_conversation("one", "Work").unwrap();
        let run = HistoryEntry::new(
            "run",
            None,
            "run",
            json!({"id":"run-1","state":"running","startedAt":1}),
        );
        let call = HistoryEntry::new(
            "call",
            Some("run".into()),
            "event",
            json!({"id":"call-1","runId":"run-1","sequence":1,"type":"tool_intent","data":{"name":"write","args":{"path":"note.md"}}}),
        );
        storage
            .append_conversation_entries("one", 0, &[run, call], Some("call"))
            .unwrap();
        let before =
            fs::read(temp.path().join(".situate/conversations/one/history.jsonl")).unwrap();
        let recovered = storage.recover_conversation("one").unwrap().unwrap();
        assert_eq!(recovered.revision, 1);
        assert_eq!(recovered.runtime.unwrap().runs[0].state, "running");
        assert_eq!(
            fs::read(temp.path().join(".situate/conversations/one/history.jsonl")).unwrap(),
            before
        );
        assert!(!temp.path().join("note.md").exists());
    }
}
