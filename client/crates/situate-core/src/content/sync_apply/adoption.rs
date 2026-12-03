use super::{
    Addition, ApplyError, ApplyResult, FileIntegration, GitHistorySelection, Repository,
    ValidatedGitHistory, prove_additions, require_retained, retention_input, technical, tree_image,
    validate_active_tree_size, validate_additions,
};
use crate::{
    content::sync_conflicts::{
        apply::{
            PreparationError, prepare_automatic_file_resolution,
            retention::{
                linear::{LinearProofError, prove_additive_resolution},
                retain_reviewed_merge,
            },
        },
        plan_conflicts,
    },
    sync_git_snapshot::{ACTIVE_REF, ResolvedAddition, resolved_projection},
    sync_pack::StagedPack,
};
use git2::Oid;
use std::{collections::BTreeMap, path::Path};

pub(super) struct MoveToCopy {
    pub(super) source: String,
    pub(super) copy: String,
    pub(super) blob: Oid,
}

/// Stages only outcomes that preserve the resolving device's existing files
/// and can be installed without replacing files on the device that published.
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
    let stage = prove_additive_resolution(retained)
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
    let (additions, moves) = prove_adoption(&repo, proof, expected.active)?;
    Ok((
        FileIntegration {
            local,
            incoming: roots,
            repo,
            objects: objects.into_keys().collect(),
            additions,
            moves,
        },
        proof,
    ))
}

fn prove_adoption(
    repo: &Repository,
    proof: &ResolvedAddition,
    target: Oid,
) -> ApplyResult<(BTreeMap<String, Addition>, Vec<MoveToCopy>)> {
    let mut before = tree_image(repo, repo.find_commit(proof.incoming_source)?.tree_id())?;
    let tree = repo.find_commit(target)?.tree()?;
    validate_active_tree_size(repo, &tree, &mut { super::MAX_EXPANDED_BYTES })?;
    let after = tree_image(repo, tree.id())?;
    let mut moves = Vec::new();
    for variant in &proof.copies {
        if variant.primary_path != variant.incoming_source_path {
            return Err(ApplyError::Unsupported);
        }
        let source = &variant.incoming_source_path;
        let copy = &variant.copy_path;
        let Some(Some((blob, 0o100644))) = before.remove(source) else {
            return Err(ApplyError::Unsupported);
        };
        if before.contains_key(copy) || after.get(copy) != Some(&Some((blob, 0o100644))) {
            return Err(ApplyError::Unsupported);
        }
        if super::super::is_markdown(source) {
            let object = repo.find_blob(blob)?;
            if let Ok(text) = std::str::from_utf8(object.content())
                && crate::metadata::requires_identity_confirmation("", text)
            {
                return Err(ApplyError::Unsupported);
            }
        }
        before.insert(copy.clone(), Some((blob, 0o100644)));
        moves.push(MoveToCopy {
            source: source.clone(),
            copy: copy.clone(),
            blob,
        });
    }
    if moves.is_empty()
        || before
            .iter()
            .any(|(path, entry)| after.get(path) != Some(entry))
    {
        return Err(ApplyError::Unsupported);
    }
    let mut additions = BTreeMap::new();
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
        additions.insert(path.clone(), addition);
    }
    validate_additions(repo, &additions, &moves)?;
    Ok((additions, moves))
}
