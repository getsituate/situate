use super::*;
use crate::{
    sync_git_snapshot::{WORKSPACE_MESSAGE, workspace::WorkspaceHistory},
    workspace_history::local_tip,
};

impl ContentStore {
    /// Retain the authenticated workspace ancestry before acknowledging receipt.
    /// The file projection and portable stores are installed separately. A device
    /// can receive a new branch even when none of its current bytes change.
    pub fn retain_workspace_history(&self, history: &WorkspaceHistory) -> Result<()> {
        let files = history.files();
        // A long-lived repository can still cache objects from an interrupted import.
        let repo = Repository::open_bare(self.repo.path())?;
        if dir_identity(&self.history_dir)? != same_file::Handle::from_path(repo.path())?
            || read_roots(&repo, &self.history_dir)? != *files.roots()
        {
            return Err(ContentError::Busy);
        }
        let previous = local_tip(&repo)?;
        let target = history.target();
        if !repo.config()?.get_bool("core.fsyncObjectFiles")? || !files.checked_stage()? {
            return Err(invalid());
        }
        let source = Repository::open_bare(files.path())?;
        let (preserve, missing) = workspace_delta(history, &source, &repo, previous)?;
        let unpublished = preserve.map(|id| repo.find_commit(id)).transpose()?;
        if previous == Some(target)
            || unpublished.as_ref().map(|c| c.parent_id(0)).transpose()? == Some(target)
        {
            if !missing.is_empty() {
                return Err(invalid());
            }
            if read_roots(&repo, &self.history_dir)? != *files.roots()
                || local_tip(&repo)? != previous
            {
                return Err(ContentError::Busy);
            }
            return git_storage::sync_controls(&self.history_dir);
        }
        let odb = source.odb()?;
        for id in missing {
            let object = odb.read(id)?;
            if write_checked(&repo, object.kind(), object.data())? != id {
                return Err(invalid());
            }
        }
        let next = if let Some(previous) = unpublished {
            // Keep an unpublished local checkpoint reachable without changing
            // the signed commit or treating it as the next publication.
            let remote = repo.find_commit(target)?;
            let mut parents = vec![repo.find_commit(target)?, previous];
            for id in remote.parent_ids() {
                let parent = repo.find_commit(id)?;
                if parent.message_bytes() != WORKSPACE_MESSAGE.as_bytes() {
                    parents.push(parent);
                }
            }
            let signature = git2::Signature::now("Situate", "workspace@situate.invalid")?;
            let bytes = repo.commit_create_buffer(
                &signature,
                &signature,
                WORKSPACE_MESSAGE,
                &remote.tree()?,
                &parents.iter().collect::<Vec<_>>(),
            )?;
            write_checked(&repo, ObjectType::Commit, &bytes)?
        } else {
            target
        };
        git_storage::sync_loose_objects(&self.history_dir)?;
        if read_roots(&repo, &self.history_dir)? != *files.roots() {
            return Err(ContentError::Busy);
        }
        crate::workspace_history::advance(
            &repo,
            &self.history_dir,
            files.roots().active,
            previous,
            next,
        )
    }
}

fn write_checked(repo: &Repository, kind: ObjectType, bytes: &[u8]) -> Result<Oid> {
    // The shared ODB can acquire an object between comparison and write.
    // The writer reuses an existing ID without comparing its contents.
    let id = git_storage::write_object(repo, kind, bytes)?;
    let local = repo.odb()?;
    let stored = local.read(id)?;
    if stored.kind() != kind || stored.data() != bytes {
        return Err(invalid());
    }
    Ok(id)
}

fn workspace_delta(
    history: &WorkspaceHistory,
    source: &Repository,
    repo: &Repository,
    previous: Option<Oid>,
) -> Result<(Option<Oid>, Vec<Oid>)> {
    let verified_files = &history
        .projection
        .state
        .as_ref()
        .ok_or_else(invalid)?
        .objects;
    let mut pending = vec![history.target()];
    let mut seen = HashSet::new();
    let odb = source.odb()?;
    let local = repo.odb()?;
    let mut preserve = previous;
    let mut small = Vec::new();
    let mut missing = Vec::new();
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        // The file projection was installed separately, against the same roots.
        if verified_files.contains_key(&id) {
            if !local.exists(id) {
                return Err(invalid());
            }
            continue;
        }
        let (size, kind) = odb.read_header(id)?;
        match kind {
            ObjectType::Commit => {
                let commit = source.find_commit(id)?;
                pending.push(commit.tree_id());
                if Some(id) == previous {
                    // The installed checkpoint bounds the ancestry walk, not
                    // the comparison of objects in its current tree.
                    preserve = None;
                    for parent in commit.parent_ids() {
                        if source.find_commit(parent)?.message_bytes()
                            == WORKSPACE_MESSAGE.as_bytes()
                        {
                            repo.find_commit(parent)?;
                        } else {
                            pending.push(parent);
                        }
                    }
                } else {
                    pending.extend(commit.parent_ids());
                }
            }
            ObjectType::Tree => pending.extend(source.find_tree(id)?.iter().map(|e| e.id())),
            ObjectType::Blob => (),
            _ => return Err(invalid()),
        }
        // Avoid inflating several large attachments at once.
        if size > 1 << 20 {
            compare_objects(&odb, &local, &[id], &mut missing)?;
        } else {
            small.push(id);
        }
    }
    compare_small(source, repo, &small, &mut missing)?;
    Ok((preserve, missing))
}

fn compare_small(
    source: &Repository,
    repo: &Repository,
    ids: &[Oid],
    missing: &mut Vec<Oid>,
) -> Result<()> {
    if ids.len() < 128 {
        return compare_objects(&source.odb()?, &repo.odb()?, ids, missing);
    }
    // Libgit2 serializes reads on one ODB. Use independent readers, but keep
    // all writes and durability barriers on the workspace writer.
    let path = repo.path();
    let staged = source.path();
    std::thread::scope(|scope| {
        let readers = ids
            .chunks(ids.len().div_ceil(4))
            .map(|batch| {
                std::thread::Builder::new().spawn_scoped(scope, move || {
                    let reader = Repository::open_bare(path)?;
                    let mut absent = Vec::new();
                    let source = Repository::open_bare(staged)?;
                    compare_objects(&source.odb()?, &reader.odb()?, batch, &mut absent)?;
                    Ok::<_, ContentError>(absent)
                })
            })
            .collect::<io::Result<Vec<_>>>()?;
        for reader in readers {
            missing.extend(reader.join().map_err(|_| invalid())??);
        }
        Ok(())
    })
}

fn compare_objects(
    source: &Odb<'_>,
    local: &Odb<'_>,
    ids: &[Oid],
    missing: &mut Vec<Oid>,
) -> Result<()> {
    for &id in ids {
        // Only a genuinely absent object can be imported. Never replace or
        // accept a damaged object left under the expected ID.
        match local.read(id) {
            Ok(existing) => {
                let object = source.read(id)?;
                if existing.kind() != object.kind() || existing.data() != object.data() {
                    return Err(invalid());
                }
            }
            Err(e) if e.code() == git2::ErrorCode::NotFound && !local.exists(id) => {
                missing.push(id)
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
