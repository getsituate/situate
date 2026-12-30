use super::*;
use git2::{ObjectType, Odb, OdbWriter, Tree, TreeBuilder};
use sha1collisiondetection::Sha1CD;

// Retirement requires a reusable change identity and unlink without clearing
// READONLY on hard-linked objects. The Windows host provides neither today.
#[cfg(unix)]
pub(super) mod packing;

// Situate owns this repository and does not run GC. Reusing an immutable object
// must not invoke libgit2's freshening, which can clear READONLY on Windows.
pub(super) fn configure(repo: Repository, directory: &Dir) -> Result<Repository> {
    let path = repo.path().to_path_buf();
    let mut config = repo.config()?.open_level(git2::ConfigLevel::Local)?;
    let enabled = match config.get_bool("core.fsyncObjectFiles") {
        Ok(value) => value,
        Err(error) if error.code() == git2::ErrorCode::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    if !enabled {
        sync_history_file(directory, std::ffi::OsStr::new("config"))?;
        config.set_bool("core.fsyncObjectFiles", true)?;
    }
    drop(config);
    // ODB and ref backends cache this setting when first opened.
    drop(repo);
    Ok(Repository::open_bare(path)?)
}

pub(crate) struct History {
    repo: Repository,
    pub(crate) branch: Option<String>,
}

impl std::ops::Deref for History {
    type Target = Repository;

    fn deref(&self) -> &Repository {
        &self.repo
    }
}

impl History {
    pub(crate) fn ordinary(repo: Repository) -> Self {
        Self { repo, branch: None }
    }

    pub(crate) fn area(repo: Repository, branch: String) -> Self {
        Self {
            repo,
            branch: Some(branch),
        }
    }

    pub(crate) fn current(&self) -> Result<git2::Reference<'_>> {
        if let Some(name) = &self.branch {
            let reference = self.repo.find_reference(name)?;
            if reference.target().is_none() {
                return Err(super::history_records::invalid());
            }
            return Ok(reference);
        }
        file_head(&self.repo)
    }

    pub(crate) fn migration_ref(&self, parent: Oid) -> String {
        match &self.branch {
            Some(name) => format!("{name}-{parent}"),
            None => format!("refs/situate/migrations/plugin-manifests/{parent}"),
        }
    }
}

/// Before the first checkpoint (and in file-only review repositories)
/// main itself holds the files. Afterwards writes advance the file cursor
/// without changing the last completed workspace until every owner is ready.
pub(crate) fn file_head(repo: &Repository) -> Result<git2::Reference<'_>> {
    match repo.find_reference(crate::sync_git_snapshot::FILE_REF) {
        Ok(files) => Ok(files),
        Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(repo.head()?),
        Err(e) => Err(e.into()),
    }
}

/// A failed first checkpoint can leave both names on the same initial
/// file revision. Remove only that redundant cursor, never a later edit.
pub(super) fn resume_initial_checkpoint(repo: &Repository, dir: &Dir) -> Result<()> {
    use crate::sync_git_snapshot::{ACTIVE_REF, FILE_REF};
    let mut files = file_head(repo)?;
    if files.name()? == FILE_REF && files.target() == Some(repo.refname_to_id(ACTIVE_REF)?) {
        super::history_records::Envelope::read(&files.peel_to_commit()?)?;
        files.delete()?;
        sync_controls(dir)?;
    }
    Ok(())
}

pub(crate) fn write_object(repo: &Repository, kind: ObjectType, bytes: &[u8]) -> Result<Oid> {
    let oid = Oid::hash_object(kind, bytes)?;
    let database = repo.odb()?;
    if !database.exists(oid) && database.write(kind, bytes)? != oid {
        return Err(invalid_object());
    }
    Ok(oid)
}

pub(crate) fn write_tree(repo: &Repository, builder: &mut TreeBuilder<'_>) -> Result<Oid> {
    let mut entries = Vec::with_capacity(builder.len());
    builder.filter(|entry| {
        entries.push(entry.to_owned());
        true
    })?;
    // TreeEntry ordering uses Git's directory-aware filename comparator.
    entries.sort();
    let mut bytes = Vec::new();
    for entry in entries {
        write!(bytes, "{:o} ", entry.filemode())?;
        bytes.extend_from_slice(entry.name_bytes());
        bytes.push(0);
        bytes.extend_from_slice(entry.id().as_bytes());
    }
    write_object(repo, ObjectType::Tree, &bytes)
}

pub(super) struct BlobWriter<'odb, 'repo> {
    database: &'odb Odb<'repo>,
    stream: OdbWriter<'odb>,
    hash: Sha1CD,
}

impl<'odb, 'repo> BlobWriter<'odb, 'repo> {
    pub(super) fn new(database: &'odb Odb<'repo>, size: usize) -> Result<Self> {
        let mut hash = Sha1CD::default();
        hash.update(format!("blob {size}\0"));
        Ok(Self {
            database,
            stream: database.writer(size, ObjectType::Blob)?,
            hash,
        })
    }

    pub(super) fn finish(mut self) -> Result<Oid> {
        // Keep collision detection on the reuse path, where libgit2's stream
        // finalizer (and its collision check) deliberately does not run.
        let digest = self.hash.finalize_cd().map_err(|_| invalid_object())?;
        let oid = Oid::from_bytes(&digest)?;
        if !self.database.exists(oid) && self.stream.finalize()? != oid {
            return Err(invalid_object());
        }
        Ok(oid)
    }
}

impl Write for BlobWriter<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.stream.write(bytes)?;
        self.hash.update(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn invalid_object() -> ContentError {
    ContentError::History("native.content.history.invalidObject".into())
}

pub(super) fn commit(
    repo: &History,
    directory: &Dir,
    tree: &Tree<'_>,
    parents: &[&git2::Commit<'_>],
    message: &str,
) -> Result<Oid> {
    let fact = if message == "native.history.externalChanges" {
        super::history_records::Fact::Observation
    } else {
        super::history_records::Fact::Change
    };
    commit_fact(repo, directory, tree, parents, message, fact)
}

pub(super) fn commit_fact(
    repo: &History,
    directory: &Dir,
    tree: &Tree<'_>,
    parents: &[&git2::Commit<'_>],
    summary: &str,
    fact: super::history_records::Fact,
) -> Result<Oid> {
    commit_to_ref(repo, directory, tree, parents, summary, fact, None)
}

pub(super) fn commit_to_ref(
    repo: &History,
    directory: &Dir,
    tree: &Tree<'_>,
    parents: &[&git2::Commit<'_>],
    summary: &str,
    fact: super::history_records::Fact,
    destination: Option<&str>,
) -> Result<Oid> {
    if parents.len() > 1 {
        return Err(super::history_records::invalid());
    }
    let message = super::history_records::Envelope {
        version: 1,
        parent_tree: parents.first().map(|parent| parent.tree_id().to_string()),
        result_tree: tree.id().to_string(),
        fact,
    }
    .message(summary)?;
    let author = Signature::now("Situate", "content@situate.invalid")?;
    let bytes = repo.commit_create_buffer(&author, &author, &message, tree, parents)?;
    let oid = write_object(repo, ObjectType::Commit, &bytes)?;
    sync_objects(directory)?;
    crate::plugins::sync_source_objects(repo)?;
    let name = if let Some(destination) = destination {
        destination.to_owned()
    } else if let Some(branch) = &repo.branch {
        branch.clone()
    } else {
        if parents.is_empty() {
            repo.find_reference("HEAD")?
                .symbolic_target()?
                .ok_or(ContentError::InvalidPath)?
                .to_owned()
        } else {
            file_head(repo)?.name()?.to_owned()
        }
    };
    if repo.branch.is_some()
        && destination.is_none()
        && let Some(parent) = parents.first()
    {
        repo.reference_matching(&name, oid, true, parent.id(), "")?;
    } else {
        repo.reference(
            &name,
            oid,
            destination.is_none() && repo.branch.is_none(),
            &message,
        )?;
    }
    sync_published_ref(directory)?;
    Ok(oid)
}

pub(super) fn sync_published_ref(directory: &Dir) -> Result<()> {
    #[cfg(test)]
    if FAIL_REF_SYNC.with(|failure| match failure.get() {
        Some(0) => {
            failure.set(None);
            true
        }
        Some(remaining) => {
            failure.set(Some(remaining - 1));
            false
        }
        None => false,
    }) {
        return Err(io::Error::other("native.content.history.unavailable").into());
    }
    sync_controls(directory)
}

pub(super) fn sync_history(directory: &Dir) -> Result<()> {
    // An unchanged retry can follow a ref update whose final flush failed.
    sync_objects(directory)?;
    sync_controls(directory)
}

// Only loose objects are written by a checkpoint. Flush the fan-out directories
// even on a retry that reuses objects left by an interrupted first attempt.
pub(crate) fn sync_loose_objects(directory: &Dir) -> Result<()> {
    let objects = child_dir(directory, "objects")?;
    let mut batch = crate::durable_storage::SyncBatch::default();
    for entry in objects.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(name) = name.to_str()
            && name.len() == 2
            && name.bytes().all(|c| c.is_ascii_hexdigit())
        {
            batch.sync_directory(&child_dir(&objects, name)?)?;
        }
    }
    batch.sync_directory(&objects)?;
    batch.sync_directory(directory)?;
    batch.finish()?;
    Ok(())
}

pub(super) fn sync_objects(directory: &Dir) -> Result<()> {
    let mut batch = crate::durable_storage::SyncBatch::default();
    sync_object_directories(&child_dir(directory, "objects")?, &mut batch)?;
    batch.sync_directory(directory)?;
    batch.finish()?;
    Ok(())
}

fn sync_object_directories(
    directory: &Dir,
    batch: &mut crate::durable_storage::SyncBatch,
) -> Result<()> {
    for entry in directory.entries()? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let child = cap_primitives::fs::open_dir_nofollow(
                &directory.try_clone()?.into_std_file(),
                Path::new(&entry.file_name()),
            )?;
            sync_object_directories(&Dir::from_std_file(child), batch)?;
        } else if !kind.is_file() {
            return Err(ContentError::History(
                "native.content.history.unsupportedEntry".into(),
            ));
        }
    }
    // Object bytes were flushed by their creation handle, before publication.
    batch.sync_directory(directory)?;
    Ok(())
}

pub(crate) fn sync_controls(directory: &Dir) -> Result<()> {
    let mut batch = crate::durable_storage::SyncBatch::default();
    for entry in directory.entries()? {
        let entry = entry?;
        if entry.file_name() == "objects" {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let child = cap_primitives::fs::open_dir_nofollow(
                &directory.try_clone()?.into_std_file(),
                Path::new(&entry.file_name()),
            )?;
            sync_tree_in_batch(&Dir::from_std_file(child), &mut batch)?;
        } else if kind.is_file() {
            batch.sync_file(history_file_for_sync(directory, &entry.file_name())?)?;
        } else {
            return Err(ContentError::History(
                "native.content.history.unsupportedEntry".into(),
            ));
        }
    }
    batch.sync_directory(directory)?;
    batch.finish()?;
    Ok(())
}

#[cfg(test)]
thread_local! {
    pub(super) static FAIL_REF_SYNC: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(all(test, target_vendor = "apple"))]
mod sync_tests;
#[cfg(test)]
mod tests;
