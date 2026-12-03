use super::{
    Addition, ApplyError, ApplyResult, Changes, FileIntegration, GitHistorySelection, Repository,
    ValidatedGitHistory, prove_additions, require_retained, retention_input, technical, tree_image,
    validate_active_tree_size, validate_additions,
};
use crate::{
    content::sync_conflicts::{
        apply::{
            PreparationError, prepare_automatic_file_resolution,
            retention::{
                linear::{LinearProofError, prove_automatic_resolution},
                retain_reviewed_merge,
            },
        },
        plan_conflicts,
    },
    sync_git_snapshot::{ACTIVE_REF, ResolvedAddition, resolved_projection},
    sync_pack::StagedPack,
};
use git2::Oid;
use std::path::Path;

pub(super) struct MoveToCopy {
    pub(super) source: String,
    pub(super) copy: String,
    pub(super) blob: Oid,
}

/// Stages an automatic resolution with an exact active projection and both
/// input histories, and checks that the other device can adopt it.
pub fn stage_file_resolution(
    local: &StagedPack,
    incoming: &ValidatedGitHistory,
    label: &str,
    parent: &Path,
) -> ApplyResult<ValidatedGitHistory> {
    let left = local.repository();
    let right = Repository::open_bare(incoming.path())?;
    let plan = plan_conflicts(
        left,
        left.refname_to_id(ACTIVE_REF)?,
        &right,
        incoming.roots().active,
    )
    .map_err(|_| ApplyError::Unsupported)?;
    let stage =
        prepare_automatic_file_resolution(left, &right, &plan, label, parent).map_err(|error| {
            match error {
                PreparationError::History(error) => ApplyError::Content(error),
                _ => ApplyError::Unsupported,
            }
        })?;
    let retained = retain_reviewed_merge(stage, left, &right)?;
    let stage = prove_automatic_resolution(retained)
        .and_then(|proof| proof.into_validated_addition(label))
        .map_err(|error| match error {
            LinearProofError::History(error) => ApplyError::Content(error),
            _ => ApplyError::Unsupported,
        })?;
    let proof = stage
        .resolved_addition(stage.roots().active)
        .ok_or(ApplyError::Unsupported)?;
    let repo = Repository::open_bare(stage.path())?;
    prove_adoption(&repo, proof, stage.roots().active)?;
    Ok(stage)
}

/// Installs a published resolution only on the exact workspace history that
/// supplied its incoming version. The witness names each version to preserve.
pub fn prepare_resolved_addition<'stage>(
    local: &'stage GitHistorySelection,
    incoming: &'stage ValidatedGitHistory,
) -> ApplyResult<(FileIntegration<'stage>, &'stage ResolvedAddition)> {
    let expected = incoming.roots();
    let repo = Repository::open_bare(incoming.path())?;
    let mut matched = None;
    for (name, _) in &expected.retained {
        let Some(proof) =
            resolved_projection(name).and_then(|projection| incoming.resolved_addition(projection))
        else {
            continue;
        };
        if proof.incoming_source != local.roots().active {
            continue;
        }
        if expected.active != proof.projection
            && !repo.graph_descendant_of(expected.active, proof.projection)?
        {
            continue;
        }
        if matched.replace(proof).is_some() {
            return Err(ApplyError::Unsupported);
        }
    }
    let proof = matched.ok_or(ApplyError::Unsupported)?;
    if proof.projection != expected.active {
        prove_additions(&repo, proof.projection, expected.active)?;
    }
    let (roots, objects) = retention_input(&repo, expected.active)?;
    if &roots != expected {
        return Err(ApplyError::Stale);
    }
    require_retained(local, &roots)?;
    let changes = prove_adoption(&repo, proof, expected.active)?;
    Ok((
        FileIntegration {
            local,
            incoming: roots,
            repo,
            objects: objects.into_keys().collect(),
            additions: changes.additions,
            moves: changes.moves,
            retirements: changes.previous,
        },
        proof,
    ))
}

fn prove_adoption(
    repo: &Repository,
    proof: &ResolvedAddition,
    target: Oid,
) -> ApplyResult<Changes> {
    let mut before = tree_image(repo, repo.find_commit(proof.incoming_source)?.tree_id())?;
    let tree = repo.find_commit(target)?.tree()?;
    validate_active_tree_size(repo, &tree, &mut { super::MAX_EXPANDED_BYTES })?;
    let after = tree_image(repo, tree.id())?;
    let mut changes = Changes::default();
    for variant in &proof.copies {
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
    let projection = repo.find_commit(proof.projection)?.tree()?;
    for path in &proof.writes {
        let Some(Some((old, 0o100644))) = before.get(path).copied() else {
            return Err(ApplyError::Unsupported);
        };
        let projected = projection.get_path(Path::new(path))?;
        if projected.filemode_raw() != 0o100644
            || path.split('/').any(technical)
            || after.get(path) != Some(&Some((projected.id(), 0o100644)))
        {
            return Err(ApplyError::Unsupported);
        }
        if old != projected.id() {
            before.remove(path);
            changes.previous.insert(path.clone(), old);
        }
    }
    if (proof.copies.is_empty() && proof.writes.is_empty())
        || before
            .iter()
            .any(|(path, entry)| after.get(path) != Some(entry))
    {
        return Err(ApplyError::Unsupported);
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
