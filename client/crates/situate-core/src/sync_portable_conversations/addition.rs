use std::io::Read;

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::OpenOptions;

use super::*;
use crate::{
    attachment::MAX_ATTACHMENT_BYTES,
    conversation_history::portable::{Addition, conversation_addition},
    durable_storage::{rename_noreplace, sync_directory},
};

pub struct ConversationAddition<'a> {
    pub(super) stage: &'a StagedConversations,
    pub(super) before: [u8; 32],
    pub(super) after: [u8; 32],
    pub(super) byte_limit: u64,
    pub(super) addition: Addition,
    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) previous: Option<String>,
}

impl StagedConversations {
    /// Plans a new conversation between two verified stream snapshots.
    /// The caller verifies the provenance of the staged records and their digests.
    pub fn plan_addition(
        &self,
        base: &StagedConversations,
        before: [u8; 32],
        after: [u8; 32],
        byte_limit: u64,
    ) -> io::Result<Option<ConversationAddition<'_>>> {
        let base = open_records(base, "portable-validation")?;
        let incoming = open_records(self, "portable-validation")?;
        Ok(
            conversation_addition(&base, &incoming, &before, &after, byte_limit)?.map(|addition| {
                ConversationAddition {
                    stage: self,
                    before,
                    after,
                    byte_limit,
                    addition,
                    #[cfg(any(target_vendor = "apple", windows))]
                    previous: None,
                }
            }),
        )
    }
}

impl ConversationAddition<'_> {
    pub fn install(self, destination: &Storage) -> io::Result<()> {
        self.install_after_attachments(destination, || Ok(()))
    }

    pub(super) fn install_after_attachments(
        self,
        destination: &Storage,
        before_publish: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        self.install_checked(destination, before_publish, stream::digest)
    }

    pub(super) fn install_checked(
        self,
        destination: &Storage,
        before_publish: impl FnOnce() -> io::Result<()>,
        digest: impl Fn(&Storage, u64) -> io::Result<[u8; 32]>,
    ) -> io::Result<()> {
        let _conversations = destination.lock_conversation(true).map_err(lock_error)?;
        let _attachments = destination
            .lock_named("attachments.lock")
            .map_err(lock_error)?;
        if digest(destination, self.byte_limit)? != self.before {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let source = Dir::open_ambient_dir(self.stage.path(), ambient_authority())?;
        let source_chats = source.open_dir_nofollow("conversations")?;
        let destination_chats = destination
            .conversations_directory(false)
            .map_err(io::Error::other)?;
        let id = self.addition.id.as_str();
        #[cfg(any(target_vendor = "apple", windows))]
        let mappings = if self.previous.is_none() {
            destination_chats
                .as_ref()
                .map(crate::conversation_history::portable::identities::for_directory)
                .transpose()?
        } else {
            None
        };
        #[cfg(any(target_vendor = "apple", windows))]
        let id = mappings.as_ref().map_or(id, |aliases| aliases.physical(id));
        if let Some(chats) = &destination_chats {
            check_unused(chats, id)?;
        }
        #[cfg(any(target_vendor = "apple", windows))]
        let write = destination.begin_chat_write(id).map_err(lock_error)?;
        #[cfg(any(target_vendor = "apple", windows))]
        if let Some(wire) = &self.previous {
            let chats = destination_chats.as_ref().ok_or_else(invalid_bundle)?;
            publish_attachments(&source, &destination.dir, &self.addition.attachments)?;
            destination.navigation_directory_change(chats, &self.addition.id, || {
                super::fork::publish(
                    &source_chats,
                    chats,
                    &self.addition.id,
                    wire,
                    before_publish,
                )
            })?;
            drop(write);
            return verify_install(digest(destination, self.byte_limit)?, self.after);
        }
        // Compare replays against the original portable record, not just
        // the title or archive state at the time the copy was deleted.
        #[cfg(any(target_vendor = "apple", windows))]
        destination
            .record_installed_copy(&source_chats, &self.addition.id)
            .map_err(io::Error::other)?;
        #[cfg(any(target_vendor = "apple", windows))]
        if let Some(mappings) = mappings.as_ref() {
            use crate::conversation_history::portable::identities;
            let next = source_chats.open_dir_nofollow(&self.addition.id)?;
            identities::localize(&next, mappings)?;
        }
        publish_attachments(&source, &destination.dir, &self.addition.attachments)?;
        before_publish()?;
        if let Some(chats) = destination_chats {
            destination.navigation_directory_change(&chats, id, || {
                rename_noreplace(&source_chats, &self.addition.id, &chats, id)
            })?;
            sync_directory(&chats)?;
        } else {
            drop(source_chats);
            rename_noreplace(&source, "conversations", &destination.dir, "conversations")?;
            sync_directory(&destination.dir)?;
        }
        #[cfg(any(target_vendor = "apple", windows))]
        drop(write);
        verify_install(digest(destination, self.byte_limit)?, self.after)
    }
}

fn check_unused(chats: &Dir, id: &str) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    {
        use std::os::fd::AsRawFd;
        // The borrowed descriptor stays open for the query. On a case-folding
        // volume a single lookup also checks all case variants.
        if unsafe { libc::fpathconf(chats.as_raw_fd(), libc::_PC_CASE_SENSITIVE) } == 0 {
            return match chats.symlink_metadata(id) {
                Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            };
        }
    }
    for entry in chats.entries()? {
        if entry?.file_name().eq_ignore_ascii_case(id) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
    }
    Ok(())
}

fn verify_install(actual: [u8; 32], expected: [u8; 32]) -> io::Result<()> {
    if actual != expected {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    Ok(())
}

/// Confirms the exact postimage when the rename may have completed before its checkpoint.
pub fn confirm_conversation_addition(
    storage: &Storage,
    expected: [u8; 32],
    byte_limit: u64,
) -> io::Result<()> {
    let _conversations = storage.lock_conversation(true).map_err(lock_error)?;
    let _attachments = storage.lock_named("attachments.lock").map_err(lock_error)?;
    if stream::digest(storage, byte_limit)? != expected {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let chats = storage
        .conversations_directory(false)
        .map_err(io::Error::other)?
        .ok_or_else(invalid_bundle)?;
    sync_directory(&storage.dir)?;
    sync_directory(&chats)?;
    #[cfg(any(target_vendor = "apple", windows))]
    super::fork::confirm(&chats)?;
    Ok(())
}

pub(super) fn publish_attachments(
    source: &Dir,
    destination: &Dir,
    ids: &[String],
) -> io::Result<()> {
    let mut missing = Vec::new();
    for id in ids {
        for name in [
            format!("attachment-{id}.bin"),
            format!("attachment-{id}.json"),
        ] {
            match existing(destination, &name)? {
                Some(bytes) if existing(source, &name)?.as_ref() == Some(&bytes) => (),
                Some(_) => return Err(io::ErrorKind::AlreadyExists.into()),
                None => missing.push(name),
            }
        }
    }
    // A crash can leave unreferenced attachments, but not a chat pointing to partial files.
    for name in missing {
        rename_noreplace(source, &name, destination, &name)?;
    }
    sync_directory(destination)
}

pub(super) fn existing(directory: &Dir, name: &str) -> io::Result<Option<Vec<u8>>> {
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    situate_host::fs::nonblocking_file_options(&mut options);
    let file = match directory.open_with(name, &options) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || situate_host::fs::executable(&metadata)
        || !situate_host::fs::enforce_single_link_on_write(&file)?
    {
        return Err(invalid_bundle());
    }
    let mut bytes = Vec::new();
    file.take(MAX_ATTACHMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_ATTACHMENT_BYTES || bytes.len() as u64 != metadata.len() {
        return Err(invalid_bundle());
    }
    Ok(Some(bytes))
}

pub(super) fn lock_error(error: String) -> io::Error {
    if matches!(
        error.as_str(),
        crate::ai_storage::CONVERSATION_BUSY | "native.ai.storage.busy"
    ) {
        io::ErrorKind::WouldBlock.into()
    } else {
        io::Error::other(error)
    }
}
