use super::super::automatic::{automatic_choices, separate_replacements};
use crate::content::{
    Result,
    history_records::{Envelope, Fact, Operation, invalid},
    paths,
    sync_conflicts::{ConflictPlan, Proposal, plan_conflicts},
};
use git2::{Oid, Repository};
use std::collections::BTreeSet;

pub(in crate::content) fn plan(
    repo: &Repository,
    local: Oid,
    incoming: Oid,
) -> Result<ConflictPlan> {
    let mut plan = plan_conflicts(repo, local, repo, incoming)?;
    separate_replacements(&mut plan);
    Ok(plan)
}

fn destination(proposal: &Proposal) -> Option<&str> {
    match proposal {
        Proposal::Reuse(selected) => Some(&selected.path),
        Proposal::MergedText { path, .. } => Some(path),
        _ => None,
    }
}

pub(in crate::content) fn displaced(plan: &ConflictPlan, peer: bool) -> BTreeSet<&str> {
    plan.entries
        .iter()
        .filter_map(|row| {
            let version = if peer { &row.incoming } else { &row.local };
            let path = version.version()?.path.as_str();
            (matches!(row.proposal, Proposal::Remove)
                || destination(&row.proposal).is_some_and(|target| target != path))
            .then_some(path)
        })
        .collect()
}

// Compare identities, not the net tree diff: delete and recreate can leave
// the same blob at the same path while invalidating every older selector.
pub(in crate::content) fn structural(plan: &ConflictPlan) -> Result<Vec<Operation>> {
    structural_from(plan, false)
}

fn structural_from(plan: &ConflictPlan, peer: bool) -> Result<Vec<Operation>> {
    let mut deletes = Vec::new();
    let mut moves = Vec::new();
    for row in &plan.entries {
        let version = if peer { &row.incoming } else { &row.local };
        let Some(version) = version.version() else {
            continue;
        };
        let source = version.path.clone();
        if matches!(row.proposal, Proposal::Remove) {
            paths::validate_portable_path(&source)?;
            deletes.push(Operation::Delete { source });
        } else if let Some(target) = destination(&row.proposal)
            && source != target
        {
            paths::validate_portable_path(&source)?;
            paths::validate_portable_path(target)?;
            moves.push(Operation::Move {
                source,
                destination: target.into(),
            });
        }
    }
    deletes.extend(moves);
    Ok(deletes)
}

pub(super) fn moved_writes(plan: &ConflictPlan, writes: &mut BTreeSet<String>) -> Result<()> {
    for row in &plan.entries {
        if let (Some(left), Some(right), Some(target)) = (
            row.local.version(),
            row.incoming.version(),
            destination(&row.proposal),
        ) && left.path != right.path
        {
            paths::validate_portable_path(target)?;
            writes.insert(target.to_owned());
        }
    }
    Ok(())
}

// The envelope describes the first parent only. Replay the admitted
// resolution to distinguish a move to a conflict copy from a replacement.
pub(in crate::content) fn incoming(
    repo: &Repository,
    merge: &git2::Commit<'_>,
    mut plan: ConflictPlan,
) -> Result<Vec<Operation>> {
    let Fact::Merge { label, .. } = Envelope::read(merge)?.fact else {
        return Err(invalid());
    };
    separate_replacements(&mut plan);
    let mut operations = structural_from(&plan, true)?;
    let choices = automatic_choices(repo, repo, &plan, &label).map_err(|_| invalid())?;
    for copy in super::addition::resolved_copies(&plan, choices)? {
        operations.push(Operation::Move {
            source: copy.incoming_source_path,
            destination: copy.copy_path,
        });
    }
    Ok(operations)
}
