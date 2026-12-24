use std::{
    ffi::c_void,
    fs::{DirBuilder, File, Metadata, OpenOptions},
    io,
    os::fd::AsRawFd,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};
use situate_host_api::sync_storage::SyncStorageHost;

pub struct Host;

fn require_no_acl(file: &File) -> io::Result<()> {
    const ACL_TYPE_EXTENDED: i32 = 0x100;
    unsafe extern "C" {
        fn acl_get_fd_np(fd: i32, kind: i32) -> *mut c_void;
        fn acl_free(acl: *mut c_void) -> i32;
    }
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED) };
    if !acl.is_null() {
        unsafe { acl_free(acl) };
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(code)
            if code == rustix::io::Errno::NOENT.raw_os_error()
                || code == rustix::io::Errno::NOTSUP.raw_os_error() =>
        {
            Ok(())
        }
        _ => Err(error),
    }
}

fn private(file: &File, metadata: &Metadata, kind_ok: bool) -> io::Result<()> {
    if kind_ok
        && metadata.mode() & 0o077 == 0
        && metadata.uid() == rustix::process::geteuid().as_raw()
    {
        require_no_acl(file)
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

fn has_acl_grant(file: &File) -> io::Result<bool> {
    use std::ptr::null_mut;

    const ACL_TYPE_EXTENDED: libc::c_int = 0x100;
    const ACL_FIRST_ENTRY: libc::c_int = 0;
    const ACL_NEXT_ENTRY: libc::c_int = -1;
    const ACL_EXTENDED_DENY: libc::c_int = 2;
    unsafe extern "C" {
        fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut c_void;
        fn acl_get_entry(acl: *mut c_void, id: libc::c_int, entry: *mut *mut c_void)
        -> libc::c_int;
        fn acl_get_tag_type(entry: *mut c_void, tag: *mut libc::c_int) -> libc::c_int;
        fn acl_free(acl: *mut c_void) -> libc::c_int;
    }
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED) };
    if acl.is_null() {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ENOENT | libc::ENOTSUP) => Ok(false),
            _ => Err(error),
        };
    }
    let result = (|| {
        let mut id = ACL_FIRST_ENTRY;
        loop {
            let mut entry = null_mut();
            if unsafe { acl_get_entry(acl, id, &mut entry) } != 0 {
                let error = io::Error::last_os_error();
                // Darwin returns EINVAL at the end of a valid ACL.
                return if error.raw_os_error() == Some(libc::EINVAL) {
                    Ok(false)
                } else {
                    Err(error)
                };
            }
            let mut tag = 0;
            if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if tag != ACL_EXTENDED_DENY {
                return Ok(true);
            }
            id = ACL_NEXT_ENTRY;
        }
    })();
    unsafe { acl_free(acl) };
    result
}

impl SyncStorageHost for Host {
    type ObjectId = u64;
    type ChangeStamp = (u64, u64, i64, i64, u32);

    fn change_stamp(file: &File) -> io::Result<Self::ChangeStamp> {
        let metadata = file.metadata()?;
        Ok((
            metadata.dev(),
            metadata.ino(),
            metadata.ctime(),
            metadata.ctime_nsec(),
            metadata.mode(),
        ))
    }

    fn exchange_directories(
        from: &cap_std::fs::Dir,
        old: &str,
        to: &cap_std::fs::Dir,
        new: &str,
    ) -> io::Result<()> {
        rustix::fs::renameat_with(from, old, to, new, rustix::fs::RenameFlags::EXCHANGE)?;
        Ok(())
    }

    fn identity(file: &File) -> io::Result<(u64, Self::ObjectId)> {
        let metadata = file.metadata()?;
        Ok((metadata.dev(), metadata.ino()))
    }

    fn available_bytes(directory: &File) -> io::Result<u64> {
        let stat = rustix::fs::fstatfs(directory)?;
        Ok(stat.f_bavail.saturating_mul(u64::from(stat.f_bsize)))
    }

    fn check_install_ancestor(file: &File) -> io::Result<()> {
        let metadata = file.metadata()?;
        if (metadata.uid() != rustix::process::geteuid().as_raw() && metadata.uid() != 0)
            || metadata.mode() & 0o022 != 0
            || has_acl_grant(file)?
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }

    fn check_install_destination(file: &File) -> io::Result<()> {
        if file.metadata()?.uid() != rustix::process::geteuid().as_raw() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
        if unsafe { libc::fstatfs(file.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let flags = unsafe { stat.assume_init() }.f_flags;
        if flags & (libc::MNT_LOCAL | libc::MNT_IGNORE_OWNERSHIP) as u32 != libc::MNT_LOCAL as u32 {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(())
    }

    fn open_install_child(parent: &cap_std::fs::Dir, name: &str) -> io::Result<cap_std::fs::Dir> {
        situate_host_posix::fs::open_workspace_stage(parent, name)
    }

    fn lock_reconstruction(
        _app_root: &cap_std::fs::Dir,
        stage: &cap_std::fs::Dir,
    ) -> io::Result<File> {
        let lock = stage.try_clone()?.into_std_file();
        let metadata = lock.metadata()?;
        if metadata.mode() & 0o077 != 0
            || metadata.uid() != rustix::process::geteuid().as_raw()
            || has_acl_grant(&lock)?
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        lock.try_lock().map_err(io::Error::from)?;
        Ok(lock)
    }

    fn check_directory(directory: &File) -> io::Result<()> {
        let metadata = directory.metadata()?;
        private(
            directory,
            &metadata,
            metadata.is_dir() && metadata.mode() & 0o700 == 0o700,
        )
    }

    fn check_record(file: &File) -> io::Result<()> {
        let metadata = file.metadata()?;
        private(file, &metadata, metadata.is_file() && metadata.nlink() == 1)
    }

    fn open_directory(path: &Path) -> io::Result<File> {
        let dir = File::from(open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        Self::check_directory(&dir)?;
        Ok(dir)
    }

    fn create_directory(path: &Path) -> io::Result<()> {
        DirBuilder::new().mode(0o700).create(path)
    }

    fn open_record(path: &Path) -> io::Result<File> {
        let file = File::from(open(
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        Self::check_record(&file)?;
        Ok(file)
    }

    fn create_record(path: &Path) -> io::Result<File> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        Self::check_record(&file)?;
        Ok(file)
    }

    fn lock_stage(parent: &Path) -> io::Result<File> {
        let lock = Self::open_directory(parent)?;
        flock(&lock, FlockOperation::NonBlockingLockExclusive)?;
        Ok(lock)
    }
}
