use situate_host_api::sync_storage::SyncStorageHost;
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetTokenInformation, IsValidAcl,
        IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER, TokenUser, WinBuiltinAdministratorsSid,
        WinLocalSystemSid,
    },
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    },
    System::{
        SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

use crate::fs::{check_cap_std_mutation_path, check_single_link_record, handle_path};

mod exchange;

pub struct Host;

struct Descriptor(PSECURITY_DESCRIPTOR);
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Ancestor,
    Private,
}

fn check_access(file: &File, access: Access) -> io::Result<()> {
    check_cap_std_mutation_path(&handle_path(file)?)?;
    let (mut owner, mut acl, mut descriptor) = (null_mut(), null_mut(), null_mut());
    // Owner and DACL point into the same allocation returned by GetSecurityInfo.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let _descriptor = Descriptor(descriptor);
    if owner.is_null() || acl.is_null() || unsafe { IsValidAcl(acl) } == 0 {
        return Err(denied());
    }
    let mut raw = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    // TokenUser stores its SID after the aligned TOKEN_USER header.
    const WORDS: usize =
        (size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize).div_ceil(size_of::<usize>());
    let mut buffer = [0usize; WORDS];
    let mut returned = 0;
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut returned,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let user = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    if unsafe { EqualSid(owner, user) } == 0
        && (access == Access::Private
            || unsafe {
                IsWellKnownSid(owner, WinLocalSystemSid) == 0
                    && IsWellKnownSid(owner, WinBuiltinAdministratorsSid) == 0
            })
    {
        return Err(denied());
    }
    // SAFETY: the OS returned this valid ACL; the descriptor remains alive throughout.
    unsafe { check_grants(&*acl, user, access) }
}

unsafe fn check_grants(acl: &ACL, user: PSID, access: Access) -> io::Result<()> {
    for index in 0..acl.AceCount {
        let mut entry = null_mut();
        if unsafe { GetAce(acl, u32::from(index), &mut entry) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let header = unsafe { &*entry.cast::<ACE_HEADER>() };
        match u32::from(header.AceType) {
            ACCESS_DENIED_ACE_TYPE => continue,
            ACCESS_ALLOWED_ACE_TYPE
                if usize::from(header.AceSize) >= size_of::<ACCESS_ALLOWED_ACE>() => {}
            _ => return Err(denied()),
        }
        if access == Access::Ancestor {
            use windows_sys::Win32::{
                Foundation::{GENERIC_EXECUTE, GENERIC_READ},
                Storage::FileSystem::{FILE_GENERIC_EXECUTE, FILE_GENERIC_READ},
            };
            let mask = unsafe { (*entry.cast::<ACCESS_ALLOWED_ACE>()).Mask };
            if mask & !(GENERIC_READ | GENERIC_EXECUTE | FILE_GENERIC_READ | FILE_GENERIC_EXECUTE)
                == 0
            {
                continue;
            }
        }
        let sid = unsafe { (&raw mut (*entry.cast::<ACCESS_ALLOWED_ACE>()).SidStart).cast() };
        // Include inheritable grants: new plaintext records inherit the directory DACL.
        if unsafe {
            EqualSid(user, sid) == 0
                && IsWellKnownSid(sid, WinLocalSystemSid) == 0
                && IsWellKnownSid(sid, WinBuiltinAdministratorsSid) == 0
        } {
            return Err(denied());
        }
    }
    Ok(())
}

impl SyncStorageHost for Host {
    type ObjectId = [u8; 16];
    type ChangeStamp = (u64, Self::ObjectId, i64, i64, u64);

    fn change_stamp(file: &File) -> io::Result<Self::ChangeStamp> {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_BASIC_INFO, FileBasicInfo, GetFileInformationByHandleEx,
        };

        let (volume, id) = Self::identity(file)?;
        let mut info = FILE_BASIC_INFO::default();
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileBasicInfo,
                (&mut info as *mut FILE_BASIC_INFO).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok((
            volume,
            id,
            info.ChangeTime,
            info.LastWriteTime,
            file.metadata()?.len(),
        ))
    }

    fn exchange_directories(
        from: &cap_std::fs::Dir,
        old: &str,
        to: &cap_std::fs::Dir,
        new: &str,
    ) -> io::Result<()> {
        exchange::swap(from, old, to, new, |_| Ok(()))
    }

    fn identity(file: &File) -> io::Result<(u64, Self::ObjectId)> {
        check_cap_std_mutation_path(&handle_path(file)?)?;
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(denied());
        }
        let id = crate::fs::windows_file_id(file)?;
        Ok((id.VolumeSerialNumber, id.FileId.Identifier))
    }

    fn available_bytes(directory: &File) -> io::Result<u64> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

        let path = handle_path(directory)?;
        check_cap_std_mutation_path(&path)?;
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut available = 0;
        if unsafe { GetDiskFreeSpaceExW(name.as_ptr(), &mut available, null_mut(), null_mut()) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(available)
    }

    fn check_install_ancestor(directory: &File) -> io::Result<()> {
        let metadata = directory.metadata()?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(denied());
        }
        check_access(directory, Access::Ancestor)
    }

    fn check_install_destination(directory: &File) -> io::Result<()> {
        Self::check_directory(directory)
    }

    fn open_install_child(parent: &cap_std::fs::Dir, name: &str) -> io::Result<cap_std::fs::Dir> {
        crate::fs::open_install_child(parent, name)
    }

    fn lock_reconstruction(
        app_root: &cap_std::fs::Dir,
        stage: &cap_std::fs::Dir,
    ) -> io::Result<File> {
        use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
        Self::check_directory(&stage.try_clone()?.into_std_file())?;
        // Directory handles do not support byte-range locks on Windows.
        let mut options = cap_std::fs::OpenOptions::new();
        options
            .read(true)
            .write(true)
            .create(true)
            .follow(FollowSymlinks::No);
        let lock = app_root
            .open_with(".sync-workspace-stage-v1.lock", &options)?
            .into_std();
        Self::check_record(&lock)?;
        lock.try_lock().map_err(io::Error::from)?;
        Ok(lock)
    }

    fn check_directory(directory: &File) -> io::Result<()> {
        let metadata = directory.metadata()?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(denied());
        }
        check_access(directory, Access::Private)
    }

    fn check_record(file: &File) -> io::Result<()> {
        check_single_link_record(file)?;
        check_access(file, Access::Private)
    }

    fn open_directory(path: &Path) -> io::Result<File> {
        check_cap_std_mutation_path(path)?;
        let directory = File::options()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        Self::check_directory(&directory)?;
        Ok(directory)
    }

    fn create_directory(path: &Path) -> io::Result<()> {
        check_cap_std_mutation_path(path)?;
        fs::create_dir(path)?;
        Self::open_directory(path).map(drop)
    }

    fn open_record(path: &Path) -> io::Result<File> {
        check_cap_std_mutation_path(path)?;
        let file = File::options()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        Self::check_record(&file)?;
        Ok(file)
    }

    fn create_record(path: &Path) -> io::Result<File> {
        check_cap_std_mutation_path(path)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)?;
        Self::check_record(&file)?;
        Ok(file)
    }

    fn lock_stage(parent: &Path) -> io::Result<File> {
        let _parent = Self::open_directory(parent)?;
        // A persistent sibling survives removal of an interrupted stage. Deny sharing
        // rather than locking a byte range that a second opener could ignore.
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(parent.join("sync-pack-stage.lock"))
            .map_err(|error| {
                use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
                if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) {
                    io::ErrorKind::WouldBlock.into()
                } else {
                    error
                }
            })?;
        Self::check_record(&lock)?;
        Ok(lock)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    };

    fn grants(sddl: &str, access: Access) -> io::Result<()> {
        let sddl: Vec<_> = sddl.encode_utf16().chain([0]).collect();
        let mut descriptor = null_mut();
        let mut owner = null_mut();
        let mut acl = null_mut();
        let (mut present, mut defaulted) = (0, 0);
        unsafe {
            assert_ne!(
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    null_mut()
                ),
                0
            );
            let descriptor = Descriptor(descriptor);
            assert_ne!(
                GetSecurityDescriptorOwner(descriptor.0, &mut owner, &mut defaulted),
                0
            );
            assert_ne!(
                GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut acl, &mut defaulted),
                0
            );
            assert!(present != 0 && !acl.is_null() && !owner.is_null());
            check_grants(&*acl, owner, access)
        }
    }

    #[test]
    fn identity_follows_the_held_directory_not_a_replacement_at_its_path() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("workspace");
        Host::create_directory(&path).unwrap();
        let original = Host::open_directory(&path).unwrap();
        let id = Host::identity(&original).unwrap();
        fs::rename(&path, root.path().join("previous")).unwrap();
        Host::create_directory(&path).unwrap();
        assert_eq!(Host::identity(&original).unwrap(), id);
        assert_ne!(
            Host::identity(&Host::open_directory(&path).unwrap()).unwrap(),
            id
        );
    }

    #[test]
    fn install_ancestors_allow_traversal_but_not_foreign_mutations() {
        grants("O:LSD:(A;;FRFX;;;BU)", Access::Ancestor).unwrap();
        for acl in [
            "O:LSD:(A;;FW;;;WD)",
            "O:LSD:(A;OICI;DC;;;BU)",
            "O:LSD:(A;;WD;;;WD)",
        ] {
            assert_eq!(
                grants(acl, Access::Ancestor).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
    }

    #[test]
    fn reconstruction_lock_rejects_an_alias_without_modifying_it() {
        use cap_std::{ambient_authority, fs::Dir};
        let root = tempfile::tempdir().unwrap();
        let dir = Dir::open_ambient_dir(root.path(), ambient_authority()).unwrap();
        dir.create_dir("stage").unwrap();
        dir.write("existing", b"prior").unwrap();
        dir.hard_link("existing", &dir, ".sync-workspace-stage-v1.lock")
            .unwrap();
        assert!(Host::lock_reconstruction(&dir, &dir.open_dir("stage").unwrap()).is_err());
        assert_eq!(dir.read("existing").unwrap(), b"prior");
    }

    #[test]
    fn rejects_foreign_and_inheritable_read_access() {
        grants(
            "O:LSD:(A;;FA;;;LS)(A;;FA;;;SY)(A;;FA;;;BA)",
            Access::Private,
        )
        .unwrap();
        for acl in ["O:LSD:(A;;FR;;;WD)", "O:LSD:(A;OICIIO;FR;;;BU)"] {
            assert_eq!(
                grants(acl, Access::Private).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
    }
}
