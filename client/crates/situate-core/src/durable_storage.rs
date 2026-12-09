use cap_fs_ext::DirExt;
use cap_std::{ambient_authority, fs::Dir};
use situate_host::fs::HostFs;
use situate_host_api::fs::FilesystemHost;
use std::{
    io,
    path::{Component, Path},
};

pub(crate) use situate_host::fs::SyncBatch;
#[cfg(all(test, target_vendor = "apple"))]
pub(crate) use situate_host::fs::testing;

pub(crate) fn open_storage_dir(path: &Path) -> io::Result<Dir> {
    let (anchor, tail) = situate_host::fs::storage_root(path)?;
    open_beneath_storage_anchor(&anchor, tail)
}

pub(crate) fn open_workspace_marker(path: &Path) -> io::Result<Dir> {
    open_storage_dir(path)?.open_dir_nofollow(".situate")
}

fn open_beneath_storage_anchor<'a>(
    anchor: &Path,
    tail: impl Iterator<Item = Component<'a>>,
) -> io::Result<Dir> {
    let mut dir = Dir::open_ambient_dir(anchor, ambient_authority())?;
    for component in tail {
        let Component::Normal(name) = component else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        dir = dir.open_dir_nofollow(name)?;
    }
    Ok(dir)
}

pub(crate) fn rename_noreplace(from: &Dir, old: &str, to: &Dir, new: &str) -> io::Result<()> {
    HostFs::rename_noreplace(from, old, to, new)
}

pub(crate) fn sync_directory(dir: &Dir) -> io::Result<()> {
    HostFs::directory_for_sync(dir)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(unix)]
    #[test]
    fn trusted_anchor_can_be_an_alias_but_descendants_cannot_escape() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("container");
        fs::create_dir_all(home.join("Documents/Workspace")).unwrap();
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        let alias = tmp.path().join("alias");
        symlink(&home, &alias).unwrap();
        symlink(&outside, home.join("Documents/Redirected")).unwrap();

        let workspace =
            open_beneath_storage_anchor(&alias, Path::new("Documents/Workspace").components())
                .unwrap();
        workspace.write("saved", b"inside").unwrap();
        assert_eq!(
            fs::read(home.join("Documents/Workspace/saved")).unwrap(),
            b"inside"
        );
        for path in ["Documents/Redirected", "../outside"] {
            assert!(open_beneath_storage_anchor(&alias, Path::new(path).components()).is_err());
        }
        assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
    }

    #[test]
    fn nofollow_directory_can_be_synced() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("data")).unwrap();
        let root = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
        let dir = Dir::from_std_file(
            cap_primitives::fs::open_dir_nofollow(&root.into_std_file(), Path::new("data"))
                .unwrap(),
        );
        dir.write("saved", b"contents").unwrap();
        let sync_handle = HostFs::directory_for_sync(&dir)
            .unwrap_or_else(|error| panic!("Opening directory sync handle failed: {error:?}"));
        sync_handle
            .sync_all()
            .unwrap_or_else(|error| panic!("Flushing directory sync handle failed: {error:?}"));
        sync_directory(&dir).unwrap();
    }
}
