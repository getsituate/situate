use std::io::{Seek, SeekFrom};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::OpenOptions;

use super::{
    addition::{existing, lock_error, publish_attachments},
    *,
};
use crate::{
    conversation_history::portable::{
        Continuation, copy_retained_history, history_extension, identities,
    },
    durable_storage::{exchange_directory_names, sync_directory},
};

pub enum ConversationChange<'a> {
    Addition(super::ConversationAddition<'a>),
    Continuation(ConversationContinuation<'a>),
}

pub struct ConversationContinuation<'a> {
    pub(super) stage: &'a StagedConversations,
    pub(super) before: [u8; 32],
    pub(super) after: [u8; 32],
    pub(super) limit: u64,
    pub(super) changes: Continuation,
}

impl StagedConversations {
    pub fn plan_live_change(
        &self,
        base: &StagedConversations,
        before: [u8; 32],
        after: [u8; 32],
        limit: u64,
    ) -> io::Result<Option<ConversationChange<'_>>> {
        if let Some(addition) = self.plan_addition(base, before, after, limit)? {
            return Ok(Some(ConversationChange::Addition(addition)));
        }
        let local = open_records(base, "portable-validation")?;
        let remote = open_records(self, "portable-validation")?;
        let Some(changes) = history_extension(&local, &remote, limit)? else {
            return Ok(None);
        };
        if stream::digest(&local, limit)? != before || stream::digest(&remote, limit)? != after {
            return Ok(None);
        }
        for entry in local.dir.entries()? {
            let name = entry?.file_name();
            if let Some(name) = name.to_str().filter(|name| name.starts_with("attachment-"))
                && existing(&local.dir, name)? != existing(&remote.dir, name)?
            {
                return Ok(None);
            }
        }
        Ok(Some(ConversationChange::Continuation(
            ConversationContinuation {
                stage: self,
                before,
                after,
                limit,
                changes,
            },
        )))
    }
}

impl ConversationChange<'_> {
    pub fn install(self, destination: &Storage) -> io::Result<()> {
        match self {
            Self::Addition(plan) => plan.install(destination),
            Self::Continuation(plan) => plan.install_checked(destination, stream::digest),
        }
    }
}

impl ConversationContinuation<'_> {
    pub(super) fn install_checked(
        self,
        destination: &Storage,
        digest: impl Fn(&Storage, u64) -> io::Result<[u8; 32]>,
    ) -> io::Result<()> {
        let _conversations = destination.lock_conversation(true).map_err(lock_error)?;
        let _attachments = destination
            .lock_named("attachments.lock")
            .map_err(lock_error)?;
        if digest(destination, self.limit)? != self.before {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let directory = destination
            .conversations_directory(false)
            .map_err(io::Error::other)?
            .ok_or_else(invalid_bundle)?;
        let identities = identities::for_directory(&directory)?;
        let wire = self.changes.id;
        let id = identities.physical(&wire);
        let current = directory.open_dir_nofollow(id)?;
        let stage = open_records(self.stage, "portable-validation")?;
        let source = stage.dir.open_dir_nofollow("conversations")?;
        let replacement = source.open_dir_nofollow(&wire)?;
        for entry in current.entries()? {
            let entry = entry?;
            if crate::ignored_files::local_artifact(&entry)? {
                // The old chat is discarded after the swap. Preserve open
                // editor handles without adding their bytes to the export.
                let name = entry.file_name();
                current.hard_link(&name, &replacement, &name)?;
                if !replacement.symlink_metadata(&name)?.is_file() {
                    return Err(io::ErrorKind::Unsupported.into());
                }
                continue;
            }
            if !entry.file_type()?.is_file()
                || !matches!(
                    entry.file_name().to_str(),
                    Some("history.jsonl" | "metadata.json" | "archive.json")
                )
            {
                return Err(io::ErrorKind::Unsupported.into());
            }
        }
        identities::localize(&replacement, &identities)?;
        let mut suffix = replacement.open_with(
            "history.jsonl",
            OpenOptions::new().read(true).follow(FollowSymlinks::No),
        )?;
        let limit = self
            .limit
            .checked_sub(self.changes.suffix_bytes)
            .ok_or_else(invalid_bundle)?;
        if suffix.metadata()?.len() != self.changes.prefix_bytes + self.changes.suffix_bytes {
            return Err(invalid_bundle());
        }
        suffix.seek(SeekFrom::Start(self.changes.prefix_bytes))?;
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        situate_host::fs::private_file_options(&mut options);
        let mut file = replacement.open_with("history.tmp", &options)?;
        copy_retained_history(&current, limit, &mut file)?;
        if io::copy(&mut suffix.take(self.changes.suffix_bytes), &mut file)?
            != self.changes.suffix_bytes
        {
            return Err(invalid_bundle());
        }
        file.sync_all()?;
        replacement.rename("history.tmp", &replacement, "history.jsonl")?;
        sync_directory(&replacement)?;
        publish_attachments(&stage.dir, &destination.dir, &self.changes.attachments)?;
        // Metadata and its selected history must become visible together.
        destination.navigation_directory_change(&directory, id, || {
            exchange_directory_names(&source, &wire, &directory, id)
        })?;
        sync_directory(&directory)?;
        sync_directory(&source)?;
        if digest(destination, self.limit)? != self.after {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    }
}
