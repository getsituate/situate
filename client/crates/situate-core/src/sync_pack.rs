use git2::{Oid, Repository};
use std::{
    fs::File,
    io::{self, Seek, Write},
    path::Path,
};

/// Exports the Git object closure of the given commit IDs, with no external delta bases.
/// The caller must keep these commits retained throughout export. This follows Git
/// ancestry and trees, not application-level references embedded in commit messages.
/// Shallow repositories and empty selections are not supported.
///
/// `private_staging` must be an existing, access-restricted directory controlled by
/// the caller, outside the workspace and repository. Only a successful export returns
/// a file, positioned at byte zero. The temporary file is not published by name and
/// is removed when its last handle closes. Keep the handle only for local processing;
/// the plaintext must not be sent over the network or stored as a workspace artifact.
/// `max_pack_bytes` caps the staged pack, not libgit2's working memory or traversal.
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
        let size = bytes.len() as u64;
        if size > remaining {
            failure = Some(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "Git pack exceeds the staging size limit",
            ));
            return false;
        }
        if let Err(error) = file.write_all(bytes) {
            failure = Some(error);
            return false;
        }
        remaining -= size;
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
