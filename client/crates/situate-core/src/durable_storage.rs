use cap_fs_ext::DirExt;
use cap_std::{ambient_authority, fs::Dir};
use situate_host::fs::HostFs;
use situate_host_api::fs::FilesystemHost;
use std::{
    ffi::OsStr,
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

pub(crate) fn device_store_location(root: &Path) -> io::Result<&Path> {
    #[cfg(target_os = "ios")]
    let root = ios_device_store_location(root, &situate_host::fs::documents_directory()?);
    Ok(root)
}

#[cfg(any(target_os = "ios", all(test, unix)))]
fn ios_device_store_location<'a>(root: &'a Path, documents: &Path) -> &'a Path {
    use situate_host_api::fs::ios_path_components;

    ios_path_components(root)
        .strip_prefix(ios_path_components(documents))
        .unwrap_or(root)
}

pub(crate) fn open_workspace_marker(path: &Path) -> io::Result<Dir> {
    open_storage_dir(path)?.open_dir_nofollow(".situate")
}

pub(crate) fn is_git_metadata_component(name: &OsStr) -> bool {
    name.as_encoded_bytes().eq_ignore_ascii_case(b".git")
}

#[cfg(target_os = "ios")]
pub(crate) use situate_host::fs::storage_ancestors;
#[cfg(not(target_os = "ios"))]
pub(crate) fn storage_ancestors(path: &Path) -> io::Result<std::path::Ancestors<'_>> {
    Ok(path.ancestors())
}

pub(crate) fn git_staging_is_independent(canonical: &Path) -> io::Result<bool> {
    if canonical
        .components()
        .any(|component| is_git_metadata_component(component.as_os_str()))
    {
        return Ok(false);
    }
    for ancestor in storage_ancestors(canonical)? {
        if is_sync_storage_boundary(|name| ancestor.join(name).symlink_metadata())? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn is_sync_storage_boundary<T>(
    mut metadata: impl FnMut(&str) -> io::Result<T>,
) -> io::Result<bool> {
    let mut present = |name| match metadata(name) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    };
    if present(".situate")? {
        return Ok(true);
    }
    // HEAD alone can be an ordinary file; Git metadata also has refs, objects or a common directory.
    Ok(present("HEAD")? && (present("refs")? || present("objects")? || present("commondir")?))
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

#[cfg(target_vendor = "apple")]
pub(crate) fn exchange_directories(from: &Dir, to: &Dir, name: &str) -> io::Result<()> {
    exchange_directory_names(from, name, to, name)
}

#[cfg(target_vendor = "apple")]
pub(crate) fn exchange_directory_names(
    from: &Dir,
    old: &str,
    to: &Dir,
    new: &str,
) -> io::Result<()> {
    use std::{ffi::CString, os::fd::AsRawFd};
    let old = CString::new(old)?;
    let new = CString::new(new)?;
    // Both directory handles and the C strings outlive the syscall.
    if unsafe {
        libc::renameatx_np(
            from.as_raw_fd(),
            old.as_ptr(),
            to.as_raw_fd(),
            new.as_ptr(),
            libc::RENAME_SWAP,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn sync_directory(dir: &Dir) -> io::Result<()> {
    HostFs::directory_for_sync(dir)?.sync_all()
}

pub(crate) fn open_sync_storage_parent(path: &Path) -> io::Result<Dir> {
    #[cfg(windows)]
    situate_host::fs::check_cap_std_mutation_path(path)?;
    let dir = Dir::open_ambient_dir(path, ambient_authority())?;
    #[cfg(windows)]
    situate_host::fs::check_cap_std_mutation_dir(&dir)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(unix)]
    #[test]
    fn ios_device_store_location_survives_container_moves_without_adopting_copies() {
        let old = Path::new("/var/mobile/old/Documents");
        let current = Path::new("/private/var/mobile/new/Documents");
        let original = Path::new("/private/var/mobile/old/Documents/Projects/Notes");
        let moved = Path::new("/var/mobile/new/Documents/Projects/Notes");
        let sibling = Path::new("/var/mobile/new/Documents/Other/Notes");
        let location = ios_device_store_location(original, old);
        assert_eq!(location, Path::new("Projects/Notes"));
        assert_eq!(ios_device_store_location(moved, current), location);
        assert_ne!(ios_device_store_location(sibling, current), location);
        for external in [
            original,
            Path::new("/var/mobile/new/Documents-copy/Projects/Notes"),
            Path::new("/provider/Documents/Projects/Notes"),
        ] {
            assert_eq!(ios_device_store_location(external, current), external);
        }
        #[cfg(not(target_os = "ios"))]
        assert_eq!(device_store_location(moved).unwrap(), moved);
    }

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

    #[cfg(windows)]
    #[test]
    fn sync_stores_reject_unc_before_opening_the_share() {
        use crate::{
            sync_mutation_journal::MutationJournal,
            sync_pin::{PinScope, PinStore},
        };
        use uuid::Uuid;

        let id = Uuid::from_u128(0x00112233_4455_4677_8899_aabbccddee01);
        let scope = PinScope {
            binding: id,
            service: [2; 32],
            account: id,
            copy: id,
            device: id,
        };
        for path in [
            r"\\?\UNC\localhost\synthetic-sync-test",
            r"\\localhost\synthetic-sync-test",
        ] {
            let path = Path::new(path);
            assert!(
                matches!(PinStore::open(path, scope), Err(error) if error.kind() == io::ErrorKind::Unsupported)
            );
            assert!(
                matches!(MutationJournal::open(path, id), Err(error) if error.kind() == io::ErrorKind::Unsupported)
            );
        }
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
