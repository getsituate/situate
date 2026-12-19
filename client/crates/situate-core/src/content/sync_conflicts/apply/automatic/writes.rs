use super::super::{ConflictPlan, EntryKind, Proposal, paths};
use crate::content::{
    Result,
    git_snapshot::invalid,
    history_records::{Envelope, Fact, Operation},
    lineage::parent_index,
    sync_conflicts::{Window, incoming_operations},
};
use git2::{ObjectType, Oid, Repository};
use std::collections::BTreeSet;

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
            if !writes.insert(base.path.clone()) {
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
    let mut next = None;
    let mut window = Window::<64>::default();
    while current.id() != base {
        window.step();
        let index = parent_index(repo, &current, base)?;
        let mut fact = Envelope::read(&current)?.fact;
        if index == 1
            && let Fact::Merge { operations, .. } = &mut fact
        {
            *operations = incoming_operations(repo, current.id())?;
        }
        let parent = current.parent(index)?;
        match &fact {
            Fact::Boundary {
                operation, patches, ..
            } => {
                let paired_write = patches.is_empty()
                    && matches!(operation, Operation::Write { path } if writes.contains(path))
                    && matches!(&next, Some(Fact::Completed { boundary }) if boundary == &current.id().to_string());
                if !paired_write
                    && (patches.iter().any(|path| writes.contains(path))
                        || writes.iter().any(|path| operation.affects(path)))
                {
                    return Err(invalid());
                }
            }
            Fact::Merge { operations, .. } => {
                if operations
                    .iter()
                    .any(|op| writes.iter().any(|path| op.affects(path)))
                {
                    return Err(invalid());
                }
            }
            Fact::Completed { .. } => {} // Its exact operation is checked at the parent.
            Fact::Change if crate::content::history_records::direct_write(&current)?.is_some() => {}
            _ => {
                // Starting at a regular base file, the first unproven change
                // (including removal or a mode change) breaks continuity.
                let changed = crate::content::tree_facts::changed_old_entries(
                    repo,
                    parent.tree_id(),
                    current.tree_id(),
                    &mut 100_000,
                )?;
                if changed.iter().any(|entry| writes.contains(&entry.path)) {
                    return Err(invalid());
                }
            }
        }
        next = Some(fact);
        current = parent;
    }
    Ok(())
}
