use super::{StagedConflictTree, verified_blob};
use crate::content::{
    Result,
    git_snapshot::{MAX_BLOB_BYTES, invalid, retention_input},
    paths,
    sync_conflicts::ConflictRevisions,
};
use git2::{Blob, Commit, ObjectType, Odb, Oid, Repository, Signature, Time};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

pub(in crate::content) mod addition;
pub mod linear;

const MERGE_REF_PREFIX: &str = "refs/situate/sync/merges/";
const MAX_HISTORY_BYTES: usize = 512 << 20;

/// Owns a private Git graph, not an active history or an installable snapshot.
pub struct StagedRetainedMerge {
    stage: StagedConflictTree,
    merge: Oid,
    history: HashMap<Oid, ObjectType>,
    retained_refs: BTreeMap<Vec<u8>, Oid>,
}

impl StagedRetainedMerge {
    pub fn revisions(&self) -> ConflictRevisions {
        self.stage.revisions
    }

    pub fn merge(&self) -> Result<Commit<'_>> {
        Ok(self.stage.repository.find_commit(self.merge)?)
    }

    /// Reads an exact historical file from the admitted input closures. It does
    /// not resolve live selectors or map paths into the reviewed result.
    pub fn historical_blob(&self, revision: Oid, path: &str) -> Result<Option<Blob<'_>>> {
        paths::validate_portable_path(path)?;
        if self.history.get(&revision) != Some(&ObjectType::Commit) {
            return Ok(None);
        }
        let repo = &self.stage.repository;
        let tree = repo.find_commit(revision)?.tree()?;
        let entry = match tree.get_path(Path::new(path)) {
            Ok(entry) => entry,
            Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if !matches!(entry.filemode_raw(), 0o100644 | 0o100755) {
            return Err(invalid());
        }
        Ok(Some(verified_blob(repo, entry.id())?))
    }
}

/// Retains both independently verified, immutable input stages and the exact
/// reviewed tree. Failure drops the private output, leaving both inputs intact.
/// The merge ref is private to this owner: the workspace and manifest readers
/// must not admit it without a compatible active history and lineage binding.
pub fn retain_reviewed_merge(
    stage: StagedConflictTree,
    local: &Repository,
    incoming: &Repository,
) -> Result<StagedRetainedMerge> {
    let revisions = stage.revisions;
    let (left, left_objects) = retention_input(local, revisions.local)?;
    let (right, right_objects) = retention_input(incoming, revisions.incoming)?;
    let mut retained = BTreeMap::new();
    for (name, id) in left.retained.into_iter().chain(right.retained) {
        if retained.insert(name, id).is_some_and(|prior| prior != id) {
            return Err(invalid());
        }
    }

    let repo = &stage.repository;
    let mut history = HashMap::new();
    let mut remaining = MAX_HISTORY_BYTES;
    let destination = repo.odb()?;
    copy_objects(
        local,
        left_objects,
        &destination,
        &mut history,
        &mut remaining,
    )?;
    copy_objects(
        incoming,
        right_objects,
        &destination,
        &mut history,
        &mut remaining,
    )?;
    drop(destination);

    if repo.merge_base(revisions.local, revisions.incoming)? != revisions.base {
        return Err(invalid());
    }
    let parents = [
        repo.find_commit(revisions.local)?,
        repo.find_commit(revisions.incoming)?,
    ];
    let signature = Signature::new("Situate", "content@situate.invalid", &Time::new(0, 0))?;
    let merge = repo.commit(
        None,
        &signature,
        &signature,
        "Retain synchronized workspace histories",
        &stage.tree()?,
        &[&parents[0], &parents[1]],
    )?;
    for (name, id) in &retained {
        repo.reference(
            std::str::from_utf8(name).map_err(|_| invalid())?,
            *id,
            false,
            "",
        )?;
    }
    repo.reference(&format!("{MERGE_REF_PREFIX}{merge}"), merge, false, "")?;
    drop(parents);
    Ok(StagedRetainedMerge {
        stage,
        merge,
        history,
        retained_refs: retained,
    })
}

fn copy_objects(
    source: &Repository,
    objects: HashMap<Oid, ObjectType>,
    destination: &Odb<'_>,
    history: &mut HashMap<Oid, ObjectType>,
    remaining: &mut usize,
) -> Result<()> {
    let source = source.odb()?;
    for (id, kind) in objects {
        match history.get(&id) {
            Some(known) if *known == kind => continue,
            Some(_) => return Err(invalid()),
            None => {}
        }
        let (size, actual) = source.read_header(id)?;
        if actual != kind || size > MAX_BLOB_BYTES {
            return Err(invalid());
        }
        *remaining = remaining.checked_sub(size).ok_or_else(invalid)?;
        let object = source.read(id)?;
        if object.kind() != kind
            || object.data().len() != size
            || destination.write(kind, object.data())? != id
        {
            return Err(invalid());
        }
        history.insert(id, kind);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
