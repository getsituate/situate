use cap_std::fs::Dir;
use std::{fs::File, io, path::Path};

/// Foundation and POSIX can spell the same absolute iOS container path with or without `/private`.
pub fn ios_path_components(path: &Path) -> &Path {
    if path.starts_with("/private/var") {
        path.strip_prefix("/private").expect("checked prefix")
    } else {
        path.strip_prefix("/").unwrap_or(path)
    }
}

pub trait FilesystemHost {
    /// Opens the held directory for synchronization without redirecting through its former path.
    fn directory_for_sync(directory: &Dir) -> io::Result<File>;

    /// Publishes without replacing an existing destination, including an empty directory.
    fn rename_noreplace(from: &Dir, old: &str, to: &Dir, new: &str) -> io::Result<()>;
}
