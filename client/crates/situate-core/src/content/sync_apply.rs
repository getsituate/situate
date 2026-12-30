use super::{
    ContentError, ContentStore, GitHistorySelection, Result, child_dir,
    git_snapshot::{
        TreeLocation, match_working_blob, match_working_tree, read_roots, retention_input,
        validate_active_tree_size, validate_checkout_paths,
    },
    git_storage,
    history_records::{Envelope, Fact, Operation, below, invalid},
    lineage::{completed_with_budget, tree_image},
    paths::{sync_name_key, technical},
    read_file_bounded, sync_dir, temporary_file_with_permissions,
};
#[cfg(test)]
use crate::sync_git_snapshot::ACTIVE_REF;
use crate::{
    durable_storage::{SyncBatch, rename_noreplace},
    sync_git_snapshot::{GitHistoryRoots, ValidatedGitHistory},
};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, DirBuilder, OpenOptions};
use git2::{Oid, Repository, Tree};
use situate_host::fs::PatchIdentity;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    rc::Rc,
};

// Outside the ref and object namespaces: this intent is local, even during capture.
const INTENT: &str = "sync-apply-v1";
const INCOMING_WINDOW: usize = 64;
const MAX_PINNED_TREE_ENTRIES: usize = 128;
const MAX_DESTINATION_PARENTS: usize = 32;

type ApplyResult<T> = std::result::Result<T, ApplyError>;

mod adoption;
mod retained;
use adoption::MoveToCopy;
#[cfg(any(target_vendor = "apple", windows))]
pub use adoption::prepare_workspace_merge;
pub use adoption::{prepare_resolved_addition, stage_file_resolution};
pub(super) use retained::verify_unchanged as verify_retained_files;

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

/// The coordinator must authorize both selections and verify the other owners
/// need no writes before calling `apply` under the content owner's lock.
pub struct FileIntegration<'stage> {
    local: &'stage GitHistorySelection,
    incoming: GitHistoryRoots,
    repo: Repository,
    _scratch: Option<tempfile::TempDir>,
    objects: Vec<Oid>,
    additions: BTreeMap<String, Addition>,
    moves: Vec<MoveToCopy>,
    retirements: BTreeMap<String, Oid>,
    saved_edits: Vec<String>,
}

#[derive(Clone, Copy)]
enum Addition {
    File(Oid),
    Directory(Oid),
}

/// Accepts a verified merge followed by additions and proven writes. A matching final
/// tree does not prove continuity across a deletion or an unrecorded edit.
pub fn prepare_fast_forward<'stage>(
    local: &'stage GitHistorySelection,
    incoming: &'stage ValidatedGitHistory,
) -> ApplyResult<FileIntegration<'stage>> {
    prepare(
        local,
        Repository::open_bare(incoming.path())?,
        incoming.roots(),
        Some(incoming),
    )
}

/// Reuse the verified file history only when the installed tip is on
/// its active chain. The normal preimage and worktree checks still apply.
#[cfg(any(target_vendor = "apple", windows))]
pub fn prepare_workspace_fast_forward<'stage>(
    local: &'stage GitHistorySelection,
    history: &'stage crate::sync_git_snapshot::workspace::WorkspaceHistory,
) -> ApplyResult<FileIntegration<'stage>> {
    let incoming = history.files();
    let Some(suffix) = history.file_suffix(local.roots())? else {
        return prepare_fast_forward(local, incoming);
    };
    let repo = Repository::open_bare(incoming.path())?;
    let dir = Dir::open_ambient_dir(repo.path(), cap_std::ambient_authority())?;
    let roots = read_roots(&repo, &dir)?;
    if &roots != incoming.roots() {
        return Err(ApplyError::Stale);
    }
    plan_extension(local, repo, roots, suffix.to_vec(), Some(incoming))
}

fn prepare<'stage>(
    local: &'stage GitHistorySelection,
    repo: Repository,
    incoming: &GitHistoryRoots,
    history: Option<&ValidatedGitHistory>,
) -> ApplyResult<FileIntegration<'stage>> {
    let (roots, objects) = retention_input(&repo, incoming.active)?;
    if &roots != incoming {
        return Err(ApplyError::Stale);
    }
    plan_extension(local, repo, roots, objects.into_keys().collect(), history)
}

fn plan_extension<'stage>(
    local: &'stage GitHistorySelection,
    repo: Repository,
    roots: GitHistoryRoots,
    objects: Vec<Oid>,
    history: Option<&ValidatedGitHistory>,
) -> ApplyResult<FileIntegration<'stage>> {
    require_retained(local, &roots)?;
    let changes = prove_changes(&repo, local.roots().active, roots.active, true, history)?;
    Ok(FileIntegration {
        local,
        incoming: roots,
        repo,
        _scratch: None,
        objects,
        additions: changes.additions,
        moves: changes.moves,
        retirements: changes.previous,
        saved_edits: changes.saved_edits,
    })
}

fn require_retained(local: &GitHistorySelection, incoming: &GitHistoryRoots) -> ApplyResult<()> {
    if incoming.active == local.roots().active
        || !local
            .roots()
            .retained
            .iter()
            .all(|root| incoming.retained.binary_search(root).is_ok())
    {
        return Err(ApplyError::Unsupported);
    }
    Ok(())
}

#[derive(Default)]
struct Changes {
    saved_edits: Vec<String>,
    additions: BTreeMap<String, Addition>,
    previous: BTreeMap<String, Oid>,
    moves: Vec<MoveToCopy>,
}

struct Retirement<'a> {
    path: &'a str,
    blob: Oid,
    id: uuid::Uuid,
}

struct RetainedFile {
    dir: Dir,
    identity: PinnedEntry,
    blob: Oid,
}

impl RetainedFile {
    fn recheck(&self, repo: &Repository) -> Result<()> {
        check_addition(
            &self.dir,
            retained::PREVIOUS,
            &self.identity,
            Addition::File(self.blob),
            repo,
        )
    }
}

fn prove_changes(
    repo: &Repository,
    base: Oid,
    tip: Oid,
    writes: bool,
    history: Option<&ValidatedGitHistory>,
) -> ApplyResult<Changes> {
    let mut changes = Changes::default();
    let mut window = super::sync_conflicts::Window::<INCOMING_WINDOW>::default();
    let mut entries = super::sync_conflicts::Window::<100_000>::default();
    let mut commit = repo.find_commit(tip)?;
    validate_active_tree_size(repo, &commit.tree()?)?;
    loop {
        window.step();
        let mut budget = 100_000;
        // Any edits after this merge have already passed the ordinary
        // suffix checks. Install against the exact first-parent preimage.
        if let Some(history) = history
            && (commit.parent_count() == 2
                || matches!(Envelope::read(&commit)?.fact, Fact::Completed { .. }))
        {
            let (projection, moves) = adoption::peel_moves(repo, commit.id())?;
            if let Some(proof) = history.resolved_addition(projection)
                && (if writes {
                    proof.local_predecessor
                } else {
                    proof.incoming_source
                }) == base
            {
                return adoption::merge_delta(repo, proof, tip, !writes, &moves);
            }
            if !moves.is_empty() {
                return Err(ApplyError::Unsupported);
            }
        }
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
        let before = parent.tree()?;
        let after = commit.tree()?;
        if before.id() != after.id() {
            let write = if writes && matches!(fact, Fact::Completed { .. } | Fact::Change) {
                completed_with_budget(repo, &commit, &mut budget)?
            } else {
                None
            };
            if let Some(Operation::Write { path }) = write
                && let Ok(entry) = before.get_path(std::path::Path::new(&path))
            {
                let next = after.get_path(std::path::Path::new(&path))?;
                if path.split('/').any(technical)
                    || entry.filemode_raw() != 0o100644
                    || next.filemode_raw() != 0o100644
                {
                    return Err(ApplyError::Unsupported);
                }
                if let Some(previous) = changes.previous.get_mut(&path) {
                    if *previous != next.id() {
                        return Err(ApplyError::Unsupported);
                    }
                    *previous = entry.id();
                } else {
                    if changes
                        .additions
                        .keys()
                        .any(|other| below(other, &path) || below(&path, other))
                    {
                        return Err(ApplyError::Unsupported);
                    }
                    changes
                        .additions
                        .insert(path.clone(), Addition::File(next.id()));
                    if changes.additions.len() > MAX_PINNED_TREE_ENTRIES {
                        return Err(ApplyError::Unsupported);
                    }
                    changes.previous.insert(path, entry.id());
                }
            } else {
                collect_additions(repo, &before, &after, "", &mut changes, &mut entries)?;
            }
        }
        if parent.id() == base {
            // A completed record cannot start after a boundary in a captured tip.
            if changes.additions.is_empty()
                || matches!(Envelope::read(&parent)?.fact, Fact::Boundary { .. })
            {
                return Err(ApplyError::Unsupported);
            }
            changes.previous.retain(|path, before| {
                if matches!(changes.additions.get(path), Some(Addition::File(after)) if after == before) {
                    changes.additions.remove(path);
                    false
                } else {
                    true
                }
            });
            validate_additions(repo, &changes.additions, &[], &changes.previous)?;
            return Ok(changes);
        }
        commit = parent;
    }
}

fn validate_additions(
    repo: &Repository,
    additions: &BTreeMap<String, Addition>,
    moves: &[MoveToCopy],
    previous: &BTreeMap<String, Oid>,
) -> ApplyResult<()> {
    if previous
        .keys()
        .any(|path| path.len() > retained::MAX_PATH_BYTES)
    {
        return Err(ApplyError::Unsupported);
    }
    let parents = additions
        .keys()
        .chain(previous.keys())
        .map(String::as_str)
        .chain(
            moves
                .iter()
                .flat_map(|movement| [movement.source.as_str(), movement.copy.as_str()]),
        )
        .map(|path| path.rsplit_once('/').map_or("", |(parent, _)| parent))
        .collect::<BTreeSet<_>>();
    if parents.len() > MAX_DESTINATION_PARENTS {
        return Err(ApplyError::Unsupported);
    }
    let directories = additions.values().filter_map(|addition| match addition {
        Addition::Directory(oid) => Some(*oid),
        Addition::File(_) => None,
    });
    let mut remaining = MAX_PINNED_TREE_ENTRIES
        .checked_sub(additions.len() + moves.len() + previous.len())
        .ok_or(ApplyError::Unsupported)?;
    for oid in directories {
        let image = tree_image(repo, oid)?;
        // Keep every installed identity pinned until the active ref is durable.
        remaining = remaining
            .checked_sub(image.len())
            .ok_or(ApplyError::Unsupported)?;
        if image.values().flatten().any(|&(_, mode)| mode != 0o100644) {
            return Err(ApplyError::Unsupported);
        }
    }
    Ok(())
}

fn collect_additions(
    repo: &Repository,
    before: &Tree<'_>,
    after: &Tree<'_>,
    prefix: &str,
    changes: &mut Changes,
    entries: &mut super::sync_conflicts::Window<100_000>,
) -> ApplyResult<()> {
    for entry in before.iter() {
        entries.step();
        let next = after
            .get_name_bytes(entry.name_bytes())
            .ok_or(ApplyError::Unsupported)?;
        if entry.filemode_raw() != next.filemode_raw() {
            return Err(ApplyError::Unsupported);
        }
        if entry.id() == next.id() {
            continue;
        }
        let name = entry.name()?;
        if entry.filemode_raw() != 0o040000 || technical(name) {
            return Err(ApplyError::Unsupported);
        }
        collect_additions(
            repo,
            &repo.find_tree(entry.id())?,
            &repo.find_tree(next.id())?,
            &format!("{prefix}{name}/"),
            changes,
            entries,
        )?;
    }
    for entry in after.iter() {
        entries.step();
        if before.get_name_bytes(entry.name_bytes()).is_none() {
            let name = entry.name()?;
            if technical(name) {
                return Err(ApplyError::Unsupported);
            }
            let addition = match entry.filemode_raw() {
                0o100644 => Addition::File(entry.id()),
                0o040000 => Addition::Directory(entry.id()),
                _ => return Err(ApplyError::Unsupported),
            };
            let path = format!("{prefix}{name}");
            if let Some(previous) = changes.previous.remove(&path) {
                if !matches!(addition, Addition::File(blob) if blob == previous) {
                    return Err(ApplyError::Unsupported);
                }
                // Keep the latest blob; the receiving workspace has no preimage to retain.
                continue;
            }
            // Earlier commits can have added the directory that holds a later addition.
            if changes
                .additions
                .keys()
                .any(|other| below(other, &path) || below(&path, other))
            {
                return Err(ApplyError::Unsupported);
            }
            changes.additions.insert(path, addition);
            if changes.additions.len() > MAX_PINNED_TREE_ENTRIES {
                return Err(ApplyError::Unsupported);
            }
        }
    }
    Ok(())
}

impl FileIntegration<'_> {
    pub fn saved_edits(&self) -> &[String] {
        &self.saved_edits
    }

    pub fn roots(&self) -> &GitHistoryRoots {
        &self.incoming
    }

    pub fn apply(self, store: &mut ContentStore) -> ApplyResult<()> {
        if is_interrupted(&store.history_dir)? {
            return Err(ApplyError::Interrupted);
        }
        let mut parents = BTreeMap::new();
        self.recheck(store, &mut parents)?;
        if cfg!(windows) {
            validate_checkout_paths(
                &self.repo,
                &self.repo.find_commit(self.incoming.active)?.tree()?,
            )?;
        }
        self.import_objects(store)?;
        #[cfg(any(target_vendor = "apple", windows))]
        {
            let database = self.repo.odb()?;
            let mut bytes = 0;
            for addition in self.additions.values() {
                bytes += match *addition {
                    Addition::File(id) => database.read_header(id)?.0 as u64,
                    Addition::Directory(id) => {
                        validate_active_tree_size(&self.repo, &self.repo.find_tree(id)?)?
                    }
                };
            }
            #[cfg(test)]
            let bytes = tests::STAGING_BYTES.take().unwrap_or(bytes);
            super::git_snapshot::require_staging_space(&store.history_dir, bytes)?;
        }
        self.recheck(store, &mut parents)?;
        let before = self.local.roots().active;
        let mut intent = format!("{before}\n{}\n", self.incoming.active);
        for movement in &self.moves {
            intent.push_str(&format!("{}\n{}\n", movement.source, movement.copy));
        }
        let retirements: Vec<_> = self
            .retirements
            .iter()
            .map(|(path, blob)| {
                let id = uuid::Uuid::new_v4();
                intent.push_str(&format!("retain {id} {blob}\n{path}\n"));
                Retirement {
                    path,
                    blob: *blob,
                    id,
                }
            })
            .collect();
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        situate_host::fs::private_file_options(&mut options);
        let file = store.history_dir.open_with(INTENT, &options)?;
        self.publish(store, file.into_std(), &intent, &retirements, parents)
            .map_err(|_| ApplyError::Interrupted)
    }

    fn recheck<'a>(
        &'a self,
        store: &ContentStore,
        parents: &mut BTreeMap<&'a str, Rc<HeldParent>>,
    ) -> ApplyResult<()> {
        if !store.git_selection_is_current(self.local)? || self.has_target_draft(store)? {
            return Err(ApplyError::Stale);
        }
        if self.local.recorded_only() {
            self.check_preimages(store, parents)
                .map_err(|error| match error {
                    ContentError::Io(ref io) if io.kind() != io::ErrorKind::NotFound => {
                        ApplyError::Content(error)
                    }
                    _ => ApplyError::Stale,
                })?;
        }
        Ok(())
    }

    fn sources(&self) -> impl Iterator<Item = (&str, Oid)> {
        self.retirements
            .iter()
            .map(|(path, blob)| (path.as_str(), *blob))
            .chain(self.moves.iter().map(|m| (m.source.as_str(), m.blob)))
    }

    fn check_preimages<'a>(
        &'a self,
        store: &ContentStore,
        parents: &mut BTreeMap<&'a str, Rc<HeldParent>>,
    ) -> Result<()> {
        for (path, blob) in self.sources() {
            let source = Destination::bind(&store.root, path, parents)?;
            let pin = PinnedEntry::File(file_identity(&source.parent.dir, source.name)?);
            source.check_installed(store, &pin, Addition::File(blob))?;
        }
        for path in self
            .additions
            .keys()
            .filter(|path| !self.sources().any(|(source, _)| source == path.as_str()))
            .chain(self.moves.iter().map(|m| &m.copy))
        {
            let target = Destination::bind(&store.root, path, parents)?;
            target.recheck(&store.root)?;
            require_unoccupied(&target.parent.dir, target.name)?;
        }
        Ok(())
    }

    fn check_removals<'a>(
        &'a self,
        store: &ContentStore,
        parents: &mut BTreeMap<&'a str, Rc<HeldParent>>,
    ) -> Result<()> {
        for (path, _) in self.sources() {
            if !self.additions.contains_key(path) {
                let source = Destination::bind(&store.root, path, parents)?;
                source.recheck(&store.root)?;
                require_unoccupied(&source.parent.dir, source.name)?;
            }
        }
        Ok(())
    }

    fn has_target_draft(&self, store: &ContentStore) -> Result<bool> {
        Ok(store.drafts()?.iter().any(|draft| {
            let path = sync_name_key(&draft.path);
            self.additions
                .keys()
                .chain(self.retirements.keys())
                .map(String::as_str)
                .chain(
                    self.moves
                        .iter()
                        .flat_map(|movement| [movement.source.as_str(), movement.copy.as_str()]),
                )
                .any(|target| {
                    let target = sync_name_key(target);
                    below(&path, &target) || below(&target, &path)
                })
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
        // Include fan-out directories left by an interrupted import before recording intent.
        git_storage::sync_objects(&store.history_dir)
    }

    fn publish<'a>(
        &'a self,
        store: &mut ContentStore,
        mut file: std::fs::File,
        intent: &str,
        retirements: &[Retirement<'a>],
        mut parents: BTreeMap<&'a str, Rc<HeldParent>>,
    ) -> Result<()> {
        file.write_all(intent.as_bytes())?;
        file.sync_all()?;
        sync_dir(&store.history_dir)?;
        let intent_id = same_file::Handle::from_file(file)?;
        let mut installed = Vec::new();
        let mut staged = Vec::new();
        for (path, addition) in &self.additions {
            let destination = Destination::bind(&store.root, path, &mut parents)?;
            let (stage, identity) = match *addition {
                Addition::File(oid) => {
                    let permissions = if self.retirements.contains_key(path) {
                        Some(
                            destination
                                .parent
                                .dir
                                .symlink_metadata(destination.name)?
                                .permissions(),
                        )
                    } else {
                        None
                    };
                    let blob = store.repo.find_blob(oid)?;
                    let stage = temporary_file_with_permissions(
                        &store.history_dir,
                        blob.content(),
                        permissions,
                    )?;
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
            staged.push((path, *addition, destination, stage, identity));
        }
        for movement in &self.moves {
            let (destination, pin) = self.move_source(store, movement, &mut parents)?;
            installed.push((destination, pin, Addition::File(movement.blob)));
        }
        let mut preserved = Vec::new();
        for retirement in retirements {
            let source = Destination::bind(&store.root, retirement.path, &mut parents)?;
            preserved.push(self.retain_previous(store, &source, retirement)?);
        }
        for (_path, addition, destination, stage, identity) in staged {
            require_unoccupied(&destination.parent.dir, destination.name)?;
            if self.has_target_draft(store)? {
                return Err(invalid());
            }
            store.check_capture_binding(&self.local.workspace)?;
            check_addition(&store.history_dir, &stage, &identity, addition, &store.repo)?;
            #[cfg(test)]
            tests::before_rename(&store.root, _path);
            destination.recheck(&store.root)?;
            rename_noreplace(
                &store.history_dir,
                &stage,
                &destination.parent.dir,
                destination.name,
            )?;
            sync_dir(&destination.parent.dir)?;
            #[cfg(test)]
            tests::after_addition(store, _path);
            require_identity(&destination.parent.dir, destination.name, &identity)?;
            installed.push((destination, identity, addition));
        }
        sync_dir(&store.root)?;
        sync_dir(&store.history_dir)?;
        store.check_capture_binding(&self.local.workspace)?;
        let tree = store.repo.find_commit(self.incoming.active)?.tree()?;
        if self.local.recorded_only() {
            if tree.id() != self.repo.find_commit(self.incoming.active)?.tree_id() {
                return Err(invalid());
            }
            self.check_removals(store, &mut parents)?;
        } else {
            match_working_tree(
                &store.root,
                Some(&tree),
                &store.repo,
                TreeLocation::Root(".situate"),
                Some(self.local),
            )?;
        }
        for (destination, identity, addition) in &installed {
            destination.check_installed(store, identity, *addition)?;
        }
        for file in &preserved {
            file.recheck(&store.repo)?;
        }
        if self.has_target_draft(store)?
            || &read_roots(&store.repo, &store.history_dir)? != self.local.roots()
        {
            return Err(invalid());
        }
        for (name, oid) in &self.incoming.retained {
            if self
                .local
                .roots()
                .retained
                .binary_search_by(|(prior, _)| prior.cmp(name))
                .is_err()
            {
                store.repo.reference(
                    std::str::from_utf8(name).map_err(|_| invalid())?,
                    *oid,
                    false,
                    "",
                )?;
            }
        }
        store.repo.reference_matching(
            git_storage::file_head(&store.repo)?.name()?,
            self.incoming.active,
            true,
            self.local.roots().active,
            "",
        )?;
        git_storage::sync_controls(&store.history_dir)?;
        #[cfg(test)]
        tests::after_ref()?;
        if self.local.recorded_only() {
            self.check_removals(store, &mut parents)?;
        }
        for (destination, identity, addition) in &installed {
            destination.check_installed(store, identity, *addition)?;
        }
        for file in &preserved {
            file.recheck(&store.repo)?;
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

    fn retain_previous(
        &self,
        store: &ContentStore,
        source: &Destination<'_>,
        retirement: &Retirement<'_>,
    ) -> Result<RetainedFile> {
        let blob = retirement.blob;
        let pin = PinnedEntry::File(file_identity(&source.parent.dir, source.name)?);
        let backup = retained::reserve(&store.history_dir, retirement)?;
        store.check_capture_binding(&self.local.workspace)?;
        if self.has_target_draft(store)? {
            return Err(invalid());
        }
        source.check_installed(store, &pin, Addition::File(blob))?;
        #[cfg(test)]
        tests::before_retirement(&source.parent.dir, source.name);
        rename_noreplace(&source.parent.dir, source.name, &backup, retained::PREVIOUS)?;
        sync_dir(&backup)?;
        sync_dir(&source.parent.dir)?;
        let saved = situate_host::fs::history_file_for_sync(&backup, retained::PREVIOUS.as_ref())?;
        if !saved.metadata()?.is_file() {
            return Err(invalid());
        }
        saved.sync_all()?;
        let file = RetainedFile {
            dir: backup,
            identity: pin,
            blob,
        };
        file.recheck(&store.repo)?;
        Ok(file)
    }

    fn move_source<'a>(
        &self,
        store: &ContentStore,
        movement: &'a MoveToCopy,
        parents: &mut BTreeMap<&'a str, Rc<HeldParent>>,
    ) -> Result<(Destination<'a>, PinnedEntry)> {
        let source = Destination::bind(&store.root, &movement.source, parents)?;
        let copy = Destination::bind(&store.root, &movement.copy, parents)?;
        let pin = PinnedEntry::File(file_identity(&source.parent.dir, source.name)?);
        store.check_capture_binding(&self.local.workspace)?;
        if self.has_target_draft(store)? {
            return Err(invalid());
        }
        require_unoccupied(&copy.parent.dir, copy.name)?;
        #[cfg(test)]
        tests::before_rename(&store.root, &movement.copy);
        let addition = Addition::File(movement.blob);
        source.check_installed(store, &pin, addition)?;
        copy.recheck(&store.root)?;
        rename_noreplace(&source.parent.dir, source.name, &copy.parent.dir, copy.name)?;
        sync_dir(&copy.parent.dir)?;
        if source.path != copy.path {
            sync_dir(&source.parent.dir)?;
        }
        // Moving the actual file keeps writes through an already-open handle
        // on the preserved version. A failed check must never publish history.
        copy.check_installed(store, &pin, addition)?;
        Ok((copy, pin))
    }
}

struct Destination<'a> {
    path: &'a str,
    name: &'a str,
    parent: Rc<HeldParent>,
}

struct HeldParent {
    dir: Dir,
    identity: same_file::Handle,
}

impl<'a> Destination<'a> {
    fn bind(
        root: &Dir,
        path: &'a str,
        parents: &mut BTreeMap<&'a str, Rc<HeldParent>>,
    ) -> Result<Self> {
        super::paths::validate_portable_path(path)?;
        let (path, name) = path.rsplit_once('/').unwrap_or(("", path));
        let parent = if let Some(parent) = parents.get(path) {
            Rc::clone(parent)
        } else {
            let dir = Self::open_parent(root, path)?;
            let identity = directory_identity(&dir)?;
            let parent = Rc::new(HeldParent { dir, identity });
            parents.insert(path, Rc::clone(&parent));
            parent
        };
        Ok(Self { path, name, parent })
    }

    fn open_parent(root: &Dir, path: &str) -> Result<Dir> {
        let mut dir = root.try_clone()?;
        if !path.is_empty() {
            for name in path.split('/') {
                require_exact_name(&dir, name, true)?;
                dir = child_dir(&dir, name)?;
            }
        }
        Ok(dir)
    }

    fn recheck(&self, root: &Dir) -> Result<()> {
        if directory_identity(&Self::open_parent(root, self.path)?)? != self.parent.identity {
            return Err(invalid());
        }
        Ok(())
    }

    fn check_installed(
        &self,
        store: &ContentStore,
        entry: &PinnedEntry,
        addition: Addition,
    ) -> Result<()> {
        self.recheck(&store.root)?;
        require_exact_name(&self.parent.dir, self.name, true)?;
        check_addition(&self.parent.dir, self.name, entry, addition, &store.repo)
    }
}

fn require_unoccupied(root: &Dir, name: &str) -> Result<()> {
    require_exact_name(root, name, false)?;
    match root.symlink_metadata(name) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err(invalid()),
    }
}

fn require_exact_name(root: &Dir, name: &str, present: bool) -> Result<()> {
    let key = sync_name_key(name);
    let mut found = false;
    for entry in root.entries()? {
        let spelling = entry?.file_name();
        if let Some(other) = spelling.to_str()
            && sync_name_key(other) == key
        {
            if other != name || found {
                return Err(invalid());
            }
            found = true;
        }
    }
    if found != present {
        return Err(invalid());
    }
    Ok(())
}

enum PinnedEntry {
    File(PatchIdentity),
    Directory(PatchIdentity, BTreeMap<String, PinnedEntry>),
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
    let identity = PatchIdentity::directory(directory_identity(dir)?)?;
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
                PinnedEntry::File(PatchIdentity::new(
                    same_file::Handle::from_file(file)?,
                    true,
                )?)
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
            if !identity.matches(&directory_identity(&dir)?)? {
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
        PinnedEntry::File(identity) => (open_identity(parent, name)?, identity),
        PinnedEntry::Directory(identity, _) => {
            (directory_identity(&child_dir(parent, name)?)?, identity)
        }
    };
    if !expected.matches(&actual)? {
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

fn file_identity(dir: &Dir, name: &str) -> Result<PatchIdentity> {
    Ok(PatchIdentity::new(open_identity(dir, name)?, false)?)
}

fn directory_identity(dir: &Dir) -> Result<same_file::Handle> {
    Ok(same_file::Handle::from_file(
        dir.try_clone()?.into_std_file(),
    )?)
}

fn open_identity(dir: &Dir, name: &str) -> Result<same_file::Handle> {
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
