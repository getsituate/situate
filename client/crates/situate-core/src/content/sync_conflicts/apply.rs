use super::{
    ComparedEntry, ConflictPlan, ConflictRevisions, EntryComparison, EntryKind, EntryVersion,
    Proposal, ReviewReason, leaf_versions, plan_conflicts, tree_image, verified_blob,
};
use crate::{
    content::{ContentError, git_snapshot::portable_name, lineage::write_image, paths},
    sync_git_snapshot::{ACTIVE_REF, staging_parent},
};
use git2::{Oid, Repository, RepositoryInitOptions, Tree};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub mod retention;

#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    Local,
    Incoming,
    /// Keep the local file at its staged path and put the incoming bytes in a new sibling.
    KeepBoth {
        incoming_name: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Resolution {
    /// Index in the reviewed plan, not a pathname (which can denote several identities).
    pub entry: usize,
    pub choice: Choice,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ConfirmedResolutions {
    pub revisions: ConflictRevisions,
    pub entries: Vec<Resolution>,
}

#[derive(Debug)]
pub enum PreparationError {
    StaleReview,
    MissingChoice { entry: usize },
    UnexpectedChoice { entry: usize },
    DuplicateChoice { entry: usize },
    UnsupportedChoice { entry: usize },
    InvalidCopyName { entry: usize },
    PathCollision { path: String },
    History(ContentError),
}

impl<E: Into<ContentError>> From<E> for PreparationError {
    fn from(error: E) -> Self {
        Self::History(error.into())
    }
}

/// Owns a detached result tree and its blobs, not an active revision or a merge record.
/// The application must keep its staging directory private; crash cleanup is external.
pub struct StagedConflictTree {
    repository: Repository,
    _directory: tempfile::TempDir,
    tree: Oid,
    revisions: ConflictRevisions,
    selects_incoming: bool,
}

impl StagedConflictTree {
    pub fn revisions(&self) -> ConflictRevisions {
        self.revisions
    }

    pub fn tree(&self) -> Result<Tree<'_>, git2::Error> {
        self.repository.find_tree(self.tree)
    }
}

/// Both inputs must be immutable, independently verified private stages with direct
/// active refs. The staging parent must be stable, application-owned, and outside
/// the stages and live workspace. Neither inputs nor confirmations are consumed on
/// rejection. A result does not authorize applying it to a live workspace: that
/// owner must recheck the binding, revisions and intervening edits before publication.
pub fn prepare_conflict_tree(
    local: &Repository,
    incoming: &Repository,
    reviewed: &ConflictPlan,
    confirmed: &ConfirmedResolutions,
    private_staging: &Path,
) -> Result<StagedConflictTree, PreparationError> {
    let revisions = reviewed.revisions;
    if confirmed.revisions != revisions
        || local.find_reference(ACTIVE_REF)?.target() != Some(revisions.local)
        || incoming.find_reference(ACTIVE_REF)?.target() != Some(revisions.incoming)
        || plan_conflicts(local, revisions.local, incoming, revisions.incoming)? != *reviewed
    {
        return Err(PreparationError::StaleReview);
    }
    let mut choices = BTreeMap::new();
    for resolution in &confirmed.entries {
        let entry = resolution.entry;
        if !reviewed
            .entries
            .get(entry)
            .is_some_and(|row| matches!(row.proposal, Proposal::Review(_)))
        {
            return Err(PreparationError::UnexpectedChoice { entry });
        }
        if choices.insert(entry, &resolution.choice).is_some() {
            return Err(PreparationError::DuplicateChoice { entry });
        }
    }
    if let Some((entry, _)) = reviewed.entries.iter().enumerate().find(|(entry, row)| {
        matches!(row.proposal, Proposal::Review(_)) && !choices.contains_key(entry)
    }) {
        return Err(PreparationError::MissingChoice { entry });
    }

    let inputs = Inputs { local, incoming };
    let mut unchanged = leaf_versions(local, local.find_commit(revisions.base)?.tree_id())?;
    for row in &reviewed.entries {
        if let Some(base) = &row.base {
            unchanged.remove(&base.path);
        }
    }
    let mut layout = Layout::default();
    for entry in unchanged.into_values() {
        layout.add(entry, Some(local))?;
    }
    let mut copies = Vec::new();
    for (entry, row) in reviewed.entries.iter().enumerate() {
        match &row.proposal {
            Proposal::Remove => {}
            Proposal::Reuse(version) => {
                layout.add(version.clone(), inputs.source(row, version)?)?
            }
            Proposal::MergedText { path, mode, bytes } => {
                let blob = Oid::hash_object(git2::ObjectType::Blob, bytes)?;
                layout.insert(path, Some((blob, *mode)))?;
                layout.blobs.insert(blob, BlobSource::Merged(bytes));
            }
            Proposal::Review(reason) => match choices[&entry] {
                Choice::Local => layout.choose(entry, &row.local, local)?,
                Choice::Incoming => layout.choose(entry, &row.incoming, incoming)?,
                Choice::KeepBoth { incoming_name } => {
                    let (left, copy) = binary_pair(entry, row, reason, incoming_name)?;
                    layout.add(left.clone(), Some(local))?;
                    copies.push(copy);
                }
            },
        }
    }
    if !copies.is_empty() {
        // A copy must not take over even a staged entry rejected by another choice.
        let occupied = [
            tree_image(local, local.find_commit(revisions.local)?.tree_id())?,
            tree_image(
                incoming,
                incoming.find_commit(revisions.incoming)?.tree_id(),
            )?,
        ]
        .into_iter()
        .flat_map(|tree| tree.into_keys().map(|path| path.to_ascii_lowercase()))
        .collect::<BTreeSet<_>>();
        for copy in copies {
            if occupied.contains(&copy.path.to_ascii_lowercase()) {
                return Err(PreparationError::PathCollision { path: copy.path });
            }
            layout.add(copy, Some(incoming))?;
        }
    }
    let selects_incoming = choices
        .values()
        .all(|choice| matches!(choice, Choice::Incoming));
    layout.stage(revisions, selects_incoming, private_staging)
}

struct Inputs<'a> {
    local: &'a Repository,
    incoming: &'a Repository,
}

impl<'a> Inputs<'a> {
    fn source(
        &self,
        row: &EntryComparison,
        version: &EntryVersion,
    ) -> Result<Option<&'a Repository>, ContentError> {
        let EntryKind::File { blob, .. } = version.kind else {
            return Ok(None);
        };
        [
            (row.local.version(), self.local),
            (row.incoming.version(), self.incoming),
        ]
        .into_iter()
        .find_map(|(variant, repo)| match variant?.kind {
            EntryKind::File { blob: id, .. } if id == blob => Some(Some(repo)),
            _ => None,
        })
        .ok_or_else(super::invalid)
    }
}

fn binary_pair<'a>(
    entry: usize,
    row: &'a EntryComparison,
    reason: &ReviewReason,
    name: &str,
) -> Result<(&'a EntryVersion, EntryVersion), PreparationError> {
    let (Some(left), Some(right)) = (row.local.version(), row.incoming.version()) else {
        return Err(PreparationError::UnsupportedChoice { entry });
    };
    if *reason != ReviewReason::Binary
        || ![left, right]
            .iter()
            .all(|version| matches!(version.kind, EntryKind::File { .. }))
    {
        return Err(PreparationError::UnsupportedChoice { entry });
    }
    if portable_name(name).is_err()
        || !matches!(paths::validate_portable_path(name), Ok(parts) if parts.len() == 1)
    {
        return Err(PreparationError::InvalidCopyName { entry });
    }
    let path = left
        .path
        .rsplit_once('/')
        .map_or_else(|| name.to_owned(), |(parent, _)| format!("{parent}/{name}"));
    Ok((
        left,
        EntryVersion {
            path,
            kind: right.kind,
        },
    ))
}

enum BlobSource<'a> {
    Reuse(&'a Repository),
    Merged(&'a [u8]),
}

#[derive(Default)]
struct Layout<'a> {
    image: super::super::lineage::TreeImage,
    folded: BTreeMap<String, String>,
    selected: BTreeSet<String>,
    blobs: BTreeMap<Oid, BlobSource<'a>>,
}

impl<'a> Layout<'a> {
    fn choose(
        &mut self,
        entry: usize,
        selected: &ComparedEntry,
        repo: &'a Repository,
    ) -> Result<(), PreparationError> {
        match selected {
            ComparedEntry::Present(version) => self.add(version.clone(), Some(repo)),
            ComparedEntry::Absent => Ok(()),
            ComparedEntry::Unproven => Err(PreparationError::UnsupportedChoice { entry }),
        }
    }

    fn add(
        &mut self,
        version: EntryVersion,
        repo: Option<&'a Repository>,
    ) -> Result<(), PreparationError> {
        let value = match version.kind {
            EntryKind::Directory => None,
            EntryKind::File { blob, mode } => {
                let repo = repo.ok_or_else(super::invalid)?;
                self.blobs.entry(blob).or_insert(BlobSource::Reuse(repo));
                Some((blob, mode))
            }
        };
        self.insert(&version.path, value)
    }

    fn insert(&mut self, path: &str, value: Option<(Oid, i32)>) -> Result<(), PreparationError> {
        for part in paths::validate_tree_path(path, value.is_none())? {
            portable_name(part)?;
        }
        if !self.selected.insert(path.to_owned()) {
            return Err(PreparationError::PathCollision { path: path.into() });
        }
        for (prefix, item) in path
            .match_indices('/')
            .map(|(i, _)| (&path[..i], None))
            .chain([(path, value)])
        {
            let spelling = self
                .folded
                .entry(prefix.to_ascii_lowercase())
                .or_insert_with(|| prefix.to_owned());
            if spelling != prefix
                || self
                    .image
                    .get(prefix)
                    .is_some_and(|existing| existing.is_some() || item.is_some())
            {
                return Err(PreparationError::PathCollision { path: path.into() });
            }
            self.image.insert(prefix.into(), item);
        }
        Ok(())
    }

    fn stage(
        self,
        revisions: ConflictRevisions,
        selects_incoming: bool,
        parent: &Path,
    ) -> Result<StagedConflictTree, PreparationError> {
        let directory = tempfile::tempdir_in(staging_parent(parent)?)?;
        let repository = Repository::init_opts(
            directory.path(),
            RepositoryInitOptions::new()
                .bare(true)
                .external_template(false),
        )?;
        for (id, source) in self.blobs {
            let copied = match source {
                BlobSource::Reuse(repo) => repository.blob(verified_blob(repo, id)?.content())?,
                BlobSource::Merged(bytes) => repository.blob(bytes)?,
            };
            if copied != id {
                return Err(super::invalid().into());
            }
        }
        let tree = write_image(&repository, &self.image)?;
        if tree_image(&repository, tree)? != self.image {
            return Err(super::invalid().into());
        }
        Ok(StagedConflictTree {
            repository,
            _directory: directory,
            tree,
            revisions,
            selects_incoming,
        })
    }
}

#[cfg(test)]
mod tests;
