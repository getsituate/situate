use super::StagedRetainedMerge;
use crate::content::{
    ContentError,
    git_snapshot::portable_name,
    git_storage::write_tree,
    history_records::{Envelope, Fact, MAX_COMMITS, Operation, summary},
    lineage::{completed_with_budget, validated_history_from},
    tree_facts::validate_operation_tree,
};
use git2::{Commit, Oid, Repository, Signature, Time, Tree};
use std::collections::BTreeMap;

const MAX_OPERATIONS: usize = 16;
type Result<T> = std::result::Result<T, LinearProofError>;
type File = (Oid, i32);

#[derive(Debug)]
pub enum LinearProofError {
    ReviewDoesNotSelectIncoming,
    UnsupportedHistory,
    OverlappingPaths,
    ReviewedTreeMismatch,
    History(ContentError),
}

impl<E: Into<ContentError>> From<E> for LinearProofError {
    fn from(error: E) -> Self {
        Self::History(error.into())
    }
}

/// The detached compatible view and its original retained graph. No selector is
/// translated: an incoming-only live anchor is still absent from the linear view.
pub struct LinearConflictProof {
    retained: StagedRetainedMerge,
    tip: Oid,
}

impl LinearConflictProof {
    pub fn tip(&self) -> Result<Commit<'_>> {
        Ok(self.retained.stage.repository.find_commit(self.tip)?)
    }

    pub fn retained(&self) -> &StagedRetainedMerge {
        &self.retained
    }
}

/// Replays proven incoming operations over disjoint local creations of portable
/// root files. The reviewed choices must accept the incoming identities, even if
/// a different choice would produce the same bytes. Failure drops the private
/// stage. Neither success nor failure sets a ref or writes to an input repository.
pub fn prove_linear_history(retained: StagedRetainedMerge) -> Result<LinearConflictProof> {
    if !retained.stage.selects_incoming {
        return Err(LinearProofError::ReviewDoesNotSelectIncoming);
    }
    let tip = project(&retained)?;
    Ok(LinearConflictProof { retained, tip })
}

fn project(retained: &StagedRetainedMerge) -> Result<Oid> {
    let repo = &retained.stage.repository;
    let revisions = retained.revisions();
    let mut budget = 100_000;
    let local = operations(repo, revisions.base, revisions.local, &mut budget)?;
    let incoming = operations(repo, revisions.base, revisions.incoming, &mut budget)?;
    let mut additions = BTreeMap::new();
    for step in &local {
        let path = match &step.operation {
            Operation::Create { destination } | Operation::Write { path: destination } => {
                destination
            }
            _ => return Err(LinearProofError::UnsupportedHistory),
        };
        let file = regular_file(&step.completed.tree()?, path)?;
        if additions
            .insert(path.to_ascii_lowercase(), (path, file))
            .is_some()
        {
            return Err(LinearProofError::OverlappingPaths);
        }
    }
    let signature = Signature::new("Situate", "content@situate.invalid", &Time::new(0, 0))?;
    let mut parent = repo.find_commit(revisions.local)?;
    for step in incoming {
        let source = step.completed.tree()?;
        for entry in source.iter() {
            if additions.contains_key(&entry.name()?.to_ascii_lowercase()) {
                return Err(LinearProofError::OverlappingPaths);
            }
        }
        // Overlay only local creations; every other entry comes from this exact
        // incoming snapshot, including the absence between delete and recreate.
        let mut builder = repo.treebuilder(Some(&source))?;
        for (path, (blob, mode)) in additions.values() {
            builder.insert(path.as_str(), *blob, *mode)?;
        }
        let tree = repo.find_tree(write_tree(repo, &mut builder)?)?;
        validate_operation_tree(
            repo,
            parent.tree_id(),
            tree.id(),
            &step.operation,
            &[],
            &mut budget,
        )?;
        let before = parent.tree()?;
        let boundary = record(
            repo,
            &signature,
            &parent,
            &before,
            "native.history.operationBoundary",
            Fact::Boundary {
                operation: step.operation,
                expected_tree: tree.id().to_string(),
                patches: vec![],
            },
        )?;
        let boundary = repo.find_commit(boundary)?;
        let completed = record(
            repo,
            &signature,
            &boundary,
            &tree,
            &summary(&step.completed)?,
            Fact::Completed {
                boundary: boundary.id().to_string(),
            },
        )?;
        parent = repo.find_commit(completed)?;
    }
    if parent.tree_id() != retained.stage.tree {
        return Err(LinearProofError::ReviewedTreeMismatch);
    }
    let tip = parent.id();
    // Leave room for the released live reader's per-commit traversal charges.
    validated_history_from(repo, parent, &mut (100_000 - MAX_COMMITS))?;
    Ok(tip)
}

struct Step<'repo> {
    completed: Commit<'repo>,
    operation: Operation,
}

fn operations<'repo>(
    repo: &'repo Repository,
    base: Oid,
    tip: Oid,
    budget: &mut usize,
) -> Result<Vec<Step<'repo>>> {
    let mut cursor = tip;
    let mut steps = Vec::new();
    while cursor != base {
        if steps.len() >= MAX_OPERATIONS {
            return Err(LinearProofError::UnsupportedHistory);
        }
        let completed = repo.find_commit(cursor)?;
        let operation = completed_with_budget(repo, &completed, budget)?
            .ok_or(LinearProofError::UnsupportedHistory)?;
        let boundary = completed.parent(0)?;
        let Fact::Boundary { patches, .. } = Envelope::read(&boundary)?.fact else {
            return Err(LinearProofError::UnsupportedHistory);
        };
        if !patches.is_empty() || boundary.id() == base {
            return Err(LinearProofError::UnsupportedHistory);
        }
        check_root_files(&operation, &boundary.tree()?, &completed.tree()?)?;
        cursor = boundary.parent_id(0)?;
        steps.push(Step {
            completed,
            operation,
        });
    }
    steps.reverse();
    Ok(steps)
}

fn check_root_files(operation: &Operation, before: &Tree<'_>, after: &Tree<'_>) -> Result<()> {
    match operation {
        Operation::Delete { source } => {
            regular_file(before, source)?;
        }
        Operation::Move {
            source,
            destination,
        } => {
            regular_file(before, source)?;
            regular_file(after, destination)?;
            if source.eq_ignore_ascii_case(destination) {
                return Err(LinearProofError::UnsupportedHistory);
            }
        }
        Operation::Create { destination } => {
            regular_file(after, destination)?;
        }
        Operation::Write { path } if before.get_name(path).is_none() => {
            regular_file(after, path)?;
        }
        _ => return Err(LinearProofError::UnsupportedHistory),
    }
    Ok(())
}

fn regular_file(tree: &Tree<'_>, path: &str) -> Result<File> {
    if path.contains('/') {
        return Err(LinearProofError::UnsupportedHistory);
    }
    portable_name(path)?;
    let entry = tree
        .get_name(path)
        .ok_or(LinearProofError::UnsupportedHistory)?;
    if !matches!(entry.filemode_raw(), 0o100644 | 0o100755) {
        return Err(LinearProofError::UnsupportedHistory);
    }
    Ok((entry.id(), entry.filemode_raw()))
}

fn record(
    repo: &Repository,
    signature: &Signature<'_>,
    parent: &Commit<'_>,
    tree: &Tree<'_>,
    label: &str,
    fact: Fact,
) -> Result<Oid> {
    let message = Envelope {
        version: 1,
        parent_tree: Some(parent.tree_id().to_string()),
        result_tree: tree.id().to_string(),
        fact,
    }
    .message(label)?;
    Ok(repo.commit(None, signature, signature, &message, tree, &[parent])?)
}

#[cfg(test)]
mod tests;
