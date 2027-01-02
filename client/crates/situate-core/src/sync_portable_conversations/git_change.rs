use super::*;
use crate::{
    conversation_history::portable::{Addition, Continuation, UpdatePolicy, history_extension},
    sync_git_snapshot::workspace::WorkspaceHistory,
};
use git2::{Delta, Oid, Repository};

mod deletion;
mod metadata;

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
    change: Change,
    before: [u8; 32],
    after: [u8; 32],
    limit: u64,
}

enum Change {
    Initialize,
    New(StagedConversations, Addition),
    Update(StagedConversations, Continuation),
    Delete {
        wire: String,
        retain: Option<(StagedConversations, String)>,
    },
}

fn chat_id_receipt(id: &str) -> [u8; 32] {
    ring::digest::digest(&ring::digest::SHA256, id.as_bytes())
        .as_ref()
        .try_into()
        .expect("SHA-256")
}

fn replacement_receipt(stage: &StagedConversations, id: &str) -> io::Result<[u8; 32]> {
    use cap_fs_ext::DirExt;
    let source = open_records(stage, "portable-validation")?;
    let root = source
        .conversations_directory(false)
        .map_err(io::Error::other)?
        .ok_or_else(invalid_bundle)?;
    let replacement = root.open_dir_nofollow(id)?;
    crate::conversation_history::device::update_receipt(&replacement).map_err(io::Error::other)
}

impl continuation::ConversationChange<'_> {
    pub fn receipt(&self) -> io::Result<[u8; 32]> {
        match self {
            Self::Addition(plan) => Ok(chat_id_receipt(&plan.addition.id)),
            Self::Continuation(plan) => replacement_receipt(plan.stage, &plan.changes.id),
        }
    }
}

impl ChatChange {
    pub(super) fn requires_signed_history(&self, before: &ChatSnapshot) -> bool {
        // A deletion receipt can name a different copy of the same continuation.
        matches!(&self.change, Change::New(_, addition)
            if deletion::is_copy_id(&addition.id)
                || before.identities.physical(&addition.id) != addition.id)
    }

    pub fn receipt(&self) -> io::Result<Option<[u8; 32]>> {
        match &self.change {
            Change::New(_, addition) => Ok(Some(chat_id_receipt(&addition.id))),
            Change::Delete {
                retain: Some((_, id)),
                ..
            } => Ok(Some(chat_id_receipt(id))),
            Change::Update(stage, changes) => replacement_receipt(stage, &changes.id).map(Some),
            _ => Ok(None),
        }
    }

    fn initialize(&self, storage: &Storage) -> io::Result<()> {
        let _lock = storage
            .lock_conversation(true)
            .map_err(addition::lock_error)?;
        if storage
            .conversations_directory(false)
            .map_err(io::Error::other)?
            .is_some()
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        storage
            .conversations_directory(true)
            .map_err(io::Error::other)?;
        if ChatTrees::default()
            .git_snapshot(storage, self.limit)?
            .digest()
            != self.after
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    }

    pub fn install(self, destination: &Storage, trees: &ChatTrees) -> io::Result<()> {
        let digest = |id: String| {
            move |storage: &Storage, limit| {
                Ok(trees.check_destination(storage, limit, &id)?.digest())
            }
        };
        match self.change {
            Change::Initialize => self.initialize(destination),
            Change::New(stage, addition) => {
                let check = digest(addition.id.clone());
                ConversationAddition {
                    stage: &stage,
                    before: self.before,
                    after: self.after,
                    byte_limit: self.limit,
                    addition,
                    previous: None,
                }
                .install_checked(destination, || Ok(()), check)
            }
            Change::Delete { wire, retain } => deletion::install(
                destination,
                &wire,
                self.before,
                self.after,
                self.limit,
                trees,
                retain,
            ),
            Change::Update(stage, changes) => {
                let check = digest(changes.id.clone());
                continuation::ConversationContinuation {
                    stage: &stage,
                    before: self.before,
                    after: self.after,
                    limit: self.limit,
                    changes,
                }
                .install_checked(destination, check)
            }
        }
    }
}

pub struct ChatBatch<'a> {
    pub publications: &'a [[u8; 20]],
    pub base: [u8; 32],
    pub partial: Option<([u8; 20], [u8; 32])>,
    pub completed: &'a [u8],
}

pub struct ChatStep {
    pub after: [u8; 32],
    pub received_chat: Option<u32>,
    pub complete: bool,
    action: ChatAction,
    copy: Option<(String, String)>,
}

enum ChatAction {
    Change(ChatChange),
    Fork(ConversationFork),
    Confirm { digest: [u8; 32], limit: u64 },
}

impl ChatStep {
    pub fn adds_chat(&self) -> bool {
        matches!(
            self.action,
            ChatAction::Change(ChatChange {
                change: Change::New(..),
                ..
            })
        )
    }

    pub fn updates_existing_chat(&self) -> bool {
        matches!(
            self.action,
            ChatAction::Change(ChatChange {
                change: Change::Update(..),
                ..
            })
        )
    }

    pub fn retained_on_deletion(
        &self,
        snapshot: &ChatSnapshot,
    ) -> io::Result<Option<std::sync::Arc<dyn RetainedChat>>> {
        if let ChatAction::Change(ChatChange {
            change:
                Change::Delete {
                    wire,
                    retain: Some(_),
                },
            ..
        }) = &self.action
        {
            return snapshot.retained_chat(wire);
        }
        Ok(None)
    }

    pub fn from_fork(fork: ConversationFork, complete: bool) -> io::Result<Self> {
        Ok(Self {
            after: fork.git_fingerprint()?,
            received_chat: None,
            complete,
            action: ChatAction::Fork(fork),
            copy: None,
        })
    }

    pub fn receipt(&self) -> io::Result<Option<[u8; 32]>> {
        match &self.action {
            ChatAction::Change(change) => change.receipt(),
            ChatAction::Fork(fork) => Ok(Some(chat_id_receipt(fork.copy_details().0))),
            ChatAction::Confirm { .. } => Ok(None),
        }
    }

    pub fn copy_details(&self) -> Option<(&str, &str)> {
        match &self.action {
            ChatAction::Change(_) | ChatAction::Confirm { .. } => self
                .copy
                .as_ref()
                .map(|(id, title)| (id.as_str(), title.as_str())),
            ChatAction::Fork(fork) => Some(fork.copy_details()),
        }
    }

    pub fn install(self, destination: &Storage, trees: &ChatTrees) -> io::Result<()> {
        match self.action {
            ChatAction::Change(change) => change.install(destination, trees),
            ChatAction::Fork(fork) => fork.install(destination),
            ChatAction::Confirm { digest, limit } => {
                confirm_conversation_addition(destination, digest, limit)
            }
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
        let change = self.plan_tree_change(
            incoming.files().path(),
            incoming.chat_tree(),
            after,
            parent,
            limit,
        )?;
        Ok(change.filter(|plan| !plan.requires_signed_history(self)))
    }

    pub fn plan_independent_change(
        &self,
        incoming: &WorkspaceHistory,
        publications: impl Iterator<Item = [u8; 20]>,
        batch: ChatBatch<'_>,
        parent: &Path,
        limit: u64,
    ) -> io::Result<Option<ChatStep>> {
        let mut publications = publications.peekable();
        let mut anchor = publications.peek().copied();
        let Some((base, _)) = incoming
            .previous_chats(
                publications.inspect(|id| anchor = Some(*id)),
                batch.base,
                limit,
            )
            .map_err(io::Error::other)?
        else {
            return Ok(None);
        };
        let prior;
        let target = if let Some((publication, digest)) = batch.partial {
            if self.digest() == digest {
                return self.confirm_step(limit);
            }
            prior = incoming
                .previous_chats(std::iter::once(publication), digest, limit)
                .map_err(io::Error::other)?
                .ok_or_else(invalid_bundle)?;
            (prior.0, &prior.1)
        } else {
            incoming.chat_tree()
        };
        // An unchanged chat tree can appear in several signed publications.
        // Bound skipped deletions by the integrated publication, not its tree.
        let history = incoming.published_chat_trees(batch.publications, batch.partial.map(|p| p.0));
        let skipped = history
            .clone()
            .position(|(id, tree)| Some(id) == anchor && tree == base)
            .unwrap_or(0);
        self.plan_history(
            incoming.files().path(),
            (base, history.map(|(_, tree)| tree), skipped),
            target,
            parent,
            limit,
            batch.completed,
        )
    }

    fn confirm_step(&self, limit: u64) -> io::Result<Option<ChatStep>> {
        Ok(Some(ChatStep {
            after: self.digest(),
            received_chat: None,
            complete: true,
            copy: None,
            action: ChatAction::Confirm {
                digest: self.stream_digest()?,
                limit,
            },
        }))
    }

    #[cfg(test)]
    pub(super) fn plan_independent_tree(
        &self,
        source: &Path,
        base: Oid,
        target: (Oid, &stream::git_tree::VerifiedChats),
        parent: &Path,
        limit: u64,
    ) -> io::Result<Option<ChatStep>> {
        self.plan_batch(
            source,
            (base, std::iter::empty()),
            target,
            parent,
            limit,
            &[],
        )
    }

    #[cfg(test)]
    pub(super) fn plan_batch(
        &self,
        source: &Path,
        (base, publications): (Oid, impl Iterator<Item = Oid> + Clone),
        target: (Oid, &stream::git_tree::VerifiedChats),
        parent: &Path,
        limit: u64,
        completed: &[u8],
    ) -> io::Result<Option<ChatStep>> {
        let skipped = publications
            .clone()
            .position(|tree| tree == base)
            .unwrap_or(0);
        self.plan_history(
            source,
            (base, publications, skipped),
            target,
            parent,
            limit,
            completed,
        )
    }

    fn plan_history(
        &self,
        source: &Path,
        (base, publications, skipped): (Oid, impl Iterator<Item = Oid> + Clone, usize),
        target: (Oid, &stream::git_tree::VerifiedChats),
        parent: &Path,
        limit: u64,
        completed: &[u8],
    ) -> io::Result<Option<ChatStep>> {
        let repo = self.open()?;
        repo.odb()
            .map_err(io::Error::other)?
            .add_disk_alternate(source.join("objects").to_str().ok_or_else(invalid_bundle)?)
            .map_err(io::Error::other)?;
        if self.tree == base && empty_transition(&repo, base, target.0).map_err(io::Error::other)? {
            let after = target.1.fingerprint(target.0, limit)?.1;
            return Ok(Some(ChatStep {
                after,
                received_chat: None,
                complete: true,
                copy: None,
                action: ChatAction::Change(ChatChange {
                    change: Change::Initialize,
                    before: self.digest(),
                    after,
                    limit,
                }),
            }));
        }
        let mut pending =
            match next_chat(&repo, base, self, target, completed, publications, skipped)? {
                Some(Selection::Apply(change)) => change,
                Some(Selection::Confirm) => return self.confirm_step(limit),
                Some(Selection::AlignCopy { wire, copy }) => {
                    let mut step = deletion::keep_local(self, &wire, copy, parent, limit)?;
                    step.copy = None;
                    step.complete = step.after == target.1.fingerprint(target.0, limit)?.1;
                    return Ok(Some(step));
                }
                None => return Ok(None),
            };
        let complete = pending.complete;
        let diverged = pending.diverged;
        if diverged && pending.next.is_none() {
            let copy = deletion::copy_id(pending.current.ok_or_else(invalid_bundle)?);
            let mut step = deletion::keep_local(self, &pending.id, copy, parent, limit)?;
            step.complete = complete;
            step.received_chat = pending.position;
            return Ok(Some(step));
        }
        let original = pending.id.clone();
        let copy = pending.copy.take();
        if let Some((id, _)) = &copy {
            pending.id.clone_from(id);
        }
        let copy = copy.filter(|_| pending.current.is_none());
        let (images, source) = if pending.keeps_local_attachments(&repo)? {
            (self.verified.as_ref(), &pending.id)
        } else {
            (target.1, &original)
        };
        let Some(merged) = pending
            .merge(&repo, self, images, source)
            .map_err(io::Error::other)?
        else {
            return Ok(None);
        };
        let mut verified = self.verified.as_ref().clone();
        stream::git_tree::check_tree(
            &repo,
            merged,
            limit,
            stream::Projection::VerifyPortable,
            &mut verified,
        )?;
        let after = verified.fingerprint(merged, limit)?.1;
        let policy = if pending.relink {
            UpdatePolicy::TranslateOrigin
        } else if diverged {
            UpdatePolicy::Concurrent
        } else {
            UpdatePolicy::OneSided
        };
        if let Some(change) =
            self.prepare_change(&repo, (merged, &verified), after, parent, limit, policy)?
        {
            return Ok(Some(ChatStep {
                after,
                complete,
                received_chat: pending.position,
                action: ChatAction::Change(change),
                copy,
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
            let Some(fork) = right.plan_branch(
                left,
                before,
                remote,
                limit,
                pending.title_copy,
                pending.shared_empty_history,
            )?
            else {
                return Ok(None);
            };
            let mut step = ChatStep::from_fork(fork, complete)?;
            step.received_chat = pending.position;
            if !complete && step.after == target.1.fingerprint(target.0, limit)?.1 {
                step.complete = true;
            }
            return Ok(Some(step));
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
        self.prepare_change(
            &repo,
            (target, verified),
            after,
            parent,
            limit,
            UpdatePolicy::OneSided,
        )
    }

    fn prepare_change(
        &self,
        repo: &Repository,
        (target, verified): (Oid, &stream::git_tree::VerifiedChats),
        after: [u8; 32],
        parent: &Path,
        limit: u64,
        policy: UpdatePolicy,
    ) -> io::Result<Option<ChatChange>> {
        let plan = |change| {
            Some(ChatChange {
                change,
                before: self.digest(),
                after,
                limit,
            })
        };
        let Some(id) = one_chat(repo, self.tree, target)? else {
            return if empty_transition(repo, self.tree, target).map_err(io::Error::other)? {
                Ok(plan(Change::Initialize))
            } else {
                Ok(None)
            };
        };
        if self.verified.contains(&id) && !verified.contains(&id) {
            if self.has_draft(&id)? {
                return Ok(None);
            }
            return Ok(plan(Change::Delete {
                wire: id,
                retain: None,
            }));
        }
        let stage = fresh_stage(parent)?;
        let right = open_records(&stage, "portable-validation")?;
        let Some(attachments) = verified.checkout(repo, target, &id, &right, limit)? else {
            return Ok(None);
        };
        let change = if self.verified.contains(&id) {
            let base = fresh_stage(parent)?;
            let left = open_records(&base, "portable-validation")?;
            self.verified
                .checkout(repo, self.tree, &id, &left, limit)?
                .ok_or_else(invalid_bundle)?;
            let Some(changes) = history_extension(&left, &right, limit, policy)? else {
                return Ok(None);
            };
            Change::Update(stage, changes)
        } else {
            Change::New(stage, Addition { id, attachments })
        };
        Ok(plan(change))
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
    let selected =
        match crate::sync_reconciliation::choose(archive(&old), archive(&here), archive(&there)) {
            Some(flag) => flag,
            None => {
                // All three representations differ. Missing and explicit false
                // both mean restored; keep the explicit value of the change.
                let restored = Oid::hash_object(git2::ObjectType::Blob, b"false")?;
                let archived = Oid::hash_object(git2::ObjectType::Blob, b"true")?;
                let flag = if archive(&old) == Some(archived) {
                    restored
                } else {
                    archived
                };
                if ![archive(&here), archive(&there)].contains(&Some(flag)) {
                    return Ok(None);
                }
                Some(flag)
            }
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

enum Selection {
    Apply(PendingChat),
    AlignCopy { wire: String, copy: String },
    Confirm,
}

struct PendingChat {
    id: String,
    position: Option<u32>,
    title_copy: Option<String>,
    shared_empty_history: bool,
    current: Option<Oid>,
    next: Option<Oid>,
    diverged: bool,
    relink: bool,
    intermediate: bool,
    copy: Option<(String, String)>,
    complete: bool,
}

fn next_chat(
    repo: &Repository,
    base: Oid,
    snapshot: &ChatSnapshot,
    (target, verified): (Oid, &stream::git_tree::VerifiedChats),
    completed: &[u8],
    publications: impl Iterator<Item = Oid> + Clone,
    skipped_count: usize,
) -> io::Result<Option<Selection>> {
    let local = snapshot.tree;
    let before = repo.find_tree(base).map_err(io::Error::other)?;
    let here = repo.find_tree(local).map_err(io::Error::other)?;
    let incoming = repo.find_tree(target).map_err(io::Error::other)?;
    let entry = |tree: &git2::Tree<'_>, name: &str| tree.get_name(name).map(|e| e.id());
    let chats = |tree: &git2::Tree<'_>| {
        entry(tree, "chats")
            .map(|oid| repo.find_tree(oid))
            .transpose()
    };
    let left = chats(&here).map_err(io::Error::other)?;
    let right = chats(&incoming).map_err(io::Error::other)?;
    let prior = chats(&before).map_err(io::Error::other)?;
    if prior.is_some() && entry(&before, "initialized.json") != entry(&incoming, "initialized.json")
    {
        return Ok(None);
    }
    // Positions refer to the immutable signed target, never the changing local tree.
    let mut received = std::collections::BTreeSet::new();
    if let Some(tree) = &right
        && !completed.is_empty()
    {
        for (index, chat) in tree.iter().enumerate() {
            if completed
                .get(index / 8)
                .is_some_and(|byte| byte & (1 << (index % 8)) != 0)
            {
                received.insert(chat.name().map_err(|_| invalid_bundle())?.to_owned());
            }
        }
    }
    // Two receivers can independently preserve the same signed edit. Its
    // original tree, not the larger local revision number, proves their base.
    let mut published_splits = std::collections::BTreeMap::new();
    let mut shared_copies = std::collections::BTreeMap::new();
    let mut copy_bases = std::collections::BTreeMap::new();
    if let Some(right) = &right {
        let local_has = |id: &str| {
            left.as_ref()
                .is_some_and(|tree| tree.get_name(id).is_some())
        };
        let sources = deletion::copy_sources(
            repo,
            prior.as_ref(),
            (snapshot, left.as_ref()),
            right,
            publications.clone(),
        )?;
        for (id, &(original, offset)) in &sources {
            let copy = deletion::copy_id(original);
            if right.get_name(&copy).is_some()
                && (local_has(&copy) || snapshot.deleted_copy(&copy)?.is_some())
            {
                shared_copies.insert(id.clone(), copy);
            } else if let Some((wire, copy)) = deletion::equivalent_copies(
                repo,
                id,
                original,
                prior.as_ref(),
                (snapshot, left.as_ref()),
                right,
                publications.clone().skip(offset),
            )? && !received.contains(&copy)
            {
                if wire == copy || !local_has(&wire) {
                    shared_copies.insert(id.clone(), copy);
                } else if !local_has(&copy) && snapshot.deleted_copy(&copy)?.is_none() {
                    let Some(other) = right.get_name(&wire) else {
                        // Only align identities here. The next comparison still
                        // needs to reconcile the copy against the signed base.
                        return Ok(Some(Selection::AlignCopy { wire, copy }));
                    };
                    // A receiver that skipped an edit can have the second draft
                    // under the first copy's ID. Install both identities atomically.
                    if !received.contains(&wire)
                        && let Some(here) = left.as_ref().and_then(|tree| entry(tree, &wire))
                        && metadata::different_inputs(repo, here, other.id())?
                        && deletion::reidentify(repo, original, id, &wire)?.0 == here
                    {
                        published_splits.insert(wire, copy);
                    }
                }
            }
        }
        for (id, copy) in &shared_copies {
            let (original, _) = sources[id];
            let (_, tree, _) = deletion::copy_incoming(repo, id, original, &shared_copies)?;
            copy_bases.insert(copy.as_str(), tree);
        }
    }
    let skipped = deletion::skipped_deletions(
        repo,
        skipped_count,
        prior.as_ref(),
        (snapshot, left.as_ref()),
        right.as_ref(),
        publications.clone(),
    )?;
    let mut changed = skipped
        .keys()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    let mut confirm = false;
    let mut pending = std::collections::BTreeMap::new();
    let mut title_forks = std::collections::BTreeSet::new();
    let mut installed_copies = Vec::new();
    let mut paired = Vec::new();
    let mut origins = std::collections::BTreeSet::new();
    let mut copies = std::collections::BTreeMap::new();
    if prior.is_none() && right.is_none() {
        confirm =
            left.is_some() && empty_transition(repo, base, target).map_err(io::Error::other)?;
    } else {
        let diff = repo
            .diff_tree_to_tree(prior.as_ref(), right.as_ref(), None)
            .map_err(io::Error::other)?;
        for delta in diff.deltas() {
            let Some(path) = delta.new_file().path().and_then(Path::to_str) else {
                return Ok(None);
            };
            let Some((id, _)) = path.split_once('/') else {
                return Ok(None);
            };
            changed.insert(id.to_owned());
        }
    }
    for id in &changed {
        let id = id.as_str();
        let mut current = left.as_ref().and_then(|tree| entry(tree, id));
        let mut old = prior
            .as_ref()
            .and_then(|tree| entry(tree, id))
            .or_else(|| copy_bases.get(id).copied())
            .or_else(|| skipped.get(id).copied());
        let previous = snapshot.identities.physical(id);
        let mut installed = None;
        let split = published_splits.remove(id);
        if old.is_none()
            && split.is_none()
            && let Some(there) = right.as_ref().and_then(|tree| entry(tree, id))
            && current != Some(there)
        {
            let predecessor = snapshot.identities.predecessor(id);
            if current.is_some() {
                installed = snapshot.installed_copy(id)?;
            }
            if installed.is_some() && installed == verified.chat_digest(id) {
                old = Some(there);
            } else if installed.is_some() && installed == snapshot.verified.chat_digest(id) {
                old = current;
            } else if predecessor.is_some() || installed.is_some() {
                for candidate in current.into_iter().chain([there]) {
                    old = deletion::archive_base(repo, candidate, id, predecessor, installed)?;
                    if old.is_some() {
                        break;
                    }
                }
            }
        }
        // A restore can materialize archive.json without changing the chat.
        let remote = right.as_ref().and_then(|tree| entry(tree, id));
        if let Some(base) = old
            && let Some(survivor) = current.xor(remote)
            && base != survivor
        {
            let archived =
                Oid::hash_object(git2::ObjectType::Blob, b"true").map_err(io::Error::other)?;
            let effective_record = |oid| -> io::Result<_> {
                let tree = repo.find_tree(oid).map_err(io::Error::other)?;
                Ok((
                    entry(&tree, "history"),
                    entry(&tree, "metadata.json"),
                    entry(&tree, "archive.json") == Some(archived),
                ))
            };
            if effective_record(base)? == effective_record(survivor)?
                || (skipped.contains_key(id)
                    && snapshot
                        .installed_copy(id)?
                        .is_some_and(|digest| snapshot.verified.chat_digest(id) == Some(digest)))
                || (remote.is_none()
                    && skipped_count > 0
                    && deletion::proposed_copy_was_deleted(
                        repo,
                        id,
                        survivor,
                        right.as_ref(),
                        publications.clone().take(skipped_count),
                    )?)
            {
                old = Some(survivor);
            }
        }
        let mut deleted_alias = current.is_none() && previous != id;
        if current.is_none()
            && prior
                .as_ref()
                .is_none_or(|tree| tree.get_name(id).is_none())
            && let Some(deleted) = snapshot.deleted_copy(id)?
        {
            if let Some(incoming) = verified.chat_digest(id)
                && (incoming == deleted || snapshot.installed_copy(id)? == Some(incoming))
            {
                confirm = true;
                continue;
            }
            deleted_alias = true;
        }
        let incoming_copy = |there| -> io::Result<String> {
            if let Some(base) = old {
                let first = deletion::first_edit(repo, id, base, there, publications.clone())?;
                if first != there {
                    let copy = deletion::copy_id(first);
                    if snapshot.deleted_copy(&copy)?.is_none()
                        && right
                            .as_ref()
                            .is_none_or(|tree| tree.get_name(&copy).is_none())
                    {
                        return Ok(copy);
                    }
                }
            }
            Ok(deletion::copy_id(there))
        };
        if received.contains(id) {
            if let (None, Some(base), Some(there), Some(local), Some(target)) =
                (current, old, remote, &left, &right)
            {
                let copy = incoming_copy(there)?;
                if local.get_name(&copy).is_some() {
                    copies.insert(id.to_owned(), copy);
                } else if let Some((copy, ..)) = deletion::preserved_continuation(
                    repo,
                    id,
                    base,
                    there,
                    local,
                    target,
                    publications.clone(),
                )? {
                    copies.insert(id.to_owned(), copy);
                }
            }
            confirm = true;
            continue;
        }
        let draft = current.is_some()
            && right.as_ref().and_then(|tree| entry(tree, id)).is_none()
            && snapshot.has_draft(id)?;
        let mut one_sided = false;
        let mut advance = None;
        // A deterministic copy can have a common creation point even if
        // neither device published it before their first independent edits.
        let shared_copy = previous != id || installed.is_some();
        let mut relink = false;
        let mut intermediate = false;
        let incoming = match (old, current, remote) {
            (Some(base), _, Some(there)) if there == base => {
                confirm = true;
                continue;
            }
            (None, Some(here), Some(there))
                if here != there && metadata::different_inputs(repo, here, there)? =>
            {
                // With a deleted base, revision order cannot establish title ancestry.
                Some(there)
            }
            (None, Some(here), Some(there))
                if here != there && stream::git_tree::retains_copy(repo, here, there)? =>
            {
                // A paired copy may already have advanced beyond the alias we
                // just installed. Archive-only changes retain both prefixes.
                one_sided = true;
                Some(there)
            }
            (None, Some(here), Some(there))
                if here != there && stream::git_tree::retains_copy(repo, there, here)? =>
            {
                confirm = true;
                continue;
            }
            (Some(mut base), Some(here), Some(there)) if here != base && here != there => {
                let there = deletion::align_incoming_origin(
                    repo,
                    &mut base,
                    here,
                    there,
                    left.as_ref().ok_or_else(invalid_bundle)?,
                )?;
                if let Some((linked, follow_up)) = deletion::local_origin_update(
                    repo,
                    &mut base,
                    here,
                    there,
                    right.as_ref().ok_or_else(invalid_bundle)?,
                )? {
                    relink = true;
                    intermediate = follow_up;
                    Some(linked)
                } else {
                    old = Some(base);
                    let Some(next) =
                        merge_archive(repo, base, here, there).map_err(io::Error::other)?
                    else {
                        return Ok(None);
                    };
                    let superseded = skipped_count > 0
                        && metadata::different_inputs(repo, here, there)?
                        && deletion::proposed_copy_was_deleted(
                            repo,
                            id,
                            here,
                            right.as_ref(),
                            publications.clone().take(skipped_count),
                        )?;
                    if let Some(merged) =
                        metadata::merge_title(repo, base, here, there, next, superseded)?
                    {
                        one_sided = true;
                        Some(merged)
                    } else {
                        Some(next)
                    }
                }
            }
            (Some(_), Some(here), Some(there)) if here != there => {
                relink = deletion::translated_origin(
                    repo,
                    here,
                    there,
                    right.as_ref().ok_or_else(invalid_bundle)?,
                )?;
                Some(there)
            }
            (Some(base), None, Some(there))
                if let (Some(local), Some(target)) = (&left, &right)
                    && let Some((copy, installed, next, title)) =
                        deletion::preserved_continuation(
                            repo,
                            id,
                            base,
                            there,
                            local,
                            target,
                            publications.clone(),
                        )? =>
            {
                copies.insert(id.to_owned(), copy.clone());
                if installed == next {
                    confirm = true;
                    continue;
                }
                current = Some(installed);
                one_sided = true;
                advance = Some((copy, title));
                Some(next)
            }
            (_, None, Some(there)) if old.is_some() || deleted_alias => {
                let copy = incoming_copy(there)?;
                copies.insert(id.to_owned(), copy.clone());
                if let Some(installed) = left.as_ref().and_then(|tree| entry(tree, &copy)) {
                    installed_copies.push((id.to_owned(), there, installed));
                    continue;
                }
                Some(there)
            }
            (Some(base), Some(here), None) if here != base || draft => {
                // A third device may have published this exact edit under its
                // copy ID already. Move the local identity instead of adding it twice.
                if let Some(origin) = deletion::origin(repo, here)? {
                    origins.insert(origin);
                }
                let copy = deletion::copy_id(here);
                if let Some(published) = right.as_ref().and_then(|tree| entry(tree, &copy)) {
                    copies.insert(id.to_owned(), copy);
                    paired.push((id.to_owned(), here, published));
                }
                None
            }
            (_, _, incoming) => incoming,
        };
        if current == incoming {
            confirm = true;
            continue;
        }
        let diverged = draft
            || !one_sided
                && match (old, current, incoming) {
                    (Some(base), Some(here), Some(_)) if here != base => {
                        let base = repo.find_tree(base).map_err(io::Error::other)?;
                        let here = repo.find_tree(here).map_err(io::Error::other)?;
                        entry(&base, "metadata.json") != entry(&here, "metadata.json")
                            || entry(&base, "history") != entry(&here, "history")
                    }
                    _ => old != current || deleted_alias,
                };
        if let Some(copy) = &split {
            title_forks.insert(copy.clone());
        } else if diverged
            && let (Some(here), Some(there), Some(target)) = (current, incoming, &right)
            && metadata::different_inputs(repo, here, there)?
            && let Some(copy) = deletion::published_title_fork(repo, id, here, target)?
        {
            title_forks.insert(copy);
        }
        pending.insert(
            id.to_owned(),
            PendingChat {
                id: id.to_owned(),
                position: None,
                title_copy: split.or_else(|| {
                    current
                        .filter(|_| diverged && (old.is_some() || shared_copy))
                        .map(deletion::copy_id)
                }),
                shared_empty_history: diverged
                    && old
                        .map(|oid| stream::git_tree::empty_history(repo, oid))
                        .transpose()?
                        .unwrap_or(shared_copy),
                current,
                next: incoming,
                diverged,
                relink,
                intermediate,
                copy: advance,
                complete: false,
            },
        );
    }
    for (id, edited, installed) in installed_copies {
        let (_, expected, _) = deletion::copy_incoming(repo, &id, edited, &copies)?;
        if !stream::git_tree::retains_copy(repo, expected, installed)? {
            return Ok(None);
        }
    }
    let mut follow_up = false;
    let mut paired_targets = std::collections::BTreeMap::new();
    for (id, edited, published) in paired {
        let (copy, expected, _) = deletion::copy_incoming(repo, &id, edited, &copies)?;
        if !stream::git_tree::retains_copy(repo, expected, published)? {
            return Ok(None);
        }
        pending.remove(&copy);
        if published == expected {
            paired_targets.insert(id, copy);
        } else {
            follow_up = true;
        }
    }
    let waiting = if !copies.is_empty()
        && let Some(local) = &left
    {
        deletion::link_origins(repo, local, &copies, &mut pending)?
    } else {
        false
    };
    // A new assignment belongs to the published branch. Install its parent
    // first so localization sees the final alias instead of the local branch.
    let mut incoming_dependents = std::collections::BTreeSet::new();
    for change in pending.values() {
        if change.current.is_none()
            && let Some(next) = change.next
            && let Some(parent) = deletion::origin(repo, next)?
            && pending.get(&parent).is_some_and(|origin| {
                origin.diverged && origin.current.is_some() && origin.next.is_some()
            })
        {
            incoming_dependents.insert(change.id.clone());
        }
    }
    let complete = pending.len() == 1 && !waiting && !follow_up;
    let settled = pending.is_empty() && !waiting;
    if let Some(mut change) = pending
        .into_values()
        // Preserve children before an alias changes the tree used for their copy ID.
        .filter(|chat| !origins.contains(&chat.id) && !incoming_dependents.contains(&chat.id))
        // A split installs both IDs. Adding the published copy first would
        // occupy its destination. Recheck it afterwards for subsequent edits.
        .min_by_key(|chat| {
            (
                title_forks.contains(&chat.id),
                !title_forks.is_empty() && chat.relink,
                chat.diverged,
                chat.next.is_none(),
                chat.relink,
            )
        })
    {
        let received = paired_targets
            .get(&change.id)
            .or_else(|| change.next.map(|_| &change.id));
        if let (Some(id), Some(tree)) = (received, &right) {
            change.position = tree
                .iter()
                .position(|chat| chat.name_bytes() == id.as_bytes())
                .map(u32::try_from)
                .transpose()
                .map_err(|_| invalid_bundle())?;
        }
        if change.current.is_none()
            && let Some(next) = change.next
            && let Some(origin) = deletion::origin(repo, next)?
        {
            // The assignment may arrive in a later publication without
            // another change to its already preserved parent.
            if !copies.contains_key(&origin)
                && let (Some(local), Some(target)) = (&left, &right)
                && local.get_name(&origin).is_none()
                && let Some(parent) = entry(target, &origin)
                && prior.as_ref().and_then(|tree| entry(tree, &origin)) == Some(parent)
                && let Some((copy, ..)) = deletion::preserved_continuation(
                    repo,
                    &origin,
                    parent,
                    parent,
                    local,
                    target,
                    publications.clone(),
                )?
            {
                copies.insert(origin.clone(), copy);
            }
            if !change.diverged
                && let Some(copy) = copies.get(&origin)
            {
                change.next = Some(deletion::reidentify(repo, next, &origin, copy)?.0);
            }
        }
        if change.diverged && change.current.is_none() {
            let (id, tree, title) = deletion::copy_incoming(
                repo,
                &change.id,
                change.next.ok_or_else(invalid_bundle)?,
                &copies,
            )?;
            change.next = Some(tree);
            change.copy = Some((id, title));
        }
        if change.intermediate {
            change.position = None;
        }
        change.complete = complete && !change.intermediate;
        return Ok(Some(Selection::Apply(change)));
    }
    Ok((settled && confirm && local != target).then_some(Selection::Confirm))
}

impl PendingChat {
    fn keeps_local_attachments(&self, repo: &Repository) -> io::Result<bool> {
        let (Some(here), Some(next)) = (self.current, self.next) else {
            return Ok(false);
        };
        let history = |oid| {
            repo.find_tree(oid)
                .map(|chat| chat.get_name("history").map(|entry| entry.id()))
                .map_err(io::Error::other)
        };
        Ok(
            metadata::read(repo, here)?.legacy_draft == metadata::read(repo, next)?.legacy_draft
                && (history(here)? == history(next)?
                    || stream::git_tree::only_renames_since(repo, here, next)?),
        )
    }

    fn merge(
        &self,
        repo: &Repository,
        local: &ChatSnapshot,
        verified: &stream::git_tree::VerifiedChats,
        source: &str,
    ) -> Result<Option<Oid>, git2::Error> {
        let here = repo.find_tree(local.tree)?;
        let subtree = |name| {
            here.get_name(name)
                .map(|e| repo.find_tree(e.id()))
                .transpose()
        };
        let left = subtree("chats")?;
        let mut updated = repo.treebuilder(left.as_ref())?;
        if let Some(next) = self.next {
            updated.insert(&self.id, next, 0o040000)?;
        } else {
            updated.remove(&self.id)?;
        }
        let mut root = repo.treebuilder(Some(&here))?;
        if updated.is_empty() {
            root.remove("chats")?;
        } else {
            root.insert("chats", updated.write()?, 0o040000)?;
            if left.is_none() {
                root.insert("initialized.json", repo.blob(b"true")?, 0o100644)?;
            }
        }
        let local_images = subtree("attachments")?;
        let mut images = repo.treebuilder(local_images.as_ref())?;
        // A fork projection must not include images unique to the other branch.
        for name in local.verified.exclusive_attachments(&self.id) {
            images.remove(name)?;
        }
        for (name, oid) in verified.attachments_for(source) {
            if local_images
                .as_ref()
                .and_then(|tree| tree.get_name(name))
                .is_some_and(|present| present.id() != oid)
            {
                return Ok(None);
            }
            images.insert(name, oid, 0o040000)?;
        }
        if !images.is_empty() {
            root.insert("attachments", images.write()?, 0o040000)?;
        } else if local_images.is_some() {
            root.remove("attachments")?;
        }
        Ok(Some(root.write()?))
    }
}

fn empty_transition(repo: &Repository, before: Oid, after: Oid) -> Result<bool, git2::Error> {
    let old = repo.find_tree(before)?;
    let new = repo.find_tree(after)?;
    if before == after || old.len() != 1 || new.len() != 1 {
        return Ok(false);
    }
    let empty = Oid::hash_object(git2::ObjectType::Blob, b"true")?;
    Ok(new
        .get_name("initialized.json")
        .is_some_and(|entry| entry.id() == empty))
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
            Some(("attachments", _)) if matches!(delta.status(), Delta::Added | Delta::Deleted) => {
            }
            None if path == "initialized.json" && old.get_name("chats").is_none() => {}
            _ => return Ok(None),
        }
    }
    Ok(selected)
}
