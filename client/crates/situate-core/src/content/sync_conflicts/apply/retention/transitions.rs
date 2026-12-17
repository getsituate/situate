use super::super::automatic::separate_replacements;
use crate::content::{
    Result,
    history_records::{Operation, invalid},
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
    let mut deletes = Vec::new();
    let mut moves = Vec::new();
    for row in &plan.entries {
        let Some(local) = row.local.version() else {
            continue;
        };
        let source = local.path.clone();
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

// The caller has already checked copy witnesses. Other incoming entries
// follow the reviewed identity, including a deletion with immediate reuse.
pub(in crate::content) fn incoming_path(
    repo: &Repository,
    local: Oid,
    incoming: Oid,
    path: &str,
) -> Result<Option<String>> {
    let plan = plan(repo, local, incoming)?;
    let Some(row) = plan
        .entries
        .iter()
        .find(|row| row.incoming.version().is_some_and(|v| v.path == path))
    else {
        return Ok(Some(path.into()));
    };
    match &row.proposal {
        Proposal::Remove => Ok(None),
        Proposal::Review(_) if row.local.version().is_none() => Ok(Some(path.into())),
        proposal => Ok(Some(destination(proposal).ok_or_else(invalid)?.into())),
    }
}
