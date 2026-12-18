use super::*;
use crate::content::git_snapshot::invalid;
use git2::{ObjectType, Odb};
use std::collections::{HashMap, HashSet};

pub(super) struct Checkpoint {
    pub branches: Vec<Oid>,
    pub files: Oid,
    pub owners: Owners,
}

// A tree checked only as private ancestry must be checked again if a
// signed publication names it as its restorable conversation state.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Role {
    Ancestor,
    Publication,
}

#[derive(Default)]
pub(super) struct CheckedTrees {
    ancestor_trees: HashSet<Oid>,
    published_tree: Option<Oid>,
    pub(super) published: VerifiedChats,
    ancestors: VerifiedChats,
    drafts: HashSet<Oid>,
    packages: HashMap<Oid, Vec<Oid>>,
    settings: HashSet<Oid>,
}

impl CheckedTrees {
    // Publication checks are stricter. An ancestor may reuse those proofs,
    // but its local migration markers must never authorize a publication.
    pub(super) fn seed_ancestors_from_publication(&mut self) {
        self.ancestors = self.published.clone();
    }

    pub(super) fn include_verified(&mut self, owners: &Owners) {
        let [chats, drafts, packages, settings] = owners.trees;
        self.published_tree = Some(chats);
        self.drafts.insert(drafts);
        self.packages.insert(packages, owners.sources.clone());
        self.settings.insert(settings);
    }
}

// Parents are workspace branches, package sources, then the current file revision.
pub(super) fn read(
    repo: &Repository,
    id: Oid,
    checked: &mut CheckedTrees,
    role: Role,
) -> Result<Checkpoint> {
    let commit = repo.find_commit(id)?;
    if commit.message_bytes() != WORKSPACE_MESSAGE.as_bytes() || commit.parent_count() == 0 {
        return Err(invalid());
    }
    let last = commit.parent_count() - 1;
    let files = commit.parent(last)?;
    let trees = verify_tree(repo, &commit.tree()?, &files.tree()?)?;
    let mut sources = Vec::new();
    let mut branches = Vec::new();
    for parent in commit.parent_ids().take(last) {
        let candidate = repo.find_commit(parent)?;
        if candidate.message_bytes() == WORKSPACE_MESSAGE.as_bytes() {
            if !sources.is_empty() || branches.len() == 2 || branches.contains(&parent) {
                return Err(invalid());
            }
            branches.push(parent);
        } else {
            sources.push(parent);
        }
    }
    // A valid current snapshot does not authorize exporting unclassified
    // records from an earlier checkpoint, even if the user deleted that chat.
    let [history, drafts, packages, header] = trees;
    // The per-chat index must describe the final target, including an A-B-A
    // sequence where the last publication restores an earlier tree.
    let limit = crate::sync_pack::WORKSPACE_STORAGE_BYTES;
    match role {
        Role::Ancestor if checked.ancestor_trees.insert(history) => {
            check_tree(
                repo,
                history,
                limit,
                Projection::VerifyCheckpoint,
                &mut checked.ancestors,
            )?;
        }
        Role::Publication if checked.published_tree != Some(history) => {
            check_tree(
                repo,
                history,
                limit,
                Projection::VerifyPortable,
                &mut checked.published,
            )?;
            checked.published_tree = Some(history);
        }
        _ => {}
    }
    if checked.drafts.insert(drafts) {
        portable_drafts::read_git_tree(repo, drafts)?;
    }
    if checked.settings.insert(header) {
        settings::read_git_tree(repo, header)?;
    }
    if let Some(expected) = checked.packages.get(&packages) {
        if *expected != sources {
            return Err(invalid());
        }
    } else {
        plugins::read_workspace_tree(repo, packages, &sources)?;
        checked.packages.insert(packages, sources.clone());
    }
    Ok(Checkpoint {
        branches,
        files: files.id(),
        owners: Owners { trees, sources },
    })
}

/// Traverse only completed checkpoints and their portable owner trees. In
/// particular, the presence of a blob in the local ODB is not export authority.
pub(super) fn include_checkpoints(
    files: &GitHistorySelection,
    repo: &Repository,
    prior: Option<&Odb<'_>>,
    published: Option<&VerifiedChats>,
    objects: &mut Vec<Oid>,
) -> Result<Option<Oid>> {
    let stage = repo;
    // The local checkpoint can advance during a download. Export only
    // the checkpoint observed with the selected file history.
    let (repo, tip) = files.checkpoint_source()?;
    let Some(tip) = tip else { return Ok(None) };
    let start = objects.len();
    let known = |id| prior.is_some_and(|db| db.exists(id));
    if known(tip) {
        return Ok(None);
    }
    let mut seen = HashSet::new();
    let mut checked = CheckedTrees::default();
    if let Some(chats) = published {
        checked.ancestors = chats.clone();
    }
    let mut pending = vec![tip];
    let mut sources = Vec::new();
    let mut trees = Vec::new();
    while let Some(id) = pending.pop() {
        if known(id) || !seen.insert(id) {
            continue;
        }
        let checkpoint = read(repo, id, &mut checked, Role::Ancestor)?;
        if !files.contains_file_tip(checkpoint.files) && !known(checkpoint.files) {
            return Err(invalid());
        }
        let tree = repo.find_commit(id)?.tree()?;
        objects.extend([
            id,
            tree.id(),
            tree.get_name(MARKER).ok_or_else(invalid)?.id(),
        ]);
        pending.extend(checkpoint.branches);
        trees.extend(checkpoint.owners.trees);
        sources.extend(checkpoint.owners.sources);
    }
    while let Some(id) = sources.pop() {
        if known(id) || !seen.insert(id) {
            continue;
        }
        let source = repo.find_commit(id)?;
        objects.push(id);
        sources.extend(source.parent_ids());
        trees.push(source.tree_id());
    }
    while let Some(id) = trees.pop() {
        if known(id) || !seen.insert(id) {
            continue;
        }
        let tree = repo.find_tree(id)?;
        objects.push(id);
        for entry in &tree {
            match entry.kind() {
                Some(ObjectType::Tree) => trees.push(entry.id()),
                Some(ObjectType::Blob) => objects.push(entry.id()),
                _ => return Err(invalid()),
            }
        }
    }
    if repo.path().join("objects").to_str().is_none() {
        let target = stage.odb()?;
        let source = repo.odb()?;
        for &id in &objects[start..] {
            if !target.exists(id) {
                let obj = source.read(id)?;
                if target.write(obj.kind(), obj.data())? != id {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(Some(tip))
}
