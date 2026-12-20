//! Device-local rollback floor for the signed v1 log, not a local integration marker.

use crate::durable_storage::{
    SyncBatch, open_sync_storage_parent, rename_noreplace, sync_directory,
};
use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, DirBuilder, OpenOptions};
use sha1collisiondetection::Sha1CD;
use std::{
    fs::File,
    io::{self, Read, Write},
    num::NonZeroU64,
    path::Path,
};
use uuid::Uuid;

const DIRECTORY: &str = "sync-pins";
const MAGIC: &[u8; 8] = b"SITSYNP\0";
const VERSION: u8 = 1;
const SCOPE_BYTES: usize = 16 + 32 + 3 * 16;
const PIN_BYTES: usize = 32 + 8 + 32 + 8 + 8 + 1 + 32 + 16;
const CHECKSUM_BYTES: usize = 20;
const RECORD_BYTES: usize = MAGIC.len() + 1 + SCOPE_BYTES + PIN_BYTES + CHECKSUM_BYTES;

type Digest = [u8; 32];

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PinScope {
    pub binding: Uuid,
    pub service: [u8; 32],
    pub account: Uuid,
    pub copy: Uuid,
    pub device: Uuid,
}

/// A locally allocated OS secure-store item ID. Never derive it from key bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct KeyRef(Uuid);

impl KeyRef {
    pub fn new(id: Uuid) -> Option<Self> {
        is_v4(id).then_some(Self(id))
    }

    pub fn id(self) -> Uuid {
        self.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Pin {
    pub scope: PinScope,
    /// Genesis signing public key `G`.
    pub genesis_key: [u8; 32],
    pub counter: u64,
    pub entry_hash: Digest,
    pub epoch: NonZeroU64,
    pub recovery_generation: NonZeroU64,
    /// Signed head revision ID. Obtain its inventory from the verified log.
    pub head_revision: Option<[u8; 32]>,
    /// Reference to a durably stored key for this epoch, or none if locked.
    pub key_ref: Option<KeyRef>,
}

/// One slot per stable local binding. A different scope cannot reuse that slot.
/// Neither a loaded pin nor its key reference establishes authorization or key access.
pub struct PinStore {
    dir: Dir,
    scope: PinScope,
    record: String,
    stage: String,
    lock: String,
}

impl PinStore {
    /// Use a private, application-owned device-local directory outside all workspaces.
    /// Keep the directory, its ancestors and the lock file stable while in use.
    /// On Windows the directory must provide a private inherited ACL and not resolve to UNC storage.
    pub fn open(app_data: &Path, scope: PinScope) -> io::Result<Self> {
        Self::open_in(&open_sync_storage_parent(app_data)?, scope)
    }

    pub(crate) fn open_in(parent: &Dir, scope: PinScope) -> io::Result<Self> {
        if scope.binding.is_nil()
            || ![scope.account, scope.copy, scope.device]
                .into_iter()
                .all(is_v4)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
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
        #[cfg(unix)]
        {
            use cap_std::fs::{MetadataExt, PermissionsExt};
            let metadata = dir.dir_metadata()?;
            if metadata.permissions().mode() & 0o777 != 0o700
                || metadata.uid() != parent.dir_metadata()?.uid()
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        sync_directory(parent)?;
        let binding = scope.binding;
        Ok(Self {
            dir,
            scope,
            record: format!("{binding}.pin"),
            stage: format!("{binding}.stage"),
            lock: format!("{binding}.lock"),
        })
    }

    /// Confirm the pin's durability before returning it, including after an
    /// interrupted replacement. `NotFound` on a known binding is checkpoint loss,
    /// not permission to provision again.
    pub fn load(&self) -> io::Result<Pin> {
        self.with_stable_pin(Ok)
    }

    /// Run a synchronous disk decision with the same lock used by pin writers.
    /// The callback must not reenter this binding's PinStore.
    pub fn with_stable_pin<T, E: From<io::Error>>(
        &self,
        decide: impl FnOnce(Pin) -> Result<T, E>,
    ) -> Result<T, E> {
        let _lock = self.acquire()?;
        decide(self.load_locked()?)
    }

    /// Check a pin without waiting for its lease while holding another owner lock.
    pub fn try_load(&self) -> io::Result<Pin> {
        self.try_with_stable_pin(Ok)
    }

    /// Like the blocking pin decision, but returns `WouldBlock` without calling
    /// `decide` if the pin is busy. Use when already holding a workspace lease.
    /// The callback is local and synchronous and must not reenter pin storage.
    pub fn try_with_stable_pin<T, E: From<io::Error>>(
        &self,
        decide: impl FnOnce(Pin) -> Result<T, E>,
    ) -> Result<T, E> {
        let lock = self.lock_file()?;
        lock.try_lock().map_err(io::Error::from)?;
        decide(self.load_locked()?)
    }

    /// Inspect the installed pin without discarding a staged replacement.
    pub fn try_load_preserved(&self) -> io::Result<Pin> {
        let lock = self.lock_file()?;
        lock.try_lock().map_err(io::Error::from)?;
        let pin = self.read_pin()?.ok_or(io::ErrorKind::NotFound)?;
        self.flush()?;
        Ok(pin)
    }

    fn load_locked(&self) -> io::Result<Pin> {
        let pin = self.read_pin()?.ok_or(io::ErrorKind::NotFound)?;
        self.discard_stage()?;
        self.flush()?;
        Ok(pin)
    }

    /// Only call for a binding independently known to be new, after authenticating
    /// the first checkpoint and securing any referenced key. Missing storage is not
    /// evidence of a new binding. An existing pin is never overwritten.
    pub fn initialize_new(&self, pin: &Pin) -> io::Result<()> {
        self.validate_candidate(pin)?;
        let _lock = self.acquire()?;
        if self.read_pin()?.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        self.discard_stage()?;
        self.publish(pin, false)
    }

    /// Verify the signed chain using the saved scope and genesis key. Check that
    /// the chain contains the exact saved counter and entry hash, with the saved
    /// epoch, recovery generation and head at that entry. Derive `next` from
    /// that chain. Store any referenced key durably first, under a new ID for a
    /// new epoch. Keep keys needed by pending operations.
    ///
    /// At the same checkpoint, attach a key reference only if none is pinned and
    /// the caller has verified the key for that epoch. An unchanged pin is also
    /// accepted. Same-epoch advances retain any already attached reference.
    /// `AlreadyExists` means the expected state is stale.
    /// Only success or a successful reload of the required authenticated pin
    /// permits clearing a committed journal entry. An error after rename leaves
    /// durability uncertain: reload, reverify, and keep the journal and keys until
    /// reconciled.
    pub fn compare_and_replace(&self, expected: &Pin, next: &Pin) -> io::Result<()> {
        self.validate_candidate(expected)?;
        self.validate_candidate(next)?;
        let _lock = self.acquire()?;
        let current = self.read_pin()?.ok_or(io::ErrorKind::NotFound)?;
        if current != *expected {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if current == *next {
            self.discard_stage()?;
            return self.flush();
        }
        let attaches_key = current.key_ref.is_none()
            && next.key_ref.is_some()
            && current
                == (Pin {
                    key_ref: None,
                    ..*next
                });
        if !attaches_key
            && (next.genesis_key != current.genesis_key
                || next.counter <= current.counter
                || next.entry_hash == current.entry_hash
                || next.epoch < current.epoch
                || (next.epoch == current.epoch
                    && current.key_ref.is_some()
                    && next.key_ref != current.key_ref)
                || (next.epoch != current.epoch
                    && next.key_ref.is_some()
                    && next.key_ref == current.key_ref)
                || next.recovery_generation < current.recovery_generation
                || (current.head_revision.is_some() && next.head_revision.is_none()))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.discard_stage()?;
        self.publish(next, true)
    }

    fn validate_candidate(&self, pin: &Pin) -> io::Result<()> {
        if pin.scope != self.scope || !pin.valid() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(())
    }

    fn acquire(&self) -> io::Result<File> {
        let file = self.lock_file()?;
        file.lock()?;
        Ok(file)
    }

    fn lock_file(&self) -> io::Result<File> {
        let mut options = private_options();
        options.read(true).write(true).create(true);
        Ok(self.open_checked(&self.lock, &options)?.into_std())
    }

    fn open_checked(&self, name: &str, options: &OpenOptions) -> io::Result<cap_std::fs::File> {
        let file = self.dir.open_with(name, options)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || !situate_host::fs::is_private_record(&metadata) {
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
            let handle = file.try_clone()?.into_std();
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                || !situate_host::fs::is_single_link(&handle, &handle.metadata()?)?
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(file)
    }

    fn open_existing(&self, name: &str) -> io::Result<Option<cap_std::fs::File>> {
        match self.dir.symlink_metadata(name) {
            Ok(metadata) if !metadata.is_file() => return Err(io::ErrorKind::InvalidData.into()),
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        self.open_checked(name, private_options().read(true))
            .map(Some)
    }

    fn read_pin(&self) -> io::Result<Option<Pin>> {
        let Some(file) = self.open_existing(&self.record)? else {
            return Ok(None);
        };
        let mut bytes = Vec::with_capacity(RECORD_BYTES + 1);
        file.take((RECORD_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        Pin::decode(self.scope, &bytes).map(Some)
    }

    fn discard_stage(&self) -> io::Result<()> {
        // Staged bytes never reached the rename commit point, even when complete.
        if let Some(file) = self.open_existing(&self.stage)? {
            drop(file);
            self.dir.remove_file(&self.stage)?;
        }
        Ok(())
    }

    fn publish(&self, pin: &Pin, replace: bool) -> io::Result<()> {
        let bytes = pin.encode()?;
        let mut file = self
            .dir
            .open_with(&self.stage, private_options().write(true).create_new(true))?;
        file.write_all(&bytes)?;
        let mut batch = SyncBatch::default();
        batch.sync_file(file.into_std())?;
        batch.finish()?;
        if replace {
            self.dir.rename(&self.stage, &self.dir, &self.record)?;
        } else {
            rename_noreplace(&self.dir, &self.stage, &self.dir, &self.record)?;
        }
        self.flush()
    }

    fn flush(&self) -> io::Result<()> {
        let mut batch = SyncBatch::default();
        batch.sync_directory(&self.dir)?;
        batch.finish()
    }
}

impl Pin {
    fn valid(&self) -> bool {
        self.epoch <= self.recovery_generation
            && (self.counter != 0
                || (self.epoch == NonZeroU64::MIN
                    && self.recovery_generation == NonZeroU64::MIN
                    && self.head_revision.is_none()))
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        let mut bytes = prefix(self.scope);
        bytes.extend_from_slice(&self.genesis_key);
        bytes.extend_from_slice(&self.counter.to_be_bytes());
        bytes.extend_from_slice(&self.entry_hash);
        bytes.extend_from_slice(&self.epoch.get().to_be_bytes());
        bytes.extend_from_slice(&self.recovery_generation.get().to_be_bytes());
        bytes.push(u8::from(self.head_revision.is_some()));
        bytes.extend_from_slice(&self.head_revision.unwrap_or_default());
        bytes.extend_from_slice(self.key_ref.map_or(Uuid::nil(), KeyRef::id).as_bytes());
        bytes.extend_from_slice(&checksum(&bytes)?);
        Ok(bytes)
    }

    pub(crate) fn decode(scope: PinScope, bytes: &[u8]) -> io::Result<Self> {
        let invalid = io::ErrorKind::InvalidData;
        if bytes.len() != RECORD_BYTES {
            return Err(invalid.into());
        }
        let (body, digest) = bytes.split_at(RECORD_BYTES - CHECKSUM_BYTES);
        let mut fields = body.strip_prefix(prefix(scope).as_slice()).ok_or(invalid)?;
        if checksum(body)? != digest {
            return Err(invalid.into());
        }
        let genesis_key = take(&mut fields)?;
        let counter = u64::from_be_bytes(take(&mut fields)?);
        let entry_hash = take(&mut fields)?;
        let epoch = NonZeroU64::new(u64::from_be_bytes(take(&mut fields)?)).ok_or(invalid)?;
        let recovery_generation =
            NonZeroU64::new(u64::from_be_bytes(take(&mut fields)?)).ok_or(invalid)?;
        let head_tag = take::<1>(&mut fields)?[0];
        let head = take(&mut fields)?;
        let head_revision = match head_tag {
            0 if head == [0; 32] => None,
            1 => Some(head),
            _ => return Err(invalid.into()),
        };
        let key = Uuid::from_bytes(take(&mut fields)?);
        let key_ref = if key.is_nil() {
            None
        } else {
            Some(KeyRef::new(key).ok_or(invalid)?)
        };
        let pin = Self {
            scope,
            genesis_key,
            counter,
            entry_hash,
            epoch,
            recovery_generation,
            head_revision,
            key_ref,
        };
        if !pin.valid() {
            return Err(invalid.into());
        }
        Ok(pin)
    }
}

fn prefix(scope: PinScope) -> Vec<u8> {
    [
        MAGIC.as_slice(),
        &[VERSION],
        scope.binding.as_bytes(),
        &scope.service,
        scope.account.as_bytes(),
        scope.copy.as_bytes(),
        scope.device.as_bytes(),
    ]
    .concat()
}

fn take<const N: usize>(fields: &mut &[u8]) -> io::Result<[u8; N]> {
    let (value, rest) = fields
        .split_first_chunk()
        .ok_or(io::ErrorKind::InvalidData)?;
    *fields = rest;
    Ok(*value)
}

// Detect accidental damage, not tampering by a writer with access to app data.
fn checksum(bytes: &[u8]) -> io::Result<[u8; CHECKSUM_BYTES]> {
    let mut hash = Sha1CD::default();
    hash.update(bytes);
    hash.finalize_cd()
        .map(Into::into)
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

fn is_v4(id: Uuid) -> bool {
    id.get_variant() == uuid::Variant::RFC4122 && id.get_version_num() == 4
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
