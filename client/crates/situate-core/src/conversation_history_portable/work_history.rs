use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::json;

use super::*;

// Keep display and history links, not provider continuation or executable tool payloads.
pub(super) fn project(history: &str) -> io::Result<String> {
    if !history.is_empty() && !history.ends_with('\n') {
        return Err(invalid());
    }
    let mut budget = MAX_JSON_VALUES;
    let mut output = String::new();
    for line in history.split_terminator('\n') {
        let mut value = parse(line, &mut budget)?;
        let mut changed = false;
        match value["type"].as_str() {
            Some("message") => {
                let message = &mut value["data"]["message"];
                match message["role"].as_str() {
                    Some("assistant") => {
                        changed |=
                            remove(message, &["responseId", "rawStopReason", "continuation"])?;
                        if let Some(content) = message["content"].as_array_mut() {
                            for block in content {
                                changed |= remove(
                                    block,
                                    &[
                                        "continuation",
                                        "thinkingSignature",
                                        "textSignature",
                                        "thoughtSignature",
                                    ],
                                )?;
                                if block["type"] == "toolCall" {
                                    changed |= remove(block, &["namespace"])?;
                                    let args =
                                        block["arguments"].as_object_mut().ok_or_else(invalid)?;
                                    changed |= !args.is_empty();
                                    args.clear();
                                } else if block["type"] == "thinking"
                                    && block["redacted"] == true
                                    && block["thinking"] != ""
                                {
                                    block["thinking"] = json!("");
                                    changed = true;
                                }
                            }
                        }
                    }
                    Some("toolResult") => {
                        changed |=
                            remove(message, &["details", "structuredContent", "nestedCalls"])?;
                    }
                    _ => {}
                }
            }
            Some("event") => {
                let event = &mut value["data"];
                let fields: &[&str] = match event["type"].as_str() {
                    Some("tool_intent") => &["args", "definition", "provenance"],
                    Some("tool_execution_start") => &["args"],
                    _ => &[],
                };
                let data = &mut event["data"];
                changed |= remove(data, fields)?;
                if event["type"] == "tool_execution_end" {
                    if let Some(result) = event["data"].get_mut("result") {
                        changed |=
                            remove(result, &["details", "structuredContent", "nestedCalls"])?;
                    }
                } else if event["type"] == "execution_finished"
                    && event["data"]["error"].is_string()
                {
                    event["data"]["error"] = Value::Null;
                    changed = true;
                }
            }
            _ => {}
        }
        if changed {
            output.push_str(&serde_json::to_string(&value).map_err(|_| invalid())?);
        } else {
            output.push_str(line);
        }
        output.push('\n');
        if output.len() > MAX_HISTORY {
            return Err(invalid());
        }
    }
    Ok(output)
}

fn remove(value: &mut Value, fields: &[&str]) -> io::Result<bool> {
    if fields.is_empty() {
        return Ok(false);
    }
    let object = value.as_object_mut().ok_or_else(invalid)?;
    let mut changed = false;
    for key in fields {
        changed |= object.remove(*key).is_some();
    }
    Ok(changed)
}

pub(super) fn validate_development(metadata: &Value) -> io::Result<()> {
    if metadata
        .get("pluginDevelopmentPaused")
        .is_some_and(|paused| !paused.is_boolean())
    {
        return Err(invalid());
    }
    if let Some(value) = metadata.get("development") {
        let development: crate::conversation_store::Development =
            serde_json::from_value(value.clone()).map_err(|_| invalid())?;
        if development.version.is_some_and(|v| !matches!(v, 1 | 2))
            || (!development.plugin_id.is_empty()
                && !crate::plugins::valid_id(&development.plugin_id))
            || development
                .origin_conversation_id
                .as_ref()
                .is_some_and(|id| validate_portable_id(id).is_err())
        {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) fn validate_entry(
    entry: &mut HistoryEntry,
    entries: &Entries,
    attachments: &mut Attachments,
) -> io::Result<bool> {
    let data = &entry.data;
    let recognized = match entry.kind.as_str() {
        "message" if data["message"]["role"] != "user" => message(data, attachments)?,
        "event" => event(entry, entries, attachments)?,
        "action"
            if matches!(
                data["action"]["type"].as_str(),
                Some(
                    "answerQuestion"
                        | "cancel"
                        | "setDevelopmentMode"
                        | "retryPersistence"
                        | "renameTitle"
                )
            ) =>
        {
            keys(data, &["actionId", "action", "inputEntryId"])?;
            if !identity(&data["actionId"]) {
                return Err(invalid());
            }
            let action = &data["action"];
            if action["type"] == "answerQuestion" {
                let original =
                    ancestor(entry, entries, &data["inputEntryId"]).ok_or_else(invalid)?;
                if original.kind != "message"
                    || original.data["input"]["id"] != data["actionId"]
                    || original.data["input"]["timestamp"] != action["timestamp"]
                {
                    return Err(invalid());
                }
            } else if data.get("inputEntryId").is_some() {
                return Err(invalid());
            }
            action_shape(action, attachments, false)?;
            true
        }
        "compaction" => {
            keys(data, &["firstKeptEntryId", "summary", "runId"])?;
            let kept = &data["firstKeptEntryId"];
            if !data["summary"].is_string()
                || !identity(&data["runId"])
                || (kept != &entry.id && ancestor(entry, entries, kept).is_none())
            {
                return Err(invalid());
            }
            true
        }
        "legacy" if data["scope"] == "runtime" && data["field"] == "pending" => {
            keys(data, &["scope", "field", "index", "value"])?;
            let pending = &data["value"];
            keys(
                pending,
                &[
                    "id",
                    "kind",
                    "state",
                    "text",
                    "timestamp",
                    "attachments",
                    "references",
                ],
            )?;
            if !identity(&pending["id"])
                || !pending["timestamp"].is_u64()
                || !matches!(pending["kind"].as_str(), Some("steering" | "followUp"))
                || !matches!(
                    pending["state"].as_str(),
                    Some("pending" | "waiting" | "consumed" | "recalled" | "cancelled")
                )
                || data.get("index").is_some_and(|index| !index.is_u64())
            {
                return Err(invalid());
            }
            input_payload(pending, attachments)?;
            true
        }
        _ => false,
    };
    if recognized {
        entry_references(entry, "portable-validation", false).map_err(|_| invalid())?;
    }
    Ok(recognized)
}

fn message(data: &Value, attachments: &mut Attachments) -> io::Result<bool> {
    keys(data, &["message"])?;
    let message = &data["message"];
    let assistant = match message["role"].as_str() {
        Some("assistant") => {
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
            true
        }
        Some("toolResult") => {
            keys(
                message,
                &[
                    "role",
                    "content",
                    "timestamp",
                    "toolCallId",
                    "toolName",
                    "isError",
                    "durationMs",
                    "usage",
                ],
            )?;
            if !identity(&message["toolCallId"]) || !identity(&message["toolName"]) {
                return Err(invalid());
            }
            false
        }
        _ => return Err(invalid()),
    };
    crate::conversation::validate(&json!([message])).map_err(|_| invalid())?;
    for block in message["content"].as_array().ok_or_else(invalid)? {
        match block["type"].as_str() {
            Some("text") => keys(block, &["type", "text"])?,
            Some("toolCall") if assistant => {
                keys(block, &["type", "id", "name", "arguments"])?;
                if !identity(&block["id"])
                    || !identity(&block["name"])
                    || !block["arguments"].as_object().is_some_and(|a| a.is_empty())
                {
                    return Err(invalid());
                }
            }
            Some("thinking") if assistant => {
                keys(block, &["type", "thinking", "redacted"])?;
                if block["redacted"] == true && block["thinking"] != "" {
                    return Err(invalid());
                }
            }
            Some("image") if !assistant => check_image(block, attachments)?,
            _ => return Err(invalid()),
        }
    }
    Ok(true)
}

fn check_image(block: &Value, attachments: &mut Attachments) -> io::Result<()> {
    keys(block, &["type", "data", "mimeType"])?;
    let mime = block["mimeType"].as_str().ok_or_else(invalid)?;
    let bytes = block["data"].as_str().ok_or_else(invalid)?;
    if let Some(id) = bytes.strip_prefix("attachment:") {
        return require_attachment(attachments, id, mime, None);
    }
    let bytes = STANDARD.decode(bytes).map_err(|_| invalid())?;
    let valid = match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        _ => false,
    };
    if !valid || bytes.len() > attachment::MAX_ATTACHMENT_BYTES {
        return Err(invalid());
    }
    Ok(())
}

fn event(
    entry: &HistoryEntry,
    entries: &Entries,
    attachments: &mut Attachments,
) -> io::Result<bool> {
    let event: Event = serde_json::from_value(entry.data.clone()).map_err(|_| invalid())?;
    if !entry_identity(&event.id) || !entry_identity(&event.run_id) || event.sequence == 0 {
        return Err(invalid());
    }
    let data = &event.data;
    let valid = match event.kind.as_str() {
        "tool_intent" => {
            keys(
                data,
                &[
                    "toolCallId",
                    "name",
                    "messageIndex",
                    "pluginId",
                    "pluginName",
                ],
            )?;
            identity(&data["toolCallId"])
                && identity(&data["name"])
                && data["messageIndex"].is_u64()
                && ["pluginId", "pluginName"]
                    .into_iter()
                    .all(|field| data.get(field).is_none_or(|v| v.is_null() || identity(v)))
        }
        "tool_execution_start" => {
            keys(data, &["toolCallId"])?;
            identity(&data["toolCallId"])
        }
        "tool_execution_end" => {
            keys(
                data,
                &[
                    "toolCallId",
                    "isError",
                    "durationMs",
                    "outcome",
                    "resultEntryId",
                    "result",
                ],
            )?;
            let valid_result = match (data.get("resultEntryId"), data.get("result")) {
                (Some(id), None) => ancestor(entry, entries, id).is_some_and(|result| {
                    result.kind == "message"
                        && result.data["message"]["role"] == "toolResult"
                        && result.data["message"]["toolCallId"] == data["toolCallId"]
                }),
                (None, Some(result)) => {
                    keys(result, &["content"])?;
                    for block in result["content"].as_array().ok_or_else(invalid)? {
                        match block["type"].as_str() {
                            Some("text") if block["text"].is_string() => {
                                keys(block, &["type", "text"])?
                            }
                            Some("image") => check_image(block, attachments)?,
                            _ => return Err(invalid()),
                        }
                    }
                    true
                }
                _ => false,
            };
            valid_result
                && identity(&data["toolCallId"])
                && data["isError"].is_boolean()
                && data["durationMs"].is_u64()
                && matches!(data["outcome"].as_str(), Some("observed" | "unknown"))
        }
        "action_accepted" => {
            keys(data, &["action"])?;
            action_shape(&data["action"], attachments, true)?;
            true
        }
        "cancellation_requested" => {
            keys(data, &["actionId"])?;
            identity(&data["actionId"])
        }
        "context_compacted" => {
            keys(data, &["sourceCount"])?;
            data["sourceCount"].is_u64()
        }
        "input_consumed" => {
            keys(data, &["inputId"])?;
            identity(&data["inputId"])
                && (input_ancestor(entry, &data["inputId"], entries)
                    || legacy_input_ancestor(entry, entries, &data["inputId"]))
        }
        "input_accepted" if data.get("input").is_some() => {
            keys(data, &["input"])?;
            input(&data["input"], attachments)?;
            true
        }
        "question_presented" => {
            keys(
                data,
                &["id", "prompt", "timestamp", "suggestions", "preview"],
            )?;
            if let Some(suggestions) = data.get("suggestions") {
                for suggestion in suggestions.as_array().ok_or_else(invalid)? {
                    keys(suggestion, &["id", "label"])?;
                    if !identity(&suggestion["id"]) || !suggestion["label"].is_string() {
                        return Err(invalid());
                    }
                }
            }
            if let Some(preview) = data.get("preview") {
                keys(preview, &["title", "text", "summary"])?;
                if !preview["title"].is_string()
                    || !preview["text"].is_string()
                    || preview.get("summary").is_some_and(|s| !s.is_string())
                {
                    return Err(invalid());
                }
            }
            identity(&data["id"]) && data["prompt"].is_string() && data["timestamp"].is_u64()
        }
        "question_answered" => {
            keys(data, &["questionId", "inputId", "response", "answer"])?;
            question_response(&data["response"])?;
            let answer = &data["answer"];
            keys(answer, &["choiceId", "text"])?;
            answer["text"].is_string()
                && answer.get("choiceId").is_none_or(identity)
                && identity(&data["inputId"])
                && identity(&data["questionId"])
                && data["questionId"] == data["response"]["questionId"]
        }
        "question_action_completed" | "question_superseded" => {
            keys(data, &["questionId"])?;
            identity(&data["questionId"])
        }
        _ => return Ok(false),
    };
    if !valid {
        return Err(invalid());
    }
    Ok(true)
}

fn action_shape(
    action: &Value,
    attachments: &mut Attachments,
    legacy_event: bool,
) -> io::Result<()> {
    if action
        .get("version")
        .is_some_and(|version| version.as_u64() != Some(1))
    {
        return Err(invalid());
    }
    let valid = match action["type"].as_str() {
        Some("answerQuestion") => {
            keys(action, &["type", "version", "response", "timestamp"])?;
            question_response(&action["response"])?;
            action["timestamp"].is_u64()
        }
        Some("cancel") => {
            keys(action, &["type", "version", "runId"])?;
            identity(&action["runId"])
        }
        Some("setDevelopmentMode") => {
            keys(action, &["type", "version", "enabled"])?;
            action["enabled"].is_boolean()
        }
        Some("retryPersistence") => {
            keys(action, &["type", "version"])?;
            true
        }
        Some("renameTitle") => {
            keys(action, &["type", "version", "expected", "title"])?;
            action["expected"].is_string() && action["title"].is_string()
        }
        Some("submit") if legacy_event => {
            keys(action, &["type", "version", "input", "timestamp"])?;
            input(&action["input"], attachments)?;
            action["timestamp"].is_u64()
        }
        Some("draft") if legacy_event => {
            keys(action, &["type", "version", "input", "expected"])?;
            input(&action["input"], attachments)?;
            input(&action["expected"], attachments)?;
            true
        }
        _ => false,
    };
    if !valid {
        return Err(invalid());
    }
    Ok(())
}

fn question_response(value: &Value) -> io::Result<()> {
    keys(value, &["questionId", "choiceId", "text"])?;
    if !identity(&value["questionId"])
        || !matches!((value.get("choiceId"), value.get("text")), (Some(id), None) if identity(id))
            && !matches!((value.get("choiceId"), value.get("text")), (None, Some(text)) if text.is_string())
    {
        return Err(invalid());
    }
    Ok(())
}

fn input(value: &Value, attachments: &mut Attachments) -> io::Result<()> {
    keys(value, &["text", "attachments", "references"])?;
    input_payload(value, attachments)
}

fn input_payload(value: &Value, attachments: &mut Attachments) -> io::Result<()> {
    if !value["text"].is_string() {
        return Err(invalid());
    }
    if let Some(references) = value.get("references") {
        let mut references = json!({"references":references});
        super::super::references(&mut references, "portable-validation", false)
            .map_err(|_| invalid())?;
    }
    check_attachments(value, attachments)
}

fn ancestor<'a>(
    entry: &HistoryEntry,
    entries: &'a Entries,
    id: &Value,
) -> Option<&'a HistoryEntry> {
    let wanted = id.as_str()?;
    let mut parent = entry.parent_id.as_ref();
    while let Some(node) = parent {
        let candidate = &entries.get(node)?.0;
        if node == wanted {
            return Some(candidate);
        }
        parent = candidate.parent_id.as_ref();
    }
    None
}

fn legacy_input_ancestor(entry: &HistoryEntry, entries: &Entries, id: &Value) -> bool {
    let mut parent = entry.parent_id.as_ref();
    while let Some(node) = parent {
        let earlier = &entries[node].0;
        if earlier.kind == "event"
            && earlier.data["type"] == "input_accepted"
            && earlier.data["runId"] == *id
            && earlier.data["data"].get("input").is_some()
        {
            return true;
        }
        parent = earlier.parent_id.as_ref();
    }
    false
}

fn identity(value: &Value) -> bool {
    value.as_str().is_some_and(entry_identity)
}
