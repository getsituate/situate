use super::*;
use crate::conversation_history::ConversationMetadata;

pub(super) fn read(repo: &Repository, chat: Oid) -> io::Result<ConversationMetadata> {
    let chat = repo.find_tree(chat).map_err(io::Error::other)?;
    let id = chat
        .get_name("metadata.json")
        .ok_or_else(invalid_bundle)?
        .id();
    let blob = repo.find_blob(id).map_err(io::Error::other)?;
    serde_json::from_slice(blob.content()).map_err(|_| invalid_bundle())
}

pub(super) fn different_inputs(repo: &Repository, here: Oid, there: Oid) -> io::Result<bool> {
    let here = read(repo, here)?;
    let there = read(repo, there)?;
    Ok(here.title != there.title
        || here.legacy_draft != there.legacy_draft
        || here
            .development
            .as_ref()
            .and_then(|d| d.origin_conversation_id.as_ref())
            != there
                .development
                .as_ref()
                .and_then(|d| d.origin_conversation_id.as_ref()))
}

fn rename_only(base: &ConversationMetadata, next: &ConversationMetadata) -> bool {
    let mut renamed = base.clone();
    renamed.title.clone_from(&next.title);
    renamed.title_input.clone_from(&next.title_input);
    renamed.revision = next.revision;
    renamed == *next && next.revision > base.revision
}

// Title actions can change the selected entry without adding a message.
pub(super) fn merge_title(
    repo: &Repository,
    base: Oid,
    local: Oid,
    remote: Oid,
    archived: Oid,
    local_copy_deleted: bool,
) -> io::Result<Option<Oid>> {
    let old = read(repo, base)?;
    let here = read(repo, local)?;
    let there = read(repo, remote)?;
    let history = |oid| -> io::Result<_> {
        Ok(repo
            .find_tree(oid)
            .map_err(io::Error::other)?
            .get_name("history")
            .map(|e| e.id()))
    };
    let local_history = history(local)?;
    let remote_history = history(remote)?;
    if local_history == remote_history {
        let mut same = here.clone();
        same.revision = there.revision;
        if same == there {
            let source = if here.revision > there.revision {
                local
            } else {
                remote
            };
            return with_archive(repo, source, archived, None);
        }
    }
    let merge_record =
        |transcript, other: &ConversationMetadata, mut merged: ConversationMetadata| {
            if merged != *other
                || (transcript != local && merged.revision <= here.revision)
                || (transcript != remote && merged.revision <= there.revision)
            {
                merged.revision = here
                    .revision
                    .max(there.revision)
                    .checked_add(1)
                    .ok_or_else(invalid_bundle)?;
            }
            with_archive(
                repo,
                transcript,
                archived,
                (merged != *other).then_some(merged),
            )
        };
    if local_copy_deleted {
        return merge_record(remote, &there, there.clone());
    }
    let base_history = history(base)?;
    // An edit reverted to the base still advances the revision. Keep the
    // other side's changes, but never install them under an older revision.
    for (tree, record, entries, changed, other) in [
        (local, &here, local_history, remote, &there),
        (remote, &there, remote_history, local, &here),
    ] {
        let mut unchanged = old.clone();
        if record.legacy_draft == other.legacy_draft {
            unchanged.legacy_draft.clone_from(&record.legacy_draft);
        }
        unchanged.revision = record.revision;
        if tree != base && entries == base_history && unchanged == *record {
            return merge_record(changed, other, other.clone());
        }
    }
    if rename_only(&there, &here) && stream::git_tree::only_renames_since(repo, remote, local)? {
        return with_archive(repo, local, archived, None);
    }
    for (tree, rename, continued, other) in [
        (local, &here, remote, &there),
        (remote, &there, local, &here),
    ] {
        let mut start = old.clone();
        start
            .selected_entry_id
            .clone_from(&rename.selected_entry_id);
        if (rename.legacy_draft != old.legacy_draft || other.legacy_draft != old.legacy_draft)
            && (history(continued)? == base_history || local_history == remote_history)
            && (history(tree)? == base_history
                || stream::git_tree::only_renames_since(repo, base, tree)?)
        {
            let mut draft = if history(continued)? == base_history {
                old.clone()
            } else {
                rename.clone()
            };
            draft.legacy_draft.clone_from(&other.legacy_draft);
            draft.revision = other.revision;
            start.legacy_draft.clone_from(&rename.legacy_draft);
            if draft == *other
                && rename_only(&start, rename)
                && (rename.legacy_draft == old.legacy_draft
                    || other.legacy_draft == old.legacy_draft
                    || rename.legacy_draft == other.legacy_draft)
            {
                let mut merged = rename.clone();
                if merged.legacy_draft == old.legacy_draft {
                    merged.legacy_draft.clone_from(&other.legacy_draft);
                }
                if merged.legacy_draft.is_some() {
                    return merge_record(tree, rename, merged);
                }
            }
        }
        if other.message_count > old.message_count
            && history(tree)? != base_history
            && rename_only(&start, rename)
            && ((other.title == old.title && other.title_input == old.title_input)
                || (other.title == rename.title && other.title_input == rename.title_input))
            && let Some(joined) = stream::git_tree::join_rename(repo, base, tree, continued)?
        {
            let mut merged = other.clone();
            merged.title.clone_from(&rename.title);
            merged.title_input.clone_from(&rename.title_input);
            if joined == continued {
                return with_archive(repo, continued, archived, None);
            }
            return merge_record(joined, other, merged);
        }
    }
    let (rename, other, transcript) = if local_history == remote_history
        && remote_history != base_history
        && there.title == old.title
        && there.title_input == old.title_input
        && rename_only(&there, &here)
    {
        (&here, &here, local)
    } else if rename_only(&old, &here) && base_history == local_history {
        (&here, &there, remote)
    } else if rename_only(&old, &there) && base_history == remote_history {
        (&there, &here, local)
    } else {
        return Ok(None);
    };
    if history(transcript)? == base_history
        && old.development == other.development
        && old.active_development() == other.active_development()
    {
        return Ok(None);
    }
    if (other.title != old.title || other.title_input != old.title_input)
        && (other.title != rename.title || other.title_input != rename.title_input)
    {
        return Ok(None);
    }
    let mut merged = other.clone();
    merged.title.clone_from(&rename.title);
    merged.title_input.clone_from(&rename.title_input);
    merge_record(transcript, other, merged)
}

fn with_archive(
    repo: &Repository,
    transcript: Oid,
    archived: Oid,
    metadata: Option<ConversationMetadata>,
) -> io::Result<Option<Oid>> {
    let source = repo.find_tree(transcript).map_err(io::Error::other)?;
    let archive = repo.find_tree(archived).map_err(io::Error::other)?;
    let mut next = repo.treebuilder(Some(&source)).map_err(io::Error::other)?;
    if let Some(flag) = archive.get_name("archive.json") {
        next.insert("archive.json", flag.id(), 0o100644)
            .map_err(io::Error::other)?;
    } else if source.get_name("archive.json").is_some() {
        next.remove("archive.json").map_err(io::Error::other)?;
    }
    if let Some(merged) = metadata {
        let bytes = serde_json::to_vec(&merged)?;
        if bytes.len() > crate::conversation_history::portable::MAX_METADATA {
            return Ok(None);
        }
        let blob = repo.blob(&bytes).map_err(io::Error::other)?;
        next.insert("metadata.json", blob, 0o100644)
            .map_err(io::Error::other)?;
    }
    next.write().map(Some).map_err(io::Error::other)
}
