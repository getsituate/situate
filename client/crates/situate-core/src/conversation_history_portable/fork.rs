use std::io::Write;

use super::{identities::*, *};

pub(crate) struct Fork {
    pub(crate) previous: String,
    pub(crate) id: String,
    pub(crate) attachments: Vec<String>,
}

/// Adds one branch to a private, canonical copy of the local export. Neither
/// the remote export nor the installed conversations are modified here.
pub(crate) fn stage_fork(
    local: &Storage,
    remote: &Storage,
    limit: u64,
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
        let old = read_conversation(&left, id, &mut left_budget)?;
        let next = read_conversation(&right, id, &mut right_budget)?;
        let metadata: ConversationMetadata =
            serde_json::from_str(&old.metadata).map_err(|_| invalid())?;
        if let Some(origin) = metadata
            .development
            .as_ref()
            .and_then(|d| d.origin_conversation_id.as_ref())
        {
            dependents.push(origin.clone());
        }
        if old == next {
            continue;
        }
        if changed.is_some() || metadata.development.is_some() {
            return Ok(None);
        }
        let incoming: ConversationMetadata =
            serde_json::from_str(&next.metadata).map_err(|_| invalid())?;
        if incoming.development.is_some() {
            return Ok(None);
        }
        let Some(child) = divergent_child(&old.history, &next.history, &metadata, &incoming)?
        else {
            return Ok(None);
        };
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        hash.update(b"situate-conversation-fork-v1\0");
        hash.update(id.as_bytes());
        hash.update(b"\0");
        hash.update(child.as_bytes());
        let fork_id = hash
            .finish()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if ids.binary_search(&fork_id).is_ok() {
            return Ok(None);
        }
        changed = Some((id, fork_id, next));
    }
    let Some((id, fork_id, mut next)) = changed else {
        return Ok(None);
    };
    if dependents.contains(id) {
        return Ok(None);
    }
    let mut attachments = Attachments::new();
    next.validate_profile(&mut attachments, true)?;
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
    next.id.clone_from(&fork_id);
    reidentify(&mut next.metadata, |_| fork_id.clone())?;
    next.write_to_fresh_stage(local).map_err(io::Error::other)?;
    let records = records(&left)?;
    let record = open_dir(&records, &fork_id, true)
        .map_err(io::Error::other)?
        .ok_or_else(invalid)?;
    write_alias(&record, id, id)?;
    crate::durable_storage::sync_directory(&records)?;
    Ok(Some(Fork {
        previous: id.clone(),
        id: fork_id,
        attachments: attachments.into_keys().collect(),
    }))
}

fn divergent_child(
    left: &str,
    right: &str,
    old: &ConversationMetadata,
    incoming: &ConversationMetadata,
) -> io::Result<Option<String>> {
    let (mut left, mut right) = (left.lines(), right.lines());
    let mut common = None;
    let (first_left, first_right) = loop {
        match (left.next(), right.next()) {
            (Some(local), Some(remote)) if local == remote => common = Some(local),
            (Some(local), Some(remote)) => break (local, remote),
            _ => return Ok(None),
        }
    };
    let Some(common) = common else {
        return Ok(None);
    };
    let parse_entry =
        |line: &str| serde_json::from_str::<HistoryEntry>(line).map_err(|_| invalid());
    let parent = parse_entry(common)?.id;
    let read_branch =
        |mut tip: String, path: &mut dyn Iterator<Item = &str>| -> io::Result<Vec<String>> {
            let mut tail = Vec::new();
            for line in path {
                let entry = parse_entry(line)?;
                if entry.parent_id.as_deref() != Some(&tip) {
                    return Ok(Vec::new());
                }
                tip = entry.id.clone();
                tail.push(entry.id);
            }
            Ok(tail)
        };
    let local = read_branch(parent.clone(), &mut std::iter::once(first_left).chain(left))?;
    let remote = read_branch(parent, &mut std::iter::once(first_right).chain(right))?;
    let remote_ids = remote.iter().collect::<std::collections::BTreeSet<_>>();
    if local.is_empty()
        || remote.is_empty()
        || local.last() != old.selected_entry_id.as_ref()
        || remote.last() != incoming.selected_entry_id.as_ref()
        || local.iter().any(|id| remote_ids.contains(id))
    {
        return Ok(None);
    }
    Ok(local.into_iter().next())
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
