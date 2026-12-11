use super::*;

pub(crate) struct Addition {
    pub(crate) id: String,
    pub(crate) attachments: Vec<String>,
}

pub(crate) fn conversation_addition(
    before: &Storage,
    next: &Storage,
    base_digest: &[u8; 32],
    next_digest: &[u8; 32],
    byte_limit: u64,
) -> io::Result<Option<Addition>> {
    let before_root = portable_root(before)?;
    let before_ids = stream::view_ids(before_root.as_ref())?;
    let Some(incoming_root) = portable_root(next)? else {
        return Ok(None);
    };
    let incoming = stream::view_ids(Some(&incoming_root))?.ok_or_else(invalid)?;
    let before = before_ids.as_deref().unwrap_or_default();
    if incoming.len() != before.len() + 1 {
        return Ok(None);
    }
    let mut added = incoming
        .iter()
        .filter(|id| before.binary_search(id).is_err());
    let Some(id) = added.next() else {
        return Ok(None);
    };
    if added.next().is_some() {
        return Ok(None);
    }
    let mut budget = usize::try_from(byte_limit).unwrap_or(usize::MAX);
    let record = read_conversation(&incoming_root, id, &mut budget)?;
    // The full canonical view without the new conversation must be the exact base,
    // including the attachments referenced by all existing conversations.
    if &stream::view_digest(
        next,
        Some(&incoming_root),
        before_ids.as_deref(),
        byte_limit,
    )? != base_digest
        || &stream::view_digest(next, Some(&incoming_root), Some(&incoming), byte_limit)?
            != next_digest
    {
        return Ok(None);
    }
    let mut attachments = Attachments::new();
    record.validate_profile(&mut attachments, true)?;
    Ok(Some(Addition {
        id: id.clone(),
        attachments: attachments.into_keys().collect(),
    }))
}

#[cfg(target_os = "macos")]
pub(crate) struct Continuation {
    pub(crate) id: String,
    pub(crate) suffix: String,
    pub(crate) attachments: Vec<String>,
}

#[cfg(target_os = "macos")]
pub(crate) fn history_extension(
    base: &Storage,
    incoming: &Storage,
    limit: u64,
) -> io::Result<Option<Continuation>> {
    let (Some(left), Some(right)) = (portable_root(base)?, portable_root(incoming)?) else {
        return Ok(None);
    };
    let ids = stream::view_ids(Some(&left))?.ok_or_else(invalid)?;
    if stream::view_ids(Some(&right))?.as_ref() != Some(&ids) {
        return Ok(None);
    }
    let mut result = None;
    let mut budget = usize::try_from(limit).unwrap_or(usize::MAX);
    let mut remote_budget = budget;
    for id in ids {
        let old = read_conversation(&left, &id, &mut budget)?;
        let next = read_conversation(&right, &id, &mut remote_budget)?;
        if old == next {
            continue;
        }
        if result.is_some() || old.archive != next.archive {
            return Ok(None);
        }
        let Some(suffix) = next
            .history
            .strip_prefix(&old.history)
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        let before: ConversationMetadata =
            serde_json::from_str(&old.metadata).map_err(|_| invalid())?;
        let after: ConversationMetadata =
            serde_json::from_str(&next.metadata).map_err(|_| invalid())?;
        if after.revision <= before.revision
            || before.development.is_some()
            || after.development.is_some()
            || before.legacy_draft.is_some()
            || after.legacy_draft.is_some()
            || !extends_selected_tip(suffix, &before, &after)?
            || has_retained_work(base, &id)?
        {
            return Ok(None);
        }
        let mut attachments = Attachments::new();
        next.validate_profile(&mut attachments, true)?;
        result = Some(Continuation {
            id,
            suffix: suffix.to_owned(),
            attachments: attachments.into_keys().collect(),
        });
    }
    Ok(result)
}

#[cfg(target_os = "macos")]
fn extends_selected_tip(
    suffix: &str,
    before: &ConversationMetadata,
    after: &ConversationMetadata,
) -> io::Result<bool> {
    let mut tip = before.selected_entry_id.clone();
    for line in suffix.lines() {
        let entry: HistoryEntry = serde_json::from_str(line).map_err(|_| invalid())?;
        if entry.parent_id != tip {
            return Ok(false);
        }
        tip = Some(entry.id);
    }
    Ok(tip == after.selected_entry_id)
}

#[cfg(target_os = "macos")]
fn has_retained_work(storage: &Storage, id: &str) -> io::Result<bool> {
    let record = storage
        .read_conversation(id)
        .map_err(io::Error::other)?
        .ok_or_else(invalid)?;
    Ok(record.runtime.as_ref().is_some_and(|runtime| {
        !runtime.pending.is_empty() || runtime.runs.iter().any(|run| run.state == "running")
    }))
}

#[cfg(target_os = "macos")]
pub(crate) fn retained_history(storage: &Storage, id: &str, appended: usize) -> io::Result<String> {
    let root = portable_root(storage)?.ok_or_else(invalid)?;
    let history = read_conversation(&root, id, &mut (MAX_METADATA + MAX_HISTORY + 5))?.history;
    if history.len().saturating_add(appended) > MAX_HISTORY {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(history)
}
