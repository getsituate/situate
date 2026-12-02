use git2::{Indexer, ObjectType, Oid, Repository, RepositoryInitOptions};
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    path::Path,
};

/// Packs the Git ancestry and trees of a valid set of commit IDs without external
/// delta bases. The caller must keep the commits retained throughout export. This
/// does not follow application-level links in commit messages. Successful export
/// does not establish object integrity or readiness for activation; import must
/// validate independently. Shallow repositories and empty selections are unsupported.
///
/// `private_staging` must be an existing, private, application-owned directory outside
/// the workspace and repository. The caller must keep it and its parent path stable
/// during export; path checks do not protect against concurrent replacement.
/// Only success returns a file, positioned at byte zero. The temporary file is not
/// published by name and is removed when its last handle closes. Keep it only for
/// local processing; do not send plaintext over the network or keep it in the workspace.
/// `max_pack_bytes` limits disk writes, not memory or CPU use. Pack generation may
/// continue after a size refusal or write failure, but no further bytes are staged.
pub fn export_commits(
    source: &Repository,
    workspace_root: &Path,
    roots: &[Oid],
    private_staging: &Path,
    max_pack_bytes: u64,
) -> io::Result<File> {
    if roots.is_empty() || source.is_shallow() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Pack export requires selected commits from a non-shallow repository",
        ));
    }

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

    let mut walk = source.revwalk().map_err(io::Error::other)?;
    for root in roots {
        source
            .find_commit(*root)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        walk.push(*root).map_err(io::Error::other)?;
    }
    let mut builder = source.packbuilder().map_err(io::Error::other)?;
    builder.insert_walk(&mut walk).map_err(io::Error::other)?;

    let mut file = staging_file(&staging)?;
    let mut remaining = max_pack_bytes;
    let mut failure = None;
    let result = builder.foreach(|bytes| {
        // libgit2 1.9.7 can leak uncached deltas on callback abort; drain without writing.
        if failure.is_none() {
            let size = bytes.len() as u64;
            if size > remaining {
                failure = Some(io::Error::new(
                    io::ErrorKind::FileTooLarge,
                    "Git pack exceeds the staging size limit",
                ));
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

/// Owns the private staging directory. Dropping it closes the repository before
/// removing the directory. Do not retain independently opened handles across drop.
pub struct StagedPack {
    repository: Repository,
    _directory: tempfile::TempDir,
}

impl StagedPack {
    pub fn repository(&self) -> &Repository {
        &self.repository
    }
}

/// Indexes exactly one authenticated, decrypted, standalone version 2 SHA-1 Git
/// pack in a fresh bare repository with no populated refs. The caller must supply
/// at least one commit ID and keep `private_staging` private, stable, and outside
/// all live workspaces and repositories. No source repository or alternate ODB
/// is used.
///
/// Every packed object must be a readable commit, tree or blob with its Git
/// dependencies present and correctly typed. Gitlinks are left opaque; commit
/// messages and file contents are not interpreted as application records.
///
/// The byte limit bounds received pack data written to disk. Packs also have a
/// fixed limit of 1,000,000 object entries, checked before libgit2 indexes them.
/// Neither limit bounds inflated object size, memory use or CPU time; the byte
/// limit excludes index, repository and filesystem allocation overhead. Staging
/// is temporary, not a crash recovery mechanism. This does not authenticate
/// ciphertext, check workspace compatibility, reconcile history, or activate
/// data in a workspace.
pub fn import_commits(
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
    if &header[..8] != b"PACK\0\0\0\x02" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported Git pack header",
        ));
    }
    let object_count = u32::from_be_bytes(header[8..].try_into().unwrap());
    if object_count > 1_000_000 {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "Git pack exceeds the object count limit",
        ));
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
    let mut indexer = Indexer::new(None, &repository.path().join("objects/pack"), 0o600, false)
        .map_err(io::Error::other)?;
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
        indexer.write_all(&buffer[..size]).map_err(invalid_pack)?;
        remaining -= size as u64;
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
                for entry in tree.iter() {
                    let kind = match entry.filemode_raw() {
                        0o040000 => ObjectType::Tree,
                        0o100644 | 0o100755 | 0o120000 => ObjectType::Blob,
                        0o160000 => continue,
                        _ => return Err(git2::Error::from_str("Unsupported Git tree entry mode")),
                    };
                    require(entry.id(), kind)?;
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

#[cfg(test)]
mod tests;
