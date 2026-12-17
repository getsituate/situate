use super::{Records, decode};
use git2::{ObjectType, Oid, Repository};
use std::{
    collections::{BTreeMap, HashSet},
    io,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DetachedSourceRevision {
    pub commit: Oid,
    pub tree: Oid,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DetachedSourceAncestry {
    pub plugin_id: String,
    pub common: Oid,
    pub local: DetachedSourceRevision,
    pub incoming: DetachedSourceRevision,
}

/// Compares the installed-source Git heads recorded in two exact portable exports.
/// The caller binds the local capture and authenticates the incoming export. The
/// result proves a fork with distinct source trees in the same installation. It
/// does not classify conflicts, compare version declarations, or describe the
/// working source or the revision selected for activation.
pub fn detached_source_ancestry(
    local: &[u8],
    incoming: &[u8],
) -> io::Result<Vec<DetachedSourceAncestry>> {
    forks(&decode(local)?.records, &decode(incoming)?.records)
}

pub(super) fn forks(
    local: &Records,
    incoming: &Records,
) -> io::Result<Vec<DetachedSourceAncestry>> {
    let local = histories(local)?;
    let incoming = histories(incoming)?;
    Ok(local
        .into_iter()
        .filter_map(|(id, local)| {
            let incoming = incoming.get(&id)?;
            compare(id, local, incoming)
        })
        .collect())
}

struct History {
    incarnation: String,
    head: DetachedSourceRevision,
    parents: Vec<Oid>,
}

fn histories(records: &Records) -> io::Result<BTreeMap<String, History>> {
    let mut histories = BTreeMap::new();
    records.validate_with_source_history(|id, incarnation, repo, commit| {
        if let Some(history) = source_history(repo, commit, incarnation)? {
            histories.insert(id.to_owned(), history);
        }
        Ok(())
    })?;
    Ok(histories)
}

fn source_history(
    repo: &Repository,
    commit: Oid,
    incarnation: &str,
) -> io::Result<Option<History>> {
    let mut current = repo.find_commit(commit).map_err(io::Error::other)?;
    let tree = current.tree().map_err(io::Error::other)?;
    if !tree
        .get_name("plugin.json")
        .is_some_and(|entry| entry.kind() == Some(ObjectType::Blob))
    {
        return Ok(None);
    }
    let head = DetachedSourceRevision {
        commit,
        tree: tree.id(),
    };
    let mut parents = Vec::new();
    loop {
        match current.parent_count() {
            0 => break,
            1 => {
                current = current.parent(0).map_err(io::Error::other)?;
                parents.push(current.id());
            }
            _ => return Ok(None),
        }
    }
    Ok(Some(History {
        incarnation: incarnation.to_owned(),
        head,
        parents,
    }))
}

fn compare(id: String, local: History, incoming: &History) -> Option<DetachedSourceAncestry> {
    if local.incarnation != incoming.incarnation || local.head.tree == incoming.head.tree {
        return None;
    }
    let incoming_parents: HashSet<_> = incoming.parents.iter().copied().collect();
    if incoming_parents.contains(&local.head.commit)
        || local.parents.contains(&incoming.head.commit)
    {
        return None;
    }
    let common = local
        .parents
        .into_iter()
        .find(|commit| incoming_parents.contains(commit))?;
    Some(DetachedSourceAncestry {
        plugin_id: id,
        common,
        local: local.head,
        incoming: incoming.head,
    })
}
