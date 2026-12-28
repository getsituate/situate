use std::{
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
};

#[derive(Debug)]
pub struct Instance {
    pub profile: String,
    lease: File,
}

impl Drop for Instance {
    fn drop(&mut self) {
        // Closing our descriptor alone can leave a forked process holding the lock until exec.
        let _ = self.lease.unlock();
    }
}

impl Instance {
    pub fn reserve(root: &Path) -> io::Result<Self> {
        let data = root.join("client/.desktop-sync-dev-data");
        match DirBuilder::new().mode(0o700).create(&data) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if !fs::symlink_metadata(&data)?.is_dir() {
            return Err(io::Error::other("Invalid desktop data directory."));
        }
        // Reuse the two existing data directories and credential scopes.
        for number in 1.. {
            let profile = match number {
                1 => "primary".to_owned(),
                2 => "secondary".to_owned(),
                _ => format!("client-{number}"),
            };
            let lease = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
                .open(data.join(format!(".{profile}.lock")))?;
            if !lease.metadata()?.is_file() {
                return Err(io::Error::other("Invalid desktop instance lock."));
            }
            match lease.try_lock() {
                Ok(()) => {
                    return Ok(Self { profile, lease });
                }
                Err(TryLockError::WouldBlock) => continue,
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
        unreachable!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_instances_have_distinct_profiles_and_a_closed_slot_can_reopen() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("client")).unwrap();
        let first = Instance::reserve(root.path()).unwrap();
        let second = Instance::reserve(root.path()).unwrap();
        let third = Instance::reserve(root.path()).unwrap();
        assert_eq!(
            [
                first.profile.as_str(),
                second.profile.as_str(),
                third.profile.as_str()
            ],
            ["primary", "secondary", "client-3"]
        );
        let _inherited = second.lease.try_clone().unwrap();
        drop(second);
        assert_eq!(Instance::reserve(root.path()).unwrap().profile, "secondary");
    }
}
