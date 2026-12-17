use super::{ComparedEntry, EntryKind, EntryVersion, Fact, Operation, Result, Window, invalid};
use crate::content::lineage::{Continuity, ForwardRange, HistoryCommit, trace_step};
use git2::{Oid, Repository};
use std::collections::{BTreeMap, HashSet};

type Leaves = BTreeMap<String, EntryVersion>;

struct Cursor<'a> {
    repo: &'a Repository,
    id: Oid,
    depth: usize,
}

impl<'a> Cursor<'a> {
    fn new(repo: &'a Repository, id: Oid) -> Self {
        Self { repo, id, depth: 0 }
    }

    fn advance(&mut self) -> Result<bool> {
        let commit = self.repo.find_commit(self.id)?;
        match commit.parent_count() {
            0 => return Ok(false),
            1 | 2 => self.id = commit.parent_id(0)?,
            _ => return Err(invalid()),
        }
        self.depth += 1;
        if self.depth.is_multiple_of(256) {
            std::thread::yield_now();
        }
        Ok(true)
    }
}

// The two private ODBs need not contain each other's tip. On first-parent
// chains, once both walks reach the same commit their depth difference
// is fixed. Doubling the checkpoint interval finds that offset without a
// visited set or walking the shared prefix back to the root.
fn alignment(mut a: Cursor<'_>, mut b: Cursor<'_>) -> Result<(usize, usize)> {
    let mut width = 1usize;
    loop {
        let left = (a.id, a.depth);
        let right = (b.id, b.depth);
        for _ in 0..width {
            let advanced_a = a.advance()?;
            let advanced_b = b.advance()?;
            if a.id == b.id {
                return Ok((a.depth, b.depth));
            }
            if a.id == right.0 {
                return Ok((a.depth, right.1));
            }
            if b.id == left.0 {
                return Ok((left.1, b.depth));
            }
            if !advanced_a && !advanced_b {
                return Err(invalid());
            }
        }
        width = width.checked_mul(2).ok_or_else(invalid)?;
    }
}

pub(super) fn common_base(
    local: &Repository,
    left: Oid,
    incoming: &Repository,
    right: Oid,
) -> Result<Oid> {
    let (a, b) = alignment(Cursor::new(local, left), Cursor::new(incoming, right))?;
    let mut ours = Cursor::new(local, left);
    let mut theirs = Cursor::new(incoming, right);
    for _ in b..a {
        ours.advance()?;
    }
    for _ in a..b {
        theirs.advance()?;
    }
    while ours.id != theirs.id {
        if !ours.advance()? || !theirs.advance()? {
            return Err(invalid());
        }
    }
    let base = ours.id;
    if base == left || base == right {
        return Err(invalid());
    }
    Ok(base)
}

pub(super) struct Branch {
    pub tracked: Vec<ComparedEntry>,
    pub displaced: HashSet<String>,
    positions: BTreeMap<String, usize>,
}

pub(super) fn trace(
    repo: &Repository,
    tip: Oid,
    base: Oid,
    originals: &Leaves,
    opposite: &Leaves,
    reservations: &mut Vec<(String, usize)>,
) -> Result<Branch> {
    let mut range = ForwardRange::new();
    let mut cursor = Cursor::new(repo, tip);
    while cursor.id != base {
        range.push(cursor.id)?;
        if !cursor.advance()? {
            return Err(invalid());
        }
    }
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
    range.visit(repo, &mut |id| {
        window.step();
        let entry = HistoryCommit::read_parent(repo, repo.find_commit(id)?)?;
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
