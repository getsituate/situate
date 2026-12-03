use super::{
    ContentError, ContentStore, GitHistorySelection, Result, child_dir,
    git_snapshot::{
        MAX_EXPANDED_BYTES, TreeLocation, match_working_blob, match_working_tree, read_roots,
        retention_input, validate_active_tree_size,
    },
    git_storage,
    history_records::{Envelope, Fact, Operation, invalid},
    read_file_bounded, sync_dir, sync_tree, temporary_file,
};
use crate::sync_git_snapshot::{ACTIVE_REF, GitHistoryRoots, ValidatedGitHistory};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use git2::{Oid, Repository, Tree};
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

// Outside the ref and object namespaces: this intent is local, even during capture.
const INTENT: &str = "sync-apply-v1";
const MAX_INCOMING_COMMITS: usize = 64;

type ApplyResult<T> = std::result::Result<T, ApplyError>;

#[derive(Debug)]
pub enum ApplyError {
    Unsupported,
    Stale,
    Interrupted,
    Content(ContentError),
}

impl<E: Into<ContentError>> From<E> for ApplyError {
    fn from(error: E) -> Self {
        Self::Content(error.into())
    }
}

pub(super) fn require_no_interrupted_apply(history: &Dir) -> Result<()> {
    if is_interrupted(history)? {
        return Err(ContentError::History(
            "native.content.history.syncApplyInterrupted".into(),
        ));
    }
    Ok(())
}

fn is_interrupted(history: &Dir) -> io::Result<bool> {
    match history.symlink_metadata(INTENT) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// A fast-forward from one exact content selection to one validated private stage.
/// The workspace coordinator must authorize both and verify that the other owners'
/// records need no writes before calling `apply` under the content owner's lock.
pub struct FastForward<'stage> {
    local: &'stage GitHistorySelection,
    incoming: GitHistoryRoots,
    repo: Repository,
    objects: Vec<Oid>,
    additions: BTreeMap<String, Oid>,
}

/// Only accepts an append-only linear suffix that adds ordinary root files. It
/// does not turn a matching final tree into proof of identity across a deletion.
pub fn prepare_fast_forward<'stage>(
    local: &'stage GitHistorySelection,
    incoming: &'stage ValidatedGitHistory,
) -> ApplyResult<FastForward<'stage>> {
    prepare(
        local,
        Repository::open_bare(incoming.path())?,
        incoming.roots(),
    )
}

fn prepare<'stage>(
    local: &'stage GitHistorySelection,
    repo: Repository,
    incoming: &GitHistoryRoots,
) -> ApplyResult<FastForward<'stage>> {
    let (roots, objects) = retention_input(&repo, incoming.active)?;
    if &roots != incoming {
        return Err(ApplyError::Stale);
    }
    if roots.retained != local.roots().retained || roots.active == local.roots().active {
        return Err(ApplyError::Unsupported);
    }
    let additions = prove_additions(&repo, local.roots().active, roots.active)?;
    Ok(FastForward {
        local,
        incoming: roots,
        repo,
        objects: objects.into_keys().collect(),
        additions,
    })
}

fn prove_additions(repo: &Repository, base: Oid, tip: Oid) -> ApplyResult<BTreeMap<String, Oid>> {
    let mut additions = BTreeMap::new();
    let mut commit = repo.find_commit(tip)?;
    validate_active_tree_size(repo, &commit.tree()?, &mut { MAX_EXPANDED_BYTES })?;
    for _ in 0..MAX_INCOMING_COMMITS {
        if commit.parent_count() != 1 {
            return Err(ApplyError::Unsupported);
        }
        let parent = commit.parent(0)?;
        let fact = Envelope::read(&commit)?.fact;
        match &fact {
            Fact::Change | Fact::Observation | Fact::Completed { .. } => {}
            Fact::Boundary {
                operation:
                    Operation::Create { .. } | Operation::CreateBatch { .. } | Operation::Write { .. },
                patches,
                ..
            } if patches.is_empty() && parent.tree_id() == commit.tree_id() => {}
            _ => return Err(ApplyError::Unsupported),
        }
        if commit.tree_id() != parent.tree_id() {
            additions.extend(root_additions(&parent.tree()?, &commit.tree()?)?);
        }
        if parent.id() == base {
            // A completed record cannot start after a boundary in a captured tip.
            if additions.is_empty()
                || matches!(Envelope::read(&parent)?.fact, Fact::Boundary { .. })
            {
                return Err(ApplyError::Unsupported);
            }
            return Ok(additions);
        }
        commit = parent;
    }
    Err(ApplyError::Unsupported)
}

fn root_additions(before: &Tree<'_>, after: &Tree<'_>) -> ApplyResult<BTreeMap<String, Oid>> {
    for entry in before.iter() {
        if !after
            .get_name_bytes(entry.name_bytes())
            .is_some_and(|next| {
                next.id() == entry.id() && next.filemode_raw() == entry.filemode_raw()
            })
        {
            return Err(ApplyError::Unsupported);
        }
    }
    let mut additions = BTreeMap::new();
    for entry in after.iter() {
        if before.get_name_bytes(entry.name_bytes()).is_none() {
            if entry.filemode_raw() != 0o100644 {
                return Err(ApplyError::Unsupported);
            }
            additions.insert(entry.name()?.to_owned(), entry.id());
        }
    }
    Ok(additions)
}

impl FastForward<'_> {
    pub fn apply(self, store: &mut ContentStore) -> ApplyResult<()> {
        if is_interrupted(&store.history_dir)? {
            return Err(ApplyError::Interrupted);
        }
        self.recheck(store)?;
        self.import_objects(store)?;
        self.recheck(store)?;
        let before = self.local.roots().active;
        let intent = format!("{before}\n{}\n", self.incoming.active);
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        situate_host::fs::private_file_options(&mut options);
        let file = store.history_dir.open_with(INTENT, &options)?;
        self.publish(store, file.into_std(), &intent)
            .map_err(|_| ApplyError::Interrupted)
    }

    fn recheck(&self, store: &ContentStore) -> ApplyResult<()> {
        if !store.git_selection_is_current(self.local)?
            || store.drafts()?.iter().any(|draft| {
                self.additions
                    .keys()
                    .any(|name| name.eq_ignore_ascii_case(&draft.path))
            })
        {
            return Err(ApplyError::Stale);
        }
        Ok(())
    }

    fn import_objects(&self, store: &ContentStore) -> Result<()> {
        let staged = self.repo.odb()?;
        let live = store.repo.odb()?;
        for &oid in &self.objects {
            if !live.exists(oid) {
                let object = staged.read(oid)?;
                if git_storage::write_object(&store.repo, object.kind(), object.data())? != oid {
                    return Err(invalid());
                }
            }
        }
        // Flush both histories before recording intent, including objects left by a failed import.
        sync_tree(&child_dir(&store.history_dir, "objects")?)?;
        sync_dir(&store.history_dir)?;
        Ok(())
    }

    fn publish(
        &self,
        store: &mut ContentStore,
        mut file: std::fs::File,
        intent: &str,
    ) -> Result<()> {
        file.write_all(intent.as_bytes())?;
        file.sync_all()?;
        sync_dir(&store.history_dir)?;
        let intent_id = same_file::Handle::from_file(file)?;
        for (name, oid) in &self.additions {
            let blob = store.repo.find_blob(*oid)?;
            let stage = temporary_file(&store.history_dir, blob.content())?;
            let identity = file_identity(&store.history_dir, &stage)?;
            match_working_blob(&store.history_dir, &stage, *oid, 0o100644)?;
            #[cfg(test)]
            tests::before_addition(&store.root, name);
            store.check_capture_binding(&self.local.workspace)?;
            if file_identity(&store.history_dir, &stage)? != identity {
                return Err(invalid());
            }
            crate::durable_storage::rename_noreplace(
                &store.history_dir,
                &stage,
                &store.root,
                name,
            )?;
            if file_identity(&store.root, name)? != identity {
                return Err(invalid());
            }
        }
        sync_dir(&store.root)?;
        sync_dir(&store.history_dir)?;
        store.check_capture_binding(&self.local.workspace)?;
        let tree = store.repo.find_commit(self.incoming.active)?.tree()?;
        match_working_tree(
            &store.root,
            Some(&tree),
            &store.repo,
            TreeLocation::Root(".situate"),
        )?;
        if &read_roots(&store.repo, &store.history_dir)? != self.local.roots() {
            return Err(invalid());
        }
        store.repo.reference_matching(
            ACTIVE_REF,
            self.incoming.active,
            true,
            self.local.roots().active,
            "",
        )?;
        git_storage::sync_controls(&store.history_dir)?;
        #[cfg(test)]
        tests::after_ref()?;
        store.check_capture_binding(&self.local.workspace)?;
        if read_roots(&store.repo, &store.history_dir)? != self.incoming
            || read_file_bounded(&store.history_dir, INTENT, intent.len() as u64)?
                != (intent.as_bytes().to_vec(), intent_id)
        {
            return Err(invalid());
        }
        store.history_dir.remove_file(INTENT)?;
        sync_dir(&store.history_dir)?;
        Ok(())
    }
}

fn file_identity(dir: &Dir, name: &str) -> Result<same_file::Handle> {
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    situate_host::fs::nonblocking_file_options(&mut options);
    let file = dir.open_with(name, &options)?.into_std();
    if !file.metadata()?.is_file() {
        return Err(invalid());
    }
    Ok(same_file::Handle::from_file(file)?)
}

#[cfg(test)]
mod tests;
