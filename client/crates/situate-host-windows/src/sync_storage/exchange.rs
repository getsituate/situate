use std::{
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path},
    ptr::{null, null_mut},
};

use cap_fs_ext::DirExt;
use cap_std::fs::Dir;
use situate_host_api::sync_storage::SyncStorageHost;
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    Storage::FileSystem::{
        CommitTransaction, CreateFileTransactedW, CreateTransaction, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetVolumeInformationByHandleW,
        MoveFileTransactedW, OPEN_EXISTING, RollbackTransaction,
    },
    System::SystemServices::FILE_SUPPORTS_TRANSACTIONS,
};

use crate::fs::{check_cap_std_mutation_path, handle_path, windows_file_id};

struct Transaction(OwnedHandle);

impl Transaction {
    fn begin() -> io::Result<Self> {
        let handle = unsafe { CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 30_000, null()) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    fn rename(&self, source: &[u16], destination: &[u16]) -> io::Result<()> {
        // No replace, cross-volume copy, deferred move or nontransactional fallback.
        if unsafe {
            MoveFileTransactedW(
                source.as_ptr(),
                destination.as_ptr(),
                None,
                null(),
                0,
                self.0.as_raw_handle(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn verify(&self, path: &[u16], expected: (u64, [u8; 16])) -> io::Result<()> {
        let handle = unsafe {
            CreateFileTransactedW(
                path.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
                self.0.as_raw_handle(),
                null(),
                null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { File::from_raw_handle(handle) };
        let metadata = file.metadata()?;
        let id = windows_file_id(&file)?;
        if !metadata.is_dir()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || (id.VolumeSerialNumber, id.FileId.Identifier) != expected
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }
}

fn parent(dir: &Dir) -> io::Result<std::path::PathBuf> {
    let file = dir.try_clone()?.into_std_file();
    let path = handle_path(&file)?;
    check_cap_std_mutation_path(&path)?;
    let mut flags = 0;
    if unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &mut flags,
            null_mut(),
            0,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if flags & FILE_SUPPORTS_TRANSACTIONS == 0 {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(path)
}

fn child(dir: &Dir, name: &str) -> io::Result<(u64, [u8; 16])> {
    if name.contains(['\\', '/', ':', '\0'])
        || !matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = dir.open_dir_nofollow(name)?.into_std_file();
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let id = windows_file_id(&file)?;
    Ok((id.VolumeSerialNumber, id.FileId.Identifier))
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

pub(super) fn swap(
    from: &Dir,
    old: &str,
    to: &Dir,
    new: &str,
    after_move: impl Fn(u8) -> io::Result<()>,
) -> io::Result<()> {
    let left = child(from, old)?;
    let right = child(to, new)?;
    if left.0 != right.0 || left == right {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let source = parent(from)?;
    let destination = parent(to)?;
    let a = wide(&source.join(old));
    let b = wide(&destination.join(new));
    let temp = wide(&source.join(format!(".exchange-{}", uuid::Uuid::new_v4())));
    // The filesystem journal owns recovery. Losing the last transaction handle
    // before commit must never expose an intermediate directory layout.
    let tx = Transaction::begin()?;
    let result = (|| {
        tx.rename(&a, &temp)?;
        after_move(1)?;
        tx.rename(&b, &a)?;
        after_move(2)?;
        tx.rename(&temp, &b)?;
        after_move(3)?;
        tx.verify(
            &wide(&source),
            super::Host::identity(&from.try_clone()?.into_std_file())?,
        )?;
        tx.verify(
            &wide(&destination),
            super::Host::identity(&to.try_clone()?.into_std_file())?,
        )?;
        tx.verify(&a, right)?;
        tx.verify(&b, left)?;
        if unsafe { CommitTransaction(tx.0.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })();
    if result.is_err() {
        unsafe {
            RollbackTransaction(tx.0.as_raw_handle());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use cap_std::ambient_authority;
    use std::fs;

    #[test]
    fn rejects_aliases_and_paths_outside_the_held_parent() {
        let root = tempfile::tempdir().unwrap();
        let dir = Dir::open_ambient_dir(root.path(), ambient_authority()).unwrap();
        dir.create_dir("chat").unwrap();
        for name in [
            "chat",
            "..",
            ".",
            "../chat",
            "chat:stream",
            "nested\\chat",
            "chat\0other",
        ] {
            let error = swap(&dir, "chat", &dir, name, |_| panic!("unexpected move")).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
        assert!(dir.open_dir_nofollow("chat").is_ok());
    }

    #[test]
    fn closing_an_uncommitted_transaction_preserves_the_original_name() {
        let root = tempfile::tempdir().unwrap();
        let dir = Dir::open_ambient_dir(root.path(), ambient_authority()).unwrap();
        dir.create_dir("original").unwrap();
        dir.write("original/content", "prior").unwrap();
        let path = parent(&dir).unwrap();
        let tx = Transaction::begin().unwrap();
        tx.rename(
            &wide(&path.join("original")),
            &wide(&path.join("temporary")),
        )
        .unwrap();
        drop(tx);
        assert_eq!(dir.read_to_string("original/content").unwrap(), "prior");
        assert!(!dir.try_exists("temporary").unwrap());
    }

    #[test]
    fn process_exit_before_commit_preserves_both_directories() {
        const STEP: &str = "SITUATE_TEST_EXIT_AT_TRANSACTION_STEP";
        if let Ok(value) = std::env::var(STEP) {
            let stop = value.parse::<u8>().unwrap();
            assert!((1..=3).contains(&stop));
            let dir = Dir::open_ambient_dir(".", ambient_authority()).unwrap();
            swap(&dir, "incoming", &dir, "current", |step| {
                if step == stop {
                    // Exit without unwinding or calling RollbackTransaction.
                    std::process::exit(42);
                }
                Ok(())
            })
            .unwrap();
            panic!("Unexpected commit");
        }
        let root = tempfile::tempdir().unwrap();
        for (name, data) in [("incoming", "next"), ("current", "prior")] {
            fs::create_dir(root.path().join(name)).unwrap();
            fs::write(root.path().join(name).join("entry"), data).unwrap();
        }
        for step in 1..=3 {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("process_exit_before_commit_preserves_both_directories")
                .current_dir(root.path())
                .env(STEP, step.to_string())
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(42));
            assert_eq!(
                fs::read(root.path().join("current/entry")).unwrap(),
                b"prior"
            );
            assert_eq!(
                fs::read(root.path().join("incoming/entry")).unwrap(),
                b"next"
            );
            assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
        }
    }

    #[test]
    fn only_a_complete_exchange_is_visible_after_reopen() {
        let root = tempfile::tempdir().unwrap();
        let create = |parent: &str, name: &str, contents: &str| {
            let path = root.path().join(parent);
            fs::create_dir_all(path.join(name)).unwrap();
            fs::write(path.join(name).join("entry"), contents).unwrap();
            Dir::open_ambient_dir(path, ambient_authority()).unwrap()
        };
        let left = create("stage", "incoming", "next");
        let right = create("active", "current", "prior");
        let check = |a: &str, b: &str| {
            assert_eq!(left.read_to_string("incoming/entry").unwrap(), a);
            assert_eq!(right.read_to_string("current/entry").unwrap(), b);
            assert_eq!(left.entries().unwrap().count(), 1);
            assert_eq!(right.entries().unwrap().count(), 1);
        };
        for stop in 1..=3 {
            let result = swap(&left, "incoming", &right, "current", |step| {
                if step == stop {
                    Err(io::ErrorKind::Interrupted.into())
                } else {
                    Ok(())
                }
            });
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
            check("next", "prior");
        }
        swap(&left, "incoming", &right, "current", |_| Ok(())).unwrap();
        check("prior", "next");
    }
}
