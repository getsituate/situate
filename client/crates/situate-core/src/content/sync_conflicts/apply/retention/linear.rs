use super::{StagedRetainedMerge, addition::Witness};
use crate::content::{
    ContentError,
    git_snapshot::portable_name,
    git_snapshot::{export_projected_history, invalid},
    git_storage::{write_object, write_tree},
    history_records::{Envelope, Fact, MAX_COMMITS, Operation, summary},
    lineage::{completed_with_budget, tree_image, validated_history_from},
    sync_name_key,
    tree_facts::validate_operation_tree,
};
use crate::sync_git_snapshot::{
    GitHistoryRoots, RESOLVED_ADDITIONS, ValidatedGitHistory, stage_projected_addition,
    staging_parent,
};
use git2::{Commit, ObjectType, Oid, Repository, Signature, Time, Tree};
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
    publishable: bool,
}

impl LinearConflictProof {
    pub fn tip(&self) -> Result<Commit<'_>> {
        Ok(self.retained.stage.repository.find_commit(self.tip)?)
    }

    pub fn retained(&self) -> &StagedRetainedMerge {
        &self.retained
    }

    /// Stages the linear projection and its portable witness without writing to
    /// either source repository. Use the same label as the automatic review.
    pub fn into_validated_addition(self, copy_label: &str) -> Result<ValidatedGitHistory> {
        if !self.publishable {
            return Err(LinearProofError::UnsupportedHistory);
        }
        let retained = self.retained;
        let repo = &retained.stage.repository;
        let revisions = retained.revisions();
        let tree = retained.stage.tree()?.id();
        let witness = Witness::replay(
            repo,
            revisions.local,
            revisions.incoming,
            self.tip,
            copy_label,
            retained.stage.rewrote_identities,
            !retained.stage.writes.is_empty(),
        )?;
        let body = witness.commit_body(tree, revisions.local, revisions.incoming)?;
        let side = write_object(repo, ObjectType::Commit, body.as_bytes())?;
        let mut refs = retained.retained_refs;
        let name = format!("{RESOLVED_ADDITIONS}/{}", self.tip).into_bytes();
        if refs.insert(name, side).is_some_and(|prior| prior != side) {
            return Err(invalid().into());
        }
        let roots = GitHistoryRoots {
            active: self.tip,
            retained: refs.into_iter().collect(),
        };
        let staging = staging_parent(
            retained
                .stage
                ._directory
                .path()
                .parent()
                .ok_or_else(invalid)?,
        )?;
        let capture = export_projected_history(repo, roots, &staging, u64::MAX)?;
        Ok(stage_projected_addition(capture, &staging, u64::MAX)?)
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
    Ok(LinearConflictProof {
        retained,
        tip,
        publishable: false,
    })
}

/// Keeps the local active lineage and records new paths in the same form as
/// ordinary batch creation. The original incoming history remains detached.
pub fn prove_additive_resolution(retained: StagedRetainedMerge) -> Result<LinearConflictProof> {
    if !retained.stage.writes.is_empty() {
        return Err(LinearProofError::UnsupportedHistory);
    }
    prove_automatic_resolution(retained)
}

/// Projects additions and proven same-lineage writes. The original source tips
/// remain retained; the projection contains only released history operations.
pub fn prove_automatic_resolution(retained: StagedRetainedMerge) -> Result<LinearConflictProof> {
    if !retained.stage.preserves_local_lineage {
        return Err(LinearProofError::UnsupportedHistory);
    }
    let repo = &retained.stage.repository;
    let local = repo.find_commit(retained.revisions().local)?;
    let local_tree = local.tree()?;
    let result_tree = retained.stage.tree()?;
    let before = tree_image(repo, local_tree.id())?;
    let after = tree_image(repo, result_tree.id())?;
    let mut writes = Vec::new();
    for (path, entry) in &before {
        if after.get(path) == Some(entry) {
            continue;
        }
        if !retained.stage.writes.contains(path)
            || !matches!(
                (entry, after.get(path)),
                (Some((_, 0o100644)), Some(Some((_, 0o100644))))
            )
        {
            return Err(LinearProofError::UnsupportedHistory);
        }
        writes.push(path);
    }
    let mut directories = Vec::new();
    let mut files = Vec::new();
    for (path, entry) in after.iter().filter(|(path, _)| !before.contains_key(*path)) {
        if path
            .rsplit_once('/')
            .is_some_and(|(dir, _)| !before.contains_key(dir))
        {
            continue;
        }
        if entry.is_none() {
            directories.push(path);
        } else {
            files.push(path.clone());
        }
    }
    let steps = writes.len() + directories.len() + usize::from(!files.is_empty());
    if steps == 0 || steps > MAX_OPERATIONS {
        return Err(LinearProofError::UnsupportedHistory);
    }
    let signature = Signature::new("Situate", "content@situate.invalid", &Time::new(0, 0))?;
    let mut budget = 100_000;
    let mut parent = local;
    for path in writes {
        let current = parent.tree()?;
        let next = repo.find_tree(insert_result_entry(repo, &current, &result_tree, path)?)?;
        let commit = append_operation(
            repo,
            &signature,
            &parent,
            &next,
            Operation::Write { path: path.clone() },
            "native.history.externalChanges",
            &mut budget,
        )?;
        parent = repo.find_commit(commit)?;
    }
    for path in directories {
        let current = parent.tree()?;
        let next = repo.find_tree(insert_result_entry(repo, &current, &result_tree, path)?)?;
        let commit = append_operation(
            repo,
            &signature,
            &parent,
            &next,
            Operation::Create {
                destination: path.clone(),
            },
            "native.history.externalChanges",
            &mut budget,
        )?;
        parent = repo.find_commit(commit)?;
    }
    if !files.is_empty() {
        let commit = append_operation(
            repo,
            &signature,
            &parent,
            &result_tree,
            Operation::CreateBatch {
                destinations: files,
            },
            "native.history.externalChanges",
            &mut budget,
        )?;
        parent = repo.find_commit(commit)?;
    }
    if parent.tree_id() != result_tree.id() {
        return Err(LinearProofError::ReviewedTreeMismatch);
    }
    let tip = parent.id();
    validated_history_from(repo, parent, &mut (100_000 - MAX_COMMITS))?;
    drop((result_tree, local_tree));
    Ok(LinearConflictProof {
        retained,
        tip,
        publishable: true,
    })
}

fn insert_result_entry(
    repo: &Repository,
    before: &Tree<'_>,
    after: &Tree<'_>,
    path: &str,
) -> Result<Oid> {
    let (name, rest) = path
        .split_once('/')
        .map_or((path, None), |(name, rest)| (name, Some(rest)));
    let target = after
        .get_name(name)
        .ok_or(LinearProofError::ReviewedTreeMismatch)?;
    let id = if let Some(rest) = rest {
        let previous = before
            .get_name(name)
            .ok_or(LinearProofError::ReviewedTreeMismatch)?;
        insert_result_entry(
            repo,
            &repo.find_tree(previous.id())?,
            &repo.find_tree(target.id())?,
            rest,
        )?
    } else {
        target.id()
    };
    let mut builder = repo.treebuilder(Some(before))?;
    builder.insert(name, id, target.filemode_raw())?;
    Ok(write_tree(repo, &mut builder)?)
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
            .insert(sync_name_key(path), (path, file))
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
            if additions.contains_key(&sync_name_key(entry.name()?)) {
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
        let completed = append_operation(
            repo,
            &signature,
            &parent,
            &tree,
            step.operation,
            &summary(&step.completed)?,
            &mut budget,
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

fn append_operation(
    repo: &Repository,
    signature: &Signature<'_>,
    parent: &Commit<'_>,
    tree: &Tree<'_>,
    operation: Operation,
    label: &str,
    budget: &mut usize,
) -> Result<Oid> {
    validate_operation_tree(repo, parent.tree_id(), tree.id(), &operation, &[], budget)?;
    let boundary = record(
        repo,
        signature,
        parent,
        &parent.tree()?,
        "native.history.operationBoundary",
        Fact::Boundary {
            operation,
            expected_tree: tree.id().to_string(),
            patches: vec![],
        },
    )?;
    record(
        repo,
        signature,
        &repo.find_commit(boundary)?,
        tree,
        label,
        Fact::Completed {
            boundary: boundary.to_string(),
        },
    )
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
