use super::{
    ComparedEntry, ConflictPlan, ConflictRevisions, EntryComparison, EntryKind, EntryVersion,
    Proposal, ReviewReason, leaf_versions, plan_conflicts, tree_image, verified_blob,
};
use crate::{
    content::{
        ContentError, git_snapshot::portable_name, lineage::write_image, paths, sync_name_key,
    },
    sync_git_snapshot::{ACTIVE_REF, staging_parent},
};
use git2::{Oid, Repository, RepositoryInitOptions, Tree};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

mod automatic;
pub mod retention;

pub use automatic::prepare_automatic_file_resolution;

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
    UnsafeCopyIdentity { entry: usize },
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
    preserves_local_lineage: bool,
    rewrote_identities: bool,
    writes: BTreeSet<String>,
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
    if confirmed.revisions != reviewed.revisions {
        return Err(PreparationError::StaleReview);
    }
    verify_review(local, incoming, reviewed)?;
    prepare_verified_tree(
        local,
        incoming,
        reviewed,
        &confirmed.entries,
        false,
        BTreeSet::new(),
        private_staging,
    )
}

fn verify_review(
    local: &Repository,
    incoming: &Repository,
    reviewed: &ConflictPlan,
) -> Result<(), PreparationError> {
    let revisions = reviewed.revisions;
    if local.find_reference(ACTIVE_REF)?.target() != Some(revisions.local)
        || incoming.find_reference(ACTIVE_REF)?.target() != Some(revisions.incoming)
        || plan_conflicts(local, revisions.local, incoming, revisions.incoming)? != *reviewed
    {
        return Err(PreparationError::StaleReview);
    }
    Ok(())
}

fn prepare_verified_tree(
    local: &Repository,
    incoming: &Repository,
    reviewed: &ConflictPlan,
    resolutions: &[Resolution],
    regenerate_ids: bool,
    writes: BTreeSet<String>,
    private_staging: &Path,
) -> Result<StagedConflictTree, PreparationError> {
    let (layout, selects_incoming, preserves_local_lineage) = reviewed_layout(
        local,
        incoming,
        reviewed,
        resolutions,
        regenerate_ids,
        &writes,
    )?;
    layout.stage(
        reviewed.revisions,
        selects_incoming,
        preserves_local_lineage,
        writes,
        private_staging,
    )
}

fn reviewed_layout<'a>(
    local: &'a Repository,
    incoming: &'a Repository,
    reviewed: &'a ConflictPlan,
    resolutions: &[Resolution],
    regenerate_ids: bool,
    writes: &BTreeSet<String>,
) -> Result<(Layout<'a>, bool, bool), PreparationError> {
    let revisions = reviewed.revisions;
    let mut choices = BTreeMap::new();
    for resolution in resolutions {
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
                layout
                    .blobs
                    .insert(blob, BlobSource::Generated(Cow::Borrowed(bytes)));
            }
            Proposal::Review(reason) => match choices[&entry] {
                Choice::Local => layout.choose(entry, &row.local, local)?,
                Choice::Incoming => layout.choose(entry, &row.incoming, incoming)?,
                Choice::KeepBoth { incoming_name } => {
                    let (left, copy) = named_copy(entry, row, reason, incoming_name)?;
                    layout.add(left.clone(), Some(local))?;
                    copies.push((
                        entry,
                        row.incoming.version().ok_or_else(super::invalid)?,
                        copy,
                    ));
                }
            },
        }
    }
    if !copies.is_empty() {
        // A copy must not take over even a staged entry rejected by another choice.
        let occupied = occupied_paths(local, incoming, revisions)?;
        for (entry, source, copy) in copies {
            if occupied.contains(&sync_name_key(&copy.path)) {
                return Err(PreparationError::PathCollision { path: copy.path });
            }
            if regenerate_ids {
                let EntryKind::File { blob, mode } = copy.kind else {
                    return Err(super::invalid().into());
                };
                if super::super::is_markdown(&source.path) || super::super::is_markdown(&copy.path)
                {
                    let input = verified_blob(incoming, blob)?;
                    if let Some(projected) = automatic::project_copy(
                        revisions.local,
                        revisions.incoming,
                        &source.path,
                        &copy.path,
                        input.content(),
                    )
                    .map_err(|_| PreparationError::UnsafeCopyIdentity { entry })?
                    {
                        let bytes = projected.source.into_bytes();
                        let blob = Oid::hash_object(git2::ObjectType::Blob, &bytes)?;
                        layout.insert(&copy.path, Some((blob, mode)))?;
                        layout
                            .blobs
                            .insert(blob, BlobSource::Generated(Cow::Owned(bytes)));
                        layout.rewrote_identities = true;
                        continue;
                    }
                }
            }
            layout.add(copy, Some(incoming))?;
        }
    }
    let selects_incoming = choices
        .values()
        .all(|choice| matches!(choice, Choice::Incoming));
    let preserves_local_lineage =
        reviewed
            .entries
            .iter()
            .enumerate()
            .all(|(entry, row)| match &row.proposal {
                Proposal::Remove => matches!(row.local, ComparedEntry::Absent),
                Proposal::Reuse(selected) => match &row.local {
                    ComparedEntry::Present(local) => {
                        selected == local
                            || writes.contains(&local.path) && selected.path == local.path
                    }
                    ComparedEntry::Absent => true,
                    ComparedEntry::Unproven => false,
                },
                Proposal::MergedText { path, .. } => writes.contains(path),
                Proposal::Review(_) => match choices[&entry] {
                    Choice::Local | Choice::KeepBoth { .. } => true,
                    Choice::Incoming => matches!(row.local, ComparedEntry::Absent),
                },
            });
    Ok((layout, selects_incoming, preserves_local_lineage))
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

fn occupied_paths(
    local: &Repository,
    incoming: &Repository,
    revisions: ConflictRevisions,
) -> Result<BTreeSet<String>, PreparationError> {
    Ok([
        tree_image(local, local.find_commit(revisions.local)?.tree_id())?,
        tree_image(
            incoming,
            incoming.find_commit(revisions.incoming)?.tree_id(),
        )?,
    ]
    .into_iter()
    .flat_map(|tree| tree.into_keys().map(|path| sync_name_key(&path)))
    .collect())
}

fn ordinary_file(version: &EntryVersion) -> bool {
    matches!(version.kind, EntryKind::File { .. })
        && paths::validate_portable_path(&version.path).is_ok()
}

fn file_pair<'a>(
    row: &'a EntryComparison,
    reason: &ReviewReason,
) -> Option<(&'a EntryVersion, &'a EntryVersion)> {
    let allowed = match reason {
        ReviewReason::Text | ReviewReason::Binary | ReviewReason::ContentLimit => true,
        ReviewReason::Structural => row.base.as_ref().is_some_and(ordinary_file),
        ReviewReason::UnprovenIdentity => row.base.is_none(),
        ReviewReason::PathCollision => false,
    };
    let pair = (row.local.version()?, row.incoming.version()?);
    (allowed && ordinary_file(pair.0) && ordinary_file(pair.1)).then_some(pair)
}

fn named_copy<'a>(
    entry: usize,
    row: &'a EntryComparison,
    reason: &ReviewReason,
    name: &str,
) -> Result<(&'a EntryVersion, EntryVersion), PreparationError> {
    let (left, right) =
        file_pair(row, reason).ok_or(PreparationError::UnsupportedChoice { entry })?;
    if portable_name(name).is_err() || !paths::windows_checkout_name(name) {
        return Err(PreparationError::InvalidCopyName { entry });
    }
    let path = left
        .path
        .rsplit_once('/')
        .map_or_else(|| name.to_owned(), |(parent, _)| format!("{parent}/{name}"));
    if path.len() > 4096 {
        return Err(PreparationError::InvalidCopyName { entry });
    }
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
    Generated(Cow<'a, [u8]>),
}

#[derive(Default)]
struct Layout<'a> {
    image: super::super::lineage::TreeImage,
    folded: BTreeMap<String, String>,
    selected: BTreeSet<String>,
    blobs: BTreeMap<Oid, BlobSource<'a>>,
    rewrote_identities: bool,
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
            if part != ".situate" {
                portable_name(part)?;
            }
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
                .entry(sync_name_key(prefix))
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
        preserves_local_lineage: bool,
        writes: BTreeSet<String>,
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
                BlobSource::Generated(bytes) => repository.blob(&bytes)?,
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
            preserves_local_lineage,
            rewrote_identities: self.rewrote_identities,
            writes,
        })
    }
}

#[cfg(test)]
mod tests;
