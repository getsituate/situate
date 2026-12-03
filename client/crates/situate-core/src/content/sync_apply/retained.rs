use super::{
    Dir, FollowSymlinks, Oid, OpenOptions, Result, Retirement, child_dir, invalid, io,
    read_file_bounded, sync_dir,
};
use crate::content::{ContentError, history_records::MAX_COMMITS, paths};
use cap_fs_ext::OpenOptionsFollowExt;
use std::io::Write;

const DIRECTORY: &str = "sync-retained-files-v1";
const RECORD: &str = "source";
pub(super) const PREVIOUS: &str = "previous";
pub(super) const MAX_PATH_BYTES: usize = 4096;
const MAX_RECORD_BYTES: u64 = (MAX_PATH_BYTES + 42) as u64;

// The retained inode can still be open in an external editor. Its bytes are
// device-local and must not be pruned just because the new revision committed.
pub(super) fn reserve(history: &Dir, source: &Retirement<'_>) -> Result<Dir> {
    let Retirement { path, blob, id } = source;
    paths::validate_portable_path(path)?;
    if path.len() > MAX_PATH_BYTES {
        return Err(invalid());
    }
    let mut builder = cap_std::fs::DirBuilder::new();
    situate_host::fs::private_dir_builder(&mut builder);
    match history.create_dir_with(DIRECTORY, &builder) {
        Ok(()) => sync_dir(history)?,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error.into()),
    }
    let retained = child_dir(history, DIRECTORY)?;
    let name = id.to_string();
    retained.create_dir_with(&name, &builder)?;
    let entry = child_dir(&retained, &name)?;
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    situate_host::fs::private_file_options(&mut options);
    let mut record = entry.open_with(RECORD, &options)?;
    writeln!(record, "{blob}\n{path}")?;
    record.sync_all()?;
    sync_dir(&entry)?;
    sync_dir(&retained)?;
    Ok(entry)
}

fn directory(history: &Dir) -> Result<Option<Dir>> {
    match history.symlink_metadata(DIRECTORY) {
        Ok(metadata) if metadata.is_dir() => Ok(Some(child_dir(history, DIRECTORY)?)),
        Ok(_) => Err(invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn has_capacity(history: &Dir, additional: usize) -> Result<bool> {
    let Some(retained) = directory(history)? else {
        return Ok(additional <= MAX_COMMITS);
    };
    for (index, item) in retained.entries()?.enumerate() {
        item?;
        if index + additional >= MAX_COMMITS {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(in crate::content) fn verify_unchanged(history: &Dir, repo: &git2::Repository) -> Result<()> {
    let Some(retained) = directory(history)? else {
        return Ok(());
    };
    for (index, item) in retained.entries()?.enumerate() {
        let item = item?;
        let name = item.file_name().into_string().map_err(|_| invalid())?;
        let Some(id) = uuid::Uuid::parse_str(&name).ok() else {
            return Err(invalid());
        };
        if index >= MAX_COMMITS
            || id.get_version_num() != 4
            || id.to_string() != name
            || !item.file_type()?.is_dir()
        {
            return Err(invalid());
        }
        let entry = child_dir(&retained, &name)?;
        let (raw, _) = read_file_bounded(&entry, RECORD, MAX_RECORD_BYTES)?;
        let (blob, path) = std::str::from_utf8(&raw)
            .ok()
            .and_then(|line| line.strip_suffix('\n'))
            .and_then(|line| line.split_once('\n'))
            .ok_or_else(invalid)?;
        paths::validate_portable_path(path)?;
        let blob = Oid::from_str(blob)?;
        repo.find_blob(blob)?;
        if super::match_working_blob(&entry, PREVIOUS, blob, 0o100644).is_err() {
            return Err(ContentError::History(
                "native.content.history.syncRetainedFileChanged".into(),
            ));
        }
    }
    Ok(())
}
