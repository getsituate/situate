use crate::durable_storage::{
    SyncBatch, open_sync_storage_parent, rename_noreplace, sync_directory,
};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, DirBuilder, OpenOptions};
use sha1collisiondetection::Sha1CD;
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};
use uuid::Uuid;

const DIRECTORY: &str = "sync-mutation-journal";
const MAGIC: &[u8; 8] = b"SITSYNC\0";
const VERSION: u8 = 1;
const HEADER_BYTES: usize = 8 + 1 + 1 + 16 + 32 + 32 + 16 + 16 + 16;
const CHECKSUM_BYTES: usize = 20;
pub const MAX_REQUEST_BYTES: usize = 9 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct MutationKey {
    pub action: u8,
    pub operation: [u8; 32],
    pub service: [u8; 32],
    pub account: Uuid,
    pub copy: Option<Uuid>,
    pub device: Uuid,
}

impl MutationKey {
    fn valid(self) -> bool {
        matches!(self.action, 0..=5 | 32..=39)
            && (self.action == 32) == self.copy.is_none()
            && self.copy.is_none_or(v4)
            && v4(self.account)
            && v4(self.device)
    }
}

#[derive(PartialEq, Eq)]
pub struct PendingMutation {
    binding: Uuid,
    key: MutationKey,
    body: Vec<u8>,
}

impl PendingMutation {
    /// `body` must be the exact v1 carrier body for `key`, built by the trusted
    /// protocol caller. Pass only signed/public metadata and sealed attachments,
    /// never credentials, recovery secrets, plaintext, or HTTP headers.
    pub fn new(binding: Uuid, key: MutationKey, body: Vec<u8>) -> io::Result<Self> {
        if binding.is_nil() || !key.valid() || !(1..=MAX_REQUEST_BYTES).contains(&body.len()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self { binding, key, body })
    }

    pub fn key(&self) -> MutationKey {
        self.key
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    fn header(&self) -> Vec<u8> {
        [
            MAGIC.as_slice(),
            &[VERSION, self.key.action],
            self.binding.as_bytes(),
            &self.key.operation,
            &self.key.service,
            self.key.account.as_bytes(),
            self.key.copy.unwrap_or(Uuid::nil()).as_bytes(),
            self.key.device.as_bytes(),
        ]
        .concat()
    }
}

fn v4(id: Uuid) -> bool {
    id.get_variant() == uuid::Variant::RFC4122 && id.get_version_num() == 4
}

// This detects damaged local records, not tampering by a writer with access to app data.
fn checksum(header: &[u8], body: &[u8]) -> io::Result<[u8; CHECKSUM_BYTES]> {
    let mut hash = Sha1CD::default();
    hash.update(header);
    hash.update(body);
    hash.finalize_cd()
        .map(Into::into)
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

/// The caller attests to an authenticated terminal outcome for the original request.
/// Timeouts, missing receipts, and access denials are not resolutions.
#[derive(Clone, Copy)]
pub enum Resolution {
    AuthorizedTerminalRejection,
    VerifiedAndPinnedCommit,
}

/// One pending v1 mutation per stable device-local binding. The same binding must
/// be reopened after a crash, including while its server copy is being replaced.
pub struct MutationJournal {
    dir: Dir,
    binding: Uuid,
    record: String,
    stage: String,
    lock: String,
}

impl MutationJournal {
    /// `app_data` must be an existing private, application-owned device-local
    /// directory, outside all workspaces. Keep it and its ancestors stable
    /// while this journal is open. On Windows the child inherits its ACL,
    /// and the directory must not resolve to UNC storage.
    pub fn open(app_data: &Path, binding: Uuid) -> io::Result<Self> {
        if binding.is_nil() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let parent = open_sync_storage_parent(app_data)?;
        let mut builder = DirBuilder::new();
        situate_host::fs::private_dir_builder(&mut builder);
        match parent.create_dir_with(DIRECTORY, &builder) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
        let dir = Dir::from_std_file(cap_primitives::fs::open_dir_nofollow(
            &parent.try_clone()?.into_std_file(),
            Path::new(DIRECTORY),
        )?);
        #[cfg(windows)]
        situate_host::fs::check_cap_std_mutation_dir(&dir)?;
        // A previous process may have stopped between creating the directory and syncing its parent.
        sync_directory(&parent)?;
        Ok(Self {
            dir,
            binding,
            record: format!("{binding}.pending"),
            stage: format!("{binding}.stage"),
            lock: format!("{binding}.lock"),
        })
    }

    /// Reopen the original bytes without treating their presence as authorization.
    /// Before dispatch, match the key against the selected local binding, trusted
    /// service configuration and current authenticated account and device.
    pub fn pending(&self) -> io::Result<Option<PendingMutation>> {
        let _lock = self.acquire()?;
        self.recover_stage()?;
        let record = self.read_pending()?;
        // Both publish and removal may have stopped before their directory barrier.
        self.flush()?;
        Ok(record)
    }

    /// Do not dispatch until this succeeds. An identical request can be retried;
    /// a different request cannot replace a pending record. Never reuse an operation
    /// ID after terminal resolution.
    pub fn prepare(&self, request: &PendingMutation) -> io::Result<()> {
        if request.binding != self.binding {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let _lock = self.acquire()?;
        self.recover_stage()?;
        match self.read_pending()? {
            Some(existing) if existing == *request => (),
            Some(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            None => self.publish(request)?,
        }
        self.flush()
    }

    fn publish(&self, request: &PendingMutation) -> io::Result<()> {
        let header = request.header();
        let digest = checksum(&header, request.body())?;
        let mut options = private_options();
        options.write(true).create_new(true);
        let mut stage = self.dir.open_with(&self.stage, &options)?;
        let written = stage
            .write_all(&header)
            .and_then(|_| stage.write_all(request.body()))
            .and_then(|_| stage.write_all(&digest));
        let synced = written.and_then(|_| {
            let mut batch = SyncBatch::default();
            batch.sync_file(stage.into_std())?;
            batch.finish()
        });
        let published =
            synced.and_then(|_| rename_noreplace(&self.dir, &self.stage, &self.dir, &self.record));
        if published.is_err() {
            self.recover_stage()?;
        }
        published
    }

    /// Clear only the complete matching record. For a committed outcome, first
    /// verify the corresponding result and durably pin it (and its key reference,
    /// if applicable). The journal cannot verify authorization, receipts or pins.
    /// Retry this with the original after a barrier failure. An empty slot only
    /// confirms durable absence; it does not prove which request was there before.
    pub fn resolve(&self, original: &PendingMutation, _resolution: Resolution) -> io::Result<()> {
        if original.binding != self.binding {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let _lock = self.acquire()?;
        self.recover_stage()?;
        match self.read_pending()? {
            Some(record) if record == *original => self.dir.remove_file(&self.record)?,
            Some(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            None => (),
        }
        self.flush()
    }

    fn flush(&self) -> io::Result<()> {
        let mut batch = SyncBatch::default();
        batch.sync_directory(&self.dir)?;
        batch.finish()
    }

    fn acquire(&self) -> io::Result<File> {
        let mut options = private_options();
        options.read(true).write(true).create(true);
        // Keep this inode even when the pending slot is empty so handles cannot lock different files.
        let file = self.dir.open_with(&self.lock, &options)?.into_std();
        if !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        file.try_lock().map_err(io::Error::from)?;
        Ok(file)
    }

    fn recover_stage(&self) -> io::Result<()> {
        // Only this binding's writer can create this reserved name under the lock.
        // Even a complete stage was never published and cannot supply retry bytes.
        let metadata = match self.dir.symlink_metadata(&self.stage) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        self.open_record(&self.stage, &metadata)?;
        self.dir.remove_file(&self.stage)
    }

    fn check_record_metadata(&self, metadata: &cap_std::fs::Metadata) -> io::Result<()> {
        if !metadata.is_file() || !situate_host::fs::is_private_record(metadata) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        #[cfg(unix)]
        {
            use cap_std::fs::MetadataExt;
            if metadata.uid() != self.dir.dir_metadata()?.uid() {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        #[cfg(windows)]
        {
            use cap_std::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(())
    }

    fn open_record(
        &self,
        name: &str,
        metadata: &cap_std::fs::Metadata,
    ) -> io::Result<cap_std::fs::File> {
        self.check_record_metadata(metadata)?;
        let mut options = private_options();
        options.read(true);
        let file = self.dir.open_with(name, &options)?;
        self.check_record_metadata(&file.metadata()?)?;
        #[cfg(windows)]
        {
            let handle = file.try_clone()?.into_std();
            if !situate_host::fs::is_single_link(&handle, &handle.metadata()?)? {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(file)
    }

    fn read_pending(&self) -> io::Result<Option<PendingMutation>> {
        let metadata = match self.dir.symlink_metadata(&self.record) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut file = self.open_record(&self.record, &metadata)?;
        let overhead = (HEADER_BYTES + CHECKSUM_BYTES) as u64;
        let len = file.metadata()?.len();
        if !(overhead + 1..=overhead + MAX_REQUEST_BYTES as u64).contains(&len) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut header = [0; HEADER_BYTES];
        file.read_exact(&mut header)?;
        if !header.starts_with(MAGIC) || header[8] != VERSION {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let binding = Uuid::from_bytes(header[10..26].try_into().unwrap());
        let copy = Uuid::from_bytes(header[106..122].try_into().unwrap());
        let key = MutationKey {
            action: header[9],
            operation: header[26..58].try_into().unwrap(),
            service: header[58..90].try_into().unwrap(),
            account: Uuid::from_bytes(header[90..106].try_into().unwrap()),
            copy: (!copy.is_nil()).then_some(copy),
            device: Uuid::from_bytes(header[122..138].try_into().unwrap()),
        };
        if binding != self.binding || !key.valid() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut body = vec![0; (len - overhead) as usize];
        file.read_exact(&mut body)?;
        let mut digest = [0; CHECKSUM_BYTES];
        file.read_exact(&mut digest)?;
        if file.read(&mut [0])? != 0 || checksum(&header, &body)? != digest {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Some(PendingMutation { binding, key, body }))
    }
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.follow(FollowSymlinks::No);
    situate_host::fs::private_file_options(&mut options);
    situate_host::fs::nonblocking_file_options(&mut options);
    options
}

#[cfg(test)]
mod tests;
