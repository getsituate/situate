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
    let mut record = stream::Chat::read(&incoming_root, id, &mut budget)?;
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
    record.validate(id, &mut attachments)?;
    Ok(Some(Addition {
        id: id.clone(),
        attachments: attachments.into_keys().collect(),
    }))
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) struct Continuation {
    pub(crate) id: String,
    pub(crate) length: u64,
    pub(crate) attachments: Vec<String>,
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) enum UpdatePolicy {
    OneSided,
    Concurrent,
    TranslateOrigin,
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn history_extension(
    base: &Storage,
    incoming: &Storage,
    limit: u64,
    policy: UpdatePolicy,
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
        let mut old = stream::Chat::read(&left, &id, &mut budget)?;
        let mut next = stream::Chat::read(&right, &id, &mut remote_budget)?;
        if old.length > next.length {
            return Ok(None);
        }
        let prefix = matches_prefix(&mut old, &mut next)?;
        if !prefix && old.length == next.length {
            return Ok(None);
        }
        if old.length == next.length && old.metadata == next.metadata && old.archive == next.archive
        {
            continue;
        }
        if result.is_some() {
            return Ok(None);
        }
        if old.metadata != next.metadata || old.length != next.length {
            let mut before: ConversationMetadata =
                serde_json::from_str(&old.metadata).map_err(|_| invalid())?;
            let after: ConversationMetadata =
                serde_json::from_str(&next.metadata).map_err(|_| invalid())?;
            let one_sided = !matches!(policy, UpdatePolicy::Concurrent);
            if matches!(policy, UpdatePolicy::TranslateOrigin) {
                let (Some(from), Some(to)) = (&mut before.development, &after.development) else {
                    return Ok(None);
                };
                from.origin_conversation_id
                    .clone_from(&to.origin_conversation_id);
            }
            let same_transcript = old.length == next.length;
            if after.revision <= before.revision && !(same_transcript && before == after) {
                return Ok(None);
            }
            if same_transcript {
                if !one_sided || !metadata_update(before, &after) {
                    return Ok(None);
                }
            } else {
                if (!one_sided && before.title != after.title)
                    || !compatible_mode(&before, &after, one_sided)
                {
                    return Ok(None);
                }
                let extends = if prefix {
                    extends_selected_tip(
                        stream::Lines::new(&mut next.history, next.length - old.length),
                        &before,
                        &after,
                        one_sided,
                    )?
                } else {
                    one_sided && extends_rename(&mut old, &mut next, &before, &after)?
                };
                // With a verified prefix, only sibling rename receipts can
                // extend the history without advancing the selected tip.
                let detached_renames =
                    prefix && before.selected_entry_id == after.selected_entry_id;
                if !extends || !preserves_work(base, incoming, &id, detached_renames)? {
                    return Ok(None);
                }
            }
        }
        let mut attachments = Attachments::new();
        next.validate(&id, &mut attachments)?;
        result = Some(Continuation {
            id,
            length: next.length,
            attachments: attachments.into_keys().collect(),
        });
    }
    Ok(result)
}

#[cfg(any(target_vendor = "apple", windows))]
pub(super) fn compatible_mode(
    before: &ConversationMetadata,
    after: &ConversationMetadata,
    one_sided: bool,
) -> bool {
    if before.development == after.development {
        return one_sided || before.active_development() == after.active_development();
    }
    // Older clients could enable development under a local UUID that
    // exported as a hexadecimal fork ID. Accept those records on receive.
    let legacy_fork = after.id.len() == 64
        && after
            .id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
    one_sided
        && before.development.is_none()
        && (after.can_enter_development() || (legacy_fork && after.new_development_mode()))
}

#[cfg(any(target_vendor = "apple", windows))]
fn metadata_update(mut before: ConversationMetadata, after: &ConversationMetadata) -> bool {
    before.revision = after.revision;
    before.title.clone_from(&after.title);
    before.title_input.clone_from(&after.title_input);
    if after.legacy_draft.is_some() {
        before.legacy_draft.clone_from(&after.legacy_draft);
    }
    if !compatible_mode(&before, after, true) {
        return false;
    }
    before.development.clone_from(&after.development);
    before.set_active_development(after.active_development().cloned());
    before == *after
}

#[cfg(any(target_vendor = "apple", windows))]
pub(super) fn matches_prefix(old: &mut stream::Chat, next: &mut stream::Chat) -> io::Result<bool> {
    same_prefix(&mut old.history, &mut next.history, old.length)
}

#[cfg(any(target_vendor = "apple", windows))]
pub(super) fn same_prefix(
    mut old: impl Read,
    mut next: impl Read,
    mut remaining: u64,
) -> io::Result<bool> {
    let mut left = [0; 32 * 1024];
    let mut right = [0; 32 * 1024];
    while remaining != 0 {
        let size = remaining.min(left.len() as u64) as usize;
        old.read_exact(&mut left[..size])?;
        next.read_exact(&mut right[..size])?;
        if left[..size] != right[..size] {
            return Ok(false);
        }
        remaining -= size as u64;
    }
    Ok(true)
}

#[cfg(any(target_vendor = "apple", windows))]
pub(super) fn rename_action(entry: &HistoryEntry) -> bool {
    entry.kind == "action" && entry.data["action"]["type"] == "renameTitle"
}

// The incoming transcript can precede the local rename receipts on disk.
// Every displaced entry must be an unchanged rename on that one sibling path.
#[cfg(any(target_vendor = "apple", windows))]
fn extends_rename(
    old: &mut stream::Chat,
    next: &mut stream::Chat,
    before: &ConversationMetadata,
    after: &ConversationMetadata,
) -> io::Result<bool> {
    let Some((common, start)) = displaced_renames(old.lines()?, next.lines()?, before)? else {
        return Ok(false);
    };
    use std::io::{Seek, SeekFrom};
    next.history.seek(SeekFrom::Start(common))?;
    extends_selected_tip(
        stream::Lines::new(&mut next.history, next.length - common),
        &start,
        after,
        true,
    )
}

#[cfg(any(target_vendor = "apple", windows))]
pub(super) fn displaced_renames(
    mut left: stream::Lines<impl Read>,
    mut right: stream::Lines<impl Read>,
    before: &ConversationMetadata,
) -> io::Result<Option<(u64, ConversationMetadata)>> {
    let mut common = 0;
    let mut previous = None;
    let mut start = before.clone();
    while let Some(line) = left.next()? {
        let mut candidate = right.next()?;
        if previous.is_none() && candidate == Some(line) {
            common += line.len() as u64;
            continue;
        }
        let action: HistoryEntry = serde_json::from_slice(line).map_err(|_| invalid())?;
        if !rename_action(&action) {
            return Ok(None);
        }
        if previous.is_none() {
            start.selected_entry_id = action.parent_id;
            while candidate.is_some() && candidate != Some(line) {
                candidate = right.next()?;
            }
        } else if action.parent_id != previous {
            return Ok(None);
        }
        if candidate != Some(line) {
            return Ok(None);
        }
        previous = Some(action.id);
    }
    if previous.is_none() {
        return Ok(None);
    }
    if previous != before.selected_entry_id {
        start
            .selected_entry_id
            .clone_from(&before.selected_entry_id);
    }
    Ok(Some((common, start)))
}

#[cfg(any(target_vendor = "apple", windows))]
pub(super) fn extends_selected_tip(
    mut suffix: stream::Lines<impl Read>,
    before: &ConversationMetadata,
    after: &ConversationMetadata,
    one_sided: bool,
) -> io::Result<bool> {
    let draft_changed = before.legacy_draft != after.legacy_draft;
    if draft_changed && !one_sided {
        return Ok(false);
    }
    let mut submitted = false;
    let mut tip = before.selected_entry_id.clone();
    while let Some(line) = suffix.next()? {
        let entry: HistoryEntry = serde_json::from_slice(line).map_err(|_| invalid())?;
        if entry.parent_id != tip {
            if one_sided && rename_action(&entry) {
                continue;
            }
            return Ok(false);
        }
        submitted |= entry.kind == "message"
            && entry.data["message"]["role"] == "user"
            && entry.data["input"]["id"].is_string();
        tip = Some(entry.id);
    }
    Ok(tip == after.selected_entry_id
        && (!draft_changed || after.legacy_draft.is_some() || submitted))
}

#[cfg(any(target_vendor = "apple", windows))]
fn preserves_work(
    base: &Storage,
    incoming: &Storage,
    id: &str,
    detached_renames: bool,
) -> io::Result<bool> {
    let runtime = |storage: &Storage| {
        storage
            .read_conversation(id)
            .map_err(io::Error::other)?
            .map(|record| record.runtime.unwrap_or_default())
            .ok_or_else(invalid)
    };
    let before = runtime(base)?;
    if !before.pending.is_empty()
        && (!detached_renames || before.pending != runtime(incoming)?.pending)
    {
        return Ok(false);
    }
    let mut running = before.runs.iter().filter(|run| run.state == "running");
    let Some(run) = running.next() else {
        return Ok(true);
    };
    // Older peers could publish a prefix before the answer. Only a linear
    // extension that finishes that exact run can replace such a prefix.
    if running.next().is_some() {
        return Ok(false);
    }
    let after = runtime(incoming)?;
    Ok(!after.runs.iter().any(|next| next.state == "running")
        && after.runs.iter().any(|next| {
            next.id == run.id && next.started_at == run.started_at && next.state == "completed"
        }))
}
