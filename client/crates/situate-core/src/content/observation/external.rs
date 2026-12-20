use super::*;
use same_file::Handle;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[cfg(test)]
mod tests;

/// One worker's private status index. Preparation never writes Git objects or refs.
#[derive(Default)]
pub struct ExternalObservation {
    previous: Option<Arc<Attempt>>,
    cache: ObservationCache,
}

struct Attempt {
    binding: Binding,
    published: AtomicBool,
}

#[derive(PartialEq, Eq)]
struct Binding {
    path: PathBuf,
    root: Handle,
    marker: Handle,
    history: Handle,
    drafts: Handle,
    lock: Handle,
}

impl Binding {
    fn open(path: &Path) -> Result<(Self, Dir)> {
        let root = Dir::open_ambient_dir(path, ambient_authority())?;
        let marker = child_dir(&root, ".situate")?;
        let mut options = OpenOptions::new();
        options.read(true).nonblock(true).follow(FollowSymlinks::No);
        let lock = marker.open_with("content.lock", &options)?;
        if !lock.metadata()?.is_file() {
            return Err(ContentError::InvalidPath);
        }
        let binding = Self {
            path: path.to_owned(),
            root: Handle::from_file(root.try_clone()?.into_std_file())?,
            history: Handle::from_file(child_dir(&marker, "history.git")?.into_std_file())?,
            drafts: Handle::from_file(child_dir(&marker, "drafts")?.into_std_file())?,
            marker: Handle::from_file(marker.into_std_file())?,
            lock: Handle::from_file(lock.into_std())?,
        };
        Ok((binding, root))
    }

    fn check(&self, repo: &Repository) -> Result<()> {
        if self.history != Handle::from_path(repo.path())?
            || self.history != Handle::from_path(repo.commondir())?
            || Self::open(&self.path)?.0 != *self
        {
            return Err(ContentError::Busy);
        }
        Ok(())
    }
}

pub struct PreparedObservation {
    attempt: Arc<Attempt>,
    head: Oid,
    tree: Oid,
    pending: Pending,
}

impl ExternalObservation {
    /// Scan an already admitted workspace outside the writer guard. Dropping the
    /// result is safe; the next scan discards any unacknowledged index entries.
    pub fn prepare(&mut self, root: &Path) -> Result<PreparedObservation> {
        let (binding, dir) = Binding::open(root)?;
        let history = child_dir(&child_dir(&dir, ".situate")?, "history.git")?;
        sync_apply::require_no_interrupted_apply(&history)?;
        reject_links(&history)?;
        let history_path = root.join(".situate").canonicalize()?.join("history.git");
        let repo = Repository::open_bare(&history_path)?;
        crate::plugins::bind_source_history(&repo, &history_path)?;
        binding.check(&repo)?;
        let head = git_storage::file_head(&repo)?.peel_to_commit()?.id();
        if !self.previous.take().is_some_and(|prior| {
            prior.published.load(Ordering::Acquire) && prior.binding == binding
        }) {
            self.cache = ObservationCache::default();
        }
        let mut pending = Pending::default();
        let tree = self.cache.scan(&repo, &dir, Some(&mut pending))?;
        binding.check(&repo)?;
        let attempt = Arc::new(Attempt {
            binding,
            published: AtomicBool::new(false),
        });
        self.previous = Some(attempt.clone());
        Ok(PreparedObservation {
            attempt,
            head,
            tree,
            pending,
        })
    }
}

#[derive(Default)]
pub(super) struct Pending {
    files: Vec<(String, Oid, i32)>,
    trees: Vec<(Oid, Vec<u8>)>,
}

impl Pending {
    pub(super) fn file(
        &mut self,
        repo: &Repository,
        path: &str,
        file: &mut cap_std::fs::File,
        metadata: &cap_std::fs::Metadata,
    ) -> Result<(Oid, i32)> {
        let stamp = FileStamp::read(metadata)?;
        let mut hash = sha1collisiondetection::Sha1CD::default();
        hash.update(format!("blob {}\0", stamp.size));
        if io::copy(&mut (&mut *file).take(stamp.size), &mut hash)? != stamp.size
            || file.read(&mut [0])? != 0
            || FileStamp::read(&file.metadata()?)? != stamp
        {
            return Err(ContentError::Busy);
        }
        let id = Oid::from_bytes(&hash.finalize_cd().map_err(|_| history_records::invalid())?)?;
        let mode = if situate_host::fs::executable(metadata) {
            0o100755
        } else {
            0o100644
        };
        if !repo.odb()?.exists(id) {
            self.files.push((path.to_owned(), id, mode));
        }
        Ok((id, mode))
    }

    pub(super) fn tree(&mut self, repo: &Repository, entries: TreeEntries) -> Result<Oid> {
        // Encode before taking the writer guard. Reinserting a large directory
        // into a live tree builder also looks up every unchanged child in Git.
        let mut bytes = Vec::new();
        for (key, (id, mode)) in entries {
            let name = key.trim_end_matches('/');
            write!(bytes, "{mode:o} {name}\0")?;
            bytes.extend_from_slice(id.as_bytes());
        }
        let id = Oid::hash_object(git2::ObjectType::Tree, &bytes)?;
        if !repo.odb()?.exists(id) {
            self.trees.push((id, bytes));
        }
        Ok(id)
    }

    fn write(self, store: &ContentStore) -> Result<()> {
        for (path, id, mode) in self.files {
            let (dir, name) = store.parent(&path)?;
            if snapshot_blob(&store.repo, &dir, &name)? != (id, mode) {
                return Err(ContentError::Busy);
            }
        }
        for (id, bytes) in self.trees {
            if git_storage::write_object(&store.repo, git2::ObjectType::Tree, &bytes)? != id {
                return Err(history_records::invalid());
            }
        }
        Ok(())
    }
}

impl ContentStore {
    /// Publish under the workspace writer guard. Retry a stale (`Busy`) result
    /// with a fresh scan. `false` means the file revision did not change.
    pub fn record_observation(&mut self, candidate: PreparedObservation) -> Result<bool> {
        let PreparedObservation {
            attempt,
            head,
            tree,
            pending,
        } = candidate;
        let check = || -> Result<()> {
            attempt.binding.check(&self.repo)?;
            self.validate_location(&attempt.binding.path)?;
            if git_storage::file_head(&self.repo)?.peel_to_commit()?.id() != head {
                return Err(ContentError::Busy);
            }
            Ok(())
        };
        check()?;
        let (parent, interrupted) = self.observation_parent()?;
        if parent.id() != head {
            return Err(ContentError::Busy);
        }
        pending.write(self)?;
        check()?;
        let id = if interrupted {
            self.seal_interruption(&parent, tree)?
        } else {
            self.publish_snapshot(parent, tree, "native.history.externalChanges")?
        };
        attempt.published.store(true, Ordering::Release);
        Ok(id != head)
    }
}
