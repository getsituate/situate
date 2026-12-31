use super::*;
use crate::{
    conversation_history::portable::{Addition, Continuation, history_extension},
    sync_git_snapshot::workspace::WorkspaceHistory,
};
use git2::{Delta, Oid, Repository};

impl StagedConversations {
    pub fn checked_stream_digest(&self, expected: [u8; 32], limit: u64) -> io::Result<[u8; 32]> {
        let storage = open_records(self, "portable-validation")?;
        let snapshot = ChatTrees::default().git_snapshot(&storage, limit)?;
        if snapshot.digest() != expected {
            return Err(invalid_bundle());
        }
        snapshot.stream_digest()
    }
}

pub struct ChatChange {
    stage: StagedConversations,
    change: Change,
    before: [u8; 32],
    after: [u8; 32],
    limit: u64,
}

enum Change {
    New(Addition),
    Append(Continuation),
}

impl ChatChange {
    pub fn install(self, destination: &Storage, trees: &ChatTrees) -> io::Result<()> {
        let id = match &self.change {
            Change::New(addition) => addition.id.clone(),
            Change::Append(changes) => changes.id.clone(),
        };
        let digest =
            |storage: &Storage, limit| Ok(trees.check_destination(storage, limit, &id)?.digest());
        match self.change {
            Change::New(addition) => ConversationAddition {
                stage: &self.stage,
                before: self.before,
                after: self.after,
                byte_limit: self.limit,
                addition,
                previous: None,
            }
            .install_checked(destination, || Ok(()), digest),
            Change::Append(changes) => continuation::ConversationContinuation {
                stage: &self.stage,
                before: self.before,
                after: self.after,
                limit: self.limit,
                changes,
            }
            .install_checked(destination, digest),
        }
    }
}

pub struct ChatStep {
    pub after: [u8; 32],
    pub complete: bool,
    action: ChatAction,
}

enum ChatAction {
    Change(ChatChange),
    Fork(ConversationFork),
}

impl ChatStep {
    pub fn from_fork(fork: ConversationFork, complete: bool) -> io::Result<Self> {
        Ok(Self {
            after: fork.git_fingerprint()?,
            complete,
            action: ChatAction::Fork(fork),
        })
    }

    pub fn copy_details(&self) -> Option<(&str, &str)> {
        match &self.action {
            ChatAction::Change(_) => None,
            ChatAction::Fork(fork) => Some(fork.copy_details()),
        }
    }

    pub fn install(self, destination: &Storage, trees: &ChatTrees) -> io::Result<()> {
        match self.action {
            ChatAction::Change(change) => change.install(destination, trees),
            ChatAction::Fork(fork) => fork.install(destination),
        }
    }
}

impl ChatSnapshot {
    /// Compare only a checked publication with the captured local projection.
    /// The caller binds both digests to the receive intent before installation.
    pub fn plan_change(
        &self,
        incoming: &WorkspaceHistory,
        after: [u8; 32],
        parent: &Path,
        limit: u64,
    ) -> io::Result<Option<ChatChange>> {
        if incoming.chat_fingerprint(limit).map_err(io::Error::other)? != after {
            return Err(invalid_bundle());
        }
        self.plan_tree_change(
            incoming.files().path(),
            incoming.chat_tree(),
            after,
            parent,
            limit,
        )
    }

    pub fn plan_independent_change(
        &self,
        incoming: &WorkspaceHistory,
        publications: impl Iterator<Item = [u8; 20]>,
        expected: [u8; 32],
        parent: &Path,
        limit: u64,
    ) -> io::Result<Option<ChatStep>> {
        let Some(base) = incoming
            .previous_chats(publications, expected, limit)
            .map_err(io::Error::other)?
        else {
            return Ok(None);
        };
        self.plan_independent_tree(
            incoming.files().path(),
            base,
            incoming.chat_tree(),
            parent,
            limit,
        )
    }

    pub(super) fn plan_independent_tree(
        &self,
        source: &Path,
        base: Oid,
        target: (Oid, &stream::git_tree::VerifiedChats),
        parent: &Path,
        limit: u64,
    ) -> io::Result<Option<ChatStep>> {
        let repo = self.open()?;
        repo.odb()
            .map_err(io::Error::other)?
            .add_disk_alternate(source.join("objects").to_str().ok_or_else(invalid_bundle)?)
            .map_err(io::Error::other)?;
        let Some((merged, complete, diverged)) =
            next_chat(&repo, base, self.tree, target).map_err(io::Error::other)?
        else {
            return Ok(None);
        };
        if complete && self.tree == base {
            return Ok(None);
        }
        let mut verified = self.verified.as_ref().clone();
        stream::git_tree::check_tree(
            &repo,
            merged,
            limit,
            stream::Projection::VerifyPortable,
            &mut verified,
        )?;
        let after = verified.fingerprint(merged, limit)?.1;
        if let Some(change) =
            self.plan_tree_change(source, (merged, &verified), after, parent, limit)?
        {
            return Ok(Some(ChatStep {
                after,
                complete,
                action: ChatAction::Change(change),
            }));
        }
        if diverged {
            // Project just this branch onto the local export. The fork planner
            // still verifies the common entries, attachments and dependent chats.
            let stage = |tree| -> io::Result<_> {
                use std::io::Seek;
                let mut file = tempfile::tempfile_in(parent)?;
                read_git_tree(&repo, tree, &mut file, limit)?;
                file.rewind()?;
                let stage = reconstruct_stream(file, parent, limit)?;
                let digest = stream::digest(&open_records(&stage, "portable-validation")?, limit)?;
                Ok((stage, digest))
            };
            let (left, before) = stage(self.tree)?;
            let (right, remote) = stage(merged)?;
            let Some(fork) = right.plan_fork(left, before, remote, limit)? else {
                return Ok(None);
            };
            return ChatStep::from_fork(fork, complete).map(Some);
        }
        Ok(None)
    }

    pub(super) fn plan_tree_change(
        &self,
        source: &Path,
        (target, verified): (Oid, &stream::git_tree::VerifiedChats),
        after: [u8; 32],
        parent: &Path,
        limit: u64,
    ) -> io::Result<Option<ChatChange>> {
        let repo = self.open()?;
        let alternate = source.join("objects");
        repo.odb()
            .map_err(io::Error::other)?
            .add_disk_alternate(alternate.to_str().ok_or_else(invalid_bundle)?)
            .map_err(io::Error::other)?;
        let Some(id) = one_chat(&repo, self.tree, target)? else {
            return Ok(None);
        };
        let stage = fresh_stage(parent)?;
        let right = open_records(&stage, "portable-validation")?;
        let Some(attachments) = verified.checkout(&repo, target, &id, &right, limit)? else {
            return Ok(None);
        };
        let change = if self.verified.contains(&id) {
            let base = fresh_stage(parent)?;
            let left = open_records(&base, "portable-validation")?;
            self.verified
                .checkout(&repo, self.tree, &id, &left, limit)?
                .ok_or_else(invalid_bundle)?;
            let Some(changes) = history_extension(&left, &right, limit)? else {
                return Ok(None);
            };
            Change::Append(changes)
        } else {
            Change::New(Addition { id, attachments })
        };
        Ok(Some(ChatChange {
            stage,
            change,
            before: self.digest(),
            after,
            limit,
        }))
    }
}

// Keep the transcript and its selection together. The archive flag is
// independent, even when both devices have advanced the same conversation.
fn merge_archive(
    repo: &Repository,
    base: Oid,
    local: Oid,
    incoming: Oid,
) -> Result<Option<Oid>, git2::Error> {
    let old = repo.find_tree(base)?;
    let here = repo.find_tree(local)?;
    let there = repo.find_tree(incoming)?;
    let archive = |tree: &git2::Tree<'_>| tree.get_name("archive.json").map(|e| e.id());
    let Some(selected) =
        crate::sync_reconciliation::choose(archive(&old), archive(&here), archive(&there))
    else {
        return Ok(None);
    };
    let only_archive = repo
        .diff_tree_to_tree(Some(&old), Some(&there), None)?
        .deltas()
        .all(|d| d.new_file().path_bytes() == Some(b"archive.json"));
    let transcript = if only_archive { &here } else { &there };
    if archive(transcript) == selected {
        return Ok(Some(transcript.id()));
    }
    let mut next = repo.treebuilder(Some(transcript))?;
    if let Some(oid) = selected {
        next.insert("archive.json", oid, 0o100644)?;
    } else {
        next.remove("archive.json")?;
    }
    next.write().map(Some)
}

fn next_chat(
    repo: &Repository,
    base: Oid,
    local: Oid,
    (target, verified): (Oid, &stream::git_tree::VerifiedChats),
) -> Result<Option<(Oid, bool, bool)>, git2::Error> {
    let before = repo.find_tree(base)?;
    let here = repo.find_tree(local)?;
    let incoming = repo.find_tree(target)?;
    let entry = |tree: &git2::Tree<'_>, name: &str| tree.get_name(name).map(|e| e.id());
    if entry(&before, "initialized.json") != entry(&incoming, "initialized.json") {
        return Ok(None);
    }
    let chats = |tree: &git2::Tree<'_>| {
        entry(tree, "chats")
            .map(|oid| repo.find_tree(oid))
            .transpose()
    };
    let (Some(left), Some(right)) = (chats(&here)?, chats(&incoming)?) else {
        return Ok(None);
    };
    let prior = chats(&before)?;
    let mut pending = std::collections::BTreeSet::new();
    let mut selected = None;
    let diff = repo.diff_tree_to_tree(prior.as_ref(), Some(&right), None)?;
    for delta in diff.deltas() {
        let Some(path) = delta.new_file().path().and_then(Path::to_str) else {
            return Ok(None);
        };
        let Some((id, _)) = path.split_once('/') else {
            return Ok(None);
        };
        if pending.contains(id) {
            continue;
        }
        let current = entry(&left, id);
        let old = prior.as_ref().and_then(|tree| entry(tree, id));
        let incoming = match (old, current, entry(&right, id)) {
            (Some(base), Some(here), Some(there)) if here != base && here != there => {
                let Some(next) = merge_archive(repo, base, here, there)? else {
                    return Ok(None);
                };
                Some(next)
            }
            (_, _, incoming) => incoming,
        };
        if current == incoming {
            continue;
        }
        pending.insert(id.to_owned());
        if let Some(next) = incoming {
            let diverged = old != current;
            if !diverged || (selected.is_none() && current.is_some()) {
                selected = Some((id.to_owned(), next, diverged));
            }
        }
    }
    let Some((id, next, diverged)) = selected else {
        return Ok(None);
    };
    let mut updated = repo.treebuilder(Some(&left))?;
    updated.insert(&id, next, 0o040000)?;
    let mut root = repo.treebuilder(Some(&here))?;
    root.insert("chats", updated.write()?, 0o040000)?;
    let mut additions = verified.attachments_for(&id).peekable();
    if additions.peek().is_some() {
        let local = entry(&here, "attachments")
            .map(|oid| repo.find_tree(oid))
            .transpose()?;
        let mut images = repo.treebuilder(local.as_ref())?;
        for (name, oid) in additions {
            if local
                .as_ref()
                .and_then(|tree| entry(tree, name))
                .is_some_and(|present| present != oid)
            {
                return Ok(None);
            }
            images.insert(name, oid, 0o040000)?;
        }
        root.insert("attachments", images.write()?, 0o040000)?;
    }
    Ok(Some((root.write()?, pending.len() == 1, diverged)))
}

fn one_chat(repo: &Repository, before: Oid, after: Oid) -> io::Result<Option<String>> {
    let old = repo.find_tree(before).map_err(io::Error::other)?;
    let new = repo.find_tree(after).map_err(io::Error::other)?;
    let diff = repo
        .diff_tree_to_tree(Some(&old), Some(&new), None)
        .map_err(io::Error::other)?;
    let mut selected = None;
    for delta in diff.deltas() {
        let path = delta
            .new_file()
            .path()
            .and_then(Path::to_str)
            .ok_or_else(invalid_bundle)?;
        match path.split_once('/') {
            Some(("chats", rest)) => {
                let (id, _) = rest.split_once('/').ok_or_else(invalid_bundle)?;
                if selected.as_deref().is_some_and(|known| known != id) {
                    return Ok(None);
                }
                selected = Some(id.to_owned());
            }
            Some(("attachments", _)) if delta.status() == Delta::Added => {}
            None if path == "initialized.json" => {}
            _ => return Ok(None),
        }
    }
    Ok(selected)
}
