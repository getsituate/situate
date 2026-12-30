use super::{StagedConflictTree, verified_blob};
use crate::content::history_records::{Envelope, Fact, Operation};
use crate::content::{
    Result,
    git_snapshot::{MAX_BLOB_BYTES, invalid, retention_input},
    paths,
    sync_conflicts::ConflictRevisions,
};
use crate::sync_git_snapshot::{
    GitHistoryRoots, ValidatedGitHistory, stage_projected_repository, staging_parent,
};
use git2::{Blob, ObjectType, Oid, Repository};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

fn append_move(repo: &Repository, parent: Oid, operation: Operation) -> Result<Oid> {
    let Operation::Move {
        source,
        destination,
    } = &operation
    else {
        return Err(invalid());
    };
    let parent = repo.find_commit(parent)?;
    let tree = parent.tree()?;
    let file = tree.get_path(Path::new(source))?;
    if file.filemode_raw() != 0o100644 {
        return Err(invalid());
    }
    let next = git2::build::TreeUpdateBuilder::new()
        .remove(source.as_str())
        .upsert(destination.as_str(), file.id(), git2::FileMode::Blob)
        .create_updated(repo, &tree)?;
    let author = git2::Signature::new("Situate", "content@situate.invalid", &parent.time())?;
    let commit = |previous: &git2::Commit<'_>, result: Oid, fact| {
        let message = Envelope {
            version: 1,
            parent_tree: Some(previous.tree_id().to_string()),
            result_tree: result.to_string(),
            fact,
        }
        .message("native.history.moveContent")?;
        Ok::<_, crate::content::ContentError>(repo.commit(
            None,
            &author,
            &author,
            &message,
            &repo.find_tree(result)?,
            &[previous],
        )?)
    };
    let boundary = commit(
        &parent,
        tree.id(),
        Fact::Boundary {
            operation,
            expected_tree: next.to_string(),
            patches: Vec::new(),
        },
    )?;
    commit(
        &repo.find_commit(boundary)?,
        next,
        Fact::Completed {
            boundary: boundary.to_string(),
        },
    )
}

pub(in crate::content) mod addition;
pub(in crate::content) mod transitions;

/// Owns a private Git graph, not an active history or an installable snapshot.
pub struct StagedRetainedMerge {
    stage: StagedConflictTree,
    history: HashMap<Oid, ObjectType>,
    retained_refs: BTreeMap<Vec<u8>, Oid>,
}

impl StagedRetainedMerge {
    pub fn revisions(&self) -> ConflictRevisions {
        self.stage.revisions
    }

    pub(in crate::content) fn into_validated(self, label: &str) -> Result<ValidatedGitHistory> {
        let (repo, directory, roots) = self.into_parts(label)?;
        let staging = staging_parent(directory.path().parent().ok_or_else(invalid)?)?;
        stage_projected_repository(&repo, roots, &staging)
    }

    pub(in crate::content) fn into_parts(
        self,
        label: &str,
    ) -> Result<(Repository, tempfile::TempDir, GitHistoryRoots)> {
        let repo = &self.stage.repository;
        let revisions = self.revisions();
        let plan = transitions::plan(repo, revisions.local, revisions.incoming)?;
        let record = Envelope {
            version: 1,
            parent_tree: Some(repo.find_commit(revisions.local)?.tree_id().to_string()),
            result_tree: self.stage.tree.to_string(),
            fact: Fact::Merge {
                label: label.to_owned(),
                operations: transitions::structural(&plan)?,
            },
        };
        let body = addition::commit_body(&record, revisions.local, revisions.incoming)?;
        let active =
            crate::content::git_storage::write_object(repo, ObjectType::Commit, body.as_bytes())?;
        // Released readers replay the merge at its original path. Append normal
        // moves in the private graph so only the final tree reaches the workspace.
        let mut active = active;
        for operation in super::deletion_copies(repo, &plan, self.stage.tree, label)? {
            active = append_move(repo, active, operation)?;
        }
        let roots = GitHistoryRoots {
            active,
            retained: self.retained_refs.into_iter().collect(),
        };
        Ok((self.stage.repository, self.stage._directory, roots))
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
    let mut remaining = crate::sync_pack::WORKSPACE_STORAGE_BYTES;
    copy_objects(local, left_objects, repo, &mut history, &mut remaining)?;
    copy_objects(incoming, right_objects, repo, &mut history, &mut remaining)?;

    finish(stage, history, retained)
}

// Only the synchronous application path may borrow these ODBs. It validates
// the whole merge closure before import and keeps both owners alive.
#[cfg(any(target_vendor = "apple", windows))]
pub(in crate::content) fn borrow_for_application(
    stage: StagedConflictTree,
    local: &Repository,
    incoming: &Repository,
    roots: [&crate::sync_git_snapshot::GitHistoryRoots; 2],
) -> Result<StagedRetainedMerge> {
    let mut retained = BTreeMap::new();
    for root in roots {
        for (name, id) in &root.retained {
            if retained
                .insert(name.clone(), *id)
                .is_some_and(|prior| prior != *id)
            {
                return Err(invalid());
            }
        }
    }
    let database = stage.repository.odb()?;
    for repo in [local, incoming] {
        database.add_disk_alternate(repo.path().join("objects").to_str().ok_or_else(invalid)?)?;
    }
    drop(database);
    finish(stage, HashMap::new(), retained)
}

fn finish(
    stage: StagedConflictTree,
    history: HashMap<Oid, ObjectType>,
    retained: BTreeMap<Vec<u8>, Oid>,
) -> Result<StagedRetainedMerge> {
    let repo = &stage.repository;
    let revisions = stage.revisions;
    if repo.merge_base(revisions.local, revisions.incoming)? != revisions.base {
        return Err(invalid());
    }
    for (name, id) in &retained {
        repo.reference(
            std::str::from_utf8(name).map_err(|_| invalid())?,
            *id,
            false,
            "",
        )?;
    }
    Ok(StagedRetainedMerge {
        stage,
        history,
        retained_refs: retained,
    })
}

fn copy_objects(
    source: &Repository,
    objects: HashMap<Oid, ObjectType>,
    destination: &Repository,
    history: &mut HashMap<Oid, ObjectType>,
    remaining: &mut u64,
) -> Result<()> {
    let database = source.odb()?;
    let mut selected = Vec::new();
    for (id, kind) in objects {
        match history.get(&id) {
            Some(known) if *known == kind => continue,
            Some(_) => return Err(invalid()),
            None => {}
        }
        let (size, actual) = database.read_header(id)?;
        if actual != kind || size > MAX_BLOB_BYTES {
            return Err(invalid());
        }
        selected.push(id);
        history.insert(id, kind);
    }
    crate::sync_pack::copy_local_objects(&database, destination, selected, remaining)?;
    Ok(())
}

#[cfg(test)]
mod tests;
