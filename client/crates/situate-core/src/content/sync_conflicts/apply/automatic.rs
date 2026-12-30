use super::{
    Choice, ComparedEntry, ConflictPlan, PreparationError, Proposal, Resolution, ReviewReason,
    StagedConflictTree, file_pair, occupied_paths, ordinary_file, paths, portable_name,
    prepare_verified_tree, sync_name_key, verify_review,
};
use crate::{
    content::is_markdown,
    metadata::{IdentityCopy, regenerate_conflict_copy},
};
use git2::{Oid, Repository};
use sha1collisiondetection::Sha1CD;
use std::{collections::BTreeSet, path::Path};
use uuid::Uuid;

mod writes;

pub(super) use writes::proven_writes;

const MAX_NAME_ATTEMPTS: usize = 256;

/// Cleans up a file-only divergence in a private tree. A name reserved against
/// both inputs still needs an exclusive create at live installation.
pub fn prepare_automatic_file_resolution(
    local: &Repository,
    incoming: &Repository,
    reviewed: &ConflictPlan,
    copy_label: &str,
    private_staging: &Path,
) -> Result<StagedConflictTree, PreparationError> {
    verify_review(local, incoming, reviewed)?;
    let mut automatic = reviewed.clone();
    separate_replacements(&mut automatic);
    let reviewed = &automatic;
    let resolutions = automatic_choices(local, incoming, reviewed, copy_label)?;
    proven_writes(local, incoming, reviewed)?;
    prepare_verified_tree(
        local,
        incoming,
        reviewed,
        &resolutions,
        true,
        private_staging,
    )
}

// A managed deletion reserves the old name during review. A subsequent
// creation there is independent, even when both blobs are identical.
pub(in crate::content) fn separate_replacements(plan: &mut ConflictPlan) {
    let mut originals = std::collections::BTreeMap::new();
    for index in 0..plan.entries.len() {
        let (old, rest) = plan.entries.split_at_mut(index);
        let row = &mut rest[0];
        if let Some(base) = &row.base {
            if ordinary_file(base) {
                originals.insert(base.path.clone(), index);
            }
            continue;
        }
        let (replacement, local) = match (&row.local, &row.incoming) {
            (ComparedEntry::Present(file), ComparedEntry::Absent) => (file, true),
            (ComparedEntry::Absent, ComparedEntry::Present(file)) => (file, false),
            (ComparedEntry::Present(file), ComparedEntry::Present(_)) => (file, true),
            _ => continue,
        };
        let Some(&original_index) = originals.get(&replacement.path) else {
            continue;
        };
        let original = &mut old[original_index];
        if matches!(
            (&original.local, &original.incoming),
            (ComparedEntry::Absent, ComparedEntry::Absent)
        ) {
            original.proposal = Proposal::Remove;
            if matches!(row.proposal, Proposal::Review(ReviewReason::PathCollision)) {
                row.proposal = Proposal::Reuse(replacement.clone());
            }
            continue;
        }
        if !matches!(row.proposal, Proposal::Review(ReviewReason::PathCollision)) {
            continue;
        }
        let (deleted, surviving) = if local {
            (&original.local, &original.incoming)
        } else {
            (&original.incoming, &original.local)
        };
        if !matches!(deleted, ComparedEntry::Absent) {
            continue;
        }
        match original.proposal {
            Proposal::Remove | Proposal::Review(ReviewReason::PathCollision)
                if surviving.version() == original.base.as_ref() =>
            {
                original.proposal = Proposal::Remove;
                row.proposal = Proposal::Reuse(replacement.clone());
            }
            Proposal::Review(ReviewReason::Structural) => {
                let (source, target) = if local {
                    (&mut original.incoming, &mut row.incoming)
                } else {
                    (&mut original.local, &mut row.local)
                };
                if source.version().is_some_and(ordinary_file) {
                    std::mem::swap(source, target);
                    original.proposal = Proposal::Remove;
                    row.proposal = Proposal::Review(ReviewReason::UnprovenIdentity);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn project_copy(
    local: Oid,
    incoming: Oid,
    source: &str,
    destination: &str,
    bytes: &[u8],
) -> Result<Option<IdentityCopy>, String> {
    if !(is_markdown(source) || is_markdown(destination)) {
        return Ok(None);
    }
    let Ok(source) = std::str::from_utf8(bytes) else {
        return Ok(None);
    };
    let mut scope = Sha1CD::default();
    scope.update(b"situate-conflict-task-id-v1\0");
    scope.update(local.as_bytes());
    scope.update(incoming.as_bytes());
    scope.update(destination.as_bytes());
    scope.update(b"\0");
    let copy = regenerate_conflict_copy(source, |old, offset| {
        let mut digest = scope.clone();
        if old.is_empty() {
            digest.update((offset as u64).to_be_bytes());
        } else {
            digest.update(old.as_bytes());
        }
        let hash = digest
            .finalize_cd()
            .map_err(|_| "native.metadata.identityRegenerationUnsafe")?;
        let mut bytes: [u8; 16] = hash[..16].try_into().unwrap();
        bytes[6] = (bytes[6] & 0x0f) | 0x80;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Ok(Uuid::from_bytes(bytes))
    })?;
    Ok((copy.source != source).then_some(copy))
}

pub(super) fn automatic_choices(
    local: &Repository,
    incoming: &Repository,
    reviewed: &ConflictPlan,
    copy_label: &str,
) -> Result<Vec<Resolution>, PreparationError> {
    let mut occupied = occupied_paths(local, incoming, reviewed.revisions)?;
    let mut resolutions = Vec::new();
    for (entry, row) in reviewed.entries.iter().enumerate() {
        let Proposal::Review(reason) = &row.proposal else {
            continue;
        };
        let choice = if let Some((left, _)) = file_pair(row, reason) {
            let incoming_name = copy_name(&left.path, copy_label, &mut occupied)
                .ok_or(PreparationError::InvalidCopyName { entry })?;
            Choice::KeepBoth { incoming_name }
        } else if *reason == ReviewReason::Structural
            && row.base.as_ref().is_some_and(ordinary_file)
        {
            match (&row.local, &row.incoming) {
                (ComparedEntry::Present(file), ComparedEntry::Absent) if ordinary_file(file) => {
                    Choice::Local
                }
                (ComparedEntry::Absent, ComparedEntry::Present(file)) if ordinary_file(file) => {
                    Choice::Incoming
                }
                _ => return Err(PreparationError::UnsupportedChoice { entry }),
            }
        } else {
            return Err(PreparationError::UnsupportedChoice { entry });
        };
        resolutions.push(Resolution { entry, choice });
    }
    Ok(resolutions)
}

pub(in crate::content) fn deletion_copies(
    repo: &Repository,
    plan: &ConflictPlan,
    tree: Oid,
    label: &str,
) -> crate::content::Result<Vec<crate::content::history_records::Operation>> {
    use crate::content::{
        history_records::{Operation, invalid},
        lineage::tree_image,
    };
    let mut occupied = None;
    let mut moves = Vec::new();
    for row in &plan.entries {
        if !matches!(row.proposal, Proposal::Review(ReviewReason::Structural)) {
            continue;
        }
        let ((ComparedEntry::Present(file), ComparedEntry::Absent)
        | (ComparedEntry::Absent, ComparedEntry::Present(file))) = (&row.local, &row.incoming)
        else {
            continue;
        };
        let Some(base) = &row.base else { continue };
        if !ordinary_file(file) || base.path != file.path {
            continue;
        }
        if occupied.is_none() {
            let mut names = occupied_paths(repo, repo, plan.revisions).map_err(|_| invalid())?;
            names.extend(
                tree_image(repo, tree)?
                    .into_keys()
                    .map(|p| sync_name_key(&p)),
            );
            occupied = Some(names);
        }
        let source = &file.path;
        let name = copy_name(source, label, occupied.as_mut().unwrap()).ok_or_else(invalid)?;
        let destination = source
            .rsplit_once('/')
            .map_or_else(|| name.clone(), |(parent, _)| format!("{parent}/{name}"));
        moves.push(Operation::Move {
            source: source.clone(),
            destination,
        });
    }
    Ok(moves)
}

fn copy_name(path: &str, label: &str, occupied: &mut BTreeSet<String>) -> Option<String> {
    let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
    if portable_name(name).is_err()
        || portable_name(label).is_err()
        || !matches!(paths::validate_portable_path(label), Ok(parts) if parts.len() == 1)
    {
        return None;
    }
    let prefix = if parent.is_empty() {
        0
    } else {
        parent.len() + 1
    };
    let limit = 255.min(4096usize.checked_sub(prefix)?);
    let (stem, extension) = name
        .rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map_or((name, ""), |(stem, _)| (stem, &name[stem.len()..]));
    for ordinal in 1..=MAX_NAME_ATTEMPTS {
        let suffix = if ordinal == 1 {
            format!(" ({label})")
        } else {
            format!(" ({label} {ordinal})")
        };
        let free = limit.checked_sub(suffix.len())?;
        // Preserve the extension when there is also room for part of the stem.
        let ext = if extension.len() < free {
            extension
        } else {
            ""
        };
        let keep = stem.floor_char_boundary(free - ext.len());
        let stem = stem.get(..keep)?.trim_end_matches([' ', '.']);
        if stem.is_empty() {
            return None;
        }
        let name = format!("{stem}{suffix}{ext}").replace(['<', '>', '"', '|', '?', '*', '~'], "-");
        let full = if parent.is_empty() {
            sync_name_key(&name)
        } else {
            sync_name_key(&format!("{parent}/{name}"))
        };
        if occupied.insert(full) {
            return Some(name);
        }
    }
    None
}
