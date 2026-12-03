use super::super::{ConflictPlan, EntryKind, Proposal, paths};
use crate::content::{
    Result,
    git_snapshot::invalid,
    history_records::{Envelope, Fact, MAX_COMMITS, Operation},
};
use git2::{ObjectType, Oid, Repository, Tree};
use std::{collections::BTreeSet, path::Path};

pub(crate) const MAX_WRITES: usize = 16;

pub(crate) fn proven_writes(
    local: &Repository,
    incoming: &Repository,
    plan: &ConflictPlan,
) -> Result<BTreeSet<String>> {
    let mut writes = BTreeSet::new();
    for row in &plan.entries {
        let (Some(base), Some(left), Some(right)) =
            (&row.base, row.local.version(), row.incoming.version())
        else {
            continue;
        };
        let [
            EntryKind::File { mode: 0o100644, .. },
            EntryKind::File {
                mode: 0o100644,
                blob: left_blob,
            },
            EntryKind::File {
                mode: 0o100644,
                blob: right_blob,
            },
        ] = [base.kind, left.kind, right.kind]
        else {
            continue;
        };
        if left.path != base.path || right.path != base.path {
            continue;
        }
        let projected = match &row.proposal {
            Proposal::MergedText {
                path,
                mode: 0o100644,
                bytes,
            } if path == &base.path => Oid::hash_object(ObjectType::Blob, bytes)?,
            Proposal::Reuse(selected) if selected.path == base.path => {
                let EntryKind::File {
                    mode: 0o100644,
                    blob,
                } = selected.kind
                else {
                    continue;
                };
                blob
            }
            _ => continue,
        };
        if projected != left_blob || projected != right_blob {
            paths::validate_portable_path(&base.path)?;
            if !writes.insert(base.path.clone()) || writes.len() > MAX_WRITES {
                return Err(invalid());
            }
        }
    }
    if !writes.is_empty() {
        let revisions = plan.revisions;
        verify_suffix(local, revisions.base, revisions.local, &writes)?;
        verify_suffix(incoming, revisions.base, revisions.incoming, &writes)?;
    }
    Ok(writes)
}

fn verify_suffix(repo: &Repository, base: Oid, tip: Oid, writes: &BTreeSet<String>) -> Result<()> {
    // The conflict planner has already validated each operation against its trees.
    let mut current = repo.find_commit(tip)?;
    let mut tree = current.tree()?;
    let mut next = None;
    for _ in 0..MAX_COMMITS {
        if current.id() == base {
            return Ok(());
        }
        let fact = Envelope::read(&current)?.fact;
        let parent = current.parent(0)?;
        let previous = parent.tree()?;
        let writer = if matches!(fact, Fact::Completed { .. }) {
            match Envelope::read(&parent)?.fact {
                Fact::Boundary {
                    operation: Operation::Write { path },
                    patches,
                    ..
                } if patches.is_empty() => Some(path),
                _ => None,
            }
        } else {
            None
        };
        for path in writes {
            if let Fact::Boundary {
                operation, patches, ..
            } = &fact
                && (operation.affects(path) || patches.contains(path))
                && !(patches.is_empty()
                    && matches!(operation, Operation::Write { path: selected } if selected == path)
                    && matches!(&next, Some(Fact::Completed { boundary }) if boundary == &current.id().to_string()))
            {
                return Err(invalid());
            }
            if tree.id() != previous.id()
                && normal_blob(&tree, path)? != normal_blob(&previous, path)?
                && writer.as_ref() != Some(path)
            {
                return Err(invalid());
            }
        }
        next = Some(fact);
        current = parent;
        tree = previous;
    }
    Err(invalid())
}

fn normal_blob(tree: &Tree<'_>, path: &str) -> Result<Oid> {
    let entry = tree.get_path(Path::new(path))?;
    if entry.filemode_raw() != 0o100644 {
        return Err(invalid());
    }
    Ok(entry.id())
}
