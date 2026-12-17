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
        if read_roots(&self.repo, &self.history_dir)? != *files.roots() {
            return Err(ContentError::Busy);
        }
        let previous = local_tip(&self.repo)?;
        let target = history.target();
        if previous == Some(target) {
            return git_storage::sync_controls(&self.history_dir);
        }
        if !files.checked_stage()? {
            return Err(invalid());
        }
        let source = Repository::open_bare(files.path())?;
        let verified_files = &history
            .projection
            .state
            .as_ref()
            .ok_or_else(invalid)?
            .objects;
        let mut pending = vec![target];
        let mut seen = HashSet::new();
        let odb = source.odb()?;
        let local = self.repo.odb()?;
        let mut preserve = previous;
        while let Some(id) = pending.pop() {
            if Some(id) == previous {
                preserve = None;
                continue;
            }
            if !seen.insert(id) {
                continue;
            }
            if verified_files.contains_key(&id) {
                if !local.exists(id) {
                    return Err(invalid());
                }
                continue;
            }
            let object = odb.read(id)?;
            match object.kind() {
                ObjectType::Commit => {
                    let commit = source.find_commit(id)?;
                    pending.push(commit.tree_id());
                    pending.extend(commit.parent_ids());
                }
                ObjectType::Tree => pending.extend(source.find_tree(id)?.iter().map(|e| e.id())),
                ObjectType::Blob => (),
                _ => return Err(invalid()),
            }
            // An interrupted import may have left a file at this object ID.
            // Existence alone does not establish that it is the verified object.
            if local.exists(id) {
                let existing = local.read(id)?;
                if existing.kind() != object.kind() || existing.data() != object.data() {
                    return Err(invalid());
                }
            } else if git_storage::write_object(&self.repo, object.kind(), object.data())? != id {
                return Err(invalid());
            }
        }
        let next = if let Some(old) = preserve {
            let previous = self.repo.find_commit(old)?;
            if previous.parent_id(0)? == target {
                return git_storage::sync_controls(&self.history_dir);
            }
            // Keep an unpublished local checkpoint reachable without changing
            // the signed commit or treating it as the next publication.
            let remote = self.repo.find_commit(target)?;
            let mut parents = vec![self.repo.find_commit(target)?, previous];
            for id in remote.parent_ids() {
                let parent = self.repo.find_commit(id)?;
                if parent.message_bytes() != WORKSPACE_MESSAGE.as_bytes() {
                    parents.push(parent);
                }
            }
            let signature = git2::Signature::now("Situate", "workspace@situate.invalid")?;
            let bytes = self.repo.commit_create_buffer(
                &signature,
                &signature,
                WORKSPACE_MESSAGE,
                &remote.tree()?,
                &parents.iter().collect::<Vec<_>>(),
            )?;
            git_storage::write_object(&self.repo, ObjectType::Commit, &bytes)?
        } else {
            target
        };
        git_storage::sync_loose_objects(&self.history_dir)?;
        if read_roots(&self.repo, &self.history_dir)? != *files.roots() {
            return Err(ContentError::Busy);
        }
        crate::workspace_history::advance(
            &self.repo,
            &self.history_dir,
            files.roots().active,
            previous,
            next,
        )
    }
}
