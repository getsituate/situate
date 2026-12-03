use super::{
    history_records::{Envelope, Fact, MAX_COMMITS, MAX_RECORD_BYTES, Operation},
    *,
};
use crate::{
    ignored_files::is_ignored,
    sync_git_snapshot::{ACTIVE_REF, CapturedGitHistory, GitHistoryRoots, retained_source},
    sync_pack::export_verified_ordinary_objects,
};
use git2::{ObjectType, Odb, Tree};
use sha1collisiondetection::Sha1CD;
use std::collections::{BTreeMap, HashSet};

const MAX_TREE_ENTRIES: usize = 1_000_000;

pub(crate) use super::history_records::invalid;

impl ContentStore {
    /// Captures only the writer's Git history under its ownership lock. The caller
    /// must keep external editors and Git writers quiescent and supply the enclosing
    /// workspace root (also for separate stores). Rechecks are not atomic snapshots.
    /// Open a closed store with [`ContentStore::open_existing_history`] to avoid
    /// recording changes as a side effect of open. Capture refuses unobserved
    /// changes and unsupported paths (including non-ASCII names). Drafts and
    /// other stores under `.situate` are not included.
    pub fn capture_git_history(
        &self,
        workspace_root: &Path,
        private_staging: &Path,
        max_pack_bytes: u64,
    ) -> Result<CapturedGitHistory> {
        export_history(
            &self.root,
            &self.history_dir,
            &self.repo,
            read_roots(&self.repo, &self.history_dir)?,
            workspace_root,
            private_staging,
            max_pack_bytes,
        )
    }

    /// Selects roots from the active writer, without opening another ContentStore
    /// or recording external changes. Verify the selection again with the same
    /// owner after exporting the pack without holding the writer's mutex.
    pub fn select_git_history(&self, workspace: &Path) -> Result<GitHistorySelection> {
        self.check_capture_binding(workspace)?;
        let roots = read_roots(&self.repo, &self.history_dir)?;
        Ok(GitHistorySelection {
            workspace: workspace.to_path_buf(),
            root: self.root.try_clone()?,
            history_dir: self.history_dir.try_clone()?,
            repo: Repository::open_bare(workspace.join(".situate/history.git"))?,
            roots,
        })
    }

    pub fn git_selection_is_current(&self, selection: &GitHistorySelection) -> Result<bool> {
        self.check_capture_binding(&selection.workspace)?;
        Ok(dir_identity(&selection.root)? == dir_identity(&self.root)?
            && dir_identity(&selection.history_dir)? == dir_identity(&self.history_dir)?
            && selection.roots == read_roots(&self.repo, &self.history_dir)?)
    }

    fn check_capture_binding(&self, workspace: &Path) -> Result<()> {
        let root = Dir::open_ambient_dir(workspace, ambient_authority())?;
        let marker = child_dir(&root, ".situate")?;
        let history = child_dir(&marker, "history.git")?;
        let drafts = child_dir(&marker, "drafts")?;
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        situate_host::fs::nonblocking_file_options(&mut options);
        let lock = marker.open_with("content.lock", &options)?.into_std();
        if dir_identity(&root)? != dir_identity(&self.root)?
            || dir_identity(&marker)? != dir_identity(&self.marker)?
            || dir_identity(&history)? != dir_identity(&self.history_dir)?
            || dir_identity(&drafts)? != dir_identity(&self.drafts)?
            || !lock.metadata()?.is_file()
            || same_file::Handle::from_file(lock)?
                != same_file::Handle::from_file(self._ownership.0.try_clone()?)?
        {
            return Err(invalid());
        }
        Ok(())
    }
}

/// A read-only selection from an owning ContentStore. The caller must revalidate
/// the source and reject a stale selection; observing the tree is not a filesystem snapshot.
pub struct GitHistorySelection {
    workspace: PathBuf,
    root: Dir,
    history_dir: Dir,
    repo: Repository,
    roots: GitHistoryRoots,
}

impl GitHistorySelection {
    pub fn export(
        &self,
        private_staging: &Path,
        max_pack_bytes: u64,
    ) -> Result<CapturedGitHistory> {
        export_history(
            &self.root,
            &self.history_dir,
            &self.repo,
            self.roots.clone(),
            &self.workspace,
            private_staging,
            max_pack_bytes,
        )
    }
}

fn dir_identity(dir: &Dir) -> Result<same_file::Handle> {
    Ok(same_file::Handle::from_file(
        dir.try_clone()?.into_std_file(),
    )?)
}

fn export_history(
    root: &Dir,
    history_dir: &Dir,
    repo: &Repository,
    roots: GitHistoryRoots,
    workspace_root: &Path,
    private_staging: &Path,
    max_pack_bytes: u64,
) -> Result<CapturedGitHistory> {
    let parent = private_staging.canonicalize()?;
    let identity = dir_identity(root)?;
    for ancestor in parent.ancestors() {
        if same_file::Handle::from_path(ancestor)? == identity {
            return Err(invalid());
        }
    }
    if roots != read_roots(repo, history_dir)? {
        return Err(invalid());
    }
    let mut objects: Vec<_> = validate_closure(repo, &roots)?.into_keys().collect();
    objects.sort_unstable();
    let tree = repo.find_commit(roots.active)?.tree()?;
    match_working_tree(root, Some(&tree), repo, TreeLocation::Root(".situate"))?;
    let ids = roots
        .commit_ids()
        .map(|id| id.as_bytes().try_into().map_err(|_| invalid()))
        .collect::<Result<Vec<[u8; 20]>>>()?;
    let pack = export_verified_ordinary_objects(
        repo,
        workspace_root,
        &objects,
        &ids,
        &parent,
        max_pack_bytes,
    )?;
    match_working_tree(root, Some(&tree), repo, TreeLocation::Root(".situate"))?;
    if roots != read_roots(repo, history_dir)? {
        return Err(invalid());
    }
    Ok(CapturedGitHistory { roots, pack })
}

pub(crate) fn validate_ref_names(roots: &GitHistoryRoots) -> Result<()> {
    if roots.retained.len() > MAX_COMMITS
        || roots
            .retained
            .iter()
            .any(|(name, _)| retained_source(name).is_none())
        || roots.retained.windows(2).any(|pair| pair[0].0 >= pair[1].0)
    {
        return Err(invalid());
    }
    Ok(())
}

fn read_roots(repo: &Repository, dir: &Dir) -> Result<GitHistoryRoots> {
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
            && (path == ACTIVE_REF || retained_source(path.as_bytes()).is_some())
        {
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

pub(crate) fn install_staged_refs(repo: &Repository, roots: &GitHistoryRoots) -> Result<()> {
    let mut objects = validate_closure(repo, roots)?;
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
    Ok(())
}

fn validate_closure(
    repo: &Repository,
    roots: &GitHistoryRoots,
) -> Result<HashMap<Oid, ObjectType>> {
    validate_ref_names(roots)?;
    let database = repo.odb()?;
    let mut facts = HashMap::new();
    let mut objects = HashMap::new();
    let mut trees = HashSet::new();
    let mut entries = MAX_TREE_ENTRIES;
    let mut metadata = 16 * 1024 * 1024usize;
    let mut operation_budget = 100_000;
    for root in roots.commit_ids() {
        let mut id = root;
        while !facts.contains_key(&id) {
            if facts.len() >= MAX_COMMITS {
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
                lineage::completed_with_budget(repo, &commit, &mut operation_budget)?;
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
        let source = retained_source(name).ok_or_else(invalid)?;
        if facts[target] != (Fact::Change, Some(source)) {
            return Err(invalid());
        }
        let from = repo.find_commit(source)?.tree()?;
        let to = repo.find_commit(*target)?.tree()?;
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
            &mut operation_budget,
        )?;
    }
    Ok(objects)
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

fn portable_name(name: &str) -> Result<()> {
    // This profile does not infer a cross-filesystem Unicode or short-name alias.
    if !name.is_ascii()
        || name.len() > 255
        || name.contains(['<', '>', '"', '|', '?', '*', '~', '/'])
        || is_ignored(name)
    {
        return Err(invalid());
    }
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or_default().trim_end();
    if matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        || ["com", "lpt"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|tail| tail.len() == 1 && tail.as_bytes()[0].is_ascii_digit())
        })
    {
        return Err(invalid());
    }
    Ok(())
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
        portable_name(name)?;
        let path = format!("{prefix}{name}");
        let mode = entry.filemode_raw();
        paths::validate_tree_path(&path, mode == 0o040000)?;
        let mut key = name.as_bytes().to_vec();
        key.push(if mode == 0o040000 { b'/' } else { 0 });
        if path.len() > 4096
            || depth == 64
            || !names.insert(name.to_ascii_lowercase())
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

#[derive(Clone, Copy)]
enum TreeLocation<'a> {
    Root(&'a str),
    Marker,
    Content,
}

fn match_working_tree(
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

fn match_working_blob(dir: &Dir, name: &str, expected: Oid, mode: i32) -> Result<()> {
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
    if situate_host::fs::executable(&metadata) != (mode == 0o100755) {
        return Err(invalid());
    }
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
        || Oid::from_bytes(&hash.finalize_cd().map_err(|_| invalid())?)? != expected
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod checkout;
#[cfg(target_os = "macos")]
pub(crate) use checkout::restore_history;

#[cfg(test)]
mod tests;
