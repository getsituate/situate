use super::{
    ComparedEntry, ConflictRevisions, EntryKind, EntryVersion, Fact, Operation, Result, Window,
    invalid,
};
use crate::content::lineage::{Ancestry, Continuity, HistoryCommit, trace_step};
use git2::{Oid, Repository};
use std::collections::{BTreeMap, HashMap, HashSet};

type Leaves = BTreeMap<String, EntryVersion>;

fn common_base(local: &Repository, left: Oid, incoming: &Repository, right: Oid) -> Result<Oid> {
    let base = if std::ptr::eq(local, incoming) {
        let bases = local.merge_bases(left, right)?;
        let [base] = &bases[..] else {
            return Err(invalid());
        };
        *base
    } else {
        shared_frontier(local, left, incoming, right)?
    };
    if base == left || base == right {
        return Err(invalid());
    }
    Ok(base)
}

// The two private ODBs can have in-memory alternates and unrelated objects.
// Stop each walk at a proven ancestor of the other tip, not just an ODB hit.
fn shared_frontier(
    local: &Repository,
    left: Oid,
    incoming: &Repository,
    right: Oid,
) -> Result<Oid> {
    let database = local.odb()?;
    let mut pending = vec![right];
    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    let mut window = Window::<256>::default();
    while let Some(id) = pending.pop() {
        window.step();
        if !seen.insert(id) {
            continue;
        }
        if id == left || (database.exists(id) && local.graph_descendant_of(left, id)?) {
            candidates.push(id);
            continue;
        }
        let commit = incoming.find_commit(id)?;
        if commit.parent_count() > 2 {
            return Err(invalid());
        }
        pending.extend(commit.parent_ids());
    }
    // A shorter route through another parent can end at an older ancestor.
    // Incomparable best bases require a virtual merge, not a tie-break by time.
    let mut best = *candidates.first().ok_or_else(invalid)?;
    for &id in &candidates[1..] {
        if local.graph_descendant_of(id, best)? {
            best = id;
        }
    }
    for id in candidates {
        if id != best && !local.graph_descendant_of(best, id)? {
            return Err(invalid());
        }
    }
    Ok(best)
}

pub(super) struct Divergence {
    pub revisions: ConflictRevisions,
    pub ours: Ancestry,
    pub theirs: Ancestry,
}

impl Divergence {
    pub fn new(local: &Repository, left: Oid, incoming: &Repository, right: Oid) -> Result<Self> {
        let base = common_base(local, left, incoming, right)?;
        Ok(Self {
            revisions: ConflictRevisions {
                base,
                local: left,
                incoming: right,
            },
            ours: ancestry(local, left, base)?,
            theirs: ancestry(incoming, right, base)?,
        })
    }
}

fn ancestry(repo: &Repository, tip: Oid, base: Oid) -> Result<Ancestry> {
    let mut window = Window::<256>::default();
    Ancestry::between(repo, tip, base, |_| {
        window.step();
        Ok(())
    })
}

pub(super) type IncomingEdges = HashMap<Oid, Vec<Operation>>;

// Reconstruct only the second-parent edges crossed by the comparison. A
// previous merge can itself depend on another such edge. Resolve these once,
// oldest dependency first, without recursively verifying parent closures.
pub(super) fn incoming_edges(
    repo: &Repository,
    ids: impl Iterator<Item = Oid>,
    edges: &mut IncomingEdges,
) -> Result<()> {
    let mut pending: Vec<(Oid, Option<Divergence>)> = ids.map(|id| (id, None)).collect();
    while let Some((id, ready)) = pending.pop() {
        if edges.contains_key(&id) {
            continue;
        }
        let merge = repo.find_commit(id)?;
        if let Some(divergence) = ready {
            let plan = super::compare_branches(repo, repo, divergence, edges)?;
            let operations = super::apply::retention::transitions::incoming(repo, &merge, plan)?;
            edges.insert(id, operations);
        } else {
            let divergence = Divergence::new(repo, merge.parent_id(0)?, repo, merge.parent_id(1)?)?;
            let children: Vec<_> = divergence
                .ours
                .second_parent_merges()
                .chain(divergence.theirs.second_parent_merges())
                .collect();
            pending.push((id, Some(divergence)));
            pending.extend(children.into_iter().map(|child| (child, None)));
        }
    }
    Ok(())
}

pub(super) struct Branch {
    pub tracked: Vec<ComparedEntry>,
    pub displaced: HashSet<String>,
    positions: BTreeMap<String, usize>,
}

pub(super) fn trace(
    repo: &Repository,
    range: Ancestry,
    edges: &IncomingEdges,
    base: Oid,
    originals: &Leaves,
    opposite: &Leaves,
    reservations: &mut Vec<(String, usize)>,
) -> Result<Branch> {
    let mut branch = Branch {
        tracked: originals
            .values()
            .cloned()
            .map(ComparedEntry::Present)
            .collect(),
        displaced: HashSet::new(),
        positions: originals
            .keys()
            .enumerate()
            .map(|(row, path)| (path.clone(), row))
            .collect(),
    };
    // Two writers can produce the same boundary in one Git timestamp
    // second but complete it in different seconds. Neither branch may
    // inherit an identity from an uncompleted shared operation.
    let shared = HistoryCommit::read_parent(repo, repo.find_commit(base)?)?;
    let mut previous_tree = shared.commit.tree_id();
    let mut shared_boundary = matches!(shared.fact, Fact::Boundary { .. });
    let mut boundary = None;
    let mut window = Window::<64>::default();
    range.visit(repo, |id, second| {
        window.step();
        let mut entry = HistoryCommit::read_parent(repo, repo.find_commit(id)?)?;
        if second {
            entry.use_incoming_operations(edges.get(&id).ok_or_else(invalid)?.clone())?;
        }
        if std::mem::take(&mut shared_boundary) && !matches!(entry.fact, Fact::Completed { .. }) {
            return Err(invalid());
        }
        let old_tree = std::mem::replace(&mut previous_tree, entry.commit.tree_id());
        if let Some(pending) = boundary.take()
            && !matches!(entry.fact, Fact::Completed { .. })
        {
            for row in 0..branch.tracked.len() {
                branch.advance(row, &pending, reservations)?;
            }
        }
        // A validated write or creation cannot remove or move an existing
        // identity. Observations still need every intermediate absence check.
        if matches!(entry.fact, Fact::Boundary { .. }) {
            boundary = Some(entry);
        } else if entry.operation.is_some() || matches!(entry.fact, Fact::Merge { .. }) {
            let mut rows = Vec::new();
            for operation in entry.operations() {
                let (Operation::Move { source, .. } | Operation::Delete { source }) = operation
                else {
                    continue;
                };
                let prefix = format!("{source}/");
                if opposite
                    .range(prefix.clone()..)
                    .next()
                    .is_some_and(|(path, _)| path.starts_with(&prefix))
                {
                    branch.displaced.insert(source.clone());
                }
                rows.extend(branch.positions.get(source).copied());
                rows.extend(
                    branch
                        .positions
                        .range(prefix.clone()..)
                        .take_while(|(path, _)| path.starts_with(&prefix))
                        .map(|(_, row)| *row),
                );
            }
            // Resolve all sources before moving any of them. A replacement
            // can reuse a deleted path even when the tree is unchanged.
            for row in rows {
                branch.advance(row, &entry, reservations)?;
            }
        } else {
            for changed in crate::content::tree_facts::changed_old_entries(
                repo,
                old_tree,
                previous_tree,
                &mut 100_000,
            )? {
                if let Some(&row) = branch.positions.get(&changed.path) {
                    branch.advance(row, &entry, reservations)?;
                }
            }
        }
        Ok(())
    })?;
    if boundary.is_some() {
        return Err(invalid());
    }
    Ok(branch)
}

impl Branch {
    fn advance(
        &mut self,
        row: usize,
        entry: &HistoryCommit<'_>,
        reservations: &mut Vec<(String, usize)>,
    ) -> Result<()> {
        let selected = &mut self.tracked[row];
        let ComparedEntry::Present(version) = selected else {
            return Ok(());
        };
        let prior = version.path.clone();
        let status = trace_step(
            &mut version.path,
            version.kind == EntryKind::Directory,
            &entry.commit,
            &entry.fact,
            None,
            entry.operation.as_ref(),
        )?;
        if matches!(status, Continuity::Present) {
            if version.path != prior {
                self.positions.remove(&prior);
                if self.positions.insert(version.path.clone(), row).is_some() {
                    return Err(invalid());
                }
            }
        } else {
            self.positions.remove(&prior);
            reservations.push((std::mem::take(&mut version.path), row));
            *selected = if matches!(status, Continuity::Deleted) {
                ComparedEntry::Absent
            } else {
                ComparedEntry::Unproven
            };
        }
        Ok(())
    }
}

pub(super) fn take_version(selected: ComparedEntry, tip: &mut Leaves) -> Result<ComparedEntry> {
    if let ComparedEntry::Present(version) = &selected {
        if let Some(entry) = tip.remove(&version.path) {
            return Ok(ComparedEntry::Present(entry));
        }
        // A formerly empty directory may now be represented by its children.
        if version.kind != EntryKind::Directory {
            return Err(invalid());
        }
    }
    Ok(selected)
}
