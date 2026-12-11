use super::{
    history_records::{Envelope, Fact, MAX_COMMITS, MAX_RECORD_BYTES, Operation},
    *,
};
use crate::{
    ignored_files::is_ignored,
    sync_git_snapshot::{
        ACTIVE_REF, CapturedGitHistory, GitHistoryRoots, RESOLVED_ADDITIONS, allows_retained_ref,
        resolved_projection, retained_source,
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
pub(crate) use additions::ResolvedAdditions;

const MAX_TREE_ENTRIES: usize = 1_000_000;
pub(super) const MAX_EXPANDED_BYTES: usize = 256 << 20;
pub(super) const MAX_BLOB_BYTES: usize = 64 << 20;

type DeletedPreimages = HashSet<(Oid, i32)>;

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
    pub(crate) fn resolved_additions_for_references(&self) -> Result<ResolvedAdditions> {
        super::sync_apply::require_no_interrupted_apply(&self.history_dir)?;
        let roots = read_roots(&self.repo, &self.history_dir)?;
        if !roots
            .retained
            .iter()
            .any(|(name, _)| resolved_projection(name).is_some())
        {
            return Ok(ResolvedAdditions::new());
        }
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
        let selection =
            source.select_history(workspace_root, private_staging, Arc::new(self.binding()?))?;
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
        let selection =
            self.history_source()
                .select_history(workspace, private_staging, Arc::new(binding))?;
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
        let current = source.matches_history(&roots, &deleted)?;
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
            source.select_history(&self.workspace, private_staging, Arc::clone(&self.binding))
        })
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
        let mut deleted = DeletedPreimages::new();
        let mut objects: Vec<_> = validate_closure(self.repo, &roots, Some(&mut deleted))?
            .0
            .into_keys()
            .collect();
        objects.sort_unstable();
        let selection = GitHistorySelection {
            workspace: workspace.to_path_buf(),
            binding,
            repo,
            roots,
            deleted,
            objects,
            staging,
        };
        self.validate_active_size(&selection.roots)?;
        if !self.matches_capture(&selection)? {
            return Err(invalid());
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
        validate_active_tree_size(self.repo, &tree, &mut { MAX_EXPANDED_BYTES })
    }

    fn matches_capture(&self, selection: &GitHistorySelection) -> Result<bool> {
        selection.binding.check_repo(self.repo)?;
        let matches = self.matches_history(&selection.roots, &selection.deleted)?;
        selection.binding.check_repo(self.repo)?;
        Ok(matches)
    }

    fn matches_history(&self, roots: &GitHistoryRoots, deleted: &DeletedPreimages) -> Result<bool> {
        super::sync_apply::require_no_interrupted_apply(self.history)?;
        let roots_match = roots == &read_roots(self.repo, self.history)?;
        super::sync_apply::verify_retained_files(self.history, self.repo)?;
        if !roots_match {
            return Ok(false);
        }
        let tree = self.repo.find_commit(roots.active)?.tree()?;
        match_working_tree(
            self.root,
            Some(&tree),
            self.repo,
            TreeLocation::Root(".situate"),
        )?;
        validate_retained_deletes(self.marker, deleted)?;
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
    roots: GitHistoryRoots,
    deleted: DeletedPreimages,
    objects: Vec<Oid>,
    staging: PathBuf,
}

pub enum GitPackExtension {
    NeedsFullPack,
    SameObjects,
    AddedObjects(LocalPack),
}

impl GitHistorySelection {
    pub fn roots(&self) -> &GitHistoryRoots {
        &self.roots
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
        let Ok((base, _)) = validate_closure(&self.repo, predecessor, None) else {
            return Ok(GitPackExtension::NeedsFullPack);
        };
        if base
            .keys()
            .any(|id| self.objects.binary_search(id).is_err())
        {
            return Ok(GitPackExtension::NeedsFullPack);
        }
        let added: Vec<_> = self
            .objects
            .iter()
            .copied()
            .filter(|id| !base.contains_key(id))
            .collect();
        let extension = if added.is_empty() {
            GitPackExtension::SameObjects
        } else {
            let database = self.repo.odb()?;
            let limits = NETWORK_PREFLIGHT_CAPS;
            let byte_limit = || io::Error::from(io::ErrorKind::FileTooLarge);
            if self.objects.len() > limits.objects as usize {
                return Err(byte_limit().into());
            }
            let mut remaining = limits.inflated_bytes;
            for id in &self.objects {
                let size = database.read_header(*id)?.0 as u64;
                if size > limits.object_bytes {
                    return Err(byte_limit().into());
                }
                remaining = remaining.checked_sub(size).ok_or_else(byte_limit)?;
            }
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
        let pack = export_verified_ordinary_objects(
            &self.repo,
            &self.objects,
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
    if roots.retained.len() > MAX_COMMITS
        || roots
            .retained
            .iter()
            .any(|(name, _)| !allows_retained_ref(name))
        || roots.retained.windows(2).any(|pair| pair[0].0 >= pair[1].0)
        || roots
            .retained
            .iter()
            .filter(|(name, _)| resolved_projection(name).is_some())
            .count()
            > additions::MAX_RESOLUTIONS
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

pub(super) fn read_roots(repo: &Repository, dir: &Dir) -> Result<GitHistoryRoots> {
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
    let active = refs.remove(ACTIVE_REF.as_bytes()).ok_or_else(invalid)?;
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
        if kind.is_file() && name.eq_ignore_ascii_case(".DS_Store") {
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
                    | "refs/situate/sync"
                    | RESOLVED_ADDITIONS
            )
        {
            read_loose_refs(repo, &child_dir(dir, &name)?, &path, refs)?;
        } else if kind.is_file() && (path == ACTIVE_REF || allows_retained_ref(path.as_bytes())) {
            let id = repo.find_reference(&path)?.target().ok_or_else(invalid)?;
            if read_file_bounded(dir, &name, 41)?.0 != format!("{id}\n").as_bytes()
                || refs.len() > MAX_COMMITS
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
    let dir = Dir::open_ambient_dir(repo.path(), ambient_authority())?;
    if &read_roots(repo, &dir)? != previous {
        return Err(invalid());
    }
    repo.find_reference(ACTIVE_REF)?.delete()?;
    for (name, _) in &previous.retained {
        let name = std::str::from_utf8(name).map_err(|_| invalid())?;
        repo.find_reference(name)?.delete()?;
    }
    install_staged_refs(repo, roots)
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
    repo.reference(ACTIVE_REF, roots.active, false, "")?;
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

fn validate_closure(
    repo: &Repository,
    roots: &GitHistoryRoots,
    mut deleted: Option<&mut DeletedPreimages>,
) -> Result<(HashMap<Oid, ObjectType>, ResolvedAdditions)> {
    validate_ref_names(roots)?;
    let database = repo.odb()?;
    let mut facts = HashMap::new();
    let mut objects = HashMap::new();
    let mut trees = HashSet::new();
    let mut entries = MAX_TREE_ENTRIES;
    let mut metadata = 16 * 1024 * 1024usize;
    let mut operation_budget = 100_000;
    let mut sides = Vec::new();
    let mut linear_roots = vec![roots.active];
    for (name, target) in &roots.retained {
        if retained_source(name).is_some() {
            linear_roots.push(*target);
        } else {
            let (len, kind) = database.read_header(*target)?;
            if kind != ObjectType::Commit
                || len > MAX_RECORD_BYTES * 2
                || objects.insert(*target, kind).is_some()
            {
                return Err(invalid());
            }
            metadata = metadata.checked_sub(len).ok_or_else(invalid)?;
            let side = additions::Side::read(repo, name, *target)?;
            linear_roots.extend([side.local, side.incoming]);
            sides.push(side);
        }
    }
    for root in linear_roots {
        let mut id = root;
        while !facts.contains_key(&id) {
            if facts.len() + sides.len() >= MAX_COMMITS || objects.contains_key(&id) {
                return Err(invalid());
            }
            let (len, kind) = database.read_header(id)?;
            if kind != ObjectType::Commit || len > MAX_RECORD_BYTES * 2 {
                return Err(invalid());
            }
            let commit = repo.find_commit(id)?;
            let record = Envelope::read(&commit)?;
            metadata = metadata
                .checked_sub(commit.message_bytes().len())
                .ok_or_else(invalid)?;
            let parent = (commit.parent_count() == 1)
                .then(|| commit.parent_id(0))
                .transpose()?;
            if trees.insert(commit.tree_id()) {
                validate_tree(
                    repo,
                    &database,
                    commit.tree_id(),
                    "",
                    0,
                    &mut objects,
                    &mut entries,
                )?;
            }
            if let Fact::Boundary {
                operation, patches, ..
            } = &record.fact
            {
                // An interrupted plan's expected tree never became history.
                // For a completed plan, that tree must be the child's actual tree.
                validate_operation_paths(operation, patches)?;
            }
            if matches!(record.fact, Fact::Completed { .. }) {
                let operation =
                    lineage::completed_with_budget(repo, &commit, &mut operation_budget)?;
                if root == roots.active
                    && let Some(deleted) = deleted.as_deref_mut()
                    && let Some(Operation::Delete { source }) = operation
                {
                    let boundary = commit.parent(0)?;
                    let original = boundary.parent(0)?;
                    if boundary.tree_id() == original.tree_id() {
                        let entry = original.tree()?.get_path(Path::new(&source))?;
                        deleted.insert((entry.id(), entry.filemode_raw()));
                    }
                }
            }
            facts.insert(id, (record.fact, parent));
            objects.insert(id, ObjectType::Commit);
            let Some(parent) = parent else {
                break;
            };
            id = parent;
        }
        if matches!(facts[&root].0, Fact::Boundary { .. }) {
            return Err(invalid());
        }
    }
    for (fact, parent) in facts.values() {
        let parent_fact = parent.map(|id| &facts[&id].0);
        match (fact, parent_fact) {
            (Fact::Change, None) => {}
            (Fact::Completed { .. } | Fact::Interrupted, Some(Fact::Boundary { .. })) => {}
            (Fact::Change | Fact::Observation | Fact::Boundary { .. }, Some(previous))
                if !matches!(previous, Fact::Boundary { .. }) => {}
            _ => return Err(invalid()),
        }
    }
    for (name, target) in &roots.retained {
        let Some(source) = retained_source(name) else {
            continue;
        };
        if facts[target] != (Fact::Change, Some(source)) {
            return Err(invalid());
        }
        validate_migration_tree(repo, source, *target, &mut operation_budget)?;
    }
    let additions = if sides.is_empty() {
        ResolvedAdditions::new()
    } else {
        additions::verify(repo, roots.active, &facts, sides)?
    };
    Ok((objects, additions))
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
    validate_retained_deletes(marker, &deleted)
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

fn validate_tree(
    repo: &Repository,
    database: &Odb<'_>,
    id: Oid,
    prefix: &str,
    depth: usize,
    objects: &mut HashMap<Oid, ObjectType>,
    entries: &mut usize,
) -> Result<()> {
    let (size, kind) = database.read_header(id)?;
    if depth > 64 || size > tree_facts::MAX_TREE_BYTES || kind != ObjectType::Tree {
        return Err(invalid());
    }
    objects.insert(id, ObjectType::Tree);
    let tree = repo.find_tree(id)?;
    *entries = entries.checked_sub(tree.len()).ok_or_else(invalid)?;
    let mut names = HashSet::new();
    let mut previous = None;
    for entry in tree.iter() {
        let name = entry.name()?;
        let mode = entry.filemode_raw();
        let path = format!("{prefix}{name}");
        if path != ".situate" || mode != 0o040000 {
            portable_name(name)?;
        }
        paths::validate_tree_path(&path, mode == 0o040000)?;
        let mut key = name.as_bytes().to_vec();
        key.push(if mode == 0o040000 { b'/' } else { 0 });
        if path.len() > 4096
            || depth == 64
            || !names.insert(sync_name_key(name))
            || previous.as_ref().is_some_and(|prior| prior >= &key)
        {
            return Err(invalid());
        }
        previous = Some(key);
        match mode {
            0o040000 => validate_tree(
                repo,
                database,
                entry.id(),
                &format!("{path}/"),
                depth + 1,
                objects,
                entries,
            )?,
            0o100644 | 0o100755 => {
                let kind = match objects.entry(entry.id()) {
                    std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        *slot.insert(database.read_header(entry.id())?.1)
                    }
                };
                if kind != ObjectType::Blob {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
    }
    Ok(())
}

fn charge_checkout_blob(size: usize, kind: ObjectType, remaining: &mut usize) -> Result<()> {
    if kind != ObjectType::Blob || size > MAX_BLOB_BYTES {
        return Err(invalid());
    }
    *remaining = remaining.checked_sub(size).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::FileTooLarge,
            "Working files exceed their staging budget",
        )
    })?;
    Ok(())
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

pub(super) fn validate_active_tree_size(
    repo: &Repository,
    tree: &Tree<'_>,
    remaining: &mut usize,
) -> Result<()> {
    let database = repo.odb()?;
    for entry in tree.iter() {
        if entry.filemode_raw() == 0o040000 {
            validate_active_tree_size(repo, &repo.find_tree(entry.id())?, remaining)?;
        } else {
            let (size, kind) = database.read_header(entry.id())?;
            charge_checkout_blob(size, kind, remaining)?;
        }
    }
    Ok(())
}

fn validate_retained_deletes(marker: &Dir, deleted: &DeletedPreimages) -> Result<()> {
    let mut entries = MAX_TREE_ENTRIES;
    let mut bytes = MAX_EXPANDED_BYTES;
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
    remaining: &mut usize,
) -> Result<(Oid, i32)> {
    *entries = entries.checked_sub(1).ok_or_else(invalid)?;
    if depth > 64 {
        return Err(invalid());
    }
    let file_type = parent.symlink_metadata(name)?.file_type();
    if file_type.is_file() {
        return working_blob_id(parent, name, remaining);
    }
    if !file_type.is_dir() {
        return Err(invalid());
    }
    let dir = child_dir(parent, name)?;
    let mut children = BTreeMap::new();
    for entry in dir.entries()? {
        let name = entry?.file_name().into_string().map_err(|_| invalid())?;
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
) -> Result<()> {
    let mut matched = 0;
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
        if matches!(location, TreeLocation::Root(marker) if name == marker) {
            let expected = tree.and_then(|tree| tree.get_name(".situate"));
            let marker = child_dir(dir, &name)?;
            let marker_tree = expected
                .as_ref()
                .map(|entry| repo.find_tree(entry.id()))
                .transpose()?;
            match_working_tree(&marker, marker_tree.as_ref(), repo, TreeLocation::Marker)?;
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
            0o040000 => match_working_tree(
                &child_dir(dir, &name)?,
                Some(&repo.find_tree(expected.id())?),
                repo,
                TreeLocation::Content,
            )?,
            mode => match_working_blob(dir, &name, expected.id(), mode)?,
        }
        matched += 1;
    }
    if matched != tree.map_or(0, Tree::len) {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn match_working_blob(dir: &Dir, name: &str, expected: Oid, mode: i32) -> Result<()> {
    if working_blob_id(dir, name, &mut { MAX_BLOB_BYTES })? != (expected, mode) {
        return Err(invalid());
    }
    Ok(())
}

fn working_blob_id(dir: &Dir, name: &str, remaining: &mut usize) -> Result<(Oid, i32)> {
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
    charge_checkout_blob(
        usize::try_from(size).map_err(|_| invalid())?,
        ObjectType::Blob,
        remaining,
    )?;
    let mode = if situate_host::fs::executable(&metadata) {
        0o100755
    } else {
        0o100644
    };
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
    let after = observation::FileStamp::read(&file.metadata()?)?;
    if read != size
        || before != after
        || before != observation::FileStamp::read(&dir.symlink_metadata(name)?)?
    {
        return Err(invalid());
    }
    Ok((
        Oid::from_bytes(&hash.finalize_cd().map_err(|_| invalid())?)?,
        mode,
    ))
}

#[cfg(target_os = "macos")]
mod checkout;
#[cfg(target_os = "macos")]
pub(crate) use checkout::restore_history;

#[cfg(test)]
mod tests;
