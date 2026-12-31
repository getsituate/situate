use super::*;
use crate::{
    attachment::{self, AttachmentRef},
    conversation_runtime::{Event, Run},
    portable_json::{Budget, Limits, Record, field},
    reference_storage::LocalReference,
};
use serde::de::{DeserializeSeed, Error as _, MapAccess, SeqAccess, Visitor};
use std::{collections::btree_map::Entry, fmt, io};

#[path = "conversation_history_portable/addition.rs"]
mod addition;
pub(crate) use addition::{Addition, conversation_addition};
#[cfg(any(target_vendor = "apple", windows))]
pub(crate) use addition::{Continuation, UpdatePolicy, history_extension};

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) type ChangeStamp =
    <situate_host::SyncStorage as situate_host::SyncStorageHost>::ChangeStamp;

#[cfg(any(target_vendor = "apple", windows))]
fn checked_record(dir: &Dir, name: &str) -> io::Result<Option<cap_std::fs::File>> {
    use cap_fs_ext::MetadataExt;

    let Some(file) = super::file(dir, name, false, false).map_err(io::Error::other)? else {
        return Ok(None);
    };
    let metadata = file.metadata()?;
    if metadata.nlink() != 1 || situate_host::fs::executable(&metadata) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(file))
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn record_stamp(
    dir: &Dir,
    name: &str,
) -> io::Result<Option<(ChangeStamp, cap_std::fs::Metadata)>> {
    use situate_host::{SyncStorage, SyncStorageHost};
    checked_record(dir, name)?
        .map(|file| {
            let metadata = file.metadata()?;
            Ok((SyncStorage::change_stamp(&file.into_std())?, metadata))
        })
        .transpose()
}

// Only the inline JSON bundle holds every payload in memory.
const MAX_RECORDS: usize = 64;
const MAX_V1_ENTRIES: usize = 1024;
const MAX_JSON_VALUES: usize = 128 * 1024;
pub(super) const MAX_METADATA: usize = 64 * 1024;
// Only the conversation and its origin can expand from 1 to 64 bytes on disk.
pub(super) const MAX_LOCAL_METADATA: usize = MAX_METADATA + 2 * (64 - 1);
const MAX_HISTORY: usize = 4 * 1024 * 1024;
const MAX_ATTACHMENT_METADATA: usize = 4096;
const MAX_TOTAL: usize = 12 * 1024 * 1024;

#[derive(Serialize, PartialEq, Eq)]
pub(crate) struct Records {
    // Distinguish an empty store from an uninitialized store.
    conversations: Option<Vec<Conversation>>,
    attachments: Vec<Attachment>,
}

#[derive(Serialize, PartialEq, Eq)]
struct Conversation {
    id: String,
    metadata: String,
    history: String,
    archive: Option<bool>,
}

#[derive(Serialize, PartialEq, Eq)]
struct Attachment {
    id: String,
    metadata: String,
    bytes: Vec<u8>,
}

impl<'de> Deserialize<'de> for Records {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        Budget::new(Limits {
            records: MAX_RECORDS,
            bytes: MAX_TOTAL,
        })
        .object(decoder)
    }
}

impl Record for Records {
    fn read<'de, A: MapAccess<'de>>(mut map: A, budget: &mut Budget) -> Result<Self, A::Error> {
        #[derive(Deserialize)]
        #[serde(field_identifier, rename_all = "snake_case")]
        enum Key {
            Conversations,
            Attachments,
        }
        let (mut conversations, mut attachments) = (None, None);
        while let Some(key) = map.next_key()? {
            match key {
                Key::Conversations => {
                    field(&mut conversations, &mut map, "conversations", |map| {
                        map.next_value_seed(budget.optional_list())
                    })?
                }
                Key::Attachments => field(&mut attachments, &mut map, "attachments", |map| {
                    map.next_value_seed(budget.list())
                })?,
            }
        }
        Ok(Self {
            conversations: conversations.ok_or_else(|| A::Error::missing_field("conversations"))?,
            attachments: attachments.ok_or_else(|| A::Error::missing_field("attachments"))?,
        })
    }
}

impl Record for Conversation {
    fn read<'de, A: MapAccess<'de>>(mut map: A, budget: &mut Budget) -> Result<Self, A::Error> {
        #[derive(Deserialize)]
        #[serde(field_identifier, rename_all = "snake_case")]
        enum Key {
            Id,
            Metadata,
            History,
            Archive,
        }
        let (mut id, mut metadata, mut history, mut archive) = (None, None, None, None);
        while let Some(key) = map.next_key()? {
            match key {
                Key::Id => field(&mut id, &mut map, "id", |map| {
                    map.next_value_seed(budget.name(64))
                })?,
                Key::Metadata => field(&mut metadata, &mut map, "metadata", |map| {
                    map.next_value_seed(budget.text(MAX_METADATA))
                })?,
                Key::History => field(&mut history, &mut map, "history", |map| {
                    map.next_value_seed(budget.text(MAX_HISTORY))
                })?,
                Key::Archive => field(&mut archive, &mut map, "archive", |map| {
                    let value: Option<bool> = map.next_value()?;
                    budget.charge(value.map_or(0, |archived| if archived { 4 } else { 5 }))?;
                    Ok(value)
                })?,
            }
        }
        Ok(Self {
            id: id.ok_or_else(|| A::Error::missing_field("id"))?,
            metadata: metadata.ok_or_else(|| A::Error::missing_field("metadata"))?,
            history: history.ok_or_else(|| A::Error::missing_field("history"))?,
            archive: archive.ok_or_else(|| A::Error::missing_field("archive"))?,
        })
    }
}

impl Record for Attachment {
    fn read<'de, A: MapAccess<'de>>(mut map: A, budget: &mut Budget) -> Result<Self, A::Error> {
        #[derive(Deserialize)]
        #[serde(field_identifier, rename_all = "snake_case")]
        enum Key {
            Id,
            Metadata,
            Bytes,
        }
        let (mut id, mut metadata, mut bytes) = (None, None, None);
        while let Some(key) = map.next_key()? {
            match key {
                Key::Id => field(&mut id, &mut map, "id", |map| {
                    map.next_value_seed(budget.name(48))
                })?,
                Key::Metadata => field(&mut metadata, &mut map, "metadata", |map| {
                    map.next_value_seed(budget.text(MAX_ATTACHMENT_METADATA))
                })?,
                Key::Bytes => field(&mut bytes, &mut map, "bytes", |map| {
                    map.next_value_seed(budget.bytes(attachment::MAX_ATTACHMENT_BYTES))
                })?,
            }
        }
        Ok(Self {
            id: id.ok_or_else(|| A::Error::missing_field("id"))?,
            metadata: metadata.ok_or_else(|| A::Error::missing_field("metadata"))?,
            bytes: bytes.ok_or_else(|| A::Error::missing_field("bytes"))?,
        })
    }
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Unsupported portable conversation records",
    )
}

fn validate_portable_id(id: &str) -> io::Result<()> {
    validate_id(id).map_err(|_| invalid())?;
    if matches!(id, "aux" | "con" | "nul" | "prn")
        || ["com", "lpt"].iter().any(|prefix| {
            id.strip_prefix(prefix)
                .is_some_and(|suffix| matches!(suffix.as_bytes(), [b'0'..=b'9']))
        })
    {
        return Err(invalid());
    }
    Ok(())
}

fn charge(remaining: &mut usize, bytes: usize) -> io::Result<()> {
    *remaining = remaining.checked_sub(bytes).ok_or_else(invalid)?;
    Ok(())
}

fn read(dir: &Dir, name: &str, limit: usize, remaining: &mut usize) -> io::Result<Vec<u8>> {
    let file = file(dir, name, false, false)
        .map_err(io::Error::other)?
        .ok_or_else(invalid)?;
    let info = file.metadata()?;
    let limit = limit.min(*remaining);
    if situate_host::fs::executable(&info)
        || !situate_host::fs::enforce_single_link_on_write(&file)?
    {
        return Err(invalid());
    }
    if info.len() > limit as u64 {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "Portable conversation record exceeds its limit",
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != info.len() {
        return Err(invalid());
    }
    charge(remaining, bytes.len())?;
    Ok(bytes)
}

fn text(bytes: Vec<u8>) -> io::Result<String> {
    String::from_utf8(bytes).map_err(|_| invalid())
}

#[cfg(any(target_vendor = "apple", windows))]
#[path = "conversation_history_portable/fork.rs"]
pub(crate) mod fork;
#[path = "conversation_history_portable/graph.rs"]
mod graph;
#[path = "conversation_history_portable/identities.rs"]
pub(crate) mod identities;
#[path = "conversation_history_portable/stream.rs"]
pub(crate) mod stream;
#[path = "conversation_history_portable/work_history.rs"]
mod work_history;
pub(super) use work_history::checkpoint;

pub(crate) fn portable_root(storage: &Storage) -> io::Result<Option<Dir>> {
    let mut has_conversations = false;
    for entry in storage.dir.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "conversations" if name == lower => has_conversations = true,
            "conversations" => return Err(invalid()),
            "conversations.lock" | "attachments.lock" => {
                if name != lower || !entry.file_type()?.is_file() {
                    return Err(invalid());
                }
            }
            _ if lower
                .strip_prefix("native-conversation-")
                .and_then(|name| name.strip_suffix(".json"))
                .is_some_and(|id| validate_id(id).is_ok()) =>
            {
                return Err(invalid());
            }
            _ => {}
        }
    }
    let root = storage
        .conversations_directory(false)
        .map_err(io::Error::other)?;
    if has_conversations != root.is_some() {
        return Err(invalid());
    }
    Ok(root)
}

fn portable_ids(root: &Dir, limit: usize) -> io::Result<Vec<String>> {
    let mut ids = Vec::new();
    for entry in root.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str().filter(|id| validate_id(id).is_ok()) else {
            continue;
        };
        if entry.file_type()?.is_file() {
            continue;
        }
        if ids.len() == limit {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "Too many portable conversations",
            ));
        }
        validate_portable_id(id)?;
        ids.push(id.to_owned());
    }
    ids.sort_unstable();
    Ok(ids)
}

fn read_conversation(root: &Dir, id: &str, remaining: &mut usize) -> io::Result<Conversation> {
    let dir = open_dir(root, id, false)
        .map_err(io::Error::other)?
        .ok_or_else(invalid)?;
    Conversation::read(id, &dir, remaining)
}

fn read_attachment(
    storage: &Storage,
    id: String,
    expected: &AttachmentUse,
    remaining: &mut usize,
) -> io::Result<Attachment> {
    let metadata = text(read(
        &storage.dir,
        &format!("attachment-{id}.json"),
        MAX_ATTACHMENT_METADATA,
        remaining,
    )?)?;
    let bytes = read(
        &storage.dir,
        &format!("attachment-{id}.bin"),
        attachment::MAX_ATTACHMENT_BYTES,
        remaining,
    )?;
    let attachment = Attachment {
        id,
        metadata,
        bytes,
    };
    if !expected.matches(&attachment.reference()?) {
        return Err(invalid());
    }
    Ok(attachment)
}

impl Records {
    pub(crate) fn capture(storage: &Storage) -> io::Result<Self> {
        let mut remaining = MAX_TOTAL;
        let conversations = portable_root(storage)?
            .map(|root| {
                portable_ids(&root, MAX_RECORDS)?
                    .iter()
                    .map(|id| read_conversation(&root, id, &mut remaining))
                    .collect::<io::Result<Vec<_>>>()
            })
            .transpose()?;
        let mut references = Attachments::new();
        let conversation_records = conversations.as_deref().unwrap_or_default();
        for conversation in conversation_records {
            conversation.validate(&mut references)?;
        }
        if conversation_records.len() + references.len() > MAX_RECORDS {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "Too many portable conversation records",
            ));
        }
        let attachments = references
            .into_iter()
            .map(|(id, expected)| read_attachment(storage, id, &expected, &mut remaining))
            .collect::<io::Result<_>>()?;
        Ok(Self {
            conversations,
            attachments,
        })
    }

    pub(crate) fn validate(&self) -> io::Result<()> {
        let conversations = self.conversations.as_deref().unwrap_or_default();
        if conversations.len() > MAX_RECORDS
            || self.attachments.len() > MAX_RECORDS
            || conversations.windows(2).any(|p| p[0].id >= p[1].id)
            || self.attachments.windows(2).any(|p| p[0].id >= p[1].id)
        {
            return Err(invalid());
        }
        let mut remaining = MAX_TOTAL;
        let mut attachments = BTreeMap::new();
        for record in &self.attachments {
            charge(&mut remaining, record.metadata.len() + record.bytes.len())?;
            let reference = record.reference()?;
            attachments.insert(record.id.as_str(), reference);
        }
        let mut references = Attachments::new();
        for record in conversations {
            charge(
                &mut remaining,
                record.metadata.len()
                    + record.history.len()
                    + record
                        .archive
                        .map_or(0, |archived| if archived { 4 } else { 5 }),
            )?;
            record.validate(&mut references)?;
        }
        if references.len() != attachments.len()
            || references.iter().any(|(id, expected)| {
                !attachments
                    .get(id.as_str())
                    .is_some_and(|actual| expected.matches(actual))
            })
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(crate) fn write_to_fresh_stage(&self, storage: &Storage) -> io::Result<()> {
        self.validate()?;
        if storage.dir.entries()?.next().is_some() {
            return Err(invalid());
        }
        for record in &self.attachments {
            storage
                .write_attachment_record(
                    &record.reference()?,
                    record.metadata.as_bytes(),
                    &record.bytes,
                )
                .map_err(io::Error::other)?;
        }
        if let Some(conversations) = &self.conversations {
            storage
                .conversations_directory(true)
                .map_err(io::Error::other)?;
            for record in conversations {
                record
                    .write_to_fresh_stage(storage)
                    .map_err(io::Error::other)?;
            }
        }
        Ok(())
    }
}

impl Attachment {
    fn reference(&self) -> io::Result<AttachmentRef> {
        if self.metadata.len() > MAX_ATTACHMENT_METADATA {
            return Err(invalid());
        }
        attachment::validate_record(&self.id, self.metadata.as_bytes(), &self.bytes)
            .map_err(|_| invalid())
    }
}

type Attachments = BTreeMap<String, AttachmentUse>;

struct AttachmentUse {
    mime: String,
    metadata: Option<AttachmentRef>,
}

impl AttachmentUse {
    fn matches(&self, actual: &AttachmentRef) -> bool {
        self.mime == actual.mime_type
            && self
                .metadata
                .as_ref()
                .is_none_or(|expected| actual == expected)
    }
}

fn read_archive(dir: &Dir, remaining: &mut usize) -> io::Result<Option<bool>> {
    match dir.symlink_metadata(ARCHIVE) {
        Ok(_) => Ok(Some(match read(dir, ARCHIVE, 5, remaining)?.as_slice() {
            b"true" => true,
            b"false" => false,
            _ => return Err(invalid()),
        })),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn validate_metadata(
    id: &str,
    record: &str,
    attachments: &mut Attachments,
    work_history: bool,
    values: &mut usize,
) -> io::Result<ConversationMetadata> {
    validate_portable_id(id)?;
    if record.len() > MAX_METADATA {
        return Err(invalid());
    }
    let value = parse(record, values)?;
    let mut metadata_keys = vec![
        "version",
        "id",
        "title",
        "titleInput",
        "revision",
        "selectedEntryId",
        "messageCount",
        "eventCount",
        "lastUserMessageAt",
        "legacyDraft",
    ];
    if work_history {
        metadata_keys.extend(["development", "pluginDevelopmentPaused", "replyEntryId"]);
        if let Some(reply) = value.get("replyEntryId")
            && !reply.as_str().is_some_and(reply_id)
        {
            return Err(invalid());
        }
        work_history::validate_development(&value)?;
    }
    keys(&value, &metadata_keys)?;
    if ["selectedEntryId", "messageCount", "eventCount"]
        .iter()
        .any(|key| value.get(*key).is_none())
    {
        return Err(invalid());
    }
    let mut metadata: ConversationMetadata =
        serde_json::from_value(value).map_err(|_| invalid())?;
    if metadata.version != 3
        || metadata.id != id
        || metadata
            .last_user_message_at
            .is_some_and(|at| !at.is_finite() || at < 0.0)
    {
        return Err(invalid());
    }
    if let Some(draft) = &metadata.legacy_draft {
        keys(draft, &["text", "attachments", "references"])?;
        if !draft["text"].is_string() {
            return Err(invalid());
        }
        check_attachments(draft, attachments)?;
    }
    metadata_references(&mut metadata, "portable-validation", false).map_err(|_| invalid())?;
    Ok(metadata)
}

fn validate_line(
    value: Value,
    graph: &mut graph::Graph,
    attachments: &mut Attachments,
    work_history: bool,
    local: bool,
) -> io::Result<()> {
    keys(&value, &["version", "id", "parentId", "type", "data"])?;
    if value.get("parentId").is_none() {
        return Err(invalid());
    }
    let mut entry: HistoryEntry = serde_json::from_value(value).map_err(|_| invalid())?;
    if entry.version != 1 || !entry_identity(&entry.id) {
        return Err(invalid());
    }
    let mut links = graph.links();
    if local && work_history::local_marker(&entry)? {
        let proof = links.finish();
        return graph.insert(entry, proof);
    }
    if !work_history || !work_history::validate_entry(&mut entry, &mut links, attachments)? {
        validate_entry(&mut entry, &mut links, attachments)?;
    }
    let proof = links.finish();
    graph.insert(entry, proof)
}

fn verify_graph(graph: &graph::Graph, metadata: &ConversationMetadata) -> io::Result<()> {
    if let Some(reply) = metadata.reply_entry_id() {
        graph.verify_reply(metadata.selected_entry_id.as_deref(), reply)?;
    }
    graph.verify(
        metadata.selected_entry_id.as_deref(),
        metadata.message_count,
        metadata.event_count,
    )
}

fn write_metadata(dir: &Dir, metadata: &str, archive: Option<bool>) -> Result<(), String> {
    replace_metadata_bytes(dir, metadata.as_bytes())?;
    if let Some(archived) = archive {
        replace_archive(dir, if archived { b"true" } else { b"false" })?;
    }
    Ok(())
}

impl Conversation {
    fn read(id: &str, dir: &Dir, remaining: &mut usize) -> io::Result<Self> {
        Ok(Self {
            id: id.into(),
            archive: read_archive(dir, remaining)?,
            metadata: text(read(dir, "metadata.json", MAX_METADATA, remaining)?)?,
            history: text(read(dir, "history.jsonl", MAX_HISTORY, remaining)?)?,
        })
    }

    fn validate(&self, attachments: &mut Attachments) -> io::Result<()> {
        if self.history.len() > MAX_HISTORY
            || (!self.history.is_empty() && !self.history.ends_with('\n'))
        {
            return Err(invalid());
        }
        let mut values = MAX_JSON_VALUES;
        let metadata =
            validate_metadata(&self.id, &self.metadata, attachments, false, &mut values)?;
        let mut graph = graph::Graph::default();
        for (index, line) in self.history.split_terminator('\n').enumerate() {
            if index == MAX_V1_ENTRIES {
                return Err(invalid());
            }
            validate_line(
                parse(line, &mut values)?,
                &mut graph,
                attachments,
                false,
                false,
            )?;
        }
        verify_graph(&graph, &metadata)
    }

    fn write_to_fresh_stage(&self, storage: &Storage) -> Result<(), String> {
        let dir = storage.conversation_dir(&self.id, true)?.ok_or(STORAGE)?;
        let mut history = file(&dir, "history.jsonl", true, true)?.ok_or(STORAGE)?;
        // Replay would change revision and selection, or normalize retained fields.
        append_lines(&mut history, &[self.history.as_bytes()])?;
        history.sync_all().map_err(|_| DURABILITY)?;
        write_metadata(&dir, &self.metadata, self.archive)
    }
}

fn validate_entry(
    entry: &mut HistoryEntry,
    links: &mut graph::Links<'_>,
    attachments: &mut Attachments,
) -> io::Result<()> {
    let data = &entry.data;
    match entry.kind.as_str() {
        "message" => {
            keys(data, &["message", "input"])?;
            let message = &data["message"];
            let user = message["role"] == "user";
            if !user && (message["role"] != "assistant" || message["stopReason"] == "toolUse") {
                return Err(invalid());
            }
            keys(
                message,
                &[
                    "role",
                    "content",
                    "timestamp",
                    "usage",
                    "stopReason",
                    "endTurn",
                    "durationMs",
                ],
            )?;
            crate::conversation::validate(&Value::Array(vec![message.clone()]))
                .map_err(|_| invalid())?;
            if let Some(blocks) = message["content"].as_array() {
                for block in blocks {
                    match block["type"].as_str() {
                        Some("text") => keys(block, &["type", "text"])?,
                        Some("image") if user => {
                            let id = block["data"]
                                .as_str()
                                .and_then(|value| value.strip_prefix("attachment:"))
                                .ok_or_else(invalid)?;
                            require_attachment(
                                attachments,
                                id,
                                block["mimeType"].as_str().ok_or_else(invalid)?,
                                None,
                            )?;
                        }
                        _ => return Err(invalid()),
                    }
                }
            }
            if let Some(input) = data.get("input") {
                keys(
                    input,
                    &[
                        "id",
                        "kind",
                        "state",
                        "attachments",
                        "references",
                        "timestamp",
                    ],
                )?;
                if !user
                    || !input["id"].as_str().is_some_and(entry_identity)
                    || !matches!(input["kind"].as_str(), Some("steering" | "followUp"))
                    || !matches!(input["state"].as_str(), Some("waiting" | "pending"))
                    || !input["timestamp"].is_u64()
                    || !input["attachments"].is_array()
                {
                    return Err(invalid());
                }
                check_attachments(input, attachments)?;
            }
        }
        "inputStatus" => {
            keys(data, &["inputId", "state"])?;
            if !data["inputId"].as_str().is_some_and(entry_identity)
                || !matches!(
                    data["state"].as_str(),
                    Some("waiting" | "pending" | "consumed" | "recalled" | "cancelled")
                )
            {
                return Err(invalid());
            }
            links.require_input(&data["inputId"], false)?;
        }
        "action" => check_action_receipt(data, links)?,
        "run" => check_run(data)?,
        "event" => check_event(entry, links)?,
        "legacy" if *data == serde_json::json!({"scope":"record","field":"version","value":2}) => {}
        _ => return Err(invalid()),
    }
    entry_references(entry, "portable-validation", false).map_err(|_| invalid())
}

fn check_action_receipt(data: &Value, links: &mut graph::Links<'_>) -> io::Result<()> {
    keys(data, &["actionId", "action", "inputEntryId"])?;
    if !data["actionId"].as_str().is_some_and(entry_identity) {
        return Err(invalid());
    }
    let action = &data["action"];
    if action
        .get("version")
        .is_some_and(|version| version.as_u64() != Some(1))
    {
        return Err(invalid());
    }
    links.unique_action();
    match action["type"].as_str() {
        Some(kind @ ("enqueue" | "submit")) => {
            let input_kind = if kind == "enqueue" {
                keys(action, &["version", "type", "kind", "timestamp"])?;
                action["kind"].as_str().ok_or_else(invalid)?
            } else {
                keys(action, &["version", "type", "timestamp"])?;
                "steering"
            };
            links.original_input(
                &data["inputEntryId"],
                &data["actionId"],
                Some(input_kind),
                &action["timestamp"],
            )
        }
        Some("recall") if data.get("inputEntryId").is_none() => keys(action, &["version", "type"]),
        _ => Err(invalid()),
    }
}

fn check_run(data: &Value) -> io::Result<()> {
    keys(
        data,
        &["id", "state", "startedAt", "endedAt", "usage", "references"],
    )?;
    let run: Run<LocalReference> = serde_json::from_value(data.clone()).map_err(|_| invalid())?;
    if !entry_identity(&run.id)
        || !run_state(&run.state)
        || run.ended_at.is_some_and(|ended| ended < run.started_at)
        || run.references.len() > 32
    {
        return Err(invalid());
    }
    for usage in run.usage.iter().flatten() {
        keys(usage, &["kind", "usage", "requestId"])?;
        if !request_kind(&usage["kind"])
            || !local_request_id(&usage["requestId"])
            || !usage.get("usage").is_some_and(crate::conversation::usage)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

fn check_event(entry: &HistoryEntry, links: &mut graph::Links<'_>) -> io::Result<()> {
    keys(&entry.data, &["id", "runId", "sequence", "type", "data"])?;
    let event: Event = serde_json::from_value(entry.data.clone()).map_err(|_| invalid())?;
    if !entry_identity(&event.id) || !entry_identity(&event.run_id) || event.sequence == 0 {
        return Err(invalid());
    }
    let data = &event.data;
    let valid = match event.kind.as_str() {
        "input_accepted" => {
            keys(data, &["inputId"])?;
            links.require_input(&data["inputId"], false)?;
            data["inputId"] == event.run_id
        }
        "work_block_start" => {
            keys(data, &["workId", "startMessageCount", "startedAt"])?;
            data["workId"] == event.run_id
                && data["startMessageCount"].is_u64()
                && data.get("startedAt").is_none_or(Value::is_u64)
        }
        "work_block_end" => {
            keys(
                data,
                &[
                    "workId",
                    "startMessageCount",
                    "messageCount",
                    "durationMs",
                    "outcome",
                ],
            )?;
            let messages = data["messageCount"].as_u64();
            let range = match (data.get("workId"), data.get("startMessageCount")) {
                (None, None) => true,
                (Some(id), Some(start)) => {
                    id == &event.run_id
                        && start
                            .as_u64()
                            .zip(messages)
                            .is_some_and(|(start, end)| start <= end)
                }
                _ => false,
            };
            range
                && messages.is_some()
                && data["durationMs"].is_u64()
                && matches!(
                    data["outcome"].as_str(),
                    Some("complete" | "cancelled" | "error")
                )
        }
        "model_intent" | "model_completed" => {
            let done = event.kind == "model_completed";
            if done {
                keys(data, &["requestId", "kind", "stopReason"])?;
            } else {
                keys(data, &["requestId", "kind"])?;
            }
            local_request_id(&data["requestId"])
                && request_kind(&data["kind"])
                && (!done
                    || matches!(
                        data["stopReason"].as_str(),
                        Some("stop" | "length" | "toolUse" | "error" | "aborted")
                    ))
        }
        "execution_finished" => {
            keys(data, &["state", "error"])?;
            data["state"]
                .as_str()
                .is_some_and(|state| state != "running" && run_state(state))
                && data.get("error").is_some_and(Value::is_null)
        }
        _ => false,
    };
    if !valid {
        return Err(invalid());
    }
    Ok(())
}

fn run_state(state: &str) -> bool {
    matches!(state, "running" | "completed" | "interrupted" | "error")
}

fn request_kind(value: &Value) -> bool {
    matches!(
        value.as_str(),
        Some("main" | "compaction" | "comment" | "title")
    )
}

fn local_request_id(value: &Value) -> bool {
    // The agent assigns these before calling a provider; provider response IDs are not portable.
    let Some(value) = value.as_str() else {
        return false;
    };
    if let Some(serial) = value.strip_prefix("request-") {
        return serial
            .parse::<u64>()
            .is_ok_and(|number| number.to_string() == serial);
    }
    reply_id(value)
}

pub(super) fn reply_id(value: &str) -> bool {
    let Some(id) = value.strip_prefix("entry-") else {
        return false;
    };
    let mut parts = id.split('-');
    [32, 8, 16].into_iter().all(|max| {
        parts.next().is_some_and(|part| {
            !part.is_empty()
                && part.len() <= max
                && part
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
    }) && parts.next().is_none()
}

fn valid_attachment_id(id: &str) -> bool {
    id.len() == 48 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn check_attachments(value: &Value, attachments: &mut Attachments) -> io::Result<()> {
    if let Some(values) = value.get("attachments") {
        for value in values.as_array().ok_or_else(invalid)? {
            let expected: AttachmentRef =
                serde_json::from_value(value.clone()).map_err(|_| invalid())?;
            expected.validate().map_err(|_| invalid())?;
            require_attachment(
                attachments,
                &expected.id,
                &expected.mime_type,
                Some(&expected),
            )?;
        }
    }
    Ok(())
}

fn require_attachment(
    attachments: &mut Attachments,
    id: &str,
    mime: &str,
    metadata: Option<&AttachmentRef>,
) -> io::Result<()> {
    if !valid_attachment_id(id) {
        return Err(invalid());
    }
    // Streaming readers retain references, not attachment bodies. The inline
    // bundle independently limits its combined conversation and image count.
    let at_capacity = attachments.len() >= stream::MAX_ATTACHMENTS;
    match attachments.entry(id.to_owned()) {
        Entry::Vacant(_) if at_capacity => return Err(io::ErrorKind::FileTooLarge.into()),
        Entry::Vacant(slot) => {
            slot.insert(AttachmentUse {
                mime: mime.into(),
                metadata: metadata.cloned(),
            });
        }
        Entry::Occupied(slot) if slot.get().mime == mime => {
            let seen = slot.into_mut();
            if let Some(metadata) = metadata {
                if seen
                    .metadata
                    .as_ref()
                    .is_some_and(|previous| previous != metadata)
                {
                    return Err(invalid());
                }
                seen.metadata = Some(metadata.clone());
            }
        }
        _ => return Err(invalid()),
    }
    Ok(())
}

fn keys(value: &Value, allowed: &[&str]) -> io::Result<()> {
    // Unknown fields stay on the source until their portability can be established.
    value
        .as_object()
        .filter(|object| object.keys().all(|key| allowed.contains(&key.as_str())))
        .map(|_| ())
        .ok_or_else(invalid)
}

fn parse(text: &str, remaining: &mut usize) -> io::Result<Value> {
    let mut decoder = serde_json::Deserializer::from_str(text);
    let value = Strict(remaining)
        .deserialize(&mut decoder)
        .map_err(|_| invalid())?;
    decoder.end().map_err(|_| invalid())?;
    Ok(value)
}

struct Strict<'a>(&'a mut usize);
impl<'de> DeserializeSeed<'de> for Strict<'_> {
    type Value = Value;

    fn deserialize<D: serde::Deserializer<'de>>(self, decoder: D) -> Result<Value, D::Error> {
        *self.0 = self
            .0
            .checked_sub(1)
            .ok_or_else(|| D::Error::custom("conversation JSON exceeds value limit"))?;
        decoder.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Strict<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JSON without duplicate keys")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut source: A) -> Result<Value, A::Error> {
        let mut map = serde_json::Map::new();
        while let Some(key) = source.next_key::<String>()? {
            if map.contains_key(&key) {
                return Err(A::Error::custom("duplicate JSON key"));
            }
            map.insert(key, source.next_value_seed(Strict(self.0))?);
        }
        Ok(Value::Object(map))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut source: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = source.next_element_seed(Strict(self.0))? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }
    fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }
    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }
    fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Value, E> {
        Ok(value.into())
    }
    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(json: &str, records: usize, bytes: usize) -> serde_json::Result<Records> {
        let mut decoder = serde_json::Deserializer::from_str(json);
        let result = Budget::new(Limits { records, bytes }).object(&mut decoder)?;
        decoder.end()?;
        Ok(result)
    }

    #[test]
    fn bounds_both_conversation_lists_and_their_shared_decoded_bytes() {
        let json = r#"{"attachments":[{"id":"a","metadata":"{}","bytes":[10]}],"conversations":[{"id":"b","metadata":"\u03bb","history":"\n","archive":true}]}"#;
        let records = decode(json, 1, 10).unwrap();
        let conversation = &records.conversations.unwrap()[0];
        assert_eq!(conversation.metadata, "λ");
        assert_eq!(conversation.history, "\n");
        assert_eq!(records.attachments[0].bytes, [10]);
        assert!(decode(json, 1, 9).is_err());

        for json in [
            r#"{"conversations":[false],"attachments":[]}"#,
            r#"{"conversations":null,"attachments":[false]}"#,
        ] {
            let error = decode(json, 0, 0).err().unwrap();
            assert!(error.to_string().contains("exceeds record or byte limits"));
        }
        assert!(decode(r#"{"conversations":null,"attachments":[]}"#, 0, 0).is_ok());
    }

    #[test]
    fn nested_metadata_and_history_use_one_value_budget() {
        let mut remaining = 5;
        assert_eq!(
            parse(r#"{"version":3}"#, &mut remaining).unwrap(),
            serde_json::json!({"version":3})
        );
        assert_eq!(
            parse(r#"[true,false]"#, &mut remaining).unwrap(),
            serde_json::json!([true, false])
        );
        assert!(parse("null", &mut remaining).is_err());
        assert!(parse(r#"{"version":3,"version":1}"#, &mut 5).is_err());
    }
}
