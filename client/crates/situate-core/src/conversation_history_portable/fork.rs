use std::io::Write;

use super::{identities::*, *};

pub(crate) struct Fork {
    pub(crate) previous: String,
    pub(crate) title: String,
    pub(crate) id: String,
    pub(crate) attachments: Vec<String>,
}

fn fork_id(digest: ring::digest::Digest) -> String {
    // Released clients require a UUID if either branch later enters development.
    let bytes = digest.as_ref()[..16].try_into().expect("SHA-256");
    uuid::Builder::from_custom_bytes(bytes)
        .into_uuid()
        .to_string()
}

/// Adds one branch to a private, canonical copy of the local export. Neither
/// the remote export nor the installed conversations are modified here.
pub(crate) fn stage_fork(
    local: &Storage,
    remote: &Storage,
    limit: u64,
    title_copy: Option<String>,
    shared_empty_history: bool,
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
        // Independently preserved origins can split the same assignment.
        // Keep each link with its own branch rather than rewriting either one.
        let split_origin = title_copy.is_some() && competing_origins(&metadata, &incoming);
        if !split_origin
            && !super::addition::compatible_mode(&metadata, &incoming, true)
            && !super::addition::compatible_mode(&incoming, &metadata, true)
        {
            return Ok(None);
        }
        let fork_id = if let Some(copy) = title_copy.as_ref()
            && (split_origin
                || metadata.title != incoming.title
                || metadata.legacy_draft != incoming.legacy_draft)
            && if old.length <= next.length {
                super::addition::matches_prefix(&mut old, &mut next)?
            } else {
                super::addition::matches_prefix(&mut next, &mut old)?
            } {
            copy.clone()
        } else {
            let Some(child) = divergent_child(
                old.lines()?,
                next.lines()?,
                &metadata,
                &incoming,
                shared_empty_history,
            )?
            else {
                return Ok(None);
            };
            let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
            hash.update(b"situate-conversation-fork-v1\0");
            hash.update(id.as_bytes());
            hash.update(b"\0");
            hash.update(child.as_bytes());
            fork_id(hash.finish())
        };
        if ids.binary_search(&fork_id).is_ok() {
            return Ok(None);
        }
        changed = Some((id, fork_id, next, incoming.title));
    }
    let Some((id, fork_id, mut next, title)) = changed else {
        return Ok(None);
    };
    // With a shared base the local alias also translates dependent origins
    // on export. Without one we cannot assign them to either branch.
    if (dependents.contains(id) && title_copy.is_none()) || dependents.contains(&fork_id) {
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

fn competing_origins(left: &ConversationMetadata, right: &ConversationMetadata) -> bool {
    let (Some(a), Some(b)) = (&left.development, &right.development) else {
        return false;
    };
    let copy = |id: &Option<String>| {
        id.as_deref()
            .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok_and(|v| v.get_version_num() == 8))
    };
    a.version == b.version
        && a.plugin_id == b.plugin_id
        && a.origin_conversation_id != b.origin_conversation_id
        && copy(&a.origin_conversation_id)
        && copy(&b.origin_conversation_id)
}

fn divergent_child(
    mut left: stream::Lines<impl Read>,
    mut right: stream::Lines<impl Read>,
    old: &ConversationMetadata,
    incoming: &ConversationMetadata,
    shared_empty_history: bool,
) -> io::Result<Option<String>> {
    let parse_entry =
        |line: &[u8]| serde_json::from_slice::<HistoryEntry>(line).map_err(|_| invalid());
    let mut common = false;
    let (first_left, first_right) = loop {
        match (left.next()?, right.next()?) {
            (Some(local), Some(remote)) if local == remote => {
                common = true;
            }
            (Some(local), Some(remote)) => break (parse_entry(local)?, parse_entry(remote)?),
            _ => return Ok(None),
        }
    };
    let parent = if !common {
        // A newly created chat may have no messages when the first two
        // independent actions rename it or change its development mode.
        let metadata_action = |entry: &HistoryEntry| {
            entry.kind == "action"
                && matches!(
                    entry.data["action"]["type"].as_str(),
                    Some("renameTitle" | "setDevelopmentMode")
                )
        };
        if !shared_empty_history
            && (!metadata_action(&first_left) || !metadata_action(&first_right))
        {
            return Ok(None);
        }
        None
    } else {
        // Both graphs have already verified parent-before-child ordering.
        // The last shared line can be a receipt on an unselected sibling.
        let first = if super::addition::rename_action(&first_left) {
            &first_right
        } else {
            &first_left
        };
        let Some(parent) = first.parent_id.clone() else {
            return Ok(None);
        };
        Some(parent)
    };
    let mut seen = std::collections::HashSet::new();
    let child = linear_tail(
        first_left,
        left,
        parent.as_deref(),
        old.selected_entry_id.as_deref(),
        |id| seen.insert(id.to_owned()),
    )?;
    if child.is_some()
        && linear_tail(
            first_right,
            right,
            parent.as_deref(),
            incoming.selected_entry_id.as_deref(),
            |id| !seen.contains(id),
        )?
        .is_some()
    {
        Ok(child)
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
) -> io::Result<Option<String>> {
    let mut previous = parent.map(str::to_owned);
    let mut child = None;
    loop {
        if !accept(&entry.id) {
            return Ok(None);
        }
        if entry.parent_id == previous {
            child.get_or_insert_with(|| entry.id.clone());
            previous = Some(entry.id);
        } else if !super::addition::rename_action(&entry) {
            return Ok(None);
        }
        let Some(line) = lines.next()? else {
            return Ok(child.filter(|_| previous.as_deref() == tip));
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
