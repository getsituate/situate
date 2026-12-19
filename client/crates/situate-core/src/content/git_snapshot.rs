use super::{
    history_records::{Envelope, Fact, MAX_RECORD_BYTES, Operation},
    *,
};
use crate::{
    ignored_files::is_ignored,
    sync_git_snapshot::{
        ACTIVE_REF, CapturedGitHistory, FILE_REF, GitHistoryRoots, allows_retained_ref,
        retained_source,
    },
    sync_pack::{
        LocalPack, NETWORK_PREFLIGHT_CAPS, export_selected_objects, export_staging,
        export_verified_ordinary_objects,
    },
};
use git2::{ObjectType, Odb, Tree};
use sha1collisiondetection::Sha1CD;
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

mod additions;
mod basis;
#[cfg(target_os = "macos")]
mod inputs;
#[cfg(target_os = "macos")]
pub use inputs::{OwnerInputs, PluginBasis};
#[cfg(target_os = "macos")]
mod workspace_install;
pub(crate) use additions::ResolvedAdditions;
pub use basis::GitHistoryBasis;

const MAX_TREE_ENTRIES: usize = 1_000_000;
const MAX_EXPANDED_BYTES: usize = 256 << 20;
pub(super) const MAX_BLOB_BYTES: usize = 64 << 20;

type DeletedPreimages = HashSet<(Oid, i32)>;
// A shared blob may have several files. A stamp mismatch always falls back to hashing.
type WorkingStamps = HashMap<Oid, observation::FileStamp>;

#[derive(Default)]
struct WorkingCache<'a> {
    prior: Option<&'a WorkingStamps>,
    next: Option<&'a mut WorkingStamps>,
}

#[derive(Clone, Copy)]
enum FileCheck {
    LocalMigration,
    Checkout,
    Recorded,
}

impl FileCheck {
    fn byte_budget(self) -> Option<CheckoutBudget> {
        (!matches!(self, Self::LocalMigration)).then(CheckoutBudget::default)
    }
}

/// A migration verifies the installed history in place. It cannot grant
/// permission to export the objects or stage a checkout on another device.
pub(crate) struct MigrationFiles {
    binding: CaptureBinding,
    roots: GitHistoryRoots,
    deleted: DeletedPreimages,
}

impl MigrationFiles {
    pub(crate) fn active(&self) -> Oid {
        self.roots.active
    }

    pub(crate) fn recheck(&self, store: &ContentStore, root: &Path) -> Result<()> {
        self.binding.check(root)?;
        self.binding.check_repo(&store.repo)?;
        if self.binding != store.binding()?
            || !store.history_source().matches_history(
                &self.roots,
                &self.deleted,
                FileCheck::LocalMigration,
                WorkingCache::default(),
            )?
        {
            return Err(invalid());
        }
        self.binding.check_repo(&store.repo)?;
        self.binding.check(root)
    }
}

pub(crate) fn is_retained_delete_name(name: &str) -> bool {
    name.strip_prefix("deleted-").is_some_and(|id| {
        uuid::Uuid::parse_str(id).is_ok_and(|uuid| {
            uuid.get_variant() == uuid::Variant::RFC4122
                && uuid.get_version_num() == 4
                && uuid.to_string() == id
        })
    })
}

pub(crate) use super::history_records::invalid;

impl ContentStore {
    pub(crate) fn migration_files(&self, root: &Path) -> Result<MigrationFiles> {
        let binding = self.binding()?;
        binding.check(root)?;
        let repo = binding.open_repo(self.repo.path())?;
        super::sync_apply::require_no_interrupted_apply(&self.history_dir)?;
        let roots = read_roots(&repo, &self.history_dir)?;
        let mut deleted = DeletedPreimages::new();
        let mut state = ValidationState {
            local_migration: true,
            ..Default::default()
        };
        validate_indexed(
            &repo,
            &roots,
            Some(&mut deleted),
            &mut ObjectRange::default(),
            &mut state,
            None,
        )?
        .ok_or_else(invalid)?;
        drop(state);
        let files = MigrationFiles {
            binding,
            roots,
            deleted,
        };
        files.recheck(self, root)?;
        Ok(files)
    }

    pub(crate) fn resolved_additions_for_references(&self) -> Result<ResolvedAdditions> {
        super::sync_apply::require_no_interrupted_apply(&self.history_dir)?;
        let roots = read_roots(&self.repo, &self.history_dir)?;
        let (_, additions) = validate_closure(&self.repo, &roots, None)?;
        if roots != read_roots(&self.repo, &self.history_dir)? {
            return Err(invalid());
        }
        Ok(additions)
    }

    /// Captures only the writer's Git history under its ownership lock. The caller
    /// must keep external editors and Git writers quiescent and supply the enclosing
    /// workspace root (also for separate stores). Rechecks are not atomic snapshots.
    /// Open a closed store with [`ContentStore::open_existing_history`] to avoid
    /// recording changes as a side effect of open. Capture refuses unobserved
    /// changes and ambiguous paths. Drafts and
    /// other stores under `.situate` are not included.
    pub fn capture_git_history(
        &self,
        workspace_root: &Path,
        private_staging: &Path,
        max_pack_bytes: u64,
    ) -> Result<CapturedGitHistory> {
        let source = self.history_source();
        let selection = source.select_history(
            workspace_root,
            private_staging,
            Arc::new(self.binding()?),
            FileCheck::Checkout,
            None,
        )?;
        let pack = selection.export_bound_history(max_pack_bytes)?;
        if !source.matches_capture(&selection)? {
            return Err(invalid());
        }
        Ok(pack)
    }

    /// Selects committed Git objects from the active writer without recording changes.
    /// Recheck working files with the same owner after capturing the other stores
    /// and before releasing the selection for packing.
    pub fn select_git_history(
        &self,
        workspace: &Path,
        private_staging: &Path,
    ) -> Result<GitHistorySelection> {
        let binding = self.binding()?;
        binding.check(workspace)?;
        let selection = self.history_source().select_history(
            workspace,
            private_staging,
            Arc::new(binding),
            FileCheck::Checkout,
            None,
        )?;
        selection.binding.check(workspace)?;
        Ok(selection)
    }

    /// Checks the expected roots, their closure and the working files without
    /// selecting a pack or taking ownership of any other workspace store.
    pub fn verify_sync_history(
        &self,
        workspace: &Path,
        expected_roots: impl FnOnce(&GitHistoryRoots) -> bool,
    ) -> Result<bool> {
        let binding = self.binding()?;
        binding.check(workspace)?;
        let repo = binding.open_repo(self.repo.path())?;
        let source = HistorySource {
            repo: &repo,
            ..self.history_source()
        };
        super::sync_apply::require_no_interrupted_apply(source.history)?;
        let roots = read_roots(source.repo, source.history)?;
        if !expected_roots(&roots) {
            return Ok(false);
        }
        let mut deleted = DeletedPreimages::new();
        validate_closure(source.repo, &roots, Some(&mut deleted))?;
        source.validate_active_size(&roots)?;
        let current = source.matches_history(
            &roots,
            &deleted,
            FileCheck::Checkout,
            WorkingCache::default(),
        )?;
        binding.check_repo(source.repo)?;
        binding.check(workspace)?;
        Ok(current)
    }

    pub fn git_selection_is_current(&self, selection: &GitHistorySelection) -> Result<bool> {
        let binding = self.binding()?;
        binding.check(&selection.workspace)?;
        let current =
            binding == *selection.binding && self.history_source().matches_capture(selection)?;
        binding.check(&selection.workspace)?;
        Ok(current)
    }

    /// Checks only the source binding, Git roots and interrupted-apply intent.
    /// Use after exact validation, under the caller's final commit guard. This
    /// cannot detect unobserved file changes or validate retained files.
    pub fn git_selection_roots_match(&self, selection: &GitHistorySelection) -> Result<bool> {
        let binding = self.binding()?;
        binding.check(&selection.workspace)?;
        let current =
            binding == *selection.binding && self.history_source().roots_match(selection)?;
        binding.check(&selection.workspace)?;
        Ok(current)
    }

    pub(super) fn check_capture_binding(&self, workspace: &Path) -> Result<()> {
        self.binding()?.check(workspace)
    }

    fn binding(&self) -> Result<CaptureBinding> {
        CaptureBinding::new(
            &self.root,
            &self.marker,
            &self.history_dir,
            &self.drafts,
            self._ownership.0.try_clone()?,
        )
    }

    fn history_source(&self) -> HistorySource<'_> {
        HistorySource {
            root: &self.root,
            marker: &self.marker,
            history: &self.history_dir,
            repo: &self.repo,
        }
    }
}

/// Optimistic Git reads from an already admitted local workspace. The caller
/// must validate workspace compatibility and gate use of the result against
/// concurrent changes. This does not acquire writer ownership or admit a workspace.
pub struct GitHistoryReader {
    workspace: PathBuf,
    root: Dir,
    marker: Dir,
    history: Dir,
    binding: Arc<CaptureBinding>,
}

impl GitHistoryReader {
    /// Opens existing normal history without initializing, observing or repairing it.
    pub fn open(workspace: &Path) -> Result<Self> {
        let (root, marker, history) = open_history_dirs(workspace)?;
        let binding = Arc::new(CaptureBinding::read(&root, &marker, &history)?);
        let reader = Self {
            workspace: workspace.to_path_buf(),
            root,
            marker,
            history,
            binding,
        };
        reader.with_source(|source| {
            let roots = read_roots(source.repo, source.history)?;
            source.repo.find_commit(roots.active)?.tree()?;
            Ok(())
        })?;
        Ok(reader)
    }

    pub fn select_git_history(&self, private_staging: &Path) -> Result<GitHistorySelection> {
        self.with_source(|source| {
            source.select_history(
                &self.workspace,
                private_staging,
                Arc::clone(&self.binding),
                FileCheck::Checkout,
                None,
            )
        })
    }

    /// Retain one basis per live workspace across captures. A changed binding or
    /// non-linear history forces fresh validation. Recheck the selection before use.
    pub fn select_git_history_with_basis(
        &self,
        private_staging: &Path,
        basis: &mut GitHistoryBasis,
    ) -> Result<GitHistorySelection> {
        self.select_with_basis(private_staging, basis, FileCheck::Checkout)
    }

    /// Selects the recorded file version for exchange in an admitted workspace.
    /// Rechecks do not establish that external edits have been recorded. Use
    /// `select_git_history_with_basis` when the working tree must also match.
    pub fn select_recorded_history_with_basis(
        &self,
        private_staging: &Path,
        basis: &mut GitHistoryBasis,
    ) -> Result<GitHistorySelection> {
        self.select_with_basis(private_staging, basis, FileCheck::Recorded)
    }

    fn select_with_basis(
        &self,
        private_staging: &Path,
        basis: &mut GitHistoryBasis,
        check: FileCheck,
    ) -> Result<GitHistorySelection> {
        let mut pending = std::mem::take(basis);
        let selection = self.with_source(|source| {
            source.select_history(
                &self.workspace,
                private_staging,
                Arc::clone(&self.binding),
                check,
                Some(&mut pending),
            )
        })?;
        *basis = pending;
        Ok(selection)
    }

    pub fn git_selection_is_current(&self, selection: &GitHistorySelection) -> Result<bool> {
        self.with_source(|source| {
            if self.binding != selection.binding {
                return Ok(false);
            }
            self.binding.check(&selection.workspace)?;
            let current = source.matches_capture(selection)?;
            self.binding.check(&selection.workspace)?;
            Ok(current)
        })
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn attach_chat_objects(&self, marker: &Dir, stage: &Repository) -> Result<()> {
        if dir_identity(marker)? != self.binding.marker {
            return Err(ContentError::Busy);
        }
        self.with_source(|source| {
            let objects = source.repo.path().join("objects");
            stage
                .odb()?
                .add_disk_alternate(objects.to_str().ok_or_else(invalid)?)?;
            Ok(())
        })
    }

    fn with_source<T>(&self, read: impl FnOnce(HistorySource<'_>) -> Result<T>) -> Result<T> {
        self.binding.check(&self.workspace)?;
        super::sync_apply::require_no_interrupted_apply(&self.history)?;
        reject_links(&self.history)?;
        let path = self.workspace.join(".situate/history.git").canonicalize()?;
        let repo = self.binding.open_repo(&path)?;
        let value = read(HistorySource {
            root: &self.root,
            marker: &self.marker,
            history: &self.history,
            repo: &repo,
        })?;
        super::sync_apply::require_no_interrupted_apply(&self.history)?;
        self.binding.check_repo(&repo)?;
        self.binding.check(&self.workspace)?;
        Ok(value)
    }
}

struct HistorySource<'a> {
    root: &'a Dir,
    marker: &'a Dir,
    history: &'a Dir,
    repo: &'a Repository,
}

impl HistorySource<'_> {
    fn select_history(
        &self,
        workspace: &Path,
        private_staging: &Path,
        binding: Arc<CaptureBinding>,
        check: FileCheck,
        mut basis: Option<&mut GitHistoryBasis>,
    ) -> Result<GitHistorySelection> {
        super::sync_apply::require_no_interrupted_apply(self.history)?;
        let repo = binding.open_repo(self.repo.path())?;
        let staging = export_staging(&repo, workspace, private_staging)?;
        for ancestor in staging.ancestors() {
            if same_file::Handle::from_path(ancestor)? == binding.root {
                return Err(invalid());
            }
        }
        let roots = read_roots(self.repo, self.history)?;
        let verified = basis::select(self, workspace, &binding, &roots, basis.as_deref_mut())?;
        let mut selection = GitHistorySelection {
            workspace: workspace.to_path_buf(),
            binding,
            checkpoint: crate::workspace_history::local_tip(&repo)?,
            repo,
            roots,
            deleted: verified.deleted,
            range: verified.range,
            storage: verified.storage,
            check,
            working: verified.working,
            plugin_objects: Arc::default(),
            staging,
        };
        self.validate_active_size(&selection.roots)?;
        #[cfg(test)]
        if let Some(save) = basis::BEFORE_RECHECK.take() {
            save();
        }
        let mut working = WorkingStamps::default();
        if !self.check_capture(&selection, Some(&mut working))? {
            return Err(invalid());
        }
        selection.working = Arc::new(working);
        if let Some(basis) = basis {
            basis.remember_working_files(&selection.working);
        }
        Ok(selection)
    }

    fn roots_match(&self, selection: &GitHistorySelection) -> Result<bool> {
        super::sync_apply::require_no_interrupted_apply(self.history)?;
        selection.binding.check_repo(self.repo)?;
        Ok(selection.roots == read_roots(self.repo, self.history)?)
    }

    fn validate_active_size(&self, roots: &GitHistoryRoots) -> Result<()> {
        let tree = self.repo.find_commit(roots.active)?.tree()?;
        validate_active_tree_size(self.repo, &tree).map(|_| ())
    }

    fn matches_capture(&self, selection: &GitHistorySelection) -> Result<bool> {
        self.check_capture(selection, None)
    }

    fn check_capture(
        &self,
        selection: &GitHistorySelection,
        next: Option<&mut WorkingStamps>,
    ) -> Result<bool> {
        selection.binding.check_repo(self.repo)?;
        let matches = self.matches_history(
            &selection.roots,
            &selection.deleted,
            selection.check,
            WorkingCache {
                prior: Some(&selection.working),
                next,
            },
        )?;
        selection.binding.check_repo(self.repo)?;
        if let Some(storage) = &selection.storage {
            return Ok(matches
                && storage.matches(self.history, selection)?
                && self.roots_match(selection)?);
        }
        if matches && selection.recorded_only() {
            if selection.range.largest > NETWORK_PREFLIGHT_CAPS.object_bytes {
                return Err(io::Error::from(io::ErrorKind::FileTooLarge).into());
            }
            let repo = selection.binding.open_repo(self.repo.path())?;
            basis::verify_objects(&repo, &selection.range.ids)?;
            return self.roots_match(selection);
        }
        Ok(matches)
    }

    fn matches_history(
        &self,
        roots: &GitHistoryRoots,
        deleted: &DeletedPreimages,
        check: FileCheck,
        mut cache: WorkingCache<'_>,
    ) -> Result<bool> {
        super::sync_apply::require_no_interrupted_apply(self.history)?;
        let roots_match = roots == &read_roots(self.repo, self.history)?;
        super::sync_apply::verify_retained_files(self.history, self.repo)?;
        if !roots_match {
            return Ok(false);
        }
        if !matches!(check, FileCheck::Recorded) {
            let tree = self.repo.find_commit(roots.active)?.tree()?;
            check_working_tree(
                self.root,
                Some(&tree),
                self.repo,
                TreeLocation::Root(".situate"),
                check,
                &mut check.byte_budget(),
                &mut cache,
            )?;
        }
        validate_retained_deletes(self.marker, deleted, check)?;
        super::sync_apply::require_no_interrupted_apply(self.history)?;
        Ok(roots == &read_roots(self.repo, self.history)?)
    }
}

#[derive(PartialEq, Eq)]
struct CaptureBinding {
    root: same_file::Handle,
    marker: same_file::Handle,
    history: same_file::Handle,
    drafts: same_file::Handle,
    lock: same_file::Handle,
}

impl CaptureBinding {
    fn new(
        root: &Dir,
        marker: &Dir,
        history: &Dir,
        drafts: &Dir,
        lock: std::fs::File,
    ) -> Result<Self> {
        if !lock.metadata()?.is_file() {
            return Err(invalid());
        }
        Ok(Self {
            root: dir_identity(root)?,
            marker: dir_identity(marker)?,
            history: dir_identity(history)?,
            drafts: dir_identity(drafts)?,
            lock: same_file::Handle::from_file(lock)?,
        })
    }

    fn read(root: &Dir, marker: &Dir, history: &Dir) -> Result<Self> {
        let drafts = child_dir(marker, "drafts")?;
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        situate_host::fs::nonblocking_file_options(&mut options);
        Self::new(
            root,
            marker,
            history,
            &drafts,
            marker.open_with("content.lock", &options)?.into_std(),
        )
    }

    fn check(&self, workspace: &Path) -> Result<()> {
        let (root, marker, history) = open_history_dirs(workspace)?;
        if *self != Self::read(&root, &marker, &history)? {
            return Err(invalid());
        }
        Ok(())
    }

    fn open_repo(&self, path: &Path) -> Result<Repository> {
        self.check_history_path(path)?;
        let repo = Repository::open_bare(path)?;
        self.check_repo(&repo)?;
        Ok(repo)
    }

    fn check_repo(&self, repo: &Repository) -> Result<()> {
        self.check_history_path(repo.path())?;
        self.check_history_path(repo.commondir())
    }

    fn check_history_path(&self, path: &Path) -> Result<()> {
        if self.history != same_file::Handle::from_path(path)? {
            return Err(invalid());
        }
        Ok(())
    }
}

fn open_history_dirs(workspace: &Path) -> Result<(Dir, Dir, Dir)> {
    let root = Dir::open_ambient_dir(workspace, ambient_authority())?;
    let marker = child_dir(&root, ".situate")?;
    let history = child_dir(&marker, "history.git")?;
    Ok((root, marker, history))
}

/// A read-only history selection. The caller must reject a stale selection;
/// observing the tree is not a filesystem snapshot.
pub struct GitHistorySelection {
    pub(super) workspace: PathBuf,
    binding: Arc<CaptureBinding>,
    repo: Repository,
    checkpoint: Option<Oid>,
    roots: GitHistoryRoots,
    deleted: Arc<DeletedPreimages>,
    range: Arc<ObjectRange>,
    storage: Option<Arc<basis::Storage>>,
    check: FileCheck,
    working: Arc<WorkingStamps>,
    plugin_objects: Arc<[Oid]>,
    staging: PathBuf,
}

pub enum GitPackExtension {
    NeedsFullPack,
    SameObjects,
    AddedObjects(LocalPack),
}

impl GitHistorySelection {
    pub(super) fn recorded_only(&self) -> bool {
        matches!(self.check, FileCheck::Recorded)
    }

    pub fn roots(&self) -> &GitHistoryRoots {
        &self.roots
    }

    pub(crate) fn check_binding(&self) -> Result<()> {
        self.binding.check(&self.workspace)?;
        self.binding.check_repo(&self.repo)
    }

    pub(crate) fn checkpoint_source(&self) -> Result<(&Repository, Option<Oid>)> {
        self.check_binding()?;
        Ok((&self.repo, self.checkpoint))
    }

    pub(super) fn verified_source(&self) -> Result<Option<&Repository>> {
        self.check_binding()?;
        let Some(storage) = &self.storage else {
            return Ok(None);
        };
        let history = Dir::open_ambient_dir(self.repo.path(), ambient_authority())?;
        if !storage.matches(&history, self)? || read_roots(&self.repo, &history)? != self.roots {
            return Err(ContentError::Busy);
        }
        Ok(Some(&self.repo))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn exclude_local(&self, objects: &mut HashMap<Oid, ObjectType>) {
        for id in &self.range.ids {
            objects.remove(id);
        }
    }

    pub(crate) fn contains_file_tip(&self, id: Oid) -> bool {
        self.range.ends.contains_key(&id) || self.range.side_tips.contains(&id)
    }

    pub(crate) fn stage_workspace_files(
        &self,
        stage: &Repository,
        previous: Option<&GitHistoryRoots>,
    ) -> Result<&[Oid]> {
        self.check_binding()?;
        let offset = previous
            .filter(|roots| roots.retained == self.roots.retained)
            .and_then(|roots| self.range.ends.get(&roots.active))
            .copied()
            .unwrap_or(0);
        let selected = &self.range.ids[offset..];
        let target = stage.odb()?;
        if let Some(path) = self.repo.path().join("objects").to_str() {
            target.add_disk_alternate(path)?;
        } else {
            // The alternate API only accepts UTF-8 paths.
            let source = self.repo.odb()?;
            for &id in selected {
                if !target.exists(id) {
                    let object = source.read(id)?;
                    if target.write(object.kind(), object.data())? != id {
                        return Err(invalid());
                    }
                }
            }
        }
        self.check_binding()?;
        Ok(selected)
    }

    /// Keeps the reviewed refs private. Only this handle can read the original
    /// objects through the in-memory alternate; it cannot be used for installation.
    pub fn stage_for_review(&self) -> Result<crate::sync_pack::StagedPack> {
        let stage = crate::sync_pack::StagedPack::for_review(&self.staging)?;
        let repo = stage.repository();
        self.stage_workspace_files(repo, None)?;
        let additions = if self.verified_source()?.is_some() {
            ResolvedAdditions::new()
        } else {
            validate_closure(repo, &self.roots, None)?.1
        };
        write_staged_refs(repo, &self.roots, additions)?;
        self.check_binding()?;
        Ok(stage)
    }

    pub(crate) fn staging(&self) -> &Path {
        &self.staging
    }

    /// Packs the selected objects without re-reading working files or selecting new refs.
    pub fn export(&self, max_pack_bytes: u64) -> Result<CapturedGitHistory> {
        self.binding.check(&self.workspace)?;
        let pack = self.export_bound_history(max_pack_bytes)?;
        self.binding.check(&self.workspace)?;
        Ok(pack)
    }

    /// Reuse is possible only when the predecessor's complete closure is a subset
    /// of the selected closure, including all retained roots.
    pub fn export_after(
        &self,
        predecessor: &GitHistoryRoots,
        max_pack_bytes: u64,
    ) -> Result<GitPackExtension> {
        self.binding.check(&self.workspace)?;
        self.binding.check_repo(&self.repo)?;
        let mut added = if predecessor == &self.roots {
            Vec::new()
        } else if predecessor.retained.is_empty() && self.roots.retained.is_empty() {
            let Some(&offset) = self.range.ends.get(&predecessor.active) else {
                return Ok(GitPackExtension::NeedsFullPack);
            };
            self.range.ids[offset..].to_vec()
        } else {
            let Ok((mut base, _)) = validate_closure(&self.repo, predecessor, None) else {
                return Ok(GitPackExtension::NeedsFullPack);
            };
            let added = self
                .range
                .ids
                .iter()
                .copied()
                .filter(|id| base.remove(id).is_none())
                .collect();
            if !base.is_empty() {
                return Ok(GitPackExtension::NeedsFullPack);
            }
            added
        };
        let extension = if added.is_empty() {
            GitPackExtension::SameObjects
        } else {
            let limits = NETWORK_PREFLIGHT_CAPS;
            if self.range.ids.len() > limits.objects as usize
                || self.range.largest > limits.object_bytes
                || self.range.bytes > limits.inflated_bytes
            {
                return Err(io::Error::from(io::ErrorKind::FileTooLarge).into());
            }
            added.sort_unstable();
            GitPackExtension::AddedObjects(export_selected_objects(
                &self.repo,
                &added,
                &self.staging,
                max_pack_bytes,
            )?)
        };
        self.binding.check(&self.workspace)?;
        self.binding.check_repo(&self.repo)?;
        Ok(extension)
    }

    fn export_bound_history(&self, max_pack_bytes: u64) -> Result<CapturedGitHistory> {
        self.binding.check_repo(&self.repo)?;
        let ids = self
            .roots
            .commit_ids()
            .map(|id| id.as_bytes().try_into().map_err(|_| invalid()))
            .collect::<Result<Vec<[u8; 20]>>>()?;
        let mut objects = self.range.ids.clone();
        objects.sort_unstable();
        let pack = export_verified_ordinary_objects(
            &self.repo,
            &objects,
            &ids,
            &self.staging,
            max_pack_bytes,
        )?;
        self.binding.check_repo(&self.repo)?;
        Ok(CapturedGitHistory {
            roots: self.roots.clone(),
            pack,
        })
    }
}

fn dir_identity(dir: &Dir) -> Result<same_file::Handle> {
    Ok(same_file::Handle::from_file(
        dir.try_clone()?.into_std_file(),
    )?)
}

pub(crate) fn validate_ref_names(roots: &GitHistoryRoots) -> Result<()> {
    if roots
        .retained
        .iter()
        .any(|(name, _)| !allows_retained_ref(name))
        || roots.retained.windows(2).any(|pair| pair[0].0 >= pair[1].0)
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn retention_input(
    repo: &Repository,
    expected_tip: Oid,
) -> Result<(GitHistoryRoots, HashMap<Oid, ObjectType>)> {
    let dir = Dir::open_ambient_dir(repo.path(), ambient_authority())?;
    let roots = read_roots(repo, &dir)?;
    if roots.active != expected_tip {
        return Err(invalid());
    }
    let (objects, _) = validate_closure(repo, &roots, None)?;
    Ok((roots, objects))
}

pub(crate) fn read_roots(repo: &Repository, dir: &Dir) -> Result<GitHistoryRoots> {
    if !repo.is_bare() || repo.is_shallow() || repo.is_worktree() {
        return Err(invalid());
    }
    for path in [
        "commondir",
        "shallow",
        "info/grafts",
        "objects/info/alternates",
        "objects/info/http-alternates",
        "packed-refs",
        "HEAD.lock",
        "text-write-v1",
    ] {
        require_absent(dir, path, "native.content.reference.invalid")?;
    }
    if read_file_bounded(dir, "HEAD", 128)?.0 != format!("ref: {ACTIVE_REF}\n").as_bytes()
        || repo.find_reference("HEAD")?.symbolic_target_bytes() != Some(ACTIVE_REF.as_bytes())
    {
        return Err(invalid());
    }
    // The writer uses loose refs. Libgit2 iteration can skip unreadable loose
    // refs and lock files; enumerate the writer's layout without that fallback.
    let mut refs = BTreeMap::new();
    read_loose_refs(repo, &child_dir(dir, "refs")?, "refs", &mut refs)?;
    let main = refs.remove(ACTIVE_REF.as_bytes()).ok_or_else(invalid)?;
    let active = match refs.remove(FILE_REF.as_bytes()) {
        Some(files) => {
            if files != main && crate::workspace_history::local_tip(repo)? != Some(main) {
                return Err(invalid());
            }
            files
        }
        None => main,
    };
    let roots = GitHistoryRoots {
        active,
        retained: refs.into_iter().collect(),
    };
    validate_ref_names(&roots)?;
    Ok(roots)
}

fn read_loose_refs(
    repo: &Repository,
    dir: &Dir,
    prefix: &str,
    refs: &mut BTreeMap<Vec<u8>, Oid>,
) -> Result<()> {
    for entry in dir.entries()? {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|_| invalid())?;
        let path = format!("{prefix}/{name}");
        let kind = entry.file_type()?;
        if crate::ignored_files::git_artifact(&entry)? && !git2::Reference::is_valid_name(&path) {
            continue;
        }
        if kind.is_dir()
            && matches!(
                path.as_str(),
                "refs/heads"
                    | "refs/tags"
                    | "refs/situate"
                    | "refs/situate/migrations"
                    | "refs/situate/migrations/plugin-manifests"
            )
        {
            read_loose_refs(repo, &child_dir(dir, &name)?, &path, refs)?;
        } else if kind.is_file()
            && (path == ACTIVE_REF || path == FILE_REF || allows_retained_ref(path.as_bytes()))
        {
            let id = repo.find_reference(&path)?.target().ok_or_else(invalid)?;
            if read_file_bounded(dir, &name, 41)?.0 != format!("{id}\n").as_bytes()
                || refs.insert(path.into_bytes(), id).is_some()
            {
                return Err(invalid());
            }
        } else {
            return Err(invalid());
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn replace_staged_refs(
    repo: &Repository,
    previous: &GitHistoryRoots,
    roots: &GitHistoryRoots,
) -> Result<ResolvedAdditions> {
    clear_staged_refs(repo, previous)?;
    install_staged_refs(repo, roots)
}

fn clear_staged_refs(repo: &Repository, previous: &GitHistoryRoots) -> Result<()> {
    let dir = Dir::open_ambient_dir(repo.path(), ambient_authority())?;
    if &read_roots(repo, &dir)? != previous {
        return Err(invalid());
    }
    git_storage::file_head(repo)?.delete()?;
    for (name, _) in &previous.retained {
        let name = std::str::from_utf8(name).map_err(|_| invalid())?;
        repo.find_reference(name)?.delete()?;
    }
    Ok(())
}

pub(crate) fn install_staged_refs(
    repo: &Repository,
    roots: &GitHistoryRoots,
) -> Result<ResolvedAdditions> {
    let (mut objects, additions) = validate_closure(repo, roots, None)?;
    let mut extra = false;
    repo.odb()?.foreach(|id| {
        extra = objects.remove(id).is_none();
        !extra
    })?;
    if extra || !objects.is_empty() {
        return Err(invalid());
    }
    write_staged_refs(repo, roots, additions)
}

#[derive(Default)]
pub(crate) struct WorkspaceProjection {
    state: Option<Box<ValidationState>>,
    range: ObjectRange,
}

#[cfg(target_os = "macos")]
impl WorkspaceProjection {
    pub(crate) fn suffix(&self, tip: Oid) -> Option<&[Oid]> {
        self.range
            .ends
            .get(&tip)
            .map(|&offset| &self.range.ids[offset..])
    }
}

// The authenticated pack graph already covers the whole workspace. Only its
// ordinary file parent may become the content writer's active reference.
pub(crate) fn project_workspace_refs(
    repo: &Repository,
    previous: Option<(&GitHistoryRoots, &ResolvedAdditions)>,
    roots: &GitHistoryRoots,
    file_tips: &HashSet<Oid>,
    projection: &mut WorkspaceProjection,
) -> Result<ResolvedAdditions> {
    // The materializer rechecked the private objects before extending this
    // repository. A different branch still needs its own complete walk.
    let mut state = projection.state.take();
    let mut additions = None;
    if let Some(state) = state.as_mut()
        && let Some((base, proofs)) = previous
        && base.retained == roots.retained
    {
        let tip = base.active;
        additions = validate_indexed(
            repo,
            &GitHistoryRoots {
                active: roots.active,
                retained: vec![],
            },
            None,
            &mut projection.range,
            state,
            Some((tip, repo.find_commit(tip)?.tree_id())),
        )?
        .map(|_| proofs.clone());
    }
    if additions.is_none() {
        let mut fresh = Box::<ValidationState>::default();
        projection.range = ObjectRange::default();
        additions = validate_indexed(repo, roots, None, &mut projection.range, &mut fresh, None)?;
        state = Some(fresh);
    }
    let additions = additions.ok_or_else(invalid)?;
    let checked = state.ok_or_else(invalid)?;
    // A prior publication or offline checkpoint must not silently lose
    // file ancestry, even if its objects are still in the incoming packs.
    if file_tips
        .iter()
        .any(|id| checked.objects.get(id) != Some(&ObjectType::Commit))
    {
        return Err(invalid());
    }
    projection.state = Some(checked);
    if let Some((previous, _)) = previous {
        clear_staged_refs(repo, previous)?;
    }
    write_staged_refs(repo, roots, additions)
}

fn write_staged_refs(
    repo: &Repository,
    roots: &GitHistoryRoots,
    additions: ResolvedAdditions,
) -> Result<ResolvedAdditions> {
    let file_ref = if repo.find_reference(ACTIVE_REF).is_ok() {
        FILE_REF
    } else {
        ACTIVE_REF
    };
    repo.reference(file_ref, roots.active, false, "")?;
    for (name, oid) in &roots.retained {
        repo.reference(
            std::str::from_utf8(name).map_err(|_| invalid())?,
            *oid,
            false,
            "",
        )?;
    }
    repo.set_head(ACTIVE_REF)?;
    let dir = Dir::open_ambient_dir(repo.path(), ambient_authority())?;
    if read_roots(repo, &dir)? != *roots {
        return Err(invalid());
    }
    Ok(additions)
}

pub(crate) fn stage_projection(
    repo: &Repository,
    roots: &GitHistoryRoots,
    staging: &Path,
) -> Result<crate::sync_pack::StagedPack> {
    let (closure, _) = validate_closure(repo, roots, None)?;
    let objects = closure.into_keys().collect::<Vec<_>>();
    let selected = roots
        .commit_ids()
        .map(|id| id.as_bytes().try_into().expect("SHA-1"))
        .collect::<Vec<_>>();
    let packs = crate::sync_pack::export_workspace_ranges(
        repo,
        &objects,
        &selected,
        staging,
        crate::sync_pack::WORKSPACE_STORAGE_BYTES,
        None,
    )?;
    let stage = crate::sync_pack::StagedPack::for_review(staging)?;
    for pack in packs {
        crate::sync_pack::index_local_pack(stage.repository(), pack)?;
    }
    Ok(stage)
}

#[cfg(all(test, target_os = "macos"))]
pub(super) fn export_projected_history(
    repo: &Repository,
    roots: GitHistoryRoots,
    staging: &Path,
    max_pack_bytes: u64,
) -> Result<CapturedGitHistory> {
    let (closure, _) = validate_closure(repo, &roots, None)?;
    let mut objects: Vec<_> = closure.into_keys().collect();
    objects.sort_unstable();
    let ids = roots
        .commit_ids()
        .map(|id| id.as_bytes().try_into().map_err(|_| invalid()))
        .collect::<Result<Vec<[u8; 20]>>>()?;
    let pack = export_verified_ordinary_objects(repo, &objects, &ids, staging, max_pack_bytes)?;
    Ok(CapturedGitHistory { roots, pack })
}

#[derive(Clone, Default)]
struct ObjectRange {
    ids: Vec<Oid>,
    ends: HashMap<Oid, usize>,
    side_tips: HashSet<Oid>,
    bytes: u64,
    largest: u64,
}

impl ObjectRange {
    fn push(&mut self, id: Oid, size: usize) {
        self.ids.push(id);
        self.bytes = self.bytes.saturating_add(size as u64);
        self.largest = self.largest.max(size as u64);
    }
}

pub(super) fn validate_closure(
    repo: &Repository,
    roots: &GitHistoryRoots,
    deleted: Option<&mut DeletedPreimages>,
) -> Result<(HashMap<Oid, ObjectType>, ResolvedAdditions)> {
    let mut state = ValidationState::default();
    let additions = validate_indexed(
        repo,
        roots,
        deleted,
        &mut ObjectRange::default(),
        &mut state,
        None,
    )?
    .ok_or_else(invalid)?;
    Ok((state.objects, additions))
}

#[derive(Default)]
struct ValidationState {
    local_migration: bool,
    objects: HashMap<Oid, ObjectType>,
    trees: HashSet<Oid>,
    budget: TreeBudget,
}

#[derive(Default)]
struct ValidationWindow {
    count: usize,
    bytes: u64,
}

impl ValidationWindow {
    fn charge(&mut self, len: usize) -> Result<()> {
        let limits = NETWORK_PREFLIGHT_CAPS;
        if len as u64 > limits.object_bytes {
            return Err(invalid());
        }
        if self.count >= limits.objects as usize || self.bytes + len as u64 > limits.inflated_bytes
        {
            std::thread::yield_now();
            *self = Self::default();
        }
        self.count += 1;
        self.bytes += len as u64;
        Ok(())
    }
}

// None means the new chain did not reach the exact verified tip.
fn validate_indexed(
    repo: &Repository,
    roots: &GitHistoryRoots,
    mut deleted: Option<&mut DeletedPreimages>,
    range: &mut ObjectRange,
    state: &mut ValidationState,
    prefix: Option<(Oid, Oid)>,
) -> Result<Option<ResolvedAdditions>> {
    validate_ref_names(roots)?;
    let database = repo.odb()?;
    let mut window = ValidationWindow::default();
    let mut additions = ResolvedAdditions::new();
    let mut boundaries = HashSet::new();
    let mut visiting = HashSet::new();
    // Complete both parents before verifying a merge. Only first-parent cuts
    // are exact export prefixes; a side branch may share any earlier subtree.
    enum Visit {
        Enter {
            id: Oid,
            needs_boundary: bool,
            primary: bool,
        },
        Finish {
            id: Oid,
            tree: Oid,
            previous: Option<Oid>,
            len: usize,
            primary: bool,
            operation: bool,
            merge: bool,
        },
    }
    let mut stack = Vec::new();
    for root in roots.commit_ids() {
        stack.push(Visit::Enter {
            id: root,
            needs_boundary: false,
            primary: root == roots.active,
        });
        while let Some(step) = stack.pop() {
            match step {
                Visit::Enter {
                    id,
                    needs_boundary,
                    primary,
                } => {
                    if let Some(kind) = state.objects.get(&id) {
                        if prefix.is_some_and(|(tip, _)| tip != id) {
                            return Ok(None);
                        }
                        if *kind != ObjectType::Commit || needs_boundary != boundaries.contains(&id)
                        {
                            return Err(invalid());
                        }
                        continue;
                    }
                    if !visiting.insert(id) {
                        return Err(invalid());
                    }
                    #[cfg(test)]
                    basis::VISITS.set(basis::VISITS.get() + 1);
                    let (len, kind) = database.read_header(id)?;
                    if kind != ObjectType::Commit || len > MAX_RECORD_BYTES * 2 {
                        return Err(invalid());
                    }
                    window.charge(len)?;
                    let commit = repo.find_commit(id)?;
                    let record = Envelope::read(&commit)?;
                    if let Fact::Boundary {
                        operation, patches, ..
                    } = &record.fact
                    {
                        validate_operation_paths(operation, patches)?;
                        boundaries.insert(id);
                    }
                    if needs_boundary != boundaries.contains(&id)
                        || (commit.parent_count() == 0 && record.fact != Fact::Change)
                    {
                        return Err(invalid());
                    }
                    let merge = matches!(record.fact, Fact::Merge { .. });
                    if prefix.is_some() && (merge || commit.parent_count() == 0) {
                        return Ok(None);
                    }
                    let completed = matches!(record.fact, Fact::Completed { .. });
                    let previous = record
                        .parent_tree
                        .as_deref()
                        .map(Oid::from_str)
                        .transpose()?;
                    stack.push(Visit::Finish {
                        id,
                        tree: commit.tree_id(),
                        previous,
                        len,
                        primary,
                        operation: completed || history_records::direct_write(&commit)?.is_some(),
                        merge,
                    });
                    if merge {
                        stack.push(Visit::Enter {
                            id: commit.parent_id(1)?,
                            needs_boundary: false,
                            primary: false,
                        });
                    }
                    if commit.parent_count() != 0 {
                        stack.push(Visit::Enter {
                            id: commit.parent_id(0)?,
                            needs_boundary: completed || matches!(record.fact, Fact::Interrupted),
                            primary,
                        });
                    }
                }
                Visit::Finish {
                    id,
                    tree,
                    previous,
                    len,
                    primary,
                    operation,
                    merge,
                } => {
                    visiting.remove(&id);
                    if state.trees.insert(tree) {
                        state.budget.scanned_bytes = 0;
                        state.budget.scanned_entries = 0;
                        TreeCheck {
                            local_migration: state.local_migration,
                            repo,
                            database: &database,
                            objects: &mut state.objects,
                            range,
                            budget: &mut state.budget,
                        }
                        .validate(tree, previous, "", 0)?;
                    }
                    state.objects.insert(id, ObjectType::Commit);
                    range.push(id, len);
                    if !boundaries.contains(&id) {
                        if primary {
                            range.ends.insert(id, range.ids.len());
                        } else {
                            range.side_tips.insert(id);
                        }
                    } else if state.local_migration
                        && primary
                        && let Some(deleted) = deleted.as_deref_mut()
                        && let Fact::Boundary {
                            operation: Operation::Delete { source },
                            ..
                        } = Envelope::read(&repo.find_commit(id)?)?.fact
                    {
                        // A boundary proves the retained bytes, not that the delete completed.
                        let entry = repo.find_tree(tree)?.get_path(Path::new(&source))?;
                        deleted.insert((entry.id(), entry.filemode_raw()));
                    }
                    if operation {
                        let commit = repo.find_commit(id)?;
                        let operation = lineage::completed_operation(repo, &commit)?;
                        if primary
                            && let Some(deleted) = deleted.as_deref_mut()
                            && let Some(Operation::Delete { source }) = operation
                        {
                            let original = commit.parent(0)?.parent(0)?;
                            let entry = original.tree()?.get_path(Path::new(&source))?;
                            deleted.insert((entry.id(), entry.filemode_raw()));
                        }
                    }
                    if merge {
                        let commit = repo.find_commit(id)?;
                        let proof = additions::verify(repo, &commit)?;
                        if primary
                            && let Some(deleted) = deleted.as_deref_mut()
                            && let Fact::Merge { operations, .. } = Envelope::read(&commit)?.fact
                        {
                            let tree = commit.parent(0)?.tree()?;
                            for op in operations {
                                if let Operation::Delete { source } = op {
                                    let entry = tree.get_path(Path::new(&source))?;
                                    deleted.insert((entry.id(), entry.filemode_raw()));
                                }
                            }
                        }
                        additions.insert(id, proof);
                    }
                }
            }
        }
    }
    for (name, target) in &roots.retained {
        let source = retained_source(name).ok_or_else(invalid)?;
        validate_manifest_migration(repo, source, *target)?;
    }
    range.ends.insert(roots.active, range.ids.len());
    Ok(Some(additions))
}

pub(crate) fn validate_manifest_migration(
    repo: &Repository,
    source: Oid,
    target: Oid,
) -> Result<()> {
    let target_commit = repo.find_commit(target)?;
    if Envelope::read(&target_commit)?.fact != Fact::Change
        || target_commit.parent_count() != 1
        || target_commit.parent_id(0)? != source
    {
        return Err(invalid());
    }
    validate_migration_tree(repo, source, target, &mut 100_000)
}

fn validate_migration_tree(
    repo: &Repository,
    source: Oid,
    target: Oid,
    budget: &mut usize,
) -> Result<()> {
    let from = repo.find_commit(source)?.tree()?;
    let to = repo.find_commit(target)?.tree()?;
    let path = Path::new("plugin.json");
    if from.get_path(path)?.kind() != Some(ObjectType::Blob) {
        return Err(invalid());
    }
    tree_facts::validate_operation_tree(
        repo,
        from.id(),
        to.id(),
        &Operation::Write {
            path: "plugin.json".into(),
        },
        &[],
        budget,
    )
}

pub(crate) fn verify_plugin_retained_deletes(
    repo: &Repository,
    head: Oid,
    marker: &Dir,
) -> Result<()> {
    let mut deleted = DeletedPreimages::new();
    let roots = GitHistoryRoots {
        active: head,
        retained: vec![],
    };
    validate_closure(repo, &roots, Some(&mut deleted))?;
    validate_retained_deletes(marker, &deleted, FileCheck::Checkout)
}

fn validate_operation_paths(operation: &Operation, patches: &[String]) -> Result<()> {
    let check = |path: &str| path.split('/').try_for_each(portable_name);
    for path in patches {
        check(path)?;
    }
    match operation {
        Operation::Move {
            source,
            destination,
        } => {
            check(source)?;
            check(destination)
        }
        Operation::Create { destination } => check(destination),
        Operation::CreateBatch { destinations } => {
            destinations.iter().try_for_each(|path| check(path))
        }
        Operation::Delete { source } => check(source),
        Operation::Write { path } if path == WORKING_METHOD_PATH => Ok(()),
        Operation::Write { path } => check(path),
    }
}

pub(super) fn portable_name(name: &str) -> Result<()> {
    validate_sync_name(name).map_err(|_| invalid())
}

#[derive(Default)]
struct TreeBudget {
    extents: HashMap<Oid, usize>,
    scanned_bytes: u64,
    scanned_entries: usize,
}

struct TreeCheck<'a, 'repo> {
    local_migration: bool,
    repo: &'repo Repository,
    database: &'a Odb<'repo>,
    objects: &'a mut HashMap<Oid, ObjectType>,
    range: &'a mut ObjectRange,
    budget: &'a mut TreeBudget,
}

impl TreeCheck<'_, '_> {
    fn validate(
        &mut self,
        id: Oid,
        previous: Option<Oid>,
        prefix: &str,
        depth: usize,
    ) -> Result<()> {
        let (size, kind) = self.database.read_header(id)?;
        if depth > 64 || size > tree_facts::MAX_TREE_BYTES || kind != ObjectType::Tree {
            return Err(invalid());
        }
        if self.objects.insert(id, kind).is_none() {
            self.range.push(id, size);
        }
        let tree = self.repo.find_tree(id)?;
        // A shared subtree may expand many times within a single revision.
        self.budget.scanned_bytes += size as u64;
        self.budget.scanned_entries += tree.len();
        if self.budget.scanned_entries > MAX_TREE_ENTRIES
            && self.budget.scanned_bytes > NETWORK_PREFLIGHT_CAPS.inflated_bytes
        {
            return Err(invalid());
        }
        let old = previous.map(|oid| self.repo.find_tree(oid)).transpose()?;
        let same_layout = old.as_ref().is_some_and(|prior| {
            prior.len() == tree.len()
                && tree.iter().zip(prior.iter()).all(|(a, b)| {
                    a.name_bytes() == b.name_bytes() && a.filemode_raw() == b.filemode_raw()
                })
        });
        let mut names = HashSet::new();
        let mut previous_key = None;
        let mut expanded = tree.len();
        if expanded > MAX_TREE_ENTRIES {
            return Err(invalid());
        }
        for (index, entry) in tree.iter().enumerate() {
            let mode = entry.filemode_raw();
            let prior = old.as_ref().and_then(|prior| {
                if same_layout {
                    prior.get(index)
                } else {
                    prior.get_name_bytes(entry.name_bytes())
                }
            });
            let unchanged = prior
                .as_ref()
                .is_some_and(|prior| prior.id() == entry.id() && prior.filemode_raw() == mode);
            if unchanged && mode == 0o040000 {
                expanded = expanded
                    .checked_add(*self.budget.extents.get(&entry.id()).ok_or_else(invalid)?)
                    .filter(|&count| count <= MAX_TREE_ENTRIES)
                    .ok_or_else(invalid)?;
            }
            if same_layout && unchanged {
                continue;
            }
            let name = entry.name()?;
            let path = format!("{prefix}{name}");
            if !same_layout {
                if path != ".situate" || mode != 0o040000 {
                    portable_name(name)?;
                }
                paths::validate_tree_path(&path, mode == 0o040000)?;
                let mut key = name.as_bytes().to_vec();
                key.push(if mode == 0o040000 { b'/' } else { 0 });
                // Only the installed tree needs alias checks during an in-place upgrade.
                let name_key = if self.local_migration {
                    name.to_owned()
                } else {
                    sync_name_key(name)
                };
                if path.len() > 4096
                    || depth == 64
                    || !names.insert(name_key)
                    || previous_key.as_ref().is_some_and(|prior| prior >= &key)
                {
                    return Err(invalid());
                }
                previous_key = Some(key);
                if unchanged {
                    continue;
                }
            }
            match mode {
                0o040000 => {
                    let prior = prior.filter(|e| e.filemode_raw() == mode).map(|e| e.id());
                    self.validate(entry.id(), prior, &format!("{path}/"), depth + 1)?;
                    expanded = expanded
                        .checked_add(self.budget.extents[&entry.id()])
                        .filter(|&count| count <= MAX_TREE_ENTRIES)
                        .ok_or_else(invalid)?;
                }
                0o100644 | 0o100755 => {
                    let kind = match self.objects.entry(entry.id()) {
                        std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                        std::collections::hash_map::Entry::Vacant(slot) => {
                            let (size, kind) = self.database.read_header(entry.id())?;
                            self.range.push(entry.id(), size);
                            *slot.insert(kind)
                        }
                    };
                    if kind != ObjectType::Blob {
                        return Err(invalid());
                    }
                }
                _ => return Err(invalid()),
            }
        }
        self.budget.extents.insert(id, expanded);
        Ok(())
    }
}

#[derive(Default)]
struct CheckoutBudget {
    window: ValidationWindow,
    occurrences: HashMap<Oid, usize>,
    expanded: usize,
}

impl CheckoutBudget {
    fn charge(&mut self, id: Oid, size: usize, kind: ObjectType) -> Result<()> {
        if kind != ObjectType::Blob || size > MAX_BLOB_BYTES {
            return Err(invalid());
        }
        self.window.charge(size)?;
        // Count every occurrence of a shared blob, including its first path.
        // Unlike the streaming window, this limit spans the whole tree.
        let count = self.occurrences.entry(id).or_default();
        *count += 1;
        self.expanded += match *count {
            1 => 0,
            2 => 2 * size,
            _ => size,
        };
        if self.expanded > MAX_EXPANDED_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "Repeated working files exceed their staging budget",
            )
            .into());
        }
        Ok(())
    }
}

pub(crate) fn validate_checkout_paths(repo: &Repository, tree: &Tree<'_>) -> Result<()> {
    if cfg!(windows) {
        validate_windows_tree(repo, tree, "")?;
    }
    Ok(())
}

fn validate_windows_tree(repo: &Repository, tree: &Tree<'_>, prefix: &str) -> Result<()> {
    for entry in tree.iter() {
        let name = entry.name()?;
        let path = format!("{prefix}{name}");
        if !paths::windows_checkout_name(name) {
            return Err(ContentError::UnsupportedCheckoutPath { path });
        }
        if entry.filemode_raw() == 0o040000 {
            validate_windows_tree(repo, &repo.find_tree(entry.id())?, &format!("{path}/"))?;
        }
    }
    Ok(())
}

pub(super) fn validate_active_tree_size(repo: &Repository, tree: &Tree<'_>) -> Result<u64> {
    fn visit(repo: &Repository, tree: &Tree<'_>, budget: &mut CheckoutBudget) -> Result<u64> {
        let database = repo.odb()?;
        let mut bytes = 0;
        for entry in tree.iter() {
            if entry.filemode_raw() == 0o040000 {
                bytes += visit(repo, &repo.find_tree(entry.id())?, budget)?;
            } else {
                let (size, kind) = database.read_header(entry.id())?;
                budget.charge(entry.id(), size, kind)?;
                bytes += size as u64;
            }
        }
        Ok(bytes)
    }
    visit(repo, tree, &mut CheckoutBudget::default())
}

fn validate_retained_deletes(
    marker: &Dir,
    deleted: &DeletedPreimages,
    check: FileCheck,
) -> Result<()> {
    let mut entries = MAX_TREE_ENTRIES;
    let mut bytes = check.byte_budget();
    for entry in marker.entries()? {
        let name = entry?.file_name();
        let name = name.to_str().ok_or_else(invalid)?;
        if is_retained_delete_name(name) {
            let retained = retained_entry_id(marker, name, 0, &mut entries, &mut bytes)?;
            // The UUID is not recorded in Git. Prove the whole entry is already
            // represented in history, without assigning it to a current path.
            if !deleted.contains(&retained) {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

fn retained_entry_id(
    parent: &Dir,
    name: &str,
    depth: usize,
    entries: &mut usize,
    remaining: &mut Option<CheckoutBudget>,
) -> Result<(Oid, i32)> {
    *entries = entries.checked_sub(1).ok_or_else(invalid)?;
    if depth > 64 {
        return Err(invalid());
    }
    let file_type = parent.symlink_metadata(name)?.file_type();
    if file_type.is_file() {
        return working_blob_id(parent, name, remaining, None).map(|(entry, _)| entry);
    }
    if !file_type.is_dir() {
        return Err(invalid());
    }
    let dir = child_dir(parent, name)?;
    let mut children = BTreeMap::new();
    for entry in dir.entries()? {
        let entry = entry?;
        if crate::ignored_files::local_artifact(&entry)? {
            continue;
        }
        let name = entry.file_name().into_string().map_err(|_| invalid())?;
        portable_name(&name)?;
        let id = retained_entry_id(&dir, &name, depth + 1, entries, remaining)?;
        if children.insert(name, id).is_some() {
            return Err(invalid());
        }
    }
    if dir_identity(&dir)? != dir_identity(&child_dir(parent, name)?)? {
        return Err(invalid());
    }
    Ok((tree_facts::hash_tree_entries(children)?, 0o040000))
}

#[derive(Clone, Copy)]
pub(super) enum TreeLocation<'a> {
    Root(&'a str),
    Marker,
    Content,
}

pub(super) fn match_working_tree(
    dir: &Dir,
    tree: Option<&Tree<'_>>,
    repo: &Repository,
    location: TreeLocation<'_>,
    selection: Option<&GitHistorySelection>,
) -> Result<()> {
    check_working_tree(
        dir,
        tree,
        repo,
        location,
        FileCheck::Checkout,
        &mut FileCheck::Checkout.byte_budget(),
        &mut WorkingCache {
            prior: selection.map(|s| s.working.as_ref()),
            next: None,
        },
    )
}

fn check_working_tree(
    dir: &Dir,
    tree: Option<&Tree<'_>>,
    repo: &Repository,
    location: TreeLocation<'_>,
    check: FileCheck,
    remaining: &mut Option<CheckoutBudget>,
    cache: &mut WorkingCache<'_>,
) -> Result<()> {
    let mut matched = 0;
    let mut names = HashSet::new();
    for entry in dir.entries()? {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|_| invalid())?;
        if matches!(location, TreeLocation::Marker) && name != "working-method.md" {
            continue;
        }
        if is_ignored(&name) {
            let kind = entry.file_type()?;
            if kind.is_file() || kind.is_symlink() {
                continue;
            }
            return Err(invalid());
        }
        if matches!(check, FileCheck::LocalMigration) {
            if matches!(location, TreeLocation::Root(_)) && name.eq_ignore_ascii_case(".git") {
                let kind = entry.file_type()?;
                if kind.is_dir() || kind.is_file() {
                    continue;
                }
                return Err(invalid());
            }
            if !names.insert(sync_name_key(&name)) {
                return Err(invalid());
            }
        }
        if matches!(location, TreeLocation::Root(marker) if name == marker) {
            let expected = tree.and_then(|tree| tree.get_name(".situate"));
            let marker = child_dir(dir, &name)?;
            let marker_tree = expected
                .as_ref()
                .map(|entry| repo.find_tree(entry.id()))
                .transpose()?;
            check_working_tree(
                &marker,
                marker_tree.as_ref(),
                repo,
                TreeLocation::Marker,
                check,
                remaining,
                cache,
            )?;
            matched += usize::from(expected.is_some());
            continue;
        }
        let expected = tree
            .and_then(|tree| tree.get_name(&name))
            .ok_or_else(invalid)?;
        if expected.name_bytes() != name.as_bytes() {
            return Err(invalid());
        }
        match expected.filemode_raw() {
            0o040000 => check_working_tree(
                &child_dir(dir, &name)?,
                Some(&repo.find_tree(expected.id())?),
                repo,
                TreeLocation::Content,
                check,
                remaining,
                cache,
            )?,
            mode => {
                let id = expected.id();
                let cached = cache
                    .prior
                    .and_then(|prior| prior.get(&id))
                    .map(|stamp| (id, stamp));
                let (actual, stamp) = working_blob_id(dir, &name, remaining, cached)?;
                if actual != (id, mode) {
                    return Err(invalid());
                }
                if let Some(next) = &mut cache.next
                    && stamp.reusable(&stamp)
                {
                    next.insert(id, stamp);
                }
            }
        }
        matched += 1;
    }
    if matched != tree.map_or(0, Tree::len) {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn match_working_blob(dir: &Dir, name: &str, expected: Oid, mode: i32) -> Result<()> {
    if working_blob_id(dir, name, &mut FileCheck::Checkout.byte_budget(), None)?.0
        != (expected, mode)
    {
        return Err(invalid());
    }
    Ok(())
}

fn working_blob_id(
    dir: &Dir,
    name: &str,
    remaining: &mut Option<CheckoutBudget>,
    cached: Option<(Oid, &observation::FileStamp)>,
) -> Result<((Oid, i32), observation::FileStamp)> {
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No).nonblock(true);
    let mut file = dir.open_with(name, &options)?;
    let metadata = file.metadata()?;
    let before = observation::FileStamp::read(&metadata)?;
    let handle = file.try_clone()?.into_std();
    if !situate_host::fs::is_single_link(&handle, &handle.metadata()?)? {
        return Err(invalid());
    }
    let size = metadata.len();
    if remaining.is_some() && size > MAX_BLOB_BYTES as u64 {
        return Err(invalid());
    }
    let mode = if situate_host::fs::executable(&metadata) {
        0o100755
    } else {
        0o100644
    };
    let id = match cached {
        Some((id, stamp)) if stamp.reusable(&before) => id,
        _ => hash_working_file(&mut file, size)?,
    };
    if before != observation::FileStamp::read(&file.metadata()?)?
        || before != observation::FileStamp::read(&dir.symlink_metadata(name)?)?
    {
        return Err(invalid());
    }
    if let Some(budget) = remaining {
        budget.charge(id, size as usize, ObjectType::Blob)?;
    }
    Ok(((id, mode), before))
}

fn hash_working_file(file: &mut cap_std::fs::File, size: u64) -> Result<Oid> {
    #[cfg(test)]
    basis::WORKING_READS.set(basis::WORKING_READS.get() + 1);
    let mut hash = Sha1CD::default();
    hash.update(format!("blob {size}\0"));
    let mut buffer = [0; 16 * 1024];
    let mut read = 0;
    loop {
        let len = file.read(&mut buffer)?;
        if len == 0 {
            break;
        }
        read += len as u64;
        if read > size {
            return Err(invalid());
        }
        hash.update(&buffer[..len]);
    }
    if read != size {
        return Err(invalid());
    }
    Ok(Oid::from_bytes(
        &hash.finalize_cd().map_err(|_| invalid())?,
    )?)
}

#[cfg(target_os = "macos")]
mod checkout;
#[cfg(target_os = "macos")]
pub(super) use checkout::require_staging_space;
#[cfg(target_os = "macos")]
pub(crate) use checkout::restore_history;

#[cfg(test)]
mod tests;
