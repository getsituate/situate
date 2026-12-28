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

mod creator;
mod pairing;
mod publication;

const DIRECTORY: &str = "sync-mutation-journal";
const MAGIC: &[u8; 8] = b"SITSYNC\0";
const RESERVATION_MAGIC: &[u8; 8] = b"SITSYNR\0";
const RECOVERY_MAGIC: &[u8; 8] = b"SITSYNA\0";
const RECOVERY_ADMISSION: u8 = 2;
const MAX_RECOVERY_ATTACHMENT_BYTES: usize = 512;
const ATTACHMENT_LENGTH_BYTES: usize = 2;
const RESERVE: u8 = 32;
const MAX_RESERVATION_RECEIPT_BYTES: usize = 128;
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
        matches!(self.action, 0..=5 | 32 | 34..=39)
            && (self.action == RESERVE) == self.copy.is_none()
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
    sealed_attachment: Option<Vec<u8>>,
}

impl PendingMutation {
    /// `body` must be the exact v1 carrier body for `key`, built by the trusted
    /// protocol caller. Pass only signed/public metadata and sealed attachments,
    /// never credentials, recovery secrets, plaintext, or HTTP headers.
    pub fn new(binding: Uuid, key: MutationKey, body: Vec<u8>) -> io::Result<Self> {
        if binding.is_nil() || !key.valid() || !(1..=MAX_REQUEST_BYTES).contains(&body.len()) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            binding,
            key,
            body,
            sealed_attachment: None,
        })
    }

    /// Keep the sealed opening with the exact request, so recovery can be reopened locally
    /// with the user's key after the server has consumed the challenge.
    pub fn with_sealed_recovery(mut self, attachment: Vec<u8>) -> io::Result<Self> {
        if self.key.action != RECOVERY_ADMISSION
            || !(1..=MAX_RECOVERY_ATTACHMENT_BYTES).contains(&attachment.len())
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.sealed_attachment = Some(attachment);
        Ok(self)
    }

    pub fn sealed_recovery(&self) -> Option<&[u8]> {
        (self.key.action == RECOVERY_ADMISSION)
            .then_some(self.sealed_attachment.as_deref())
            .flatten()
    }

    pub fn key(&self) -> MutationKey {
        self.key
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    fn header(&self, magic: &[u8; 8]) -> Vec<u8> {
        [
            magic.as_slice(),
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
    ConfirmedManagementReceipt,
    ClosedPairingAttempt,
}

/// One pending v1 mutation per stable device-local binding. The same binding must
/// be reopened after a crash, including while its server copy is being replaced.
pub struct MutationJournal {
    dir: Dir,
    binding: Uuid,
    record: String,
    stage: String,
    lock: String,
    reservation: String,
    reservation_stage: String,
}

pub enum ReservationJournalState {
    Empty,
    Pending(PendingMutation),
    /// The binding and canonical terminal receipt. This does not grant authorization.
    Resolved {
        key: MutationKey,
        body: Vec<u8>,
    },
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
        Ok(Self::in_directory(Self::directory(app_data)?, binding))
    }

    fn directory(app_data: &Path) -> io::Result<Dir> {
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
        {
            use situate_host::{SyncStorage, SyncStorageHost};
            SyncStorage::check_directory(&dir.try_clone()?.into_std_file())?;
        }
        // A previous process may have stopped between creating the directory and syncing its parent.
        sync_directory(&parent)?;
        Ok(dir)
    }

    fn in_directory(dir: Dir, binding: Uuid) -> Self {
        Self {
            dir,
            binding,
            record: format!("{binding}.pending"),
            stage: format!("{binding}.stage"),
            lock: format!("{binding}.lock"),
            reservation: format!("{binding}.reservation"),
            reservation_stage: format!("{binding}.reservation-stage"),
        }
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
        self.discard_unreferenced_spool(record.as_ref())?;
        Ok(record)
    }

    /// Hold journal ownership while inspecting an intent without replaying or pruning it.
    pub fn with_preserved_state<T>(
        &self,
        inspect: impl FnOnce(
            Option<&PendingMutation>,
            Option<(MutationKey, [u8; 32])>,
            &ReservationJournalState,
        ) -> io::Result<T>,
    ) -> io::Result<T> {
        let _lock = self.acquire()?;
        let pending = self.read_pending()?;
        let completion = self.read_creator_completion()?;
        let receipt = self.read_reservation()?;
        let (pending, reservation) = if let Some(receipt) = receipt {
            (pending, Self::reservation_from_slots(Some(receipt), None))
        } else {
            (None, Self::reservation_from_slots(None, pending))
        };
        let pending = match &reservation {
            ReservationJournalState::Pending(original) => Some(original),
            _ => pending.as_ref(),
        };
        self.flush()?;
        inspect(pending, completion, &reservation)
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
        if request.key.action == RESERVE && self.read_reservation()?.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        match self.read_pending()? {
            Some(existing) if existing == *request => (),
            Some(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            None => self.publish_pending(request)?,
        }
        self.flush()
    }

    fn publish_pending(&self, request: &PendingMutation) -> io::Result<()> {
        let attachment = request
            .sealed_recovery()
            .map(|bytes| (RECOVERY_MAGIC, bytes))
            .or_else(|| {
                request
                    .sealed_pairing_grant()
                    .map(|bytes| (pairing::MAGIC, bytes))
            });
        if let Some((magic, attachment)) = attachment {
            let framed = [
                &(attachment.len() as u16).to_be_bytes()[..],
                attachment,
                request.body(),
            ]
            .concat();
            return self.publish(&self.stage, &self.record, &request.header(magic), &framed);
        }
        self.publish(
            &self.stage,
            &self.record,
            &request.header(MAGIC),
            request.body(),
        )
    }

    /// A new reservation is dispatchable only on `None`. A competing writer's
    /// existing request or receipt is returned durably and is never replaced.
    pub fn prepare_reservation(
        &self,
        request: &PendingMutation,
    ) -> io::Result<Option<ReservationJournalState>> {
        if request.binding != self.binding || request.key.action != RESERVE {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let _lock = self.acquire()?;
        let state = self.read_reservation_state()?;
        let existing = match state {
            ReservationJournalState::Empty => {
                self.publish_pending(request)?;
                None
            }
            existing => Some(existing),
        };
        self.flush()?;
        Ok(existing)
    }

    /// Read both slots under the same lock so resolving a request cannot look like absence.
    pub fn reservation_state(&self) -> io::Result<ReservationJournalState> {
        let _lock = self.acquire()?;
        let state = self.read_reservation_state()?;
        self.flush()?;
        Ok(state)
    }

    fn read_reservation_state(&self) -> io::Result<ReservationJournalState> {
        self.recover_stage()?;
        self.discard_stage(&self.reservation_stage)?;
        let receipt = self.read_reservation()?;
        let pending = if receipt.is_some() {
            None
        } else {
            self.read_pending()?
        };
        Ok(Self::reservation_from_slots(receipt, pending))
    }

    fn reservation_from_slots(
        receipt: Option<PendingMutation>,
        pending: Option<PendingMutation>,
    ) -> ReservationJournalState {
        match receipt {
            Some(receipt) => ReservationJournalState::Resolved {
                key: receipt.key,
                body: receipt.body,
            },
            None => pending.map_or(
                ReservationJournalState::Empty,
                ReservationJournalState::Pending,
            ),
        }
    }

    /// Persist the canonical terminal receipt verified against the original request and caller.
    /// A binding has one ordinary reservation. A later mutation in the same journal is untouched.
    pub fn record_reservation_receipt(
        &self,
        original: &PendingMutation,
        receipt: &[u8],
    ) -> io::Result<()> {
        if original.binding != self.binding
            || original.key.action != RESERVE
            || !(1..=MAX_RESERVATION_RECEIPT_BYTES).contains(&receipt.len())
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let _lock = self.acquire()?;
        self.recover_stage()?;
        self.discard_stage(&self.reservation_stage)?;
        let pending = self.read_pending()?;
        let matches_pending = pending.as_ref() == Some(original);
        if pending.as_ref().is_some_and(|p| p.key.action == RESERVE) && !matches_pending {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        match self.read_reservation()? {
            Some(saved) if saved.key == original.key && saved.body == receipt => (),
            Some(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            None if matches_pending => self.publish(
                &self.reservation_stage,
                &self.reservation,
                &original.header(RESERVATION_MAGIC),
                receipt,
            )?,
            None => return Err(io::ErrorKind::NotFound.into()),
        }
        // The receipt must survive a crash before removing the only durable request bytes.
        self.flush()?;
        if matches_pending {
            self.dir.remove_file(&self.record)?;
            self.flush()?;
        }
        Ok(())
    }

    fn publish(
        &self,
        stage_name: &str,
        record: &str,
        header: &[u8],
        body: &[u8],
    ) -> io::Result<()> {
        let digest = checksum(header, body)?;
        let mut options = private_options();
        options.write(true).create_new(true);
        let mut stage = self.dir.open_with(stage_name, &options)?;
        #[cfg(windows)]
        {
            use situate_host::{SyncStorage, SyncStorageHost};
            SyncStorage::check_record(&stage.try_clone()?.into_std())?;
        }
        let written = stage
            .write_all(header)
            .and_then(|_| stage.write_all(body))
            .and_then(|_| stage.write_all(&digest));
        let synced = written.and_then(|_| {
            let mut batch = SyncBatch::default();
            batch.sync_file(stage.into_std())?;
            batch.finish()
        });
        let published =
            synced.and_then(|_| rename_noreplace(&self.dir, stage_name, &self.dir, record));
        if published.is_err() {
            self.discard_stage(stage_name)?;
        }
        published
    }

    /// Clear only the complete matching record. For a committed outcome, first
    /// verify the corresponding result and durably pin it (and its key reference,
    /// if applicable). The journal cannot verify authorization, receipts or pins.
    /// Retry this with the original after a barrier failure. An empty slot only
    /// confirms durable absence; it does not prove which request was there before.
    /// Management commits have no signed checkpoint to pin; acknowledge their authenticated
    /// receipt after handling the outcome. Ordinary reservations require a durable receipt.
    pub fn resolve(&self, original: &PendingMutation, resolution: Resolution) -> io::Result<()> {
        if original.binding != self.binding
            || (matches!(resolution, Resolution::ConfirmedManagementReceipt)
                && original.key.action != 35)
            || (matches!(resolution, Resolution::ClosedPairingAttempt) && original.key.action != 34)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let _lock = self.acquire()?;
        self.recover_stage()?;
        if original.key.action == RESERVE {
            let receipt = self
                .read_reservation()?
                .ok_or(io::ErrorKind::InvalidInput)?;
            if receipt.key != original.key {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            self.flush()?;
        }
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
        #[cfg(windows)]
        {
            use situate_host::{SyncStorage, SyncStorageHost};
            SyncStorage::check_record(&file)?;
        }
        if !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        file.try_lock().map_err(io::Error::from)?;
        Ok(file)
    }

    fn recover_stage(&self) -> io::Result<()> {
        self.discard_stage(&self.stage)
    }

    fn discard_stage(&self, stage: &str) -> io::Result<()> {
        // Even a complete stage was never published and cannot supply retry bytes or an outcome.
        let metadata = match self.dir.symlink_metadata(stage) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        self.open_record(stage, &metadata)?;
        self.dir.remove_file(stage)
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
            use situate_host::{SyncStorage, SyncStorageHost};
            SyncStorage::check_record(&file.try_clone()?.into_std())?;
        }
        Ok(file)
    }

    fn read_pending(&self) -> io::Result<Option<PendingMutation>> {
        self.read_record(&self.record, MAGIC, MAX_REQUEST_BYTES)
    }

    fn read_reservation(&self) -> io::Result<Option<PendingMutation>> {
        let receipt = self.read_record(
            &self.reservation,
            RESERVATION_MAGIC,
            MAX_RESERVATION_RECEIPT_BYTES,
        )?;
        if receipt
            .as_ref()
            .is_some_and(|record| record.key.action != RESERVE)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(receipt)
    }

    // Both formats share the fixed-width binding header and a collision-detecting SHA-1 checksum.
    fn read_record(
        &self,
        name: &str,
        magic: &[u8; 8],
        max_body: usize,
    ) -> io::Result<Option<PendingMutation>> {
        let metadata = match self.dir.symlink_metadata(name) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut file = self.open_record(name, &metadata)?;
        let overhead = (HEADER_BYTES + CHECKSUM_BYTES) as u64;
        let len = file.metadata()?.len();
        let extra = if magic == MAGIC {
            ATTACHMENT_LENGTH_BYTES + MAX_RECOVERY_ATTACHMENT_BYTES.max(pairing::MAX_GRANT_BYTES)
        } else {
            0
        };
        if !(overhead + 1..=overhead + (max_body + extra) as u64).contains(&len) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut header = [0; HEADER_BYTES];
        file.read_exact(&mut header)?;
        let recovery = magic == MAGIC && header.starts_with(RECOVERY_MAGIC);
        let pairing = magic == MAGIC && header.starts_with(pairing::MAGIC);
        if (!recovery && !pairing && !header.starts_with(magic)) || header[8] != VERSION {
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
        let invalid = io::ErrorKind::InvalidData;
        let (body, attachment) = if recovery || pairing {
            let (length, rest) = body
                .split_first_chunk::<ATTACHMENT_LENGTH_BYTES>()
                .ok_or(invalid)?;
            let length = usize::from(u16::from_be_bytes(*length));
            let (attachment, packet) = rest.split_at_checked(length).ok_or(invalid)?;
            (packet.to_vec(), Some(attachment.to_vec()))
        } else {
            (body, None)
        };
        if body.len() > max_body {
            return Err(invalid.into());
        }
        let mut pending = PendingMutation::new(binding, key, body).map_err(|_| invalid)?;
        if let Some(attachment) = attachment {
            pending = if pairing {
                pending.with_sealed_pairing_grant(attachment)
            } else {
                pending.with_sealed_recovery(attachment)
            }
            .map_err(|_| invalid)?;
        }
        Ok(Some(pending))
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
