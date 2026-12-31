use super::*;
use crate::{
    conversation_history::{
        ConversationMetadata, open_dir,
        portable::{
            fork::{records, write_alias},
            identities,
        },
    },
    durable_storage::{rename_noreplace, sync_directory},
};
use cap_fs_ext::DirExt;
use std::io::Seek;

// Both peers see the same edited tree, irrespective of which one deleted the chat.
pub(super) fn copy_id(edited: Oid) -> String {
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    hash.update(b"situate-chat-delete-edit-v1");
    hash.update(edited.as_bytes());
    let bytes = hash.finish().as_ref()[..16].try_into().expect("SHA-256");
    uuid::Builder::from_custom_bytes(bytes)
        .into_uuid()
        .to_string()
}

pub(super) fn copy_incoming(
    repo: &Repository,
    original: &str,
    edited: Oid,
) -> io::Result<(String, Oid, String)> {
    let copy = copy_id(edited);
    let chat = repo.find_tree(edited).map_err(io::Error::other)?;
    let oid = chat
        .get_name("metadata.json")
        .ok_or_else(invalid_bundle)?
        .id();
    let blob = repo.find_blob(oid).map_err(io::Error::other)?;
    let mut metadata = String::from_utf8(blob.content().to_vec()).map_err(|_| invalid_bundle())?;
    let parsed: ConversationMetadata =
        serde_json::from_str(&metadata).map_err(|_| invalid_bundle())?;
    identities::reidentify(&mut metadata, |id| {
        if id == original {
            copy.clone()
        } else {
            id.to_owned()
        }
    })?;
    let mut updated = repo.treebuilder(Some(&chat)).map_err(io::Error::other)?;
    let next = repo.blob(metadata.as_bytes()).map_err(io::Error::other)?;
    updated
        .insert("metadata.json", next, 0o100644)
        .map_err(io::Error::other)?;
    Ok((
        copy,
        updated.write().map_err(io::Error::other)?,
        parsed.title,
    ))
}

// Only the portable identity moves. Open panes, queued inputs and device-only
// records keep their physical chat, as they do for a branch split.
pub(super) fn keep_local(
    local: &ChatSnapshot,
    change: &PendingChat,
    parent: &Path,
    limit: u64,
) -> io::Result<ChatStep> {
    let wire = &change.id;
    let copy = copy_id(change.current.ok_or_else(invalid_bundle)?);
    if local.verified.contains(&copy) {
        return Err(invalid_bundle());
    }
    let mut file = tempfile::tempfile_in(parent)?;
    local.write_stream(&mut file)?;
    file.rewind()?;
    let stage = reconstruct_stream(file, parent, limit)?;
    let storage = open_records(&stage, "portable-validation")?;
    let title = storage
        .read_conversation_metadata(wire)
        .map_err(io::Error::other)?
        .ok_or_else(invalid_bundle)?
        .title;
    let root = storage.dir.open_dir_nofollow("conversations")?;
    let aliases = records(&root)?;
    let record = open_dir(&aliases, &copy, true)
        .map_err(io::Error::other)?
        .ok_or_else(invalid_bundle)?;
    write_alias(&record, wire, wire)?;
    let after = ChatTrees::default().git_snapshot(&storage, limit)?.digest();
    Ok(ChatStep {
        after,
        complete: change.complete,
        copy: Some((wire.clone(), title)),
        action: ChatAction::Change(ChatChange {
            before: local.digest(),
            after,
            limit,
            change: Change::Delete {
                wire: wire.clone(),
                retain: Some((stage, copy)),
            },
        }),
    })
}

pub(super) fn install(
    storage: &Storage,
    wire: &str,
    before: [u8; 32],
    after: [u8; 32],
    limit: u64,
    digest: impl Fn(&Storage, u64) -> io::Result<[u8; 32]>,
    keep: Option<(StagedConversations, String)>,
) -> io::Result<()> {
    let _chats = storage
        .lock_conversation(true)
        .map_err(addition::lock_error)?;
    let _attachments = storage
        .lock_named("attachments.lock")
        .map_err(addition::lock_error)?;
    let root = storage.dir.open_dir_nofollow("conversations")?;
    let identities = identities::for_directory(&root)?;
    let physical = identities.physical(wire);
    let stamp = continuation::chat_stamp(&root, physical)?;
    if keep.is_none() {
        for entry in root.open_dir_nofollow(physical)?.entries()? {
            let entry = entry?;
            if !entry.file_type()?.is_file()
                || !matches!(
                    entry.file_name().to_str(),
                    Some("metadata.json" | "history.jsonl" | "archive.json")
                )
            {
                return Err(io::ErrorKind::Unsupported.into());
            }
        }
    }
    if digest(storage, limit)? != before || stamp != continuation::chat_stamp(&root, physical)? {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    if let Some((stage, copy)) = &keep {
        if identities.physical(copy) != copy || identities.wire(copy) != copy {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let source = open_records(stage, "portable-validation")?;
        let aliases = records(&source.dir.open_dir_nofollow("conversations")?)?;
        write_alias(&aliases.open_dir_nofollow(copy)?, physical, wire)?;
        let destination = records(&root)?;
        let _write = storage
            .begin_chat_write(physical)
            .map_err(addition::lock_error)?;
        rename_noreplace(&aliases, copy, &destination, copy)?;
        sync_directory(&destination)?;
        sync_directory(&aliases)?;
    } else {
        storage
            .delete_conversation_unlocked(physical)
            .map_err(io::Error::other)?;
    }
    if digest(storage, limit)? != after {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    Ok(())
}
