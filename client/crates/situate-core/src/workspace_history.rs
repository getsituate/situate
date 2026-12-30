//! The main branch names the last complete portable workspace.
//! A checkpoint is not an authenticated publication or evidence that the disk is clean.

use crate::{
    ai_storage::Storage,
    content::{ContentError, Result, git_snapshot::invalid, git_storage, portable_drafts},
    conversation_history::portable::stream,
    sync_git_snapshot::{ACTIVE_REF, FILE_REF, WORKSPACE_DIRS, WORKSPACE_MESSAGE},
    sync_portable_inventory as settings, sync_portable_plugins as plugins,
};
use cap_std::{ambient_authority, fs::Dir};
use git2::{ObjectType, Oid, Repository, RepositoryInitOptions, Signature, Tree};
use std::{
    io,
    path::{Path, PathBuf},
};

const LOCAL: &str = ACTIVE_REF;
const DIR: i32 = 0o040000;

/// Returns the installed checkpoint, if any. Before reusing it for publication,
/// compare its last parent and tree against the verified selection and owner records.
pub fn local_tip(repo: &Repository) -> Result<Option<Oid>> {
    Ok(local_checkpoint(repo)?.map(|(commit, _)| commit.id()))
}

fn local_checkpoint(repo: &Repository) -> Result<Option<(git2::Commit<'_>, [Oid; 4])>> {
    let dir = Dir::open_ambient_dir(repo.path(), ambient_authority())?;
    let id = repo.refname_to_id(LOCAL)?;
    let bytes = crate::content::read_file_bounded(&dir, LOCAL, 41)?.0;
    let files = git_storage::file_head(repo)?;
    let commit = repo.find_commit(id)?;
    if files.target() == Some(id) {
        if commit.message_bytes() == WORKSPACE_MESSAGE.as_bytes() {
            return Err(invalid());
        }
        return Ok(None);
    }
    if bytes != format!("{id}\n").as_bytes() {
        return Err(invalid());
    }
    let (_, owners) = verify_checkpoint(repo, &commit)?;
    Ok(Some((commit, owners)))
}

// Creating a commit directly can freshen a tree in a read-only alternate.
// The caller writes these bytes into its own object database.
pub(crate) fn checkpoint_bytes(
    repo: &Repository,
    root: &Tree<'_>,
    parents: &[&git2::Commit<'_>],
) -> Result<git2::Buf> {
    let author = Signature::now("Situate", "workspace@situate.invalid")?;
    Ok(repo.commit_create_buffer(&author, &author, WORKSPACE_MESSAGE, root, parents)?)
}

pub(crate) fn verify_checkpoint(
    repo: &Repository,
    commit: &git2::Commit<'_>,
) -> Result<(Oid, [Oid; 4])> {
    if commit.message_bytes() != WORKSPACE_MESSAGE.as_bytes() || commit.parent_count() == 0 {
        return Err(invalid());
    }
    let parent = commit.parent(commit.parent_count() - 1)?;
    let files = parent.tree()?;
    let root = commit.tree()?;
    let marker = |tree: &Tree<'_>| {
        tree.get_name(".situate")
            .map(|entry| {
                if entry.filemode_raw() != DIR {
                    return Err(invalid());
                }
                Ok(repo.find_tree(entry.id())?)
            })
            .transpose()
    };
    let metadata = marker(&root)?.ok_or_else(invalid)?;
    let original = marker(&files)?;
    if root.len() != files.len() + usize::from(original.is_none())
        || metadata.len() != WORKSPACE_DIRS.len() + original.as_ref().map_or(0, Tree::len)
        || !same_entries(&files, &root, Some(".situate"))
        || original.as_ref().is_some_and(|tree| {
            tree.iter()
                .any(|entry| entry.name_bytes() != b"working-method.md")
                || !same_entries(tree, &metadata, None)
        })
    {
        return Err(invalid());
    }
    let mut owners = [Oid::ZERO_SHA1; 4];
    for (name, id) in WORKSPACE_DIRS.into_iter().zip(&mut owners) {
        let entry = metadata
            .get_name(name)
            .filter(|entry| entry.filemode_raw() == DIR)
            .ok_or_else(invalid)?;
        *id = repo.find_tree(entry.id())?.id();
    }
    Ok((parent.id(), owners))
}

/// Pin the file tip before replacing the initial file-only main. A failure
/// before the compare-and-swap must leave the original main usable.
pub(crate) fn advance(
    repo: &Repository,
    history: &Dir,
    files: Oid,
    previous: Option<Oid>,
    next: Oid,
) -> Result<()> {
    if git_storage::file_head(repo)?.target() != Some(files) {
        return Err(ContentError::Busy);
    }
    if previous.is_none() && git_storage::file_head(repo)?.name()? == LOCAL {
        repo.reference(FILE_REF, files, false, WORKSPACE_MESSAGE)?;
        git_storage::sync_controls(history)?;
    }
    repo.reference_matching(
        LOCAL,
        next,
        true,
        previous.unwrap_or(files),
        WORKSPACE_MESSAGE,
    )?;
    git_storage::sync_controls(history)
}

fn same_entries(before: &Tree<'_>, after: &Tree<'_>, skip: Option<&str>) -> bool {
    before.iter().all(|entry| {
        skip.is_some_and(|name| name.as_bytes() == entry.name_bytes())
            || after
                .get_name_bytes(entry.name_bytes())
                .is_some_and(|e| e.filemode_raw() == entry.filemode_raw() && e.id() == entry.id())
    })
}

pub fn workspace_tree(repo: &Repository, files: &Tree<'_>, owners: [Oid; 4]) -> Result<Oid> {
    let marker = files
        .get_name(".situate")
        .map(|entry| repo.find_tree(entry.id()))
        .transpose()?;
    let mut metadata = repo.treebuilder(marker.as_ref())?;
    for (name, id) in WORKSPACE_DIRS.into_iter().zip(owners) {
        metadata.insert(name, id, DIR)?;
    }
    let mut root = repo.treebuilder(Some(files))?;
    root.insert(
        ".situate",
        git_storage::write_tree(repo, &mut metadata)?,
        DIR,
    )?;
    git_storage::write_tree(repo, &mut root)
}

pub struct WorkspaceSnapshot {
    pub(crate) root: PathBuf,
    marker: same_file::Handle,
    owners: [Oid; 4],
    sources: Vec<Oid>,
    repo: Repository,
    _stage: tempfile::TempDir,
    #[cfg(any(target_vendor = "apple", windows))]
    chats: Option<crate::sync_portable_conversations::ChatSnapshot>,
}

impl WorkspaceSnapshot {
    /// Capture outside the editor lease. The caller must fence owner changes from
    /// before capture until recording and discard the result on a generation change.
    pub fn capture(root: &Path, scope: &str, private_staging: &Path) -> Result<Self> {
        Self::capture_inner(
            root,
            scope,
            private_staging,
            #[cfg(any(target_vendor = "apple", windows))]
            None,
        )
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub fn capture_with_chats(
        root: &Path,
        scope: &str,
        private_staging: &Path,
        trees: &crate::sync_portable_conversations::ChatTrees,
    ) -> Result<Self> {
        Self::capture_inner(root, scope, private_staging, Some((trees, false)))
    }

    /// Checkpoint known writes in an open session. This does not certify that
    /// every external edit is present in the resulting Git tree.
    #[cfg(any(target_vendor = "apple", windows))]
    pub fn capture_known(
        root: &Path,
        scope: &str,
        private_staging: &Path,
        trees: &crate::sync_portable_conversations::ChatTrees,
    ) -> Result<Self> {
        Self::capture_inner(root, scope, private_staging, Some((trees, true)))
    }

    fn capture_inner(
        root: &Path,
        scope: &str,
        private_staging: &Path,
        #[cfg(any(target_vendor = "apple", windows))] trees: Option<(
            &crate::sync_portable_conversations::ChatTrees,
            bool,
        )>,
    ) -> Result<Self> {
        let marker = same_file::Handle::from_path(root.join(".situate"))?;
        let parent = private_staging.canonicalize()?;
        for ancestor in crate::durable_storage::storage_ancestors(&parent)? {
            match ancestor.join(".situate").symlink_metadata() {
                Ok(_) => return Err(ContentError::InvalidPath),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        let mut builder = tempfile::Builder::new();
        builder.prefix(".workspace-checkpoint-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let stage = builder.tempdir_in(parent)?;
        let mut options = RepositoryInitOptions::new();
        options.bare(true).external_template(false);
        let repo = Repository::init_opts(stage.path(), &options)?;
        let storage = Storage::open(root, scope).map_err(io::Error::other)?;
        #[cfg(any(target_vendor = "apple", windows))]
        const MAX_STAGED_BYTES: u64 = 1_000_000_000;
        // A migrated journal can be a valid local checkpoint without being
        // portable. Never make the local writer depend on export eligibility.
        #[cfg(any(target_vendor = "apple", windows))]
        let chats = trees.and_then(|(cache, known)| {
            if known {
                cache.known_snapshot(&storage, MAX_STAGED_BYTES)
            } else {
                cache.git_snapshot(&storage, MAX_STAGED_BYTES)
            }
            .ok()
        });
        #[cfg(any(target_vendor = "apple", windows))]
        let projected = chats.as_ref().map(|snapshot| snapshot.tree);
        #[cfg(not(any(target_vendor = "apple", windows)))]
        let projected = None;
        let conversations = match projected {
            Some(tree) => tree,
            None => stream::git_tree::write_checkpoint(&repo, &storage)?,
        };
        let (packages, sources) = plugins::write_checkpoint(root, &repo)?;
        let owners = [
            conversations,
            portable_drafts::write_git_tree(&repo, &portable_drafts::capture(root)?)?,
            packages,
            settings::write_git_tree(&repo, &settings::checkpoint_header(root)?)?,
        ];
        Ok(Self {
            root: root.into(),
            marker,
            owners,
            sources,
            repo,
            _stage: stage,
            #[cfg(any(target_vendor = "apple", windows))]
            chats,
        })
    }

    // Existing loose objects can suppress a write even when unreadable. Check
    // the installed bytes against the independent capture before retiring backup.
    fn verify_installed_objects(&self, repo: &Repository) -> Result<()> {
        let source = self.repo.odb()?;
        let installed = repo.odb()?;
        let mut valid = true;
        source.foreach(|id| {
            valid = source.read(*id).is_ok_and(|expected| {
                installed.read(*id).is_ok_and(|actual| {
                    actual.kind() == expected.kind() && actual.data() == expected.data()
                })
            });
            valid
        })?;
        if !valid {
            return Err(invalid());
        }
        Ok(())
    }

    pub(crate) fn install(
        &self,
        repo: &Repository,
        history: &Dir,
        head: Oid,
        #[cfg(any(target_vendor = "apple", windows))] installed: &std::cell::Cell<
            Option<(Oid, Oid)>,
        >,
    ) -> Result<Oid> {
        if self.marker != same_file::Handle::from_path(self.root.join(".situate"))? {
            return Err(invalid());
        }
        // A draft write can win the race between the last generation sample and
        // acquisition of the editor lock. Do not pair it with an older draft tree.
        if portable_drafts::capture(&self.root)?
            != portable_drafts::read_git_tree(&self.repo, self.owners[1])?
        {
            return Err(ContentError::Busy);
        }
        let files = repo.find_commit(head)?;
        let checkpoint = local_checkpoint(repo)?;
        if let Some((old, owners)) = &checkpoint
            && *owners == self.owners
            && old.parent_id(old.parent_count() - 1)? == head
            && old
                .parent_ids()
                .rev()
                .skip(1)
                .take(self.sources.len())
                .eq(self.sources.iter().copied().rev())
        {
            git_storage::sync_controls(history)?;
            return Ok(old.id());
        }
        let previous = checkpoint.map(|(commit, _)| commit);
        let source = self.repo.odb()?;
        let target = repo.odb()?;
        #[cfg(any(target_vendor = "apple", windows))]
        if let Some(chats) = &self.chats {
            // Only reuse a completed checkpoint installed through this open
            // store, never a loose tree left behind by an interrupted write.
            if let Some((tip, tree)) = installed.get()
                && previous.as_ref().is_some_and(|old| old.id() == tip)
            {
                chats.install_delta(repo, tree)?;
            } else {
                chats.install(repo)?;
            }
        }
        let mut missing = Vec::new();
        source.foreach(|id| {
            if !target.exists(*id) {
                missing.push(*id);
            }
            true
        })?;
        for id in missing {
            let object = source.read(id)?;
            if git_storage::write_object(repo, object.kind(), object.data())? != id {
                return Err(invalid());
            }
        }
        let tree = workspace_tree(repo, &files.tree()?, self.owners)?;
        let resolved = self
            .sources
            .iter()
            .map(|id| repo.find_commit(*id))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut parents: Vec<_> = previous.iter().chain(&resolved).collect();
        parents.push(&files);
        let bytes = checkpoint_bytes(repo, &repo.find_tree(tree)?, &parents)?;
        let id = git_storage::write_object(repo, ObjectType::Commit, &bytes)?;
        git_storage::sync_loose_objects(history)?;
        advance(repo, history, head, previous.map(|old| old.id()), id)?;
        #[cfg(any(target_vendor = "apple", windows))]
        installed.set(self.chats.as_ref().map(|chats| (id, chats.tree)));
        Ok(id)
    }
}

/// During an upgrade, only an existing local registration may retain activation.
/// A restored or newly discovered copy has no such authority.
pub fn migrate_local(
    root: &Path,
    profile: &Path,
    layout: &Path,
    known_local: bool,
) -> situate_migrations::Result<()> {
    use crate::plugins::device_activation::DeviceActivation;
    let root = root.canonicalize()?;
    let scope = crate::workspaces::location_at(&root)
        .map_err(io::Error::other)?
        .id;
    if crate::plugins::portable::area::current(&crate::durable_storage::open_workspace_marker(
        &root,
    )?)? {
        return migrate(&root);
    }
    let _activation = if known_local {
        DeviceActivation::prepare_upgrade(&root, profile)
    } else {
        DeviceActivation::prepare(&root, profile)
    }
    .map_err(io::Error::other)?;
    crate::layout_storage::LayoutStorage::open_device(&root, &scope, layout)
        .and_then(|storage| storage.migrate())
        .map_err(io::Error::other)?;
    migrate_checked(&root, known_local).map_err(|error| io::Error::other(error.to_string()).into())
}

/// Runs only under the migration runner's exclusive lease and backup.
/// The portable header already names the new epoch; returning an error
/// restores both that header and the original repositories.
pub fn migrate(root: &Path) -> situate_migrations::Result<()> {
    migrate_checked(root, true).map_err(|error| io::Error::other(error.to_string()).into())
}

fn migrate_checked(root: &Path, known_local: bool) -> Result<()> {
    let root = root.canonicalize()?;
    crate::workspace_identity::admit(&root).ok_or_else(invalid)?;
    let scope = crate::workspaces::location_at(&root)
        .map_err(io::Error::other)?
        .id;
    let store = crate::content::ContentStore::open(&root)?;
    let private = tempfile::tempdir()?;
    let prior = store.migration_files(&root)?;
    if !crate::plugins::portable::area::current(&crate::durable_storage::open_workspace_marker(
        &root,
    )?)? {
        Storage::open(&root, &scope)
            .and_then(|storage| storage.retire_workspace_credentials())
            .map_err(io::Error::other)?;
        crate::conversation_history::device::migrate_for_installation(&root, known_local)
            .map_err(io::Error::other)?;
    }
    crate::plugins::migrate_workspace_history(&root)?;
    let snapshot = WorkspaceSnapshot::capture(&root, &scope, private.path())?;
    let id = store.record_workspace(&snapshot)?;
    let repo = Repository::open_bare(root.join(".situate/history.git"))?;
    let commit = repo.find_commit(id)?;
    if local_tip(&repo)? != Some(id)
        || commit.parent_id(commit.parent_count() - 1)? != prior.active()
    {
        return Err(invalid());
    }
    prior.recheck(&store, &root)?;
    let verify = WorkspaceSnapshot::capture(&root, &scope, private.path())?;
    verify.verify_installed_objects(&repo)?;
    if verify.owners != snapshot.owners
        || verify.sources != snapshot.sources
        || store.record_workspace(&verify)? != id
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
