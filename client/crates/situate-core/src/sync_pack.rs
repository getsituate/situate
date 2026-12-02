use git2::{Oid, Repository};
use std::{
    fs::File,
    io::{self, Seek, Write},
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

#[cfg(test)]
mod tests;
