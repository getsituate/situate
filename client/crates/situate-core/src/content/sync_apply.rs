use super::{
    ContentError, ContentStore, GitHistorySelection, Result, child_dir,
    git_snapshot::{
        MAX_EXPANDED_BYTES, TreeLocation, match_working_blob, match_working_tree, read_roots,
        retention_input, validate_active_tree_size,
    },
    git_storage,
    history_records::{Envelope, Fact, Operation, invalid},
    lineage::tree_image,
    read_file_bounded, sync_dir, sync_tree, temporary_file,
};
use crate::{
    durable_storage::{SyncBatch, rename_noreplace},
    sync_git_snapshot::{ACTIVE_REF, GitHistoryRoots, ValidatedGitHistory},
};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, DirBuilder, OpenOptions};
use git2::{Oid, Repository, Tree};
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

// Outside the ref and object namespaces: this intent is local, even during capture.
const INTENT: &str = "sync-apply-v1";
const MAX_INCOMING_COMMITS: usize = 64;
const MAX_PINNED_TREE_ENTRIES: usize = 128;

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
    additions: BTreeMap<String, Addition>,
}

#[derive(Clone, Copy)]
enum Addition {
    File(Oid),
    Directory(Oid),
}

/// Only accepts a linear suffix that adds ordinary files or complete subtrees at
/// the root. A matching final tree does not prove continuity across a deletion.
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

fn prove_additions(
    repo: &Repository,
    base: Oid,
    tip: Oid,
) -> ApplyResult<BTreeMap<String, Addition>> {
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
            validate_directories(repo, &additions)?;
            return Ok(additions);
        }
        commit = parent;
    }
    Err(ApplyError::Unsupported)
}

fn validate_directories(
    repo: &Repository,
    additions: &BTreeMap<String, Addition>,
) -> ApplyResult<()> {
    let directories = additions.values().filter_map(|addition| match addition {
        Addition::Directory(oid) => Some(*oid),
        Addition::File(_) => None,
    });
    let mut remaining = MAX_PINNED_TREE_ENTRIES;
    for oid in directories {
        let image = tree_image(repo, oid)?;
        // Every entry, including each directory root, stays pinned until apply finishes.
        remaining = remaining
            .checked_sub(image.len() + 1)
            .ok_or(ApplyError::Unsupported)?;
        if image.values().flatten().any(|&(_, mode)| mode != 0o100644) {
            return Err(ApplyError::Unsupported);
        }
    }
    Ok(())
}

fn root_additions(before: &Tree<'_>, after: &Tree<'_>) -> ApplyResult<BTreeMap<String, Addition>> {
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
            let addition = match entry.filemode_raw() {
                0o100644 => Addition::File(entry.id()),
                0o040000 => Addition::Directory(entry.id()),
                _ => return Err(ApplyError::Unsupported),
            };
            additions.insert(entry.name()?.to_owned(), addition);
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
        if !store.git_selection_is_current(self.local)? || self.has_target_draft(store)? {
            return Err(ApplyError::Stale);
        }
        Ok(())
    }

    fn has_target_draft(&self, store: &ContentStore) -> Result<bool> {
        Ok(store.drafts()?.iter().any(|draft| {
            let root = draft.path.split('/').next().unwrap_or_default();
            self.additions
                .keys()
                .any(|name| name.eq_ignore_ascii_case(root))
        }))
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
        let mut directories = Vec::new();
        for (name, addition) in &self.additions {
            let (stage, identity) = match *addition {
                Addition::File(oid) => {
                    let blob = store.repo.find_blob(oid)?;
                    let stage = temporary_file(&store.history_dir, blob.content())?;
                    let identity = file_identity(&store.history_dir, &stage)?;
                    (stage, PinnedEntry::File(identity))
                }
                Addition::Directory(oid) => stage_directory(&store.history_dir, &store.repo, oid)?,
            };
            #[cfg(test)]
            tests::before_addition(store, &stage);
            check_addition(
                &store.history_dir,
                &stage,
                &identity,
                *addition,
                &store.repo,
            )?;
            if let Addition::Directory(_) = addition {
                require_unoccupied_root(&store.root, name)?;
                if self.has_target_draft(store)? {
                    return Err(invalid());
                }
            }
            store.check_capture_binding(&self.local.workspace)?;
            require_identity(&store.history_dir, &stage, &identity)?;
            #[cfg(test)]
            tests::before_rename(&store.root, name);
            rename_noreplace(&store.history_dir, &stage, &store.root, name)?;
            #[cfg(test)]
            tests::after_addition(store, name);
            require_identity(&store.root, name, &identity)?;
            if let Addition::Directory(oid) = addition {
                directories.push((name, identity, *oid));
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
        for (name, identity, oid) in &directories {
            check_addition(
                &store.root,
                name,
                identity,
                Addition::Directory(*oid),
                &store.repo,
            )?;
        }
        if self.has_target_draft(store)?
            || &read_roots(&store.repo, &store.history_dir)? != self.local.roots()
        {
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
        for (name, identity, oid) in &directories {
            check_addition(
                &store.root,
                name,
                identity,
                Addition::Directory(*oid),
                &store.repo,
            )?;
        }
        store.check_capture_binding(&self.local.workspace)?;
        if self.has_target_draft(store)?
            || read_roots(&store.repo, &store.history_dir)? != self.incoming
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

fn require_unoccupied_root(root: &Dir, name: &str) -> Result<()> {
    for entry in root.entries()? {
        if entry?
            .file_name()
            .to_str()
            .is_some_and(|entry| name.eq_ignore_ascii_case(entry))
        {
            return Err(invalid());
        }
    }
    Ok(())
}

enum PinnedEntry {
    File(same_file::Handle),
    Directory(same_file::Handle, BTreeMap<String, PinnedEntry>),
}

fn stage_directory(parent: &Dir, repo: &Repository, oid: Oid) -> Result<(String, PinnedEntry)> {
    let stage = format!(".situate-write-{}", uuid::Uuid::new_v4());
    let mut builder = DirBuilder::new();
    situate_host::fs::private_dir_builder(&mut builder);
    parent.create_dir_with(&stage, &builder)?;
    let dir = child_dir(parent, &stage)?;
    let mut batch = SyncBatch::default();
    let identity = write_new_tree(&dir, repo, &repo.find_tree(oid)?, &builder, &mut batch)?;
    batch.finish()?;
    Ok((stage, identity))
}

fn write_new_tree(
    dir: &Dir,
    repo: &Repository,
    tree: &Tree<'_>,
    builder: &DirBuilder,
    batch: &mut SyncBatch,
) -> Result<PinnedEntry> {
    let identity = directory_identity(dir)?;
    let mut children = BTreeMap::new();
    for entry in tree.iter() {
        let name = entry.name()?;
        let child = match entry.filemode_raw() {
            0o040000 => {
                dir.create_dir_with(name, builder)?;
                write_new_tree(
                    &child_dir(dir, name)?,
                    repo,
                    &repo.find_tree(entry.id())?,
                    builder,
                    batch,
                )?
            }
            0o100644 => {
                let mut options = OpenOptions::new();
                options
                    .write(true)
                    .create_new(true)
                    .follow(FollowSymlinks::No);
                situate_host::fs::private_file_options(&mut options);
                let mut file = dir.open_with(name, &options)?.into_std();
                file.write_all(repo.find_blob(entry.id())?.content())?;
                batch.sync_file(file.try_clone()?)?;
                PinnedEntry::File(same_file::Handle::from_file(file)?)
            }
            _ => return Err(invalid()),
        };
        children.insert(name.to_owned(), child);
    }
    batch.sync_directory(dir)?;
    Ok(PinnedEntry::Directory(identity, children))
}

fn check_addition(
    parent: &Dir,
    name: &str,
    pinned: &PinnedEntry,
    addition: Addition,
    repo: &Repository,
) -> Result<()> {
    match (pinned, addition) {
        (PinnedEntry::File(_), Addition::File(oid)) => {
            match_working_blob(parent, name, oid, 0o100644)?
        }
        (PinnedEntry::Directory(identity, children), Addition::Directory(oid)) => {
            let dir = child_dir(parent, name)?;
            if &directory_identity(&dir)? != identity {
                return Err(invalid());
            }
            match_new_tree(&dir, repo, &repo.find_tree(oid)?, children)?;
        }
        _ => return Err(invalid()),
    }
    require_identity(parent, name, pinned)
}

fn require_identity(parent: &Dir, name: &str, pinned: &PinnedEntry) -> Result<()> {
    let (actual, expected) = match pinned {
        PinnedEntry::File(identity) => (file_identity(parent, name)?, identity),
        PinnedEntry::Directory(identity, _) => {
            (directory_identity(&child_dir(parent, name)?)?, identity)
        }
    };
    if &actual != expected {
        return Err(invalid());
    }
    Ok(())
}

fn match_new_tree(
    dir: &Dir,
    repo: &Repository,
    tree: &Tree<'_>,
    pinned: &BTreeMap<String, PinnedEntry>,
) -> Result<()> {
    // Unlike a workspace scan, a private checkout must have no extra entries,
    // including files the ordinary working tree ignores.
    let mut count = 0;
    for entry in dir.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(invalid)?;
        let expected = tree.get_name(name).ok_or_else(invalid)?;
        if expected.name_bytes() != name.as_bytes() {
            return Err(invalid());
        }
        count += 1;
        if count > tree.len() {
            return Err(invalid());
        }
        let addition = match expected.filemode_raw() {
            0o040000 => Addition::Directory(expected.id()),
            0o100644 => Addition::File(expected.id()),
            _ => return Err(invalid()),
        };
        check_addition(
            dir,
            name,
            pinned.get(name).ok_or_else(invalid)?,
            addition,
            repo,
        )?;
    }
    if count != tree.len() {
        return Err(invalid());
    }
    Ok(())
}

fn directory_identity(dir: &Dir) -> Result<same_file::Handle> {
    Ok(same_file::Handle::from_file(
        dir.try_clone()?.into_std_file(),
    )?)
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
