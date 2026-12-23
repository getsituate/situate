use std::{
    io::{self, Read, Write},
    num::NonZeroU64,
    path::Path,
};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, DirBuilder, OpenOptions},
};
use situate_host::{SyncStorage, SyncStorageHost};
use situate_sync_protocol::{Id, ParsedUnit, UnitRef};

const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ENTRIES: usize = 512;
const DIRECTORY: &str = "sync-ciphertext-cache-v1";

pub(super) struct UnitCache(Dir);

impl UnitCache {
    pub(super) fn open(data: &Path) -> io::Result<Self> {
        let root = Dir::open_ambient_dir(data, ambient_authority())?;
        let mut options = DirBuilder::new();
        situate_host::fs::private_dir_builder(&mut options);
        match root.create_dir_with(DIRECTORY, &options) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
        let directory = root.open_dir_nofollow(DIRECTORY)?;
        SyncStorage::check_directory(&directory.try_clone()?.into_std_file())?;
        Ok(Self(directory))
    }

    pub(super) fn read(&self, epoch: NonZeroU64, unit: UnitRef) -> Option<Vec<u8>> {
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        situate_host::fs::nonblocking_file_options(&mut options);
        let file = self.0.open_with(name(unit.id), &options).ok()?.into_std();
        SyncStorage::check_record(&file).ok()?;
        let metadata = file.metadata().ok()?;
        if !metadata.is_file() || metadata.len() != unit.byte_length() as u64 {
            return None;
        }
        let mut bytes = Vec::with_capacity(unit.byte_length());
        file.take(unit.byte_length() as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        ParsedUnit::parse(&bytes, epoch, unit.id)
            .ok()?
            .verify_reference(&unit)
            .ok()?;
        Some(bytes)
    }

    /// Only call after authenticating the unit as part of a selected inventory.
    pub(super) fn remember(&self, reference: UnitRef, bytes: &[u8]) -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.create(true).write(true).follow(FollowSymlinks::No);
        situate_host::fs::private_file_options(&mut options);
        situate_host::fs::nonblocking_file_options(&mut options);
        let lock = self.0.open_with("lock", &options)?.into_std();
        SyncStorage::check_record(&lock)?;
        if lock.try_lock().is_err() {
            return Ok(());
        }
        let key = name(reference.id);
        let mut retained = Vec::new();
        let mut total = 0_u64;
        for entry in self.0.entries()? {
            let entry = entry?;
            let file = entry.file_name();
            if !file
                .to_str()
                .is_some_and(|name| super::super::client::is_hex(name, 64))
                || !entry.file_type()?.is_file()
            {
                continue;
            }
            if file == key.as_str() {
                self.0.remove_file(&file)?;
                continue;
            }
            let metadata = entry.metadata()?;
            let length = metadata.len();
            total = total.saturating_add(length);
            retained.push((metadata.modified().ok(), file, length));
        }
        retained.sort_unstable();
        let byte_count = bytes.len() as u64;
        let mut count = retained.len();
        for (_, name, length) in retained {
            if count < MAX_ENTRIES && total <= MAX_BYTES.saturating_sub(byte_count) {
                break;
            }
            self.0.remove_file(name)?;
            count -= 1;
            total -= length;
        }
        let mut options = OpenOptions::new();
        options
            .create_new(true)
            .write(true)
            .follow(FollowSymlinks::No);
        situate_host::fs::private_file_options(&mut options);
        let mut file = self.0.open_with(key, &options)?.into_std();
        SyncStorage::check_record(&file)?;
        file.write_all(bytes)
    }
}

fn name(id: Id) -> String {
    use std::fmt::Write as _;
    let mut name = String::with_capacity(64);
    for byte in id {
        write!(name, "{byte:02x}").expect("writing to String");
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use situate_sync_protocol::{Scope, UnitPosition, UuidV4, seal};

    #[test]
    fn reopens_only_ciphertext_matching_the_exact_reference_and_epoch() {
        let data = tempfile::tempdir().unwrap();
        let id = UuidV4::from_bytes([
            0x44, 0x44, 0x44, 0x44, 0x44, 0x44, 0x44, 0x44, 0x84, 0x44, 0x44, 0x44, 0x44, 0x44,
            0x44, 0x44,
        ])
        .unwrap();
        let scope = Scope {
            service: [14; 32],
            account: id,
            copy: id,
        };
        let epoch = NonZeroU64::MIN;
        let unit = seal(
            &scope,
            epoch,
            &[3; 32],
            [8; 32],
            UnitPosition::Payload(0),
            b"Existing data",
        )
        .unwrap();
        let cache = UnitCache::open(data.path()).unwrap();
        cache.remember(unit.reference, &unit.bytes).unwrap();
        drop(cache);
        let reopened = UnitCache::open(data.path()).unwrap();
        assert_eq!(
            reopened.read(epoch, unit.reference),
            Some(unit.bytes.clone())
        );
        assert!(
            reopened
                .read(NonZeroU64::new(2).unwrap(), unit.reference)
                .is_none()
        );
        let alias = data.path().join("alias");
        let entry = data.path().join(DIRECTORY).join(name(unit.reference.id));
        std::fs::hard_link(&entry, &alias).unwrap();
        assert!(reopened.read(epoch, unit.reference).is_none());
        std::fs::remove_file(alias).unwrap();
        let mut damaged = unit.bytes.clone();
        *damaged.last_mut().unwrap() ^= 1;
        std::fs::write(entry, damaged).unwrap();
        assert!(reopened.read(epoch, unit.reference).is_none());
    }
}
