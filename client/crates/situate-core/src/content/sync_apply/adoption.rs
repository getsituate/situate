use super::{
    Addition, ApplyError, ApplyResult, Changes, FileIntegration, GitHistorySelection, Repository,
    ValidatedGitHistory, prove_changes, require_retained, retention_input, technical, tree_image,
    validate_active_tree_size, validate_additions,
};
use crate::content::{
    history_records::{Envelope, Fact, Operation},
    lineage::completed_with_budget,
};
use crate::{
    content::sync_conflicts::{
        apply::{
            PreparationError, prepare_automatic_file_resolution,
            retention::{retain_reviewed_merge, transitions},
        },
        plan_conflicts,
    },
    sync_git_snapshot::{ACTIVE_REF, ResolvedAddition},
    sync_pack::StagedPack,
};
use git2::Oid;
use std::path::Path;

pub(super) struct MoveToCopy {
    pub(super) source: String,
    pub(super) copy: String,
    pub(super) blob: Oid,
}

/// Stages an automatic resolution as a native merge and both
/// input histories, and checks that the other device can adopt it.
pub fn stage_file_resolution(
    local: &StagedPack,
    incoming: &ValidatedGitHistory,
    label: &str,
    parent: &Path,
) -> ApplyResult<ValidatedGitHistory> {
    let left = local.repository();
    let right = Repository::open_bare(incoming.path())?;
    let stage = reviewed_tree(left, &right, incoming, label, parent)?;
    let retained = retain_reviewed_merge(stage, left, &right)?;
    let stage = retained.into_validated(label)?;
    let repo = Repository::open_bare(stage.path())?;
    let (projection, moves) = peel_moves(&repo, stage.roots().active)?;
    let proof = stage
        .resolved_addition(projection)
        .ok_or(ApplyError::Unsupported)?;
    merge_delta(&repo, proof, stage.roots().active, true, &moves)?;
    merge_delta(&repo, proof, stage.roots().active, false, &moves)?;
    Ok(stage)
}

fn reviewed_tree(
    left: &Repository,
    right: &Repository,
    incoming: &ValidatedGitHistory,
    label: &str,
    parent: &Path,
) -> ApplyResult<crate::content::sync_conflicts::apply::StagedConflictTree> {
    let plan = plan_conflicts(
        left,
        left.refname_to_id(ACTIVE_REF)?,
        right,
        incoming.roots().active,
    )
    .map_err(|_| ApplyError::Unsupported)?;
    prepare_automatic_file_resolution(left, right, &plan, label, parent).map_err(
        |error| match error {
            PreparationError::History(error) => ApplyError::Content(error),
            _ => ApplyError::Unsupported,
        },
    )
}

/// The integration borrows both checked histories for its entire lifetime.
/// Only the new objects in the verified merge need to enter the workspace.
#[cfg(any(target_vendor = "apple", windows))]
pub fn prepare_workspace_merge<'a>(
    local: &'a GitHistorySelection,
    review: &'a StagedPack,
    incoming: &'a ValidatedGitHistory,
    label: &str,
    parent: &Path,
) -> ApplyResult<(FileIntegration<'a>, ResolvedAddition)> {
    use crate::content::{git_snapshot, sync_conflicts::apply::retention::borrow_for_application};
    let checked = incoming.checked_stage()?;
    let right = Repository::open_bare(incoming.path())?;
    let left = review.repository();
    if left.refname_to_id(ACTIVE_REF)? != local.roots().active {
        return Err(ApplyError::Stale);
    }
    let stage = reviewed_tree(left, &right, incoming, label, parent)?;
    let retained = if checked
        && let Some(source) = local.verified_source()?
        && source.path().to_str().is_some()
        && right.path().to_str().is_some()
    {
        let dir = cap_std::fs::Dir::open_ambient_dir(right.path(), cap_std::ambient_authority())?;
        if &git_snapshot::read_roots(&right, &dir)? != incoming.roots() {
            return Err(ApplyError::Stale);
        }
        borrow_for_application(stage, source, &right, [local.roots(), incoming.roots()])?
    } else {
        retain_reviewed_merge(stage, left, &right)?
    };
    let (repo, directory, roots) = retained.into_parts(label)?;
    let (mut objects, mut proofs) = git_snapshot::validate_closure(&repo, &roots, None)?;
    let (projection, moves) = peel_moves(&repo, roots.active)?;
    let proof = proofs.remove(&projection).ok_or(ApplyError::Unsupported)?;
    if proof.local_predecessor != local.roots().active
        || proof.incoming_source != incoming.roots().active
    {
        return Err(ApplyError::Stale);
    }
    require_retained(local, &roots)?;
    merge_delta(&repo, &proof, roots.active, true, &moves)?;
    let changes = merge_delta(&repo, &proof, roots.active, false, &moves)?;
    local.exclude_local(&mut objects);
    Ok((
        FileIntegration {
            local,
            incoming: roots,
            repo,
            _scratch: Some(directory),
            saved_edits: changes.saved_edits,
            objects: objects.into_keys().collect(),
            additions: changes.additions,
            moves: changes.moves,
            retirements: changes.previous,
        },
        proof,
    ))
}

/// Installs a published resolution only on the exact workspace history that
/// supplied its incoming version. The second parent identifies that version.
pub fn prepare_resolved_addition<'stage>(
    local: &'stage GitHistorySelection,
    incoming: &'stage ValidatedGitHistory,
) -> ApplyResult<(FileIntegration<'stage>, &'stage ResolvedAddition)> {
    let expected = incoming.roots();
    let repo = Repository::open_bare(incoming.path())?;
    let mut cursor = repo.find_commit(expected.active)?;
    let proof = loop {
        if let Some(proof) = incoming.resolved_addition(cursor.id())
            && proof.incoming_source == local.roots().active
        {
            break proof;
        }
        if cursor.parent_count() != 1 {
            return Err(ApplyError::Unsupported);
        }
        cursor = cursor.parent(0)?;
    };
    drop(cursor);
    let (roots, objects) = retention_input(&repo, expected.active)?;
    if &roots != expected {
        return Err(ApplyError::Stale);
    }
    require_retained(local, &roots)?;
    let changes = prove_changes(
        &repo,
        local.roots().active,
        expected.active,
        false,
        Some(incoming),
    )?;
    Ok((
        FileIntegration {
            local,
            incoming: roots,
            repo,
            _scratch: None,
            saved_edits: changes.saved_edits,
            objects: objects.into_keys().collect(),
            additions: changes.additions,
            moves: changes.moves,
            retirements: changes.previous,
        },
        proof,
    ))
}

pub(super) fn peel_moves(repo: &Repository, tip: Oid) -> ApplyResult<(Oid, Vec<Operation>)> {
    let mut commit = repo.find_commit(tip)?;
    let mut moves = Vec::new();
    let mut budget = 100_000;
    while matches!(Envelope::read(&commit)?.fact, Fact::Completed { .. }) {
        let Some(op @ Operation::Move { .. }) = completed_with_budget(repo, &commit, &mut budget)?
        else {
            break;
        };
        if moves.len() == super::MAX_PINNED_TREE_ENTRIES {
            return Err(ApplyError::Unsupported);
        }
        moves.push(op);
        commit = commit.parent(0)?.parent(0)?;
    }
    moves.reverse();
    Ok((commit.id(), moves))
}

pub(super) fn merge_delta(
    repo: &Repository,
    proof: &ResolvedAddition,
    target: Oid,
    peer: bool,
    moves: &[Operation],
) -> ApplyResult<Changes> {
    let from = if peer {
        proof.incoming_source
    } else {
        proof.local_predecessor
    };
    let mut before = tree_image(repo, repo.find_commit(from)?.tree_id())?;
    let tree = repo.find_commit(target)?.tree()?;
    validate_active_tree_size(repo, &tree)?;
    let after = tree_image(repo, tree.id())?;
    let mut changes = Changes::default();
    for variant in proof.copies.iter().filter(|_| peer) {
        let source = &variant.incoming_source_path;
        let copy = &variant.copy_path;
        if super::super::is_markdown(source)
            && source.rsplit_once('/').map(|(dir, _)| dir)
                != copy.rsplit_once('/').map(|(dir, _)| dir)
        {
            // A Markdown copy in another folder can change the meaning of its relative links.
            return Err(ApplyError::Unsupported);
        }
        let Some(Some((blob, 0o100644))) = before.remove(source) else {
            return Err(ApplyError::Unsupported);
        };
        let blobs = proof.copy_blobs(repo, variant)?;
        if blobs.source_blob != blob
            || before.contains_key(copy)
            || after.get(copy) != Some(&Some((blobs.copy_blob, 0o100644)))
        {
            return Err(ApplyError::Unsupported);
        }
        if blobs.source_blob == blobs.copy_blob {
            before.insert(copy.clone(), Some((blob, 0o100644)));
            changes.moves.push(MoveToCopy {
                source: source.clone(),
                copy: copy.clone(),
                blob,
            });
        } else {
            // Install the verified rewrite as a new file, leaving any open
            // editor of the original inode attached to the retained version.
            changes.previous.insert(source.clone(), blob);
        }
    }
    // Only the independently verified merge authorizes these transitions.
    // A same-byte replacement still retires the old inode and gates drafts.
    let plan = transitions::plan(repo, proof.local_predecessor, proof.incoming_source)?;
    if !moves.is_empty() {
        let merge = repo.find_commit(proof.projection)?;
        let Fact::Merge { label, .. } = Envelope::read(&merge)?.fact else {
            return Err(ApplyError::Unsupported);
        };
        let expected = crate::content::sync_conflicts::apply::deletion_copies(
            repo,
            &plan,
            merge.tree_id(),
            &label,
        )?;
        if moves != expected {
            return Err(ApplyError::Unsupported);
        }
        for op in moves {
            let Operation::Move {
                source,
                destination,
            } = op
            else {
                return Err(ApplyError::Unsupported);
            };
            if after.contains_key(source)
                || before.contains_key(destination)
                || source.split('/').any(technical)
                || destination.split('/').any(technical)
            {
                return Err(ApplyError::Unsupported);
            }
            changes.saved_edits.push(destination.clone());
            if let Some(Some((blob, 0o100644))) = before.get(source).copied()
                && after.get(destination) == Some(&Some((blob, 0o100644)))
            {
                before.remove(source);
                before.insert(destination.clone(), Some((blob, 0o100644)));
                changes.moves.push(MoveToCopy {
                    source: source.clone(),
                    copy: destination.clone(),
                    blob,
                });
            }
        }
    }
    let removed = transitions::displaced(&plan, peer);
    for (path, entry) in std::mem::take(&mut before) {
        if after.get(&path) == Some(&entry) && !removed.contains(path.as_str()) {
            before.insert(path, entry);
            continue;
        }
        let Some((old, 0o100644)) = entry else {
            return Err(ApplyError::Unsupported);
        };
        if path.split('/').any(technical) || after.get(&path).is_some_and(Option::is_none) {
            return Err(ApplyError::Unsupported);
        }
        changes.previous.insert(path, old);
    }
    for (path, entry) in after.iter().filter(|(path, _)| !before.contains_key(*path)) {
        if path
            .rsplit_once('/')
            .is_some_and(|(dir, _)| !before.contains_key(dir))
        {
            continue;
        }
        let addition = match entry {
            Some((oid, 0o100644)) => Addition::File(*oid),
            None => Addition::Directory(tree.get_path(Path::new(path))?.id()),
            _ => return Err(ApplyError::Unsupported),
        };
        if path.split('/').any(technical) {
            return Err(ApplyError::Unsupported);
        }
        changes.additions.insert(path.clone(), addition);
    }
    validate_additions(repo, &changes.additions, &changes.moves, &changes.previous)?;
    Ok(changes)
}
