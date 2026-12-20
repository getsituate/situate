use git2::{Indexer, ObjectType, Oid, PackBuilder, Repository, RepositoryInitOptions, TreeEntry};
use situate_sync_protocol::AuthenticatedPack;
use std::{
    cell::Cell,
    collections::HashSet,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

mod decode;
mod materialize;
mod ordinary_writer;
mod preflight;
mod worker;

pub(crate) use decode::decode_authenticated_packs;
pub use decode::{DecodedPack, DecodedPackObject, decode_authenticated_pack};
pub(crate) use materialize::materialize_decoded_packs;
pub use materialize::{MaterializedPack, materialize_decoded_pack};
mod graph;

// Independent fixtures share the process's single authenticated decoder slot.
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn decode_fixture() -> std::sync::MutexGuard<'static, ()> {
    static DECODER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    DECODER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) use ordinary_writer::{
    copy_local_objects, export_selected_objects, export_verified_ordinary_objects,
    export_workspace_ranges,
};
pub use preflight::{PackObjectKind, PackPreflight, PackPreflightLimits, preflight_ordinary_pack};
pub use worker::{preflight_authenticated_pack_isolated, run_pack_preflight_worker};

fn write_loose_header(mut output: impl Write, kind: PackObjectKind, bytes: u64) -> io::Result<()> {
    let name = match kind {
        PackObjectKind::Commit => "commit",
        PackObjectKind::Tree => "tree",
        PackObjectKind::Blob => "blob",
    };
    write!(output, "{name} {bytes}\0")
}

/// Total private pack storage available to one workspace transfer.
pub const WORKSPACE_STORAGE_BYTES: u64 = 1_000_000_000;

const MAX_PACK_OBJECTS: usize = 1_000_000;
const PACK_V2: &[u8; 8] = b"PACK\0\0\0\x02";
pub(crate) const NETWORK_PREFLIGHT_CAPS: PackPreflightLimits = PackPreflightLimits {
    pack_bytes: 64 * 1024 * 1024,
    objects: 100_000,
    object_bytes: 64 * 1024 * 1024,
    inflated_bytes: 256 * 1024 * 1024,
};

#[cfg(target_os = "macos")]
pub(crate) fn clamp_network_limits(limits: PackPreflightLimits) -> PackPreflightLimits {
    PackPreflightLimits {
        pack_bytes: limits.pack_bytes.min(NETWORK_PREFLIGHT_CAPS.pack_bytes),
        objects: limits.objects.min(NETWORK_PREFLIGHT_CAPS.objects),
        object_bytes: limits.object_bytes.min(NETWORK_PREFLIGHT_CAPS.object_bytes),
        inflated_bytes: limits
            .inflated_bytes
            .min(NETWORK_PREFLIGHT_CAPS.inflated_bytes),
    }
}

/// Packs the Git ancestry and trees of a valid set of commit IDs without external
/// delta bases. The caller must keep the commits retained throughout export. This
/// does not follow application-level links in commit messages. Successful export
/// does not establish object integrity or readiness for activation; import must
/// validate independently. Shallow repositories and empty selections are unsupported.
///
/// `private_staging` must be an existing, private, application-owned directory outside
/// the workspace and repository. The caller must keep it and its parent path stable
/// during export; path checks do not protect against concurrent replacement.
/// Only success returns a reader, positioned at byte zero. The temporary file is not
/// published by name and is removed when its last handle closes. Keep it only for
/// local processing; do not send plaintext over the network or keep it in the workspace.
/// Exports share the import limit of 1,000,000 object entries. `max_pack_bytes`
/// limits pack bytes staged, not memory or CPU use. Pack generation may continue
/// after a byte limit refusal or write failure, but no further bytes are staged.
pub fn export_commits(
    source: &Repository,
    workspace_root: &Path,
    roots: &[Oid],
    private_staging: &Path,
    max_pack_bytes: u64,
) -> io::Result<LocalPack> {
    if roots.is_empty() || source.is_shallow() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Pack export requires selected commits from a non-shallow repository",
        ));
    }

    let staging = export_staging(source, workspace_root, private_staging)?;
    let mut walk = source.revwalk().map_err(io::Error::other)?;
    for root in roots {
        source
            .find_commit(*root)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        walk.push(*root).map_err(io::Error::other)?;
    }
    let mut builder = source.packbuilder().map_err(io::Error::other)?;
    builder.insert_walk(&mut walk).map_err(io::Error::other)?;
    stage_export(builder, &staging, max_pack_bytes, MAX_PACK_OBJECTS).map(LocalPack)
}

pub(crate) fn export_staging(
    source: &Repository,
    workspace_root: &Path,
    private_staging: &Path,
) -> io::Result<PathBuf> {
    let staging = private_staging.canonicalize()?;
    let protected = [
        Some(workspace_root),
        Some(source.path()),
        Some(source.commondir()),
        source.workdir(),
    ]
    .into_iter()
    .flatten()
    .map(same_file::Handle::from_path)
    .collect::<io::Result<Vec<_>>>()?;
    // Compare directory identities so case aliases cannot bypass the check.
    for ancestor in staging.ancestors() {
        if protected.contains(&same_file::Handle::from_path(ancestor)?) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Pack staging must be outside the workspace and source repository",
            ));
        }
    }

    Ok(staging)
}

/// Private pack produced by the local exporter. The reader cannot modify the file.
#[derive(Debug)]
pub struct LocalPack(File);

impl Read for LocalPack {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Seek for LocalPack {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

fn stage_export(
    mut builder: PackBuilder<'_>,
    staging: &Path,
    max_pack_bytes: u64,
    max_pack_objects: usize,
) -> io::Result<File> {
    if builder.object_count() > max_pack_objects {
        return Err(pack_object_limit());
    }
    let mut file = staging_file(staging)?;
    let mut remaining = max_pack_bytes;
    let mut failure = None;
    let result = builder.foreach(|bytes| {
        // libgit2 1.9.7 can leak uncached deltas on callback abort; drain without writing.
        if failure.is_none() {
            let size = bytes.len() as u64;
            if size > remaining {
                failure = Some(pack_size_limit());
            } else if let Err(error) = file.write_all(bytes) {
                failure = Some(error);
            } else {
                remaining -= size;
            }
        }
        true
    });
    if let Some(error) = failure {
        return Err(error);
    }
    result.map_err(io::Error::other)?;
    file.rewind()?;
    Ok(file)
}

fn staging_file(directory: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        // Require unlink to succeed before the file can receive plaintext.
        let (file, path) = tempfile::NamedTempFile::new_in(directory)?.into_parts();
        path.close()?;
        Ok(file)
    }
    #[cfg(not(unix))]
    tempfile::tempfile_in(directory)
}

/// Owns the private staging directory. Drop closes the repository and attempts
/// to remove the directory. Cleanup is best effort, and a process crash can leave
/// plaintext behind. Do not retain independently opened handles across drop.
pub struct StagedPack {
    repository: Repository,
    _directory: tempfile::TempDir,
}

// Only packs generated locally from selected, hash-checked objects have
// this type. Never index a downloaded pack or accept a peer's index here.
pub(crate) fn index_local_pack(repo: &Repository, mut pack: LocalPack) -> io::Result<()> {
    let mut indexer = Indexer::new(None, &repo.path().join("objects/pack"), 0o600, false)
        .map_err(io::Error::other)?;
    io::copy(&mut pack, &mut indexer)?;
    indexer.commit().map_err(invalid_pack)?;
    repo.odb()
        .and_then(|db| db.refresh())
        .map_err(io::Error::other)
}

impl StagedPack {
    pub(crate) fn for_review(private: &Path) -> io::Result<Self> {
        let directory = tempfile::tempdir_in(private)?;
        let repository = Repository::init_opts(
            directory.path(),
            RepositoryInitOptions::new()
                .bare(true)
                .external_template(false),
        )
        .map_err(io::Error::other)?;
        Ok(Self {
            repository,
            _directory: directory,
        })
    }

    pub fn repository(&self) -> &Repository {
        &self.repository
    }
}

/// Preflights a pack matched to its authenticated manifest descriptor, using
/// the private file written during assembly. Consumes the handle without
/// invoking libgit2. Deltas and network indexing remain unsupported: these
/// limits do not bound libgit2's memory, CPU time, or disk overhead.
pub fn preflight_authenticated_pack(
    pack: AuthenticatedPack,
    limits: PackPreflightLimits,
) -> io::Result<PackPreflight> {
    let byte_length = pack.byte_length();
    let (_, summary) = prepare_ordinary_pack(pack, byte_length, limits)?;
    Ok(summary)
}

fn prepare_ordinary_pack<R: Read + Seek>(
    pack: R,
    byte_length: u64,
    limits: PackPreflightLimits,
) -> io::Result<(R, PackPreflight)> {
    let (mut pack, limits) = bind_ordinary_pack(pack, byte_length, limits)?;
    let summary = preflight_ordinary_pack(&mut pack, limits)?;
    pack.rewind()?;
    Ok((pack, summary))
}

fn bind_ordinary_pack<R: Read + Seek>(
    mut pack: R,
    byte_length: u64,
    mut limits: PackPreflightLimits,
) -> io::Result<(R, PackPreflightLimits)> {
    if byte_length > limits.pack_bytes {
        return Err(pack_size_limit());
    }
    if pack.seek(SeekFrom::End(0))? != byte_length {
        return Err(invalid_pack("Git pack length does not match the manifest"));
    }
    limits.pack_bytes = byte_length;
    limits.objects = limits.objects.min(MAX_PACK_OBJECTS as u32);
    // libgit2 decodes entry lengths through unsigned long, which is 32-bit on Windows.
    limits.object_bytes = limits.object_bytes.min(u64::from(u32::MAX));
    pack.rewind()?;
    Ok((pack, limits))
}

/// Indexes one locally generated standalone version 2 SHA-1 Git pack in a fresh
/// bare repository with no populated refs. The caller must supply at least one
/// commit ID and keep `private_staging` private, stable, and outside all live
/// workspaces and repositories. No source repository or alternate ODB is used.
///
/// Every packed object must be a readable commit, tree or blob with its Git
/// dependencies present and correctly typed. Trees must have unique entry names
/// in Git order. Gitlinks are left opaque; commit messages and file contents are
/// not interpreted as application records.
///
/// The byte limit bounds received pack data written to disk, not index,
/// repository or filesystem allocation overhead. The header may declare up to
/// 1,000,000 entries, and ingestion stops if the actual count exceeds the
/// declaration. libgit2 can inflate an object before reporting it through the
/// progress callback and can resolve deltas in `commit`. Neither limit bounds
/// expansion, memory or CPU time. Only packs produced by the local exporter
/// are accepted. This does not check workspace compatibility, reconcile history,
/// or activate data in a workspace.
pub fn import_commits(
    mut pack: LocalPack,
    roots: &[Oid],
    private_staging: &Path,
    max_pack_bytes: u64,
) -> io::Result<StagedPack> {
    pack.rewind()?;
    index_commits(pack, roots, private_staging, max_pack_bytes)
}

fn index_commits(
    mut pack: impl Read,
    roots: &[Oid],
    private_staging: &Path,
    max_pack_bytes: u64,
) -> io::Result<StagedPack> {
    if roots.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Pack import requires selected commits",
        ));
    }

    let mut header = [0; 12];
    let mut remaining = max_pack_bytes
        .checked_sub(header.len() as u64)
        .ok_or_else(pack_size_limit)?;
    pack.read_exact(&mut header)?;
    if &header[..8] != PACK_V2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported Git pack header",
        ));
    }
    let object_count = u32::from_be_bytes(header[8..].try_into().unwrap()) as usize;
    if object_count > MAX_PACK_OBJECTS {
        return Err(pack_object_limit());
    }

    let directory = tempfile::tempdir_in(private_staging.canonicalize()?)?;
    let repository = Repository::init_opts(
        directory.path(),
        RepositoryInitOptions::new()
            .bare(true)
            .external_template(false),
    )
    .map_err(io::Error::other)?;
    // The indexer's connectivity check also requires submodule targets. Check
    // typed dependencies below instead, with no ODB supplied to resolve deltas.
    let received = Cell::new(0);
    let mut indexer = Indexer::new(None, &repository.path().join("objects/pack"), 0o600, false)
        .map_err(io::Error::other)?;
    indexer.progress(|progress| {
        // Unlike indexed_objects, received_objects includes unresolved deltas.
        let count = progress.received_objects();
        received.set(count);
        count <= object_count
    });
    indexer.write_all(&header).map_err(invalid_pack)?;
    let mut buffer = [0; 16 * 1024];
    loop {
        let limit = remaining.saturating_add(1).min(buffer.len() as u64) as usize;
        let size = match pack.read(&mut buffer[..limit]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if size == 0 {
            break;
        }
        if size as u64 > remaining {
            return Err(pack_size_limit());
        }
        indexer.write_all(&buffer[..size]).map_err(|error| {
            if received.get() > object_count {
                invalid_pack("Git pack contains more objects than declared")
            } else {
                invalid_pack(error)
            }
        })?;
        remaining -= size as u64;
    }
    if received.get() != object_count {
        return Err(invalid_pack(
            "Git pack contains fewer objects than declared",
        ));
    }
    indexer.commit().map_err(invalid_pack)?;
    validate_pack(&repository, roots).map_err(invalid_pack)?;
    Ok(StagedPack {
        repository,
        _directory: directory,
    })
}

fn pack_size_limit() -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        "Git pack exceeds the staging size limit",
    )
}

fn pack_object_limit() -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        "Git pack exceeds the object count limit",
    )
}

fn invalid_pack(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

fn validate_pack(repository: &Repository, roots: &[Oid]) -> Result<(), git2::Error> {
    let odb = repository.odb()?;
    let require = |id, kind| {
        if odb.read_header(id)?.1 != kind {
            return Err(git2::Error::from_str("Unexpected Git object type"));
        }
        Ok(())
    };
    for &root in roots {
        require(root, ObjectType::Commit)?;
    }

    // Checking every object and its direct edges verifies dependency closure
    // without recursing or inflating a shared object for each incoming edge.
    let mut result = Ok(());
    let scan = odb.foreach(|&id| {
        result = (|| {
            let object = repository.find_object(id, None)?;
            if let Some(commit) = object.as_commit() {
                require(commit.tree_id(), ObjectType::Tree)?;
                for parent in commit.parent_ids() {
                    require(parent, ObjectType::Commit)?;
                }
            } else if let Some(tree) = object.as_tree() {
                let mut names = HashSet::new();
                let mut previous = None;
                for entry in tree.iter() {
                    let name = entry.name_bytes();
                    if matches!(name, b"." | b"..") || name.contains(&b'/') {
                        return Err(git2::Error::from_str("Invalid Git tree entry name"));
                    }
                    if !names.insert(name.to_vec()) {
                        return Err(git2::Error::from_str("Duplicate Git tree entry name"));
                    }
                    if let Some(prior) = previous.as_ref()
                        && !tree_sort_key(prior).lt(tree_sort_key(&entry))
                    {
                        return Err(git2::Error::from_str("Git tree entries are out of order"));
                    }
                    match entry.filemode_raw() {
                        0o040000 => require(entry.id(), ObjectType::Tree)?,
                        0o100644 | 0o100755 | 0o120000 => require(entry.id(), ObjectType::Blob)?,
                        0o160000 => (),
                        _ => return Err(git2::Error::from_str("Unsupported Git tree entry mode")),
                    }
                    previous = Some(entry);
                }
            } else if object.kind() != Some(ObjectType::Blob) {
                return Err(git2::Error::from_str("Unsupported Git pack object type"));
            }
            Ok(())
        })();
        result.is_ok()
    });
    result.and(scan)
}

fn tree_sort_key<'a>(entry: &'a TreeEntry<'_>) -> impl Iterator<Item = u8> + 'a {
    // Git compares directories as though their names end in '/'; all other
    // entries, including gitlinks, compare as though their names end in NUL.
    let suffix = if entry.filemode_raw() == 0o040000 {
        b'/'
    } else {
        0
    };
    entry.name_bytes().iter().copied().chain([suffix])
}

#[cfg(test)]
mod tests;
