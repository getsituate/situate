use super::*;
use crate::{
    content::RevisionReader,
    plugins::portable::{Projection, Records},
    sync_git_snapshot::WORKSPACE_MESSAGE,
};
use git2::{Oid, Repository};
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
};

const UNAVAILABLE: &str = "native.content.history.unavailable";

fn unavailable(_: impl std::fmt::Display) -> String {
    UNAVAILABLE.into()
}

// Reuse the decoder's validated temporary repository for ContentStore's
// operation and rename checks. No checkout or permanent refs are needed.
struct Branch<'a> {
    repo: &'a Repository,
    tree: Oid,
    parents: Vec<Oid>,
    head: Oid,
    migrations: Vec<Oid>,
}

impl Branch<'_> {
    fn open(
        &self,
        id: &str,
        projection: Projection,
    ) -> Result<(Records, tempfile::TempDir), String> {
        Records::read_source_view(self.repo, self.tree, &self.parents, id, projection)
            .map_err(unavailable)
    }
}

fn repository(package: &Path) -> Result<crate::content::git_storage::History, String> {
    crate::plugins::portable::area::repository(&package.join(".situate/history.git"))
        .map_err(unavailable)
}

pub(crate) fn package_tip(root: &Path, id: &str) -> Result<String, String> {
    let repo = repository(&history_path(root, id)?)?;
    repo.current()
        .map_err(unavailable)?
        .peel_to_commit()
        .map(|commit| commit.id().to_string())
        .map_err(unavailable)
}

pub(crate) fn follows(root: &Path, id: &str, head: &str, active: &str) -> Result<bool, String> {
    let repo = repository(&history_path(root, id)?)?;
    repo.graph_descendant_of(
        Oid::from_str(head).map_err(unavailable)?,
        Oid::from_str(active).map_err(unavailable)?,
    )
    .map_err(unavailable)
}

pub(crate) fn checkpoint(root: &Path) -> Result<Option<(Repository, Oid)>, String> {
    let marker = crate::durable_storage::open_workspace_marker(root).map_err(unavailable)?;
    if optional_child(&marker, "history.git")
        .map_err(unavailable)?
        .is_none()
    {
        return Ok(None);
    }
    crate::content::GitHistoryReader::open(root).map_err(unavailable)?;
    let repo = Repository::open_bare(root.join(".situate/history.git")).map_err(unavailable)?;
    let tip = crate::workspace_history::local_tip(&repo).map_err(unavailable)?;
    Ok(tip.map(|tip| (repo, tip)))
}

// Only checkpoint edges carry package ownership. A file commit or another
// package in the shared object database cannot authorize a source read.
fn visit<T>(
    root: &Path,
    id: &str,
    mut inspect: impl FnMut(Branch<'_>) -> Result<Option<T>, String>,
) -> Result<Option<T>, String> {
    let Some(incarnation) = folder::existing_incarnation(root, id)? else {
        return Ok(None);
    };
    let Some((repo, tip)) = checkpoint(root)? else {
        return Ok(None);
    };
    let mut pending = VecDeque::from([tip]);
    let mut seen = HashSet::new();
    let mut trees = HashSet::new();
    while let Some(next) = pending.pop_front() {
        if !seen.insert(next) {
            continue;
        }
        let commit = repo.find_commit(next).map_err(unavailable)?;
        if commit.message_bytes() != WORKSPACE_MESSAGE.as_bytes() || commit.parent_count() == 0 {
            return Err(UNAVAILABLE.into());
        }
        let mut sources = Vec::new();
        let mut branches = 0;
        for parent in commit.parent_ids().take(commit.parent_count() - 1) {
            let candidate = repo.find_commit(parent).map_err(unavailable)?;
            if candidate.message_bytes() == WORKSPACE_MESSAGE.as_bytes() {
                if branches == 2 || !sources.is_empty() {
                    return Err(UNAVAILABLE.into());
                }
                branches += 1;
                pending.push_back(parent);
            } else {
                sources.push(parent);
            }
        }
        let tree = commit
            .tree()
            .and_then(|tree| tree.get_path(Path::new(".situate/plugins")))
            .map_err(unavailable)?;
        if tree.filemode_raw() != 0o040000 {
            return Err(UNAVAILABLE.into());
        }
        if !trees.insert((tree.id(), sources.clone())) {
            continue;
        }
        let Some((head, migrations)) =
            Records::source_roots(&repo, tree.id(), id, &incarnation).map_err(unavailable)?
        else {
            continue;
        };
        if !sources.contains(&head) || !migrations.iter().all(|id| sources.contains(id)) {
            return Err(UNAVAILABLE.into());
        }
        let branch = Branch {
            repo: &repo,
            tree: tree.id(),
            parents: sources,
            head,
            migrations,
        };
        if let Some(result) = inspect(branch)? {
            if folder::existing_incarnation(root, id)?.as_ref() != Some(&incarnation) {
                return Err(UNAVAILABLE.into());
            }
            return Ok(Some(result));
        }
    }
    if folder::existing_incarnation(root, id)?.as_ref() != Some(&incarnation) {
        return Err(UNAVAILABLE.into());
    }
    Ok(None)
}

pub(crate) fn retained(
    root: &Path,
    id: &str,
    revision: &str,
) -> Result<(Records, tempfile::TempDir), String> {
    open_retained(root, id, revision, Projection::Transport)
}

fn open_retained(
    root: &Path,
    id: &str,
    revision: &str,
    projection: Projection,
) -> Result<(Records, tempfile::TempDir), String> {
    if !valid_id(id) || !valid_revision(revision) {
        return Err(UNAVAILABLE.into());
    }
    let oid = Oid::from_str(revision).map_err(unavailable)?;
    let mut checked = HashSet::new();
    visit(root, id, |branch| {
        let retained = oid == branch.head || branch.migrations.contains(&oid);
        if !retained
            && (!checked.insert(branch.head)
                || !branch.repo.odb().map_err(unavailable)?.exists(oid)
                || !branch
                    .repo
                    .graph_descendant_of(branch.head, oid)
                    .map_err(unavailable)?)
        {
            return Ok(None);
        }
        let (records, view) = branch.open(id, projection)?;
        repository(view.path())?
            .find_commit(oid)
            .map_err(unavailable)?;
        Ok(Some((records, view)))
    })?
    .ok_or_else(|| UNAVAILABLE.into())
}

fn in_mirror(repo: &crate::content::git_storage::History, revision: &str) -> Result<bool, String> {
    let oid = Oid::from_str(revision).map_err(unavailable)?;
    let head = repo
        .current()
        .map_err(unavailable)?
        .peel_to_commit()
        .map_err(unavailable)?
        .id();
    if head == oid {
        return Ok(true);
    }
    if !repo.odb().map_err(unavailable)?.exists(oid) {
        return Ok(false);
    }
    if repo.graph_descendant_of(head, oid).map_err(unavailable)? {
        return Ok(true);
    }
    let commit = repo.find_commit(oid).map_err(unavailable)?;
    if commit.parent_count() != 1 {
        return Ok(false);
    }
    let parent = commit.parent_id(0).map_err(unavailable)?;
    let name = repo.migration_ref(parent);
    match repo.find_reference(&name) {
        Ok(reference) if reference.target() == Some(oid) => {
            crate::content::git_snapshot::validate_manifest_migration(repo, parent, oid)
                .map_err(unavailable)?;
            Ok(head == parent
                || repo
                    .graph_descendant_of(head, parent)
                    .map_err(unavailable)?)
        }
        Ok(_) => Ok(false),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(false),
        Err(error) => Err(unavailable(error)),
    }
}

pub(super) struct Reader {
    pub store: RevisionReader,
    package: PathBuf,
    _projection: Option<tempfile::TempDir>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static HISTORY_OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Reader {
    pub fn open(root: &Path, id: &str, revision: &str) -> Result<Self, String> {
        #[cfg(test)]
        HISTORY_OPENS.set(HISTORY_OPENS.get() + 1);
        let package = history_path(root, id)?;
        let store = RevisionReader::open(&package.join("code"), &package.join(".situate"))
            .map_err(|e| e.to_string())?;
        // The local selector can advance before the next checkpoint.
        if in_mirror(&repository(&package)?, revision)? {
            return Ok(Self {
                store,
                package,
                _projection: None,
            });
        }
        let (_, projection) = open_retained(root, id, revision, Projection::Local)?;
        let package = projection.path().to_path_buf();
        let store = RevisionReader::open(&package.join("code"), &package.join(".situate"))
            .map_err(unavailable)?;
        Ok(Self {
            store,
            package,
            _projection: Some(projection),
        })
    }

    fn files(&self, revision: &str) -> Result<BTreeMap<String, (Oid, i32)>, String> {
        let entries = self.store.list(revision).map_err(unavailable)?;
        if entries.len() > MAX_FILES {
            return Err(PluginError::TooLarge.to_string());
        }
        let repo = repository(&self.package)?;
        let tree = repo
            .find_commit(Oid::from_str(revision).map_err(unavailable)?)
            .and_then(|c| c.tree())
            .map_err(unavailable)?;
        let mut result = BTreeMap::new();
        for entry in entries.into_iter().filter(|e| !e.is_directory) {
            source_path(&entry.path).map_err(|e| e.to_string())?;
            let item = tree.get_path(Path::new(&entry.path)).map_err(unavailable)?;
            result.insert(entry.path, (item.id(), item.filemode_raw()));
        }
        Ok(result)
    }
}

pub(super) fn changes(
    root: &Path,
    id: &str,
    before: &str,
    after: &str,
) -> Result<Vec<crate::content::RevisionChange>, String> {
    use crate::content::{RevisionChange, RevisionChangeStatus::*};
    let local = open_history(root, id)?;
    let repo = repository(&history_path(root, id)?)?;
    if in_mirror(&repo, before)? && in_mirror(&repo, after)? {
        return local
            .changes_between_revisions(before, after)
            .map_err(|e| e.to_string());
    }
    let incarnation = folder::existing_incarnation(root, id)?.ok_or(UNAVAILABLE)?;
    drop(local);
    let old = Reader::open(root, id, before)?.files(before)?;
    let mut new = Reader::open(root, id, after)?.files(after)?;
    if folder::existing_incarnation(root, id)?.as_ref() != Some(&incarnation) {
        return Err("native.plugins.stateConflict".into());
    }
    let mut changes = Vec::new();
    for (path, previous) in old {
        let status = match new.remove(&path) {
            Some(current) if previous == current => continue,
            Some(_) => Modified,
            None => Deleted,
        };
        changes.push(RevisionChange { path, status });
    }
    changes.extend(new.into_keys().map(|path| RevisionChange {
        path,
        status: Added,
    }));
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(changes)
}

pub(super) fn history(
    root: &Path,
    id: &str,
    path: Option<&str>,
) -> Result<Vec<HistoryEntry>, String> {
    let local = open_history(root, id)?;
    let mut entries = match path {
        Some(path) => local.file_history(path),
        None => local.history(),
    }
    .map_err(|e| e.to_string())?;
    let mut emitted: HashSet<_> = entries.iter().map(|e| e.revision.clone()).collect();
    let mut covered = None;
    visit::<()>(root, id, |branch| {
        let covered = match &mut covered {
            Some(known) => known,
            None => {
                let revisions = if path.is_some() {
                    local
                        .history()
                        .map_err(unavailable)?
                        .into_iter()
                        .map(|e| e.revision)
                        .collect()
                } else {
                    emitted.clone()
                };
                covered.insert(revisions)
            }
        };
        if covered.contains(&branch.head.to_string()) {
            return Ok(None);
        }
        let (_, projection) = branch.open(id, Projection::Local)?;
        let package = projection.path();
        let store =
            ContentStore::open_existing_history(&package.join("code"), &package.join(".situate"))
                .map_err(unavailable)?;
        let full = store.history().map_err(unavailable)?;
        covered.extend(full.iter().map(|e| e.revision.clone()));
        let branch = match path {
            Some(path) => store.file_history(path).map_err(unavailable)?,
            None => full,
        };
        entries.extend(
            branch
                .into_iter()
                .filter(|e| emitted.insert(e.revision.clone())),
        );
        Ok(None)
    })?;
    Ok(entries)
}
