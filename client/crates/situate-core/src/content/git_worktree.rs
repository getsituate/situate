use cap_std::fs::Metadata;
use git2::{DiffOptions, IndexEntry, IndexTime, Oid, Repository};
use std::path::Path;

/// Attach only this handle. Never install a .git link, change the user's
/// repository configuration or use their index for a workspace observation.
pub(crate) fn open(git_dir: &Path, workdir: &Path) -> Result<Repository, git2::Error> {
    let repo = Repository::open_bare(git_dir)?;
    repo.set_config(&git2::Config::new()?)?;
    repo.set_index(&mut git2::Index::new()?)?;
    repo.set_workdir(workdir, false)?;
    Ok(repo)
}

/// Git ignore rules are not Situate's ownership policy. Each owner admits
/// paths separately and reads the bytes to stage through no-follow handles.
pub(crate) fn status_options() -> DiffOptions {
    let mut options = DiffOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(true)
        .recurse_ignored_dirs(true)
        .include_unreadable(true)
        .ignore_submodules(true)
        .skip_binary_check(true)
        .include_typechange(true)
        .disable_pathspec_match(true)
        // Windows has no reliable change time for same-size edits.
        .include_unmodified(cfg!(windows));
    options
}

pub(crate) fn entry(path: &str, file: &Metadata, id: Oid, mode: i32) -> IndexEntry {
    #[cfg(unix)]
    let (ctime, mtime, dev, ino, uid, gid) = {
        use cap_std::fs::MetadataExt;
        (
            IndexTime::new(file.ctime() as i32, file.ctime_nsec() as u32),
            IndexTime::new(file.mtime() as i32, file.mtime_nsec() as u32),
            file.rdev() as u32,
            file.ino() as u32,
            file.uid(),
            file.gid(),
        )
    };
    #[cfg(not(unix))]
    let (ctime, mtime, dev, ino, uid, gid) =
        (IndexTime::new(0, 0), IndexTime::new(0, 0), 0, 0, 0, 0);
    IndexEntry {
        path: path.as_bytes().to_vec(),
        id,
        mode: mode as u32,
        ctime,
        mtime,
        dev,
        ino,
        uid,
        gid,
        file_size: file.len() as u32,
        flags: 0,
        flags_extended: 0,
    }
}
