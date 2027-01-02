#[cfg(test)]
mod tests;

use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, DirBuilder, Metadata, OpenOptions};
use std::{
    ffi::OsStr,
    fs::File,
    io,
    path::{Component, Path, PathBuf},
};

pub struct HostFs;
impl situate_host_api::fs::FilesystemHost for HostFs {
    fn directory_for_sync(directory: &Dir) -> io::Result<File> {
        directory_for_sync(directory)
    }

    fn rename_noreplace(from: &Dir, old: &str, to: &Dir, new: &str) -> io::Result<()> {
        rename_noreplace(from, old, to, new)
    }
}

pub const WRITABLE_SYNC_HANDLE: bool = true;
pub const RECHECK_HISTORY_CONTROLS: bool = true;
pub const RECOVER_UNFLUSHED_HISTORY: bool = false;
pub const RELEASE_CHILD_BEFORE_MOVE: bool = true;
pub const REMOVE_FAILED_HISTORY_STAGE: bool = false;
pub const STAGE_WORKSPACE_MARKER: bool = true;

pub use dunce::simplified as display_path;

pub fn private_file_options(_options: &mut OpenOptions) {}
pub fn nonblocking_file_options(_options: &mut OpenOptions) {}
pub fn private_dir_builder(_builder: &mut DirBuilder) {}
pub fn restrict_directory(_dir: &Dir, _name: &str) -> io::Result<()> {
    Ok(())
}
pub fn enforce_single_link_on_write(_file: &cap_std::fs::File) -> io::Result<bool> {
    Ok(true)
}
pub fn is_private_record(_metadata: &Metadata) -> bool {
    true
}
pub fn file_cache_identity(_metadata: &std::fs::Metadata) -> Option<(u64, u64)> {
    None
}
pub fn file_change_identity(_metadata: &Metadata) -> Option<(u64, u64, i64, i64, u32)> {
    None
}
pub fn executable(_metadata: &Metadata) -> bool {
    false
}
pub fn sync_registry_parent(_path: &Path) -> io::Result<()> {
    Ok(())
}

pub fn replace_file_write_through(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let from = wide(from);
    let to = wide(to);
    if unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn directory_path(dir: &Dir) -> io::Result<PathBuf> {
    handle_path(&dir.try_clone()?.into_std_file())
}

pub(crate) fn handle_path(file: &File) -> io::Result<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;

    let mut buffer = vec![0u16; 32768];
    let size = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    };
    if size == 0 {
        return Err(io::Error::last_os_error());
    }
    if size as usize >= buffer.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "native.content.path.tooLong",
        ));
    }
    Ok(std::ffi::OsString::from_wide(&buffer[..size as usize]).into())
}

/// `cap-primitives` strips `\\?\` when reconstructing paths for some mutations.
/// A UNC handle then resolves to a relative `UNC\…` path instead of its share.
pub fn check_cap_std_mutation_path(path: &Path) -> io::Result<()> {
    use std::path::Prefix;

    if let Some(Component::Prefix(prefix)) = path.components().next() {
        let unc = match prefix.kind() {
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
            Prefix::Verbatim(name) | Prefix::DeviceNS(name) => {
                name.eq_ignore_ascii_case(OsStr::new("UNC"))
            }
            _ => false,
        };
        if unc {
            return Err(io::ErrorKind::Unsupported.into());
        }
    }
    Ok(())
}

/// Check the held directory too: drive mappings and reparse points can hide UNC roots.
pub fn check_cap_std_mutation_dir(dir: &Dir) -> io::Result<()> {
    check_cap_std_mutation_path(&directory_path(dir)?)
}

pub fn rename_noreplace(from: &Dir, old: &str, to: &Dir, new: &str) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let path = |dir: &Dir, name: &str| -> io::Result<Vec<u16>> {
        Ok(directory_path(dir)?
            .join(name)
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect())
    };
    let from = path(from, old)?;
    let to = path(to, new)?;
    // Ancestors must stay put for the path-based move. Zero flags exclude replacement.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn open_workspace_stage(parent: &Dir, name: &str) -> io::Result<Dir> {
    open_stage(parent, name, false).map(Dir::from_std_file)
}

fn open_stage(parent: &Dir, name: &str, rename: bool) -> io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    };

    let mut parts = Path::new(name).components();
    if !matches!(parts.next(), Some(Component::Normal(part)) if part == name)
        || parts.next().is_some()
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // Readers allow the publisher to acquire DELETE. The publisher then pins
    // the staged directory against competing moves until its rename completes.
    let (access, share) = if rename {
        (
            FILE_GENERIC_READ | DELETE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
        )
    } else {
        (
            FILE_GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
    };
    let file = std::fs::OpenOptions::new()
        .access_mode(access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(directory_path(parent)?.join(name))?;
    let metadata = file.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok(file)
}

pub fn publish_workspace_marker(parent: &Dir, name: &str, marker: &Dir) -> io::Result<()> {
    let source = open_stage(parent, name, true)?;
    if same_file::Handle::from_file(source.try_clone()?)?
        != same_file::Handle::from_file(marker.try_clone()?.into_std_file())?
    {
        return Err(io::Error::other("native.workspace.create.locationChanged"));
    }

    rename_stage(&source, &directory_path(parent)?.join(".situate"))
}

fn rename_stage(source: &File, destination: &Path) -> io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_RENAME_INFO, FileRenameInfo, SetFileInformationByHandle,
    };

    let destination: Vec<u16> = destination.as_os_str().encode_wide().collect();
    let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let length = std::mem::size_of_val(destination.as_slice());
    let size = offset + length;
    // FILE_RENAME_INFO has a trailing filename. Zeroed, aligned storage leaves
    // replacement disabled, RootDirectory null for the absolute path, and a terminator.
    let mut buffer = vec![0usize; (size + 2).div_ceil(std::mem::size_of::<usize>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        std::ptr::addr_of_mut!((*info).FileNameLength).write(length as u32);
        std::ptr::copy_nonoverlapping(
            destination.as_ptr(),
            buffer.as_mut_ptr().cast::<u8>().add(offset).cast(),
            destination.len(),
        );
    }
    if unsafe {
        SetFileInformationByHandle(
            source.as_raw_handle(),
            FileRenameInfo,
            buffer.as_ptr().cast(),
            (size + 2) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn publish_history(marker: &Dir, stage: &str, history_path: &Path) -> io::Result<()> {
    publish_history_with_wait(marker, stage, history_path, std::thread::sleep)
}

fn publish_history_with_wait(
    marker: &Dir,
    stage: &str,
    history_path: &Path,
    mut wait: impl FnMut(std::time::Duration),
) -> io::Result<()> {
    use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;

    let source = open_stage(marker, stage, true)?;
    // An open file inside the new Git directory can temporarily block its
    // rename on Windows. Retry only that rename, on the same directory handle.
    for delay in [10, 20, 40, 80, 160] {
        match rename_stage(&source, history_path) {
            Err(error)
                if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
                    && history_path
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                wait(std::time::Duration::from_millis(delay));
            }
            result => return result,
        }
    }
    rename_stage(&source, history_path)
}

pub fn history_file_for_sync(dir: &Dir, name: &OsStr) -> io::Result<File> {
    use cap_std::fs::OpenOptionsExt;
    use std::os::windows::{
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle},
    };
    use windows_sys::Win32::{
        Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ, FILE_SHARE_WRITE, ReOpenFile,
        },
    };

    let mut options = OpenOptions::new();
    options
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .follow(FollowSymlinks::No);
    let file = dir.open_with(name, &options)?.into_std();
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "History entry is not a regular file.",
        ));
    }
    // Changing READONLY also changes every hard-link alias, including aliases
    // outside history. Do not acquire write access by changing file attributes.
    if metadata.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Read-only history files cannot be synchronized safely.",
        ));
    }
    let identity = same_file::Handle::from_file(file.try_clone()?)?;
    let handle = unsafe {
        ReOpenFile(
            file.as_raw_handle(),
            GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_FLAG_OPEN_REPARSE_POINT,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let writable = unsafe { File::from_raw_handle(handle) };
    let metadata = writable.metadata()?;
    if !metadata.is_file()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || same_file::Handle::from_file(writable.try_clone()?)? != identity
    {
        return Err(io::Error::other(
            "History file identity changed before synchronization.",
        ));
    }
    Ok(writable)
}
pub fn storage_root(
    path: &Path,
) -> Result<(std::path::PathBuf, std::path::Components<'_>), io::Error> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut components = path.components();
    let mut root = PathBuf::new();
    let implicit_unc_root = {
        use std::path::Prefix;
        let Some(Component::Prefix(prefix)) = components.next() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        match prefix.kind() {
            Prefix::Disk(_)
            | Prefix::VerbatimDisk(_)
            | Prefix::UNC(_, _)
            | Prefix::VerbatimUNC(_, _) => root.push(prefix.as_os_str()),
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        }
        matches!(prefix.kind(), Prefix::VerbatimUNC(_, _))
    };
    match components.clone().next() {
        Some(Component::RootDir) => {
            components.next();
        }
        // A bare verbatim UNC share is absolute but has no RootDir component.
        None if implicit_unc_root => {}
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    }
    root.push(std::path::MAIN_SEPARATOR_STR);
    Ok((root, components))
}
pub enum PatchIdentity {
    Ordinary(same_file::Handle),
    Detached {
        _pin: File,
        id: windows_sys::Win32::Storage::FileSystem::FILE_ID_INFO,
    },
}

impl PatchIdentity {
    pub fn new(identity: same_file::Handle, inside_moved_directory: bool) -> io::Result<Self> {
        if inside_moved_directory {
            return detached_patch_identity(identity, false);
        }
        Ok(Self::Ordinary(identity))
    }

    pub fn directory(identity: same_file::Handle) -> io::Result<Self> {
        detached_patch_identity(identity, true)
    }

    pub fn matches(&self, candidate: &same_file::Handle) -> io::Result<bool> {
        match self {
            Self::Ordinary(identity) => Ok(identity == candidate),
            Self::Detached { id, .. } => {
                Ok(same_windows_file_ids(id, &windows_file_id(candidate)?))
            }
        }
    }
}

pub(crate) fn windows_file_id(
    file: &impl std::os::windows::io::AsRawHandle,
) -> io::Result<windows_sys::Win32::Storage::FileSystem::FILE_ID_INFO> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    };
    let mut id = FILE_ID_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(id)
}

fn same_windows_file_ids(
    left: &windows_sys::Win32::Storage::FileSystem::FILE_ID_INFO,
    right: &windows_sys::Win32::Storage::FileSystem::FILE_ID_INFO,
) -> bool {
    left.VolumeSerialNumber == right.VolumeSerialNumber
        && left.FileId.Identifier == right.FileId.Identifier
}

fn detached_patch_identity(
    identity: same_file::Handle,
    directory: bool,
) -> io::Result<PatchIdentity> {
    use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
    let id = windows_file_id(&identity)?;
    let pin = open_by_id(&identity, &id, directory, FILE_READ_ATTRIBUTES)?;
    Ok(PatchIdentity::Detached { _pin: pin, id })
}

pub(crate) fn open_install_child(parent: &Dir, name: &str) -> io::Result<Dir> {
    use windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_READ;
    let child = open_stage(parent, name, false)?;
    let id = windows_file_id(&child)?;
    open_by_id(&child, &id, true, FILE_GENERIC_READ).map(Dir::from_std_file)
}

fn open_by_id(
    identity: &impl std::os::windows::io::AsRawHandle,
    id: &windows_sys::Win32::Storage::FileSystem::FILE_ID_INFO,
    directory: bool,
    access: u32,
) -> io::Result<File> {
    use std::os::windows::{fs::MetadataExt, io::FromRawHandle};
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{
            ExtendedFileIdType, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OpenFileById,
        },
    };
    let descriptor = FILE_ID_DESCRIPTOR {
        dwSize: std::mem::size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: ExtendedFileIdType,
        Anonymous: FILE_ID_DESCRIPTOR_0 {
            ExtendedFileId: id.FileId,
        },
    };
    // Relative-open readers and ReOpenFile handles can block ancestor moves.
    // Open by ID while keeping the original handle alive until verification.
    let handle = unsafe {
        OpenFileById(
            identity.as_raw_handle(),
            &descriptor,
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            FILE_FLAG_OPEN_REPARSE_POINT
                | if directory {
                    FILE_FLAG_BACKUP_SEMANTICS
                } else {
                    0
                },
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let pin = unsafe { File::from_raw_handle(handle) };
    let metadata = pin.metadata()?;
    let expected_kind = if directory {
        metadata.is_dir()
    } else {
        metadata.is_file()
    };
    if !expected_kind
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !same_windows_file_ids(id, &windows_file_id(&pin)?)
    {
        return Err(io::Error::other(
            "Content identity changed while opening its identity handle.",
        ));
    }
    Ok(pin)
}

pub fn check_single_link_record(file: &File) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || !is_single_link(file, &metadata)?
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

pub fn is_single_link(file: &File, _metadata: &std::fs::Metadata) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut information = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), information.as_mut_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { information.assume_init() }.nNumberOfLinks == 1)
}
pub fn check_directory_write(dir: &Dir) -> io::Result<()> {
    use cap_fs_ext::OpenOptionsMaybeDirExt;
    use cap_std::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ADD_SUBDIRECTORY;

    // The read-only attribute on Windows directories is not a write permission.
    let mut options = OpenOptions::new();
    options
        .access_mode(FILE_ADD_SUBDIRECTORY)
        .maybe_dir(true)
        .follow(FollowSymlinks::No);
    dir.open_with(".", &options).map(drop)
}

pub fn directory_for_sync(dir: &Dir) -> io::Result<File> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt, OpenOptionsMaybeDirExt};
    let mut options = cap_std::fs::OpenOptions::new();
    options
        .write(true)
        .maybe_dir(true)
        .follow(FollowSymlinks::No);
    // FlushFileBuffers needs write access, but ReOpenFile rejects directory
    // handles. cap-std opens "." through NtCreateFile relative to the held handle.
    dir.open_with(".", &options)
        .map(cap_std::fs::File::into_std)
}

pub fn publish_new_file(dir: &Dir, stage: &str, name: &str) -> io::Result<()> {
    dir.hard_link(stage, dir, name)
}
/// Finish the batch before publishing references to its files.
#[derive(Default)]
#[must_use]
pub struct SyncBatch {
    _private: (),
}
impl SyncBatch {
    pub fn sync_file(&mut self, file: File) -> io::Result<()> {
        file.sync_all()
    }
    pub fn sync_directory(&mut self, dir: &Dir) -> io::Result<()> {
        self.sync_file(directory_for_sync(dir)?)
    }
    pub fn finish(self) -> io::Result<()> {
        Ok(())
    }
}
