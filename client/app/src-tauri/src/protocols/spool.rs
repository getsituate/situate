//! Leave space for workspace writes while transfers use the temporary volume.
pub(super) const UNAVAILABLE: &str = "native.plugins.spoolUnavailable";

fn check(available: u64, bytes: usize) -> Result<(), String> {
    // Leave room for another full block on each upload slot. This
    // snapshot cannot reserve space against other writers; writes can still fail.
    const HEADROOM: u64 =
        (super::http::SLOTS + super::imap::SLOTS + super::outbox::SLOTS) as u64 * 1024 * 1024;
    if available.saturating_sub(bytes as u64) < HEADROOM {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn before_write(file: &impl std::os::fd::AsRawFd, bytes: usize) -> Result<(), String> {
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the file lives through the call; success initializes the output.
    let stats = unsafe {
        if libc::fstatvfs(file.as_raw_fd(), stats.as_mut_ptr()) != 0 {
            return Err(UNAVAILABLE.into());
        }
        stats.assume_init()
    };
    check(
        (stats.f_bavail as u64).saturating_mul(stats.f_frsize as u64),
        bytes,
    )
}

#[cfg(windows)]
pub(super) fn before_write<T>(_: &T, bytes: usize) -> Result<(), String> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let directory: Vec<_> = std::env::temp_dir()
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let mut available = 0;
    // SAFETY: both buffers live through the call; optional outputs are null.
    if unsafe { GetDiskFreeSpaceExW(directory.as_ptr(), &mut available, null_mut(), null_mut()) }
        == 0
    {
        return Err(UNAVAILABLE.into());
    }
    check(available, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_volume_reports_space_for_a_block_but_not_an_impossible_write() {
        let file = tempfile::tempfile().unwrap();
        before_write(&file, 1024 * 1024).unwrap();
        assert_eq!(before_write(&file, usize::MAX).unwrap_err(), UNAVAILABLE);
    }

    #[test]
    fn headroom_depends_on_available_space_not_bytes_already_sent() {
        assert!(check(0, 1).is_err());
        assert!(check(1 << 20, 1 << 20).is_err());
        for _ in 0..1024 {
            check(64 << 20, 1 << 20).unwrap();
        }
    }
}
