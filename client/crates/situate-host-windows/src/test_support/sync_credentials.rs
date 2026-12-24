use std::{io, ptr::null_mut, sync::OnceLock};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::ERROR_NOT_FOUND,
    Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW, CredEnumerateW, CredFree},
};

static PROFILE: OnceLock<String> = OnceLock::new();

fn prefix(run: Uuid) -> String {
    format!("dev.situate.sync-smoke.{run}:")
}

pub fn use_sync_profile(run: Uuid, profile: &str) -> io::Result<()> {
    if profile.is_empty() || !profile.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    PROFILE
        .set(format!("{}{profile}:", prefix(run)))
        .map_err(|_| io::ErrorKind::AlreadyExists.into())
}

pub(crate) fn credential_service(service: &str) -> String {
    match PROFILE.get() {
        Some(profile) => format!("{profile}{service}"),
        None => service.to_owned(),
    }
}

// A killed test process cannot run destructors. Only remove the disposable run's entries.
pub fn clear_sync_credentials(run: Uuid) -> io::Result<()> {
    let filter: Vec<_> = format!("{}*", prefix(run))
        .encode_utf16()
        .chain([0])
        .collect();
    let mut count = 0;
    let mut entries = null_mut();
    if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut entries) } == 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            Ok(())
        } else {
            Err(error)
        };
    }
    // CredEnumerateW owns all returned records in one allocation until CredFree.
    let mut result = Ok(());
    for i in 0..count as usize {
        let entry = unsafe { &**entries.add(i) };
        if entry.Type == CRED_TYPE_GENERIC
            && unsafe { CredDeleteW(entry.TargetName, entry.Type, 0) } == 0
        {
            result = Err(io::Error::last_os_error());
        }
    }
    unsafe { CredFree(entries.cast()) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device_secret::Host;
    use situate_host_api::device_secret::{DeviceSecretHost, Error};

    #[test]
    fn cleanup_preserves_other_test_runs() {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let service = |run| format!("{}setup:test", prefix(run));
        for run in [first, second] {
            Host::set(&service(run), "sample", &[7; 32]).unwrap();
        }
        clear_sync_credentials(first).unwrap();
        clear_sync_credentials(first).unwrap();
        let remaining = Host::get(&service(second), "sample");
        clear_sync_credentials(second).unwrap();
        assert_eq!(Host::get(&service(first), "sample"), Err(Error::Missing));
        assert!(remaining.is_ok_and(|bytes| bytes == [7; 32]));
    }
}
