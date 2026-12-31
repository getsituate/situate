use std::io::Write;

use super::{identities::*, *};

pub(crate) struct Fork {
    pub(crate) previous: String,
    pub(crate) title: String,
    pub(crate) id: String,
    pub(crate) attachments: Vec<String>,
}

fn fork_id(digest: ring::digest::Digest, development: bool) -> String {
    if development {
        let bytes = digest.as_ref()[..16].try_into().expect("SHA-256");
        uuid::Builder::from_custom_bytes(bytes)
            .into_uuid()
            .to_string()
    } else {
        digest
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

pub(crate) fn title_fork_id(metadata: &[u8]) -> String {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    hash.update(b"situate-conversation-title-v1\0");
    hash.update(metadata);
    fork_id(hash.finish(), true)
}

/// Adds one branch to a private, canonical copy of the local export. Neither
/// the remote export nor the installed conversations are modified here.
pub(crate) fn stage_fork(
    local: &Storage,
    remote: &Storage,
    limit: u64,
    concurrent_metadata: bool,
) -> io::Result<Option<Fork>> {
    let (Some(left), Some(right)) = (portable_root(local)?, portable_root(remote)?) else {
        return Ok(None);
    };
    let ids = stream::view_ids(Some(&left))?.ok_or_else(invalid)?;
    if stream::view_ids(Some(&right))?.as_ref() != Some(&ids) {
        return Ok(None);
    }
    let mut changed = None;
    let mut dependents = Vec::new();
    let mut left_budget = limit.try_into().unwrap_or(usize::MAX);
    let mut right_budget = left_budget;
    for id in &ids {
        let mut old = stream::Chat::read(&left, id, &mut left_budget)?;
        let mut next = stream::Chat::read(&right, id, &mut right_budget)?;
        let metadata: ConversationMetadata =
            serde_json::from_str(&old.metadata).map_err(|_| invalid())?;
        if let Some(origin) = metadata
            .development
            .as_ref()
            .and_then(|d| d.origin_conversation_id.as_ref())
        {
            dependents.push(origin.clone());
        }
        if old.metadata == next.metadata
            && old.archive == next.archive
            && old.length == next.length
            && super::addition::matches_prefix(&mut old, &mut next)?
        {
            continue;
        }
        if changed.is_some() {
            return Ok(None);
        }
        let incoming: ConversationMetadata =
            serde_json::from_str(&next.metadata).map_err(|_| invalid())?;
        // Each branch retains its own mode. Different plugin or origin
        // associations are not interchangeable, even with matching history.
        if !super::addition::compatible_mode(&metadata, &incoming, true)
            && !super::addition::compatible_mode(&incoming, &metadata, true)
        {
            return Ok(None);
        }
        let fork_id = if concurrent_metadata
            && metadata.title != incoming.title
            && if old.length <= next.length {
                super::addition::matches_prefix(&mut old, &mut next)?
            } else {
                super::addition::matches_prefix(&mut next, &mut old)?
            } {
            title_fork_id(old.metadata.as_bytes())
        } else {
            let Some(child) = divergent_child(old.lines()?, next.lines()?, &metadata, &incoming)?
            else {
                return Ok(None);
            };
            let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
            hash.update(b"situate-conversation-fork-v1\0");
            hash.update(id.as_bytes());
            hash.update(b"\0");
            hash.update(child.as_bytes());
            fork_id(
                hash.finish(),
                metadata.development.is_some() || incoming.development.is_some(),
            )
        };
        if ids.binary_search(&fork_id).is_ok() {
            return Ok(None);
        }
        changed = Some((id, fork_id, next, incoming.title));
    }
    let Some((id, fork_id, mut next, title)) = changed else {
        return Ok(None);
    };
    if dependents.contains(id) || dependents.contains(&fork_id) {
        return Ok(None);
    }
    let mut attachments = Attachments::new();
    next.validate(id, &mut attachments)?;
    for (attachment, expected) in &attachments {
        let remote = read_attachment(remote, attachment.clone(), expected, &mut right_budget)?;
        let name = format!("attachment-{attachment}.json");
        match local.dir.symlink_metadata(&name) {
            Ok(_) => {
                let local = read_attachment(local, attachment.clone(), expected, &mut left_budget)?;
                if local != remote {
                    return Ok(None);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                local
                    .write_attachment_record(
                        &remote.reference()?,
                        remote.metadata.as_bytes(),
                        &remote.bytes,
                    )
                    .map_err(io::Error::other)?;
            }
            Err(error) => return Err(error),
        }
    }
    reidentify(&mut next.metadata, |original| {
        if original == id {
            fork_id.clone()
        } else {
            original.to_owned()
        }
    })?;
    next.copy_into(local, &fork_id)?;
    let records = records(&left)?;
    let record = open_dir(&records, &fork_id, true)
        .map_err(io::Error::other)?
        .ok_or_else(invalid)?;
    write_alias(&record, id, id)?;
    crate::durable_storage::sync_directory(&records)?;
    Ok(Some(Fork {
        previous: id.clone(),
        title,
        id: fork_id,
        attachments: attachments.into_keys().collect(),
    }))
}

fn divergent_child(
    mut left: stream::Lines<impl Read>,
    mut right: stream::Lines<impl Read>,
    old: &ConversationMetadata,
    incoming: &ConversationMetadata,
) -> io::Result<Option<String>> {
    let parse_entry =
        |line: &[u8]| serde_json::from_slice::<HistoryEntry>(line).map_err(|_| invalid());
    let mut common = Vec::new();
    let (first_left, first_right) = loop {
        match (left.next()?, right.next()?) {
            (Some(local), Some(remote)) if local == remote => {
                common.clear();
                common.extend_from_slice(local);
            }
            (Some(local), Some(remote)) => break (parse_entry(local)?, parse_entry(remote)?),
            _ => return Ok(None),
        }
    };
    let parent = if common.is_empty() {
        // A newly created chat may have no messages when the first two
        // independent actions rename it or change its development mode.
        let metadata_action = |entry: &HistoryEntry| {
            entry.kind == "action"
                && matches!(
                    entry.data["action"]["type"].as_str(),
                    Some("renameTitle" | "setDevelopmentMode")
                )
        };
        if !metadata_action(&first_left) || !metadata_action(&first_right) {
            return Ok(None);
        }
        None
    } else {
        Some(parse_entry(&common)?.id)
    };
    let child = first_left.id.clone();
    let mut seen = std::collections::HashSet::new();
    if linear_tail(
        first_left,
        left,
        parent.as_deref(),
        old.selected_entry_id.as_deref(),
        |id| seen.insert(id.to_owned()),
    )? && linear_tail(
        first_right,
        right,
        parent.as_deref(),
        incoming.selected_entry_id.as_deref(),
        |id| !seen.contains(id),
    )? {
        Ok(Some(child))
    } else {
        Ok(None)
    }
}

fn linear_tail(
    mut entry: HistoryEntry,
    mut lines: stream::Lines<impl Read>,
    parent: Option<&str>,
    tip: Option<&str>,
    mut accept: impl FnMut(&str) -> bool,
) -> io::Result<bool> {
    let mut previous = parent.map(str::to_owned);
    loop {
        if entry.parent_id != previous || !accept(&entry.id) {
            return Ok(false);
        }
        previous = Some(entry.id);
        let Some(line) = lines.next()? else {
            return Ok(previous.as_deref() == tip);
        };
        entry = serde_json::from_slice(line).map_err(|_| invalid())?;
    }
}

pub(crate) fn records(root: &Dir) -> io::Result<Dir> {
    open_dir(root, ALIASES, true)
        .map_err(io::Error::other)?
        .ok_or_else(invalid)
}

pub(crate) fn write_alias(record: &Dir, previous: &str, wire: &str) -> io::Result<()> {
    let alias = BranchAlias {
        previous: previous.into(),
        wire: wire.into(),
    };
    let mut file = file(record, ALIAS, true, true)
        .map_err(io::Error::other)?
        .ok_or_else(invalid)?;
    file.set_len(0)?;
    file.write_all(&serde_json::to_vec(&alias).map_err(|_| invalid())?)?;
    file.sync_all()?;
    crate::durable_storage::sync_directory(record)
}
