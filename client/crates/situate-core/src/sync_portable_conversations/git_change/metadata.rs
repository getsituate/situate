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
    Ok(here.title != there.title || here.legacy_draft != there.legacy_draft)
}

fn rename_only(base: &ConversationMetadata, next: &ConversationMetadata) -> bool {
    let mut renamed = base.clone();
    renamed.title.clone_from(&next.title);
    renamed.title_input.clone_from(&next.title_input);
    renamed.revision = next.revision;
    renamed == *next && next.revision > base.revision
}

// A title edit does not select a transcript. Only combine it with the other
// branch if the selection and every other field still match the common base.
pub(super) fn merge_title(
    repo: &Repository,
    base: Oid,
    local: Oid,
    remote: Oid,
    archived: Oid,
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
            return with_archive(repo, source, archived, None).map(Some);
        }
    }
    let base_history = history(base)?;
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
    if merged.title != rename.title || merged.title_input != rename.title_input {
        merged.title.clone_from(&rename.title);
        merged.title_input.clone_from(&rename.title_input);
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
    .map(Some)
}

fn with_archive(
    repo: &Repository,
    transcript: Oid,
    archived: Oid,
    metadata: Option<ConversationMetadata>,
) -> io::Result<Oid> {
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
        let blob = repo
            .blob(&serde_json::to_vec(&merged)?)
            .map_err(io::Error::other)?;
        next.insert("metadata.json", blob, 0o100644)
            .map_err(io::Error::other)?;
    }
    next.write().map_err(io::Error::other)
}
