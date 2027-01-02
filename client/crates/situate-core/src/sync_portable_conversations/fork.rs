use cap_fs_ext::DirExt;

use crate::{
    conversation_history::portable::{
        Addition,
        fork::{records, stage_fork, write_alias},
        identities::{self, ALIASES, PENDING},
    },
    durable_storage::{exchange_directories, rename_noreplace, sync_directory},
};

use super::{addition::existing, *};

pub struct ConversationFork {
    stage: StagedConversations,
    before: [u8; 32],
    after: [u8; 32],
    limit: u64,
    previous: String,
    title: String,
    addition: Addition,
}

impl StagedConversations {
    /// Both stages are canonical exports. The caller verifies their provenance.
    pub fn plan_fork(
        &self,
        local: StagedConversations,
        before: [u8; 32],
        remote: [u8; 32],
        limit: u64,
    ) -> io::Result<Option<ConversationFork>> {
        self.plan_branch(local, before, remote, limit, None, false)
    }

    pub(super) fn plan_branch(
        &self,
        local: StagedConversations,
        before: [u8; 32],
        remote: [u8; 32],
        limit: u64,
        title_copy: Option<String>,
        shared_empty_history: bool,
    ) -> io::Result<Option<ConversationFork>> {
        let destination = open_records(&local, "portable-validation")?;
        let source = open_records(self, "portable-validation")?;
        if stream::digest(&destination, limit)? != before
            || stream::digest(&source, limit)? != remote
        {
            return Ok(None);
        }
        let Some(fork) = stage_fork(
            &destination,
            &source,
            limit,
            title_copy,
            shared_empty_history,
        )?
        else {
            return Ok(None);
        };
        for entry in source.dir.entries()? {
            let name = entry?.file_name();
            if let Some(name) = name.to_str().filter(|name| name.starts_with("attachment-"))
                && let Some(local) = existing(&destination.dir, name)?
                && existing(&source.dir, name)?.as_ref() != Some(&local)
            {
                return Ok(None);
            }
        }
        let after = stream::digest(&destination, limit)?;
        Ok(Some(ConversationFork {
            stage: local,
            before,
            after,
            limit,
            previous: fork.previous,
            title: fork.title,
            addition: Addition {
                id: fork.id,
                attachments: fork.attachments,
            },
        }))
    }
}

impl ConversationFork {
    pub fn copy_details(&self) -> (&str, &str) {
        (&self.addition.id, &self.title)
    }

    pub fn git_fingerprint(&self) -> io::Result<[u8; 32]> {
        let storage = open_records(&self.stage, "portable-validation")?;
        let snapshot = ChatTrees::default().git_snapshot(&storage, self.limit)?;
        if snapshot.stream_digest()? != self.after {
            return Err(invalid_bundle());
        }
        Ok(snapshot.digest())
    }

    pub fn digest(&self) -> [u8; 32] {
        self.after
    }

    pub fn install(self, destination: &Storage) -> io::Result<()> {
        self.install_after_prepare(destination, || Ok(()))
    }

    pub(super) fn install_after_prepare(
        self,
        destination: &Storage,
        before_publish: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        super::ConversationAddition {
            stage: &self.stage,
            before: self.before,
            after: self.after,
            byte_limit: self.limit,
            addition: self.addition,
            previous: Some(self.previous),
        }
        .install_after_attachments(destination, before_publish)
    }
}

pub(super) fn publish(
    source: &Dir,
    target: &Dir,
    fork: &str,
    wire: &str,
    before_publish: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let identities = identities::for_directory(target)?;
    identities.check_capacity()?;
    if identities.physical(fork) != fork {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    identities::localize(&source.open_dir_nofollow(fork)?, &identities)?;
    let source_records = records(source)?;
    let staged = source_records.open_dir_nofollow(fork)?;
    write_alias(&staged, identities.physical(wire), wire)?;
    rename_noreplace(source, fork, &staged, PENDING)?;
    sync_directory(&staged)?;
    drop(staged);
    sync_directory(&source_records)?;
    sync_directory(source)?;
    let destination_records = records(target)?;
    match rename_noreplace(&source_records, fork, &destination_records, fork) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let old = destination_records.open_dir_nofollow(fork)?;
            // An installed identity is never replaced, including after chat deletion.
            old.open_dir_nofollow(PENDING)?;
            drop(old);
            exchange_directories(&source_records, &destination_records, fork)?;
        }
        Err(error) => return Err(error),
    }
    sync_directory(&destination_records)?;
    sync_directory(&source_records)?;
    let candidate = destination_records.open_dir_nofollow(fork)?;
    before_publish()?;
    rename_noreplace(&candidate, PENDING, target, fork)?;
    sync_directory(target)?;
    sync_directory(&candidate)
}

pub(super) fn confirm(target: &Dir) -> io::Result<()> {
    let aliases = match target.open_dir_nofollow(ALIASES) {
        Ok(aliases) => aliases,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in aliases.entries()? {
        let entry = entry?;
        if !crate::ignored_files::local_artifact(&entry)? {
            sync_directory(&aliases.open_dir_nofollow(entry.file_name())?)?;
        }
    }
    sync_directory(&aliases)
}
