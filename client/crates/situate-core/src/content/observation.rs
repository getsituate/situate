use super::*;
use std::collections::{BTreeMap, BTreeSet};

mod external;
use external::Pending;
pub use external::{ExternalObservation, PreparedObservation};

pub(super) fn snapshot_tree(repo: &Repository, dir: &Dir) -> Result<Oid> {
    full_snapshot(repo, dir, None)
}

fn full_snapshot(repo: &Repository, dir: &Dir, pending: Option<&mut Pending>) -> Result<Oid> {
    let mut scan = Scan::new(git2::Index::new()?, pending);
    scan.walk(dir, "", Some(repo))?;
    scan.write_tree(repo)
}

struct Scan<'a> {
    pending: Option<&'a mut Pending>,
    index: git2::Index,
    directories: BTreeSet<String>,
    roots: BTreeSet<String>,
}

impl<'a> Scan<'a> {
    fn new(index: git2::Index, pending: Option<&'a mut Pending>) -> Self {
        Self {
            pending,
            index,
            directories: BTreeSet::new(),
            roots: BTreeSet::new(),
        }
    }

    // Git omits empty directories and stops at nested repositories. When
    // Git cannot enumerate the tree safely, stage admitted files here too.
    fn walk(&mut self, dir: &Dir, prefix: &str, full: Option<&Repository>) -> Result<bool> {
        for entry in dir.entries()? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                if full.is_none() {
                    return Ok(false);
                }
                continue;
            };
            let kind = entry.file_type()?;
            if full.is_none()
                && (name.eq_ignore_ascii_case(".gitattributes")
                    || (name.eq_ignore_ascii_case(".gitignore") && !kind.is_file())
                    || (!prefix.is_empty() && name.eq_ignore_ascii_case(".git"))
                    || (prefix.is_empty() && name.starts_with('!'))
                    || !(kind.is_file() || kind.is_dir() || kind.is_symlink()))
            {
                return Ok(false);
            }
            if prefix == ".situate/" && name != "working-method.md" {
                continue;
            }
            if full.is_none() && !prefix.is_empty() && !kind.is_dir() {
                continue;
            }
            let path = format!("{prefix}{name}");
            if paths::validate_tree_path(&path, kind.is_dir()).is_err()
                || crate::ignored_files::is_ignored(&name)
            {
                if path == ".situate" {
                    return Err(ContentError::InvalidPath);
                }
                if full.is_none() && kind.is_dir() && !prefix.is_empty() {
                    return Ok(false);
                }
                continue;
            }
            if full.is_none() && prefix.is_empty() && name != ".situate" {
                self.roots.insert(name.clone());
            }
            if kind.is_dir() {
                self.directories.insert(path.clone());
                if !self.walk(&child_dir(dir, &name)?, &format!("{path}/"), full)? {
                    return Ok(false);
                }
            } else if let Some(repo) = full
                && kind.is_file()
            {
                self.file(repo, dir, &name, &path)?;
            }
        }
        Ok(true)
    }

    fn file(&mut self, repo: &Repository, dir: &Dir, name: &str, path: &str) -> Result<()> {
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No).nonblock(true);
        let mut file = dir.open_with(name, &options)?;
        let metadata = file.metadata()?;
        let (id, mode) = match &mut self.pending {
            Some(pending) => pending.file(repo, path, &mut file, &metadata)?,
            None => snapshot_open_blob(repo, &mut file)?,
        };
        if FileStamp::read(&metadata)? != FileStamp::read(&dir.symlink_metadata(name)?)? {
            return Err(ContentError::Busy);
        }
        self.index
            .add(&git_worktree::entry(path, &metadata, id, mode))?;
        Ok(())
    }

    fn apply(&mut self, repo: &Repository, root: &Dir, diff: &git2::Diff<'_>) -> Result<()> {
        for delta in diff.deltas() {
            let new = delta.new_file();
            let Some(path) = new
                .path_bytes()
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
            else {
                continue;
            };
            let Ok(parts) = validate_path(path) else {
                continue;
            };
            if parts
                .iter()
                .any(|name| crate::ignored_files::is_ignored(name))
            {
                continue;
            }
            if !matches!(
                new.mode(),
                git2::FileMode::Blob | git2::FileMode::BlobExecutable
            ) {
                if self.index.get_path(Path::new(path), 0).is_some() {
                    self.index.remove(Path::new(path), 0)?;
                }
                continue;
            }
            let (name, parents) = parts.split_last().ok_or(ContentError::InvalidPath)?;
            let mut dir = root.try_clone()?;
            for parent in parents {
                dir = child_dir(&dir, parent)?;
            }
            self.file(repo, &dir, name, path)?;
        }
        Ok(())
    }

    // Git's index omits empty directories. Preserve those legacy entries and use
    // the same non-freshening object writer as single-file edits on Windows.
    fn write_tree(&mut self, repo: &Repository) -> Result<Oid> {
        let mut trees = BTreeMap::new();
        let new_tree = || -> Result<_> {
            Ok(if self.pending.is_some() {
                ScanTree::Pending(BTreeMap::new())
            } else {
                ScanTree::Live(repo.treebuilder(None)?)
            })
        };
        trees.insert(String::new(), new_tree()?);
        for path in &self.directories {
            trees.insert(path.clone(), new_tree()?);
        }
        let insert =
            |trees: &mut BTreeMap<String, ScanTree<'_>>, path: &str, id, mode| -> Result<()> {
                let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
                trees
                    .get_mut(parent)
                    .ok_or(ContentError::InvalidPath)?
                    .insert(name, id, mode)
            };
        for entry in self.index.iter() {
            let path = std::str::from_utf8(&entry.path).map_err(|_| ContentError::InvalidPath)?;
            insert(&mut trees, path, entry.id, entry.mode as i32)?;
        }
        while let Some((path, tree)) = trees.pop_last() {
            let id = match tree {
                ScanTree::Live(mut builder) => git_storage::write_tree(repo, &mut builder)?,
                ScanTree::Pending(entries) => self
                    .pending
                    .as_mut()
                    .ok_or(ContentError::InvalidPath)?
                    .tree(repo, entries)?,
            };
            if path.is_empty() {
                return Ok(id);
            }
            insert(&mut trees, &path, id, 0o040000)?;
        }
        Err(ContentError::InvalidPath)
    }
}

type TreeEntries = BTreeMap<String, (Oid, i32)>;

enum ScanTree<'repo> {
    Live(git2::TreeBuilder<'repo>),
    Pending(TreeEntries),
}

impl ScanTree<'_> {
    fn insert(&mut self, name: &str, id: Oid, mode: i32) -> Result<()> {
        match self {
            Self::Live(builder) => {
                builder.insert(name, id, mode)?;
            }
            Self::Pending(entries) => {
                // Git sorts a directory as if its name ended in a slash.
                let key = if mode == 0o040000 {
                    if entries.contains_key(name) {
                        return Err(ContentError::Busy);
                    }
                    format!("{name}/")
                } else {
                    name.to_owned()
                };
                entries.insert(key, (id, mode));
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct ObservationCache {
    pub durable_head: std::cell::Cell<Option<Oid>>,
    worktree: Option<Worktree>,
}

struct Worktree {
    status: Repository,
    tree: Oid,
    directories: BTreeSet<String>,
    roots: BTreeSet<String>,
}

impl ObservationCache {
    pub fn snapshot(&mut self, repo: &Repository, root: &Dir) -> Result<Oid> {
        self.scan(repo, root, None)
    }

    fn scan(
        &mut self,
        repo: &Repository,
        root: &Dir,
        pending: Option<&mut Pending>,
    ) -> Result<Oid> {
        // A failed observation can leave a partly updated index. Only reuse
        // the index and its tree together after a successful refresh.
        let previous = self.worktree.take();
        let workdir = repo
            .path()
            .parent()
            .and_then(Path::parent)
            .ok_or(ContentError::InvalidPath)?;

        // Plugin histories can be separate from their content directories.
        if same_file::Handle::from_path(workdir)?
            != same_file::Handle::from_file(root.try_clone()?.into_std_file())?
            || repo.path().join("info/attributes").try_exists()?
        {
            return full_snapshot(repo, root, pending);
        }
        let mut worktree = if let Some(cache) = previous {
            cache
        } else {
            let status = git_worktree::open(repo.path(), workdir)?;
            // Plugin data stores keep their refs here but their blobs in the workspace.
            status.set_odb(&repo.odb()?)?;

            Worktree {
                status,
                tree: Oid::ZERO_SHA1,
                directories: BTreeSet::new(),
                roots: BTreeSet::new(),
            }
        };
        let mut scan = Scan::new(worktree.status.index()?, pending);
        if !scan.walk(root, "", None)? {
            return full_snapshot(repo, root, scan.pending);
        }
        let mut options = git_worktree::status_options();
        options.pathspec(WORKING_METHOD_PATH);
        // Literal roots exclude managed state. Include vanished roots for deletions.
        for name in scan.roots.union(&worktree.roots) {
            options.pathspec(name.as_str());
        }
        let diff = worktree
            .status
            .diff_index_to_workdir(Some(&scan.index), Some(&mut options))
            .map_err(io::Error::other)?;
        if diff
            .deltas()
            .any(|delta| delta.status() == git2::Delta::Unreadable)
        {
            return full_snapshot(repo, root, scan.pending);
        }
        if worktree.tree.is_zero()
            || worktree.directories != scan.directories
            || diff.deltas().len() != 0
        {
            // An attached index requires each blob to exist in its owner's ODB.
            // Background scans only have hashes until the writer accepts them.
            if scan.pending.is_some() {
                worktree.status.set_index(&mut git2::Index::new()?)?;
            }
            scan.apply(repo, root, &diff)?;
            if scan.pending.is_some() {
                worktree.status.set_index(&mut scan.index)?;
            }
            worktree.tree = scan.write_tree(repo)?;
        }
        drop(diff);
        let tree = worktree.tree;
        worktree.roots = scan.roots;
        worktree.directories = scan.directories;
        self.worktree = Some(worktree);
        Ok(tree)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FileStamp {
    size: u64,
    modified: std::time::SystemTime,
    identity: Option<(u64, u64, i64, i64, u32)>,
}
impl FileStamp {
    pub fn read(metadata: &cap_std::fs::Metadata) -> Result<Self> {
        if !metadata.is_file() {
            return Err(ContentError::InvalidPath);
        }
        Ok(Self {
            size: metadata.len(),
            modified: metadata.modified()?.into_std(),
            identity: situate_host::fs::file_change_identity(metadata),
        })
    }
    pub fn reusable(&self, other: &Self) -> bool {
        // Reuse requires file identity and change time, not just a restorable modification time.
        self.identity.is_some() && self == other
    }
}

impl ContentStore {
    pub(super) fn sync_observed_history(&self) -> Result<()> {
        let head = crate::content::git_storage::file_head(&self.repo)?
            .peel_to_commit()?
            .id();
        if self.observations.durable_head.get() == Some(head) {
            // Windows sharing restrictions can change even when the revision has not.
            if situate_host::fs::RECHECK_HISTORY_CONTROLS {
                git_storage::sync_controls(&self.history_dir)?;
            }
            return Ok(());
        }
        git_storage::sync_history(&self.history_dir)?;
        self.observations.durable_head.set(Some(head));
        Ok(())
    }

    pub fn observe_listing(&mut self, full: bool) -> Result<Vec<ContentEntry>> {
        let entries = self.list()?;
        if full || self.listing_omits_recorded_entry(&entries)? {
            self.record_external_changes()?;
            if self.listing_omits_recorded_entry(&entries)? {
                return Err(ContentError::Busy);
            }
        } else {
            self.sync_observed_history()?;
        }
        Ok(entries)
    }

    fn listing_omits_recorded_entry(&self, entries: &[ContentEntry]) -> Result<bool> {
        let head = git_storage::file_head(&self.repo)?.peel_to_commit()?.id();
        Ok(self.list_revision(&head.to_string())?.iter().any(|entry| {
            entry.path != ".situate"
                && entries
                    .binary_search_by(|listed| listed.path.cmp(&entry.path))
                    .map_or(true, |index| entries[index] != *entry)
        }))
    }

    /// Retains the exact displayed bytes; identity changes require a full workspace observation.
    pub fn observe_text(&mut self, path: &str) -> Result<TextVersion> {
        self.prepare_observation()?;
        let version = self.read_text(path)?;
        self.record_observed_text(path, &version)?;
        Ok(version)
    }

    /// Resolves and retains a live selection; historical selections remain read-only.
    pub fn observe_reference(
        &mut self,
        reference: &crate::conversation_runtime::ContentReference,
    ) -> Result<
        Option<(
            crate::conversation_runtime::ContentReference,
            String,
            TextVersion,
        )>,
    > {
        if matches!(
            reference,
            crate::conversation_runtime::ContentReference::Historical { .. }
        ) {
            return self.resolve_reference(reference);
        }
        self.prepare_observation()?;
        let selected = self.resolve_reference(reference)?;
        if let Some((_, path, version)) = &selected {
            self.record_observed_text(path, version)?;
        }
        Ok(selected)
    }

    fn record_observed_text(&mut self, path: &str, version: &TextVersion) -> Result<()> {
        if revision_for_text(&version.text)? != version.revision {
            return Err(ContentError::InvalidBase);
        }
        if self.observation_changes_identity(path, version)? {
            // Moved identities must not remain at their old locations in the recorded tree.
            self.record_external_changes()?;
            let tree = crate::content::git_storage::file_head(&self.repo)?
                .peel_to_commit()?
                .tree()?;
            if tree.get_path(Path::new(path)).ok().is_none_or(|entry| {
                !matches!(entry.filemode(), 0o100644 | 0o100755)
                    || entry.id().to_string() != version.revision
            }) {
                return Err(ContentError::History(
                    "native.content.reference.changed".into(),
                ));
            }
        }
        let (dir, name) = self.parent(path)?;
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No).nonblock(true);
        let metadata = dir.open_with(&name, &options)?.metadata()?;
        FileStamp::read(&metadata)?;
        let mode = if situate_host::fs::executable(&metadata) {
            0o100755
        } else {
            0o100644
        };
        let parent = crate::content::git_storage::file_head(&self.repo)?.peel_to_commit()?;
        let blob =
            git_storage::write_object(&self.repo, git2::ObjectType::Blob, version.text.as_bytes())?;
        let tree_id = observed_tree(
            &self.repo,
            Some(&parent.tree()?),
            &validate_path(path)?,
            blob,
            mode,
        )?;
        if tree_id == parent.tree_id() {
            self.sync_observed_history()?;
        } else {
            let head = git_storage::commit(
                &self.repo,
                &self.history_dir,
                &self.repo.find_tree(tree_id)?,
                &[&parent],
                "native.history.externalChanges",
            )?;
            self.observations.durable_head.set(Some(head));
        }
        Ok(())
    }

    fn observation_changes_identity(&self, path: &str, version: &TextVersion) -> Result<bool> {
        let tree = crate::content::git_storage::file_head(&self.repo)?
            .peel_to_commit()?
            .tree()?;
        let entry = match tree.get_path(Path::new(path)) {
            Ok(entry) if matches!(entry.filemode(), 0o100644 | 0o100755) => entry,
            Ok(_) => return Ok(true),
            Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(true),
            Err(error) => return Err(error.into()),
        };
        if !is_markdown(path) || entry.id().to_string() == version.revision {
            return Ok(false);
        }
        let previous = self.repo.find_blob(entry.id())?;
        let previous = std::str::from_utf8(previous.content())
            .ok()
            .map(crate::metadata::inspect);
        let current = crate::metadata::inspect(&version.text);
        let mut previous_tasks: Vec<_> = previous
            .as_ref()
            .into_iter()
            .flat_map(|metadata| metadata.tasks.iter().map(|task| task.id.as_str()))
            .collect();
        let mut current_tasks: Vec<_> = current.tasks.iter().map(|task| task.id.as_str()).collect();
        previous_tasks.sort_unstable();
        current_tasks.sort_unstable();
        Ok(previous_tasks != current_tasks)
    }

    fn prepare_observation(&mut self) -> Result<()> {
        let (_, interrupted) = self.observation_parent()?;
        if interrupted {
            self.record_external_changes()?;
        }
        Ok(())
    }
}

fn observed_tree(
    repo: &Repository,
    tree: Option<&git2::Tree<'_>>,
    parts: &[&str],
    blob: Oid,
    mode: i32,
) -> Result<Oid> {
    let mut builder = repo.treebuilder(tree)?;
    if parts.len() == 1 {
        builder.insert(parts[0], blob, mode)?;
    } else {
        let child = tree
            .and_then(|tree| tree.get_name(parts[0]))
            .filter(|entry| entry.filemode() == 0o040000)
            .map(|entry| repo.find_tree(entry.id()))
            .transpose()?;
        builder.insert(
            parts[0],
            observed_tree(repo, child.as_ref(), &parts[1..], blob, mode)?,
            0o040000,
        )?;
    }
    git_storage::write_tree(repo, &mut builder)
}

#[cfg(all(test, unix))]
mod scan_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_status_tracks_ignored_additions_and_deleted_roots_literally() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        std::fs::create_dir(path.join(".situate")).unwrap();
        let mut store = ContentStore::open(path).unwrap();
        std::fs::write(path.join(".gitignore"), "ignored/\n*.md\n").unwrap();
        std::fs::create_dir(path.join("ignored")).unwrap();
        std::fs::write(path.join("ignored/new.md"), b"one\r\n").unwrap();
        std::fs::write(path.join("[note].md"), b"literal").unwrap();
        std::fs::write(path.join(WORKING_METHOD_PATH), b"instructions").unwrap();
        std::fs::write(path.join(".situate/private"), b"local").unwrap();
        let revision = store.record_external_changes().unwrap();
        assert_eq!(
            store.read_revision("ignored/new.md", &revision).unwrap(),
            b"one\r\n"
        );
        assert_eq!(
            store.read_revision("[note].md", &revision).unwrap(),
            b"literal"
        );
        assert_eq!(
            store.read_revision(WORKING_METHOD_PATH, &revision).unwrap(),
            b"instructions"
        );
        let index = store
            .observations
            .worktree
            .as_ref()
            .unwrap()
            .status
            .index()
            .unwrap();
        assert!(index.get_path(Path::new(".situate/private"), 0).is_none());
        std::fs::write(path.join("ignored/new.md"), b"two\r\n").unwrap();
        let next = store.record_external_changes().unwrap();
        assert_eq!(
            store.read_revision("ignored/new.md", &next).unwrap(),
            b"two\r\n"
        );
        std::fs::remove_dir_all(path.join("ignored")).unwrap();
        std::fs::remove_file(path.join("[note].md")).unwrap();
        let deleted = store.record_external_changes().unwrap();
        assert!(store.read_revision("[note].md", &deleted).is_err());
        assert!(store.read_revision("ignored/new.md", &deleted).is_err());
        assert!(index.get_path(Path::new("ignored/new.md"), 0).is_none());
    }

    #[test]
    fn external_files_keep_raw_bytes_and_ignore_nested_git_controls() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        std::fs::create_dir(path.join(".situate")).unwrap();
        let mut store = ContentStore::open(path).unwrap();
        let disk_index = store.repo.path().join("index");
        std::fs::write(&disk_index, b"not a Git index").unwrap();
        std::fs::write(path.join(".gitignore"), "nested/\n").unwrap();
        std::fs::write(path.join(".gitattributes"), "*.md text eol=lf\n").unwrap();
        std::fs::create_dir_all(path.join("nested/.git")).unwrap();
        std::fs::write(path.join("nested/.git/config"), "private").unwrap();
        std::fs::write(path.join("nested/note.md"), b"one\r\ntwo\r\n").unwrap();
        std::fs::write(path.join(".situate/private"), "private").unwrap();
        let id = store.record_external_changes().unwrap();
        assert_eq!(
            store.read_revision("nested/note.md", &id).unwrap(),
            b"one\r\ntwo\r\n"
        );
        let tree = git_storage::file_head(&store.repo)
            .unwrap()
            .peel_to_tree()
            .unwrap();
        assert!(tree.get_path(Path::new("nested/.git")).is_err());
        assert!(tree.get_path(Path::new(".situate/private")).is_err());
        drop(tree);
        std::fs::write(path.join("nested/note.md"), b"two\r\none\r\n").unwrap();
        let next = store.record_external_changes().unwrap();
        assert_eq!(
            store.read_revision("nested/note.md", &next).unwrap(),
            b"two\r\none\r\n"
        );
        drop(store);
        assert_eq!(
            ContentStore::open(path)
                .unwrap()
                .record_external_changes()
                .unwrap(),
            next
        );
        assert_eq!(std::fs::read(disk_index).unwrap(), b"not a Git index");
    }

    #[test]
    fn replacing_an_indexed_file_with_a_directory_and_back_preserves_empty_trees() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let path = root.path().join("item");
        std::fs::write(&path, "original").unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("child"), "new").unwrap();
        let nested = store.record_external_changes().unwrap();
        assert_eq!(store.read_revision("item/child", &nested).unwrap(), b"new");
        std::fs::remove_file(path.join("child")).unwrap();
        let empty = store.record_external_changes().unwrap();
        let tree = git_storage::file_head(&store.repo)
            .unwrap()
            .peel_to_tree()
            .unwrap();
        assert_eq!(tree.get_name("item").unwrap().filemode(), 0o040000);
        drop(tree);
        std::fs::remove_dir(&path).unwrap();
        assert_ne!(store.record_external_changes().unwrap(), empty);
        std::fs::write(&path, "restored").unwrap();
        let restored = store.record_external_changes().unwrap();
        assert_eq!(store.read_revision("item", &restored).unwrap(), b"restored");
    }

    #[test]
    fn listing_unchanged_paths_does_not_record_unrelated_edits() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        std::fs::write(root.path().join(WORKING_METHOD_PATH), "method").unwrap();
        let path = root.path().join("note.md");
        std::fs::write(&path, "original").unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        let before = store.repo.head().unwrap().target();
        std::fs::write(path, "edited").unwrap();

        assert_eq!(store.observe_listing(false).unwrap().len(), 2);
        assert_eq!(store.repo.head().unwrap().target(), before);
        store.observe_listing(true).unwrap();
        assert_ne!(store.repo.head().unwrap().target(), before);
    }

    #[test]
    fn listing_retries_failed_deletion_publication_before_returning() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let path = root.path().join("note.md");
        std::fs::write(&path, "original").unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        std::fs::remove_file(path).unwrap();

        git_storage::FAIL_REF_SYNC.set(Some(0));
        assert!(store.observe_listing(false).is_err());
        let head = store.repo.head().unwrap().target();
        assert_ne!(store.observations.durable_head.get(), head);
        assert!(store.observe_listing(false).unwrap().is_empty());
        assert_eq!(store.observations.durable_head.get(), head);
    }

    #[test]
    fn listing_a_deletion_ends_the_reference_even_if_identical_bytes_return() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let path = root.path().join("note.md");
        std::fs::write(&path, "original").unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        let reference = store.capture_reference("test", "note.md", None).unwrap();

        std::fs::remove_file(&path).unwrap();
        assert!(store.observe_listing(false).unwrap().is_empty());
        std::fs::write(&path, "original").unwrap();
        drop(store);

        let store = ContentStore::open(root.path()).unwrap();
        assert!(store.resolve_reference(&reference).unwrap().is_none());
    }

    #[test]
    fn selected_versions_are_retained_without_observing_unrelated_files() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        std::fs::write(root.path().join("note.md"), "A").unwrap();
        std::fs::write(root.path().join("other.md"), "original").unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        std::fs::write(root.path().join("note.md"), "B").unwrap();
        std::fs::write(root.path().join("other.md"), "unobserved").unwrap();
        let base = store.observe_text("note.md").unwrap();
        let observed = store.history().unwrap()[0].revision.clone();
        assert_eq!(store.read_revision("note.md", &observed).unwrap(), b"B");
        assert_eq!(
            store.read_revision("other.md", &observed).unwrap(),
            b"original"
        );
        std::fs::write(root.path().join("note.md"), "C").unwrap();
        assert!(matches!(
            store.save("note.md", &base, "D").unwrap(),
            SaveOutcome::Conflict { .. }
        ));
        assert!(
            store
                .file_history("note.md")
                .unwrap()
                .iter()
                .any(|entry| store.read_revision("note.md", &entry.revision).unwrap() == b"C")
        );
        assert_eq!(store.read_revision("note.md", &observed).unwrap(), b"B");
    }

    #[test]
    fn a_second_external_move_cannot_overlay_stale_identity_after_a_full_observation() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let original = format!("{}Original", crate::metadata::new_document());
        let replacement = format!("{}Replacement", crate::metadata::new_document());
        std::fs::write(root.path().join("a.md"), &original).unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        std::fs::rename(root.path().join("a.md"), root.path().join("b.md")).unwrap();
        let stale = store.read_text("b.md").unwrap();
        std::fs::rename(root.path().join("b.md"), root.path().join("c.md")).unwrap();
        std::fs::write(root.path().join("b.md"), &replacement).unwrap();
        assert!(store.record_observed_text("b.md", &stale).is_err());
        let head = store.repo.head().unwrap().target().unwrap().to_string();
        assert_eq!(
            store.read_revision("b.md", &head).unwrap(),
            replacement.as_bytes()
        );
        assert_eq!(
            store.read_revision("c.md", &head).unwrap(),
            original.as_bytes()
        );
        assert!(!store.file_history("c.md").unwrap().is_empty());
    }

    #[test]
    fn observing_a_moved_task_records_its_removal_from_the_other_file() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let source = crate::metadata::new_document();
        let destination = crate::metadata::new_document();
        let task =
            "- [ ] Read <!-- {\"situate-task-id\":\"11111111-1111-4111-8111-111111111111\"} -->\n";
        std::fs::write(root.path().join("source.md"), format!("{source}{task}")).unwrap();
        std::fs::write(root.path().join("destination.md"), &destination).unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        std::fs::write(root.path().join("source.md"), &source).unwrap();
        std::fs::write(
            root.path().join("destination.md"),
            format!("{destination}{task}"),
        )
        .unwrap();
        store.observe_text("destination.md").unwrap();
        let head = store.repo.head().unwrap().target().unwrap().to_string();
        assert_eq!(
            store.read_revision("source.md", &head).unwrap(),
            source.as_bytes()
        );
        assert_eq!(
            store.read_revision("destination.md", &head).unwrap(),
            format!("{destination}{task}").as_bytes()
        );
    }

    #[test]
    fn external_markdown_is_recorded_without_enrichment_even_after_draft_discard() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        let source = "---\nsituate-id: arbitrary metadata\n---\n# New";
        std::fs::write(root.path().join("new.md"), source).unwrap();
        store
            .stage_draft(&Draft {
                path: "new.md".into(),
                base: Some(version(source).unwrap()),
                text: "# Draft".into(),
            })
            .unwrap();
        store.record_external_changes().unwrap();
        store.discard_draft("new.md").unwrap();
        let revision = store.record_external_changes().unwrap();
        assert_eq!(
            store.read_revision("new.md", &revision).unwrap(),
            source.as_bytes()
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("new.md")).unwrap(),
            source
        );
    }

    #[test]
    fn identical_read_retries_failed_history_publication() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        std::fs::write(root.path().join("note.md"), "before").unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        std::fs::write(root.path().join("note.md"), "after").unwrap();
        git_storage::FAIL_REF_SYNC.set(Some(0));
        assert!(store.observe_text("note.md").is_err());
        let head = store.repo.head().unwrap().target().unwrap();
        assert_ne!(store.observations.durable_head.get(), Some(head));
        assert_eq!(store.observe_text("note.md").unwrap().text, "after");
        assert_eq!(store.observations.durable_head.get(), Some(head));
    }

    #[cfg(unix)]
    #[test]
    fn cached_scans_detect_same_size_edits_with_restored_modification_times_and_deletions() {
        use situate_host::unix_test_support::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let path = root.path().join("note.md");
        std::fs::write(&path, "before").unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        store.record_external_changes().unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, "after!").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(modified))
            .unwrap();
        let changed = store.record_external_changes().unwrap();
        assert_eq!(store.read_revision("note.md", &changed).unwrap(), b"after!");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let executable = store.record_external_changes().unwrap();
        assert_ne!(changed, executable);
        let tree = store
            .repo
            .find_commit(Oid::from_str(&executable).unwrap())
            .unwrap()
            .tree()
            .unwrap();
        assert_eq!(
            tree.get_path(Path::new("note.md")).unwrap().filemode(),
            0o100755
        );
        drop(tree);
        std::fs::remove_file(&path).unwrap();
        let deleted = store.record_external_changes().unwrap();
        assert!(store.read_revision("note.md", &deleted).is_err());
        assert!(
            store
                .observations
                .worktree
                .as_ref()
                .unwrap()
                .status
                .index()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn interrupted_operations_are_sealed_without_replaying_or_rebinding() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        std::fs::write(root.path().join("a.txt"), "original").unwrap();
        std::fs::write(root.path().join("note.md"), "note").unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        let reference = store.capture_reference("test", "a.txt", None).unwrap();
        live_references::INTERRUPT.set(1);
        assert!(store.move_entry("a.txt", "b.txt").is_err());
        assert_eq!(store.observe_text("note.md").unwrap().text, "note");
        let head = store.repo.head().unwrap().peel_to_commit().unwrap();
        assert!(matches!(
            history_records::Envelope::read(&head).unwrap().fact,
            history_records::Fact::Interrupted
        ));
        assert_eq!(
            std::fs::read(root.path().join("a.txt")).unwrap(),
            b"original"
        );
        assert!(!root.path().join("b.txt").exists());
        assert!(store.resolve_reference(&reference).is_err());
    }

    #[test]
    fn selected_observation_supports_new_parents_and_directory_replacement() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        std::fs::create_dir(root.path().join("old.md")).unwrap();
        std::fs::write(root.path().join("old.md/child"), "old").unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        std::fs::create_dir_all(root.path().join("new/nested")).unwrap();
        std::fs::write(root.path().join("new/nested/note.md"), "new").unwrap();
        store.observe_text("new/nested/note.md").unwrap();
        std::fs::remove_dir_all(root.path().join("old.md")).unwrap();
        std::fs::write(root.path().join("old.md"), "replacement").unwrap();
        store.observe_text("old.md").unwrap();
        let head = store.history().unwrap()[0].revision.clone();
        assert_eq!(
            store.read_revision("new/nested/note.md", &head).unwrap(),
            b"new"
        );
        assert_eq!(
            store.read_revision("old.md", &head).unwrap(),
            b"replacement"
        );
    }
}
