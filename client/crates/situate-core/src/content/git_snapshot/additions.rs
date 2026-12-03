use super::{Fact, Operation, Result, invalid};
use crate::{
    content::sync_conflicts::apply::retention::addition::Witness,
    sync_git_snapshot::{ResolvedAddition, resolved_projection},
};
use git2::{ObjectType, Oid, Repository};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(super) const MAX_RESOLUTIONS: usize = 32;
const MAX_STEPS: usize = 16;

pub(crate) type ResolvedAdditions = BTreeMap<Oid, ResolvedAddition>;

pub(super) struct Side {
    pub projection: Oid,
    pub local: Oid,
    pub incoming: Oid,
    pub tree: Oid,
    pub witness: Witness,
}

impl Side {
    pub(super) fn read(repo: &Repository, name: &[u8], target: Oid) -> Result<Self> {
        let projection = resolved_projection(name).ok_or_else(invalid)?;
        let commit = repo.find_commit(target)?;
        if commit.parent_count() != 2 {
            return Err(invalid());
        }
        let local = commit.parent_id(0)?;
        let incoming = commit.parent_id(1)?;
        if local == incoming || projection == incoming || projection == local {
            return Err(invalid());
        }
        let tree = commit.tree_id();
        let witness = Witness::read(commit.message()?, projection)?;
        let body = witness.commit_body(tree, local, incoming)?;
        if repo.odb()?.read(target)?.data() != body.as_bytes()
            || Oid::hash_object(ObjectType::Commit, body.as_bytes())? != target
        {
            return Err(invalid());
        }
        Ok(Self {
            projection,
            local,
            incoming,
            tree,
            witness,
        })
    }
}

type Facts = HashMap<Oid, (Fact, Option<Oid>)>;

pub(super) fn verify(
    repo: &Repository,
    active: Oid,
    facts: &Facts,
    sides: Vec<Side>,
) -> Result<ResolvedAdditions> {
    verify_scope(active, facts, &sides)?;
    let mut additions = BTreeMap::new();
    for side in sides {
        verify_linear_projection(facts, &side)?;
        if repo.find_commit(side.projection)?.tree_id() != side.tree {
            return Err(invalid());
        }
        side.witness
            .verify(repo, side.local, side.incoming, side.tree, side.projection)?;
        additions.insert(
            side.projection,
            ResolvedAddition {
                projection: side.projection,
                local_predecessor: side.local,
                incoming_source: side.incoming,
                copies: side.witness.copies,
                writes: side.witness.writes,
            },
        );
    }
    Ok(additions)
}

fn verify_linear_projection(facts: &Facts, side: &Side) -> Result<()> {
    let mut tip = side.projection;
    let mut writes = HashSet::new();
    for _ in 0..MAX_STEPS {
        let Some((Fact::Completed { .. }, Some(boundary))) = facts.get(&tip) else {
            return Err(invalid());
        };
        let Some((
            Fact::Boundary {
                operation, patches, ..
            },
            Some(previous),
        )) = facts.get(boundary)
        else {
            return Err(invalid());
        };
        // The ordinary history validator already checked the complete tree edit.
        if !patches.is_empty() {
            return Err(invalid());
        }
        match operation {
            Operation::Create { .. } | Operation::CreateBatch { .. } => {}
            Operation::Write { path }
                if side.witness.writes.binary_search(path).is_ok() && writes.insert(path) => {}
            _ => return Err(invalid()),
        }
        if *previous == side.local {
            return Ok(());
        }
        tip = *previous;
    }
    Err(invalid())
}

fn verify_scope(active: Oid, facts: &Facts, sides: &[Side]) -> Result<()> {
    // Following an authenticated resolution extends the scope to its exact
    // incoming lineage, but migration refs never establish resolution scope.
    let links: HashMap<_, _> = sides
        .iter()
        .map(|side| (side.projection, side.incoming))
        .collect();
    let mut work = vec![(active, false)];
    let mut visiting = HashSet::new();
    let mut visited = HashSet::new();
    while let Some((id, leaving)) = work.pop() {
        if leaving {
            visiting.remove(&id);
            visited.insert(id);
            continue;
        }
        if visited.contains(&id) {
            continue;
        }
        if !visiting.insert(id) {
            return Err(invalid());
        }
        work.push((id, true));
        if let Some(incoming) = links.get(&id) {
            work.push((*incoming, false));
        }
        if let Some(parent) = facts.get(&id).ok_or_else(invalid)?.1 {
            work.push((parent, false));
        }
    }
    if links.keys().any(|id| !visited.contains(id)) {
        return Err(invalid());
    }
    Ok(())
}
