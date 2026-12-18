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
    git: bool,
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
        let digest = |storage: &Storage, limit| {
            Ok(if self.git {
                trees.check_destination(storage, limit, &id)?
            } else {
                trees.snapshot(storage, limit)?
            }
            .digest())
        };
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
        if self.git && incoming.chat_fingerprint(limit).map_err(io::Error::other)? != after {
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
            git: self.git,
            before: self.digest(),
            after,
            limit,
        }))
    }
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
