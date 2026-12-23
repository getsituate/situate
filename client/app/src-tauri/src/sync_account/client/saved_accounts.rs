use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    path::Path,
};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use situate_host::fs::{directory_for_sync, is_private_record, private_file_options};

use super::{Client, Reason, SessionMarkers, Vault, canonical_email};

const MAX_CATALOG_BYTES: u64 = 512 * 1024;
const MAX_ACCOUNTS: usize = 128;

impl Client {
    pub(in crate::sync_account) fn saved_accounts(
        &self,
        data: &Path,
        vault: &impl Vault,
        required_locator: Option<[u8; 32]>,
    ) -> Result<Vec<String>, Reason> {
        // This is a snapshot for account selection. Requests check the session under their own lease.
        let mut active = Vec::new();
        for email in self.account_emails(data)? {
            let locator = self.account_locator(&email);
            if required_locator.is_some_and(|required| required != locator) {
                continue;
            }
            let scope = Self::locator_scope(locator);
            if SessionMarkers::new(data, &scope).usable()?
                && vault.read(&format!("{scope}:bearer"))?.is_some()
            {
                active.push(email);
            }
        }
        Ok(active)
    }

    #[cfg(sync_smoke)]
    pub(in crate::sync_account) fn hold_account_for_smoke(
        &self,
        data: &Path,
        hide_email: Option<&str>,
    ) -> Result<Option<std::fs::File>, Reason> {
        let lease = match self.lock(data) {
            Ok(lease) => lease,
            Err(Reason::Busy) => return Ok(None),
            Err(error) => return Err(error),
        };
        if let Some(email) = hide_email {
            let email = canonical_email(email)?;
            if self.saved_accounts(data, &super::VAULT, None)? != [email.as_str()] {
                return Err(Reason::InvalidInput);
            }
            self.forget_email(data, &email)?;
        }
        Ok(Some(lease))
    }

    pub(super) fn remember_email(
        &self,
        data: &Path,
        email: &str,
        vault: &impl Vault,
    ) -> Result<(), Reason> {
        let (directory, name) = self
            .saved_accounts_file(data, true)
            .map_err(|_| Reason::Storage)?;
        let _lease = lock_index(&directory, &name)?;
        // A concurrent sign-out or deletion may have retired the sign-in before this write.
        let scope = self.account_scope(email);
        if !SessionMarkers::new(data, &scope).usable()?
            || vault.read(&format!("{scope}:bearer"))?.is_none()
        {
            return Ok(());
        }
        let mut entries = read(&directory, &name)?;
        if !entries.insert(email.to_owned()) {
            return Ok(());
        }
        if entries.len() > MAX_ACCOUNTS {
            return Err(Reason::Storage);
        }
        write(&directory, &name, &entries)
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(in crate::sync_account) fn forget_saved_account(
        &self,
        data: &Path,
        email: &str,
    ) -> Result<(), Reason> {
        self.forget_email(data, &canonical_email(email)?)
    }

    pub(super) fn forget_email(&self, data: &Path, email: &str) -> Result<(), Reason> {
        let (directory, name) = self
            .saved_accounts_file(data, false)
            .map_err(|_| Reason::Storage)?;
        let _lease = lock_index(&directory, &name)?;
        let mut entries = read(&directory, &name)?;
        if !entries.remove(email) {
            return Ok(());
        }
        write(&directory, &name, &entries)
    }

    pub(super) fn account_emails(&self, data: &Path) -> Result<BTreeSet<String>, Reason> {
        match self.saved_accounts_file(data, false) {
            Ok((directory, name)) => read(&directory, &name),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeSet::new()),
            Err(_) => Err(Reason::Storage),
        }
    }

    pub(super) fn saved_accounts_file(
        &self,
        data: &Path,
        create: bool,
    ) -> io::Result<(Dir, String)> {
        let root = Dir::open_ambient_dir(data, ambient_authority())?;
        let directory = match root.open_dir_nofollow("sync-account-local-v1") {
            Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                match root.create_dir("sync-account-local-v1") {
                    Ok(()) => (),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(error) => return Err(error),
                }
                root.open_dir_nofollow("sync-account-local-v1")?
            }
            result => result?,
        };
        let name = Self::locator_scope(self.account_locator("")).replace(':', "-");
        Ok((directory, format!("accounts-{name}.json")))
    }
}

fn checked_record(file: cap_std::fs::File) -> io::Result<std::fs::File> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || !is_private_record(&metadata) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let file = file.into_std();
    #[cfg(windows)]
    {
        use situate_host::{SyncStorage, SyncStorageHost};
        SyncStorage::check_record(&file)?;
    }
    Ok(file)
}

fn lock_index(directory: &Dir, name: &str) -> Result<std::fs::File, Reason> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(true)
        .follow(FollowSymlinks::No);
    private_file_options(&mut options);
    situate_host::fs::nonblocking_file_options(&mut options);
    let lock = directory
        .open_with(format!("{name}.lock"), &options)
        .map_err(|_| Reason::Storage)?;
    let lock = checked_record(lock).map_err(|_| Reason::Storage)?;
    lock.try_lock().map_err(|error| match error {
        std::fs::TryLockError::WouldBlock => Reason::Busy,
        std::fs::TryLockError::Error(_) => Reason::Storage,
    })?;
    Ok(lock)
}

fn read(directory: &Dir, name: &str) -> Result<BTreeSet<String>, Reason> {
    let Some(bytes) = read_private(directory, name)? else {
        return Ok(BTreeSet::new());
    };
    let accounts: BTreeSet<String> = serde_json::from_slice(&bytes).map_err(|_| Reason::Storage)?;
    if accounts.len() > MAX_ACCOUNTS
        || accounts
            .iter()
            .any(|email| canonical_email(email).as_ref() != Ok(email))
    {
        return Err(Reason::Storage);
    }
    Ok(accounts)
}

pub(super) fn read_private(directory: &Dir, name: &str) -> Result<Option<Vec<u8>>, Reason> {
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    situate_host::fs::nonblocking_file_options(&mut options);
    let file = match directory.open_with(name, &options) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Reason::Storage),
    };
    let file = checked_record(file).map_err(|_| Reason::Storage)?;
    let mut bytes = Vec::new();
    file.take(MAX_CATALOG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Reason::Storage)?;
    if bytes.len() as u64 > MAX_CATALOG_BYTES {
        return Err(Reason::Storage);
    }
    Ok(Some(bytes))
}

fn write(directory: &Dir, name: &str, accounts: &BTreeSet<String>) -> Result<(), Reason> {
    let bytes = serde_json::to_vec(accounts).map_err(|_| Reason::Storage)?;
    if bytes.len() as u64 > MAX_CATALOG_BYTES {
        return Err(Reason::Storage);
    }
    write_private(directory, name, &bytes)
}

pub(super) fn write_private(directory: &Dir, name: &str, bytes: &[u8]) -> Result<(), Reason> {
    let staged = format!(".accounts-{}.tmp", uuid::Uuid::new_v4());
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    private_file_options(&mut options);
    let file = directory
        .open_with(&staged, &options)
        .map_err(|_| Reason::Storage)?;
    let result = (|| -> io::Result<()> {
        let mut file = checked_record(file)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        directory.rename(&staged, directory, name)?;
        directory_for_sync(directory)?.sync_all()
    })();
    if result.is_err() {
        let _ = directory.remove_file(&staged);
    }
    result.map_err(|_| Reason::Storage)
}

#[cfg(test)]
#[test]
fn rejects_aliases_of_the_account_index_and_its_lock() {
    let temp = tempfile::tempdir().unwrap();
    let directory = Dir::open_ambient_dir(temp.path(), ambient_authority()).unwrap();
    let name = "accounts.json";
    write_private(&directory, name, b"[]").unwrap();
    drop(lock_index(&directory, name).unwrap());
    for record in [name, "accounts.json.lock"] {
        let path = temp.path().join(record);
        std::fs::hard_link(&path, path.with_extension("alias")).unwrap();
    }
    assert_eq!(read_private(&directory, name), Err(Reason::Storage));
    assert!(matches!(lock_index(&directory, name), Err(Reason::Storage)));
}
