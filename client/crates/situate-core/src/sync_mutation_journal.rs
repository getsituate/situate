use crate::durable_storage::{SyncBatch, rename_noreplace, sync_directory};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, DirBuilder, OpenOptions},
};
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
    /// while this journal is open. On Windows the child inherits its ACL.
    pub fn open(app_data: &Path, binding: Uuid) -> io::Result<Self> {
        if binding.is_nil() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let parent = Dir::open_ambient_dir(app_data, ambient_authority())?;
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
        let record = self.read_pending()?;
        if record.is_some() {
            // A prior publish may have been interrupted before the directory sync.
            self.flush()?;
        }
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
        if let Some(existing) = self.read_pending()? {
            if existing != *request {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
        } else {
            let header = request.header();
            let digest = checksum(&header, request.body())?;
            let mut options = private_options();
            options.write(true).create_new(true);
            let mut stage = self.dir.open_with(&self.stage, &options)?;
            stage.write_all(&header)?;
            stage.write_all(request.body())?;
            stage.write_all(&digest)?;
            stage.sync_all()?;
            drop(stage);
            rename_noreplace(&self.dir, &self.stage, &self.dir, &self.record)?;
        }
        self.flush()
    }

    /// Clear only the complete matching record. For a committed outcome, first
    /// verify the corresponding result and durably pin it (and its key reference,
    /// if applicable). The journal cannot verify authorization, receipts or pins.
    /// If this fails after removal, the already-resolved record may reappear on reopen.
    pub fn resolve(&self, original: &PendingMutation, _resolution: Resolution) -> io::Result<()> {
        let _lock = self.acquire()?;
        match self.read_pending()? {
            Some(record) if record == *original => (),
            Some(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            None => return Err(io::ErrorKind::NotFound.into()),
        }
        self.dir.remove_file(&self.record)?;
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

    fn read_pending(&self) -> io::Result<Option<PendingMutation>> {
        match self.dir.symlink_metadata(&self.stage) {
            // An interrupted write is not a request eligible for dispatch or replacement.
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        let metadata = match self.dir.symlink_metadata(&self.record) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !metadata.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut options = private_options();
        options.read(true);
        let mut file = self.dir.open_with(&self.record, &options)?;
        let metadata = file.metadata()?;
        let overhead = (HEADER_BYTES + CHECKSUM_BYTES) as u64;
        let len = metadata.len();
        if !metadata.is_file()
            || !(overhead + 1..=overhead + MAX_REQUEST_BYTES as u64).contains(&len)
        {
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
