use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, DirBuilder, OpenOptions},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use situate_core::sync_pin::PinScope;
use situate_host_macos::fs::{
    SyncBatch, is_private_record, nonblocking_file_options, private_dir_builder,
};
use situate_sync_protocol::{Digest, Head, Id, SignedEntry, Transition};
use std::os::unix::fs::MetadataExt;

use crate::sync_account::portable::private_data_root;

const DIRECTORY: &str = "sync-integration-v1";
const MAX_RECORD: u64 = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cursor {
    pub(super) integrated: Option<Integrated>,
    pub(super) offered: Option<Offer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) integrated_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) resolution: Option<LocalResolution>,
}

impl Cursor {
    pub(super) fn can_publish_resolution(&self, remote: Integrated, local: Digest) -> bool {
        self.resolution.is_some_and(|resolution| {
            resolution.predecessor == remote
                && resolution.after == local
                && resolution.before != local
                && remote.domains != local
        })
    }

    pub(super) fn discard_unapplied_resolution(&mut self, local: Digest) -> bool {
        if self
            .resolution
            .is_some_and(|resolution| resolution.before == local && resolution.after != local)
        {
            self.resolution = None;
            true
        } else {
            false
        }
    }

    pub(super) fn integrate(&mut self, snapshot: Integrated) {
        if self.integrated != Some(snapshot) {
            self.integrated = Some(snapshot);
            self.integrated_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|duration| u64::try_from(duration.as_millis()).ok());
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Integrated {
    pub(crate) head: ExactHead,
    pub(crate) domains: Digest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExactHead {
    epoch: u64,
    pub(crate) revision: Id,
    inventory: Digest,
}

impl ExactHead {
    pub(super) fn new(epoch: u64, head: &Head) -> Self {
        let mut hash = Sha256::new().chain_update(b"situate-exact-head-v1");
        for unit in std::iter::once(head.manifest()).chain(head.payload()) {
            hash.update(unit.id);
            hash.update((unit.byte_length() as u64).to_be_bytes());
            hash.update(unit.digest);
        }
        Self {
            epoch,
            revision: head.revision(),
            inventory: hash.finalize().into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Offer {
    pub(super) operation: Id,
    pub(super) captured: Integrated,
}

/// The exact unpublished local result. This is not a service receipt or a
/// baseline for claiming the predecessor's workspace state has been installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LocalResolution {
    pub(super) predecessor: Integrated,
    pub(super) before: Digest,
    pub(super) after: Digest,
}

// This lock serializes exchanges for one local binding, not workspace access.
pub(super) struct Store {
    directory: Dir,
    name: String,
    scope: Digest,
    _lease: File,
}

impl Store {
    pub(super) fn acquire(data: &Path, scope: PinScope) -> io::Result<Self> {
        let root = Dir::open_ambient_dir(private_data_root(data)?, ambient_authority())?;
        let mut builder = DirBuilder::new();
        private_dir_builder(&mut builder);
        match root.create_dir_with(DIRECTORY, &builder) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
        let directory = root.open_dir_nofollow(DIRECTORY)?;
        let metadata = directory.try_clone()?.into_std_file().metadata()?;
        if metadata.mode() & 0o777 != 0o700 || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(invalid());
        }
        let name = scope.binding.to_string();
        let lease = checked_file(
            &directory,
            &format!("{name}.lock"),
            options().write(true).create(true),
        )?;
        lease.try_lock().map_err(io::Error::from)?;
        barrier(&root)?;
        let scope = Sha256::new()
            .chain_update(b"situate-integration-scope-v1")
            .chain_update(scope.binding.as_bytes())
            .chain_update(scope.service)
            .chain_update(scope.account.as_bytes())
            .chain_update(scope.copy.as_bytes())
            .chain_update(scope.device.as_bytes())
            .finalize()
            .into();
        Ok(Self {
            directory,
            name,
            scope,
            _lease: lease,
        })
    }

    pub(super) fn load(&self) -> io::Result<Cursor> {
        let file = match checked_file(&self.directory, &self.name, &options()) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Cursor::default()),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAX_RECORD + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(invalid());
        }
        let (digest, body) = bytes.split_at_checked(32).ok_or_else(invalid)?;
        if digest != self.checksum(body) {
            return Err(invalid());
        }
        let cursor = serde_json::from_slice(body).map_err(|_| invalid())?;
        barrier(&self.directory)?;
        Ok(cursor)
    }

    pub(super) fn save(&self, cursor: Cursor) -> io::Result<()> {
        let stage = format!("{}.stage", self.name);
        match self.directory.remove_file(&stage) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        let mut file = checked_file(
            &self.directory,
            &stage,
            options().write(true).create_new(true),
        )?;
        let body = serde_json::to_vec(&cursor)?;
        file.write_all(&self.checksum(&body))?;
        file.write_all(&body)?;
        let mut batch = SyncBatch::default();
        batch.sync_file(file)?;
        batch.finish()?;
        self.directory.rename(&stage, &self.directory, &self.name)?;
        barrier(&self.directory)
    }

    /// Only the exact receipt and verified log may turn an offered capture into
    /// the local baseline, including when a later remote head is already pinned.
    pub(super) fn confirm(&self, epoch: u64, exact: &SignedEntry) -> io::Result<()> {
        let mut cursor = self.load()?;
        let Transition::Publication { head, .. } = &exact.body().transition else {
            return Err(invalid());
        };
        let head = ExactHead::new(epoch, head);
        if let Some(offer) = cursor.offered.filter(|offer| {
            offer.operation == exact.body().operation && offer.captured.head == head
        }) {
            if let Some(resolution) = cursor.resolution {
                if resolution.after != offer.captured.domains {
                    return Err(invalid());
                }
                cursor.resolution = None;
            }
            cursor.integrate(offer.captured);
            self.save(cursor)
        } else if cursor.integrated.is_none() && cursor.offered.is_none() {
            // An exact journal from before this device had a cursor supplies no capture proof.
            Ok(())
        } else {
            Err(invalid())
        }
    }

    fn checksum(&self, body: &[u8]) -> Digest {
        Sha256::new()
            .chain_update(self.scope)
            .chain_update(body)
            .finalize()
            .into()
    }
}

fn options() -> OpenOptions {
    use cap_std::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.read(true).mode(0o600).follow(FollowSymlinks::No);
    nonblocking_file_options(&mut options);
    options
}

fn checked_file(directory: &Dir, name: &str, options: &OpenOptions) -> io::Result<File> {
    let file = directory.open_with(name, options)?;
    if !file.metadata()?.is_file() || !is_private_record(&file.metadata()?) {
        return Err(invalid());
    }
    let file = file.into_std();
    if file.metadata()?.uid() != unsafe { libc::geteuid() } {
        return Err(invalid());
    }
    Ok(file)
}

fn barrier(directory: &Dir) -> io::Result<()> {
    let mut batch = SyncBatch::default();
    batch.sync_directory(directory)?;
    batch.finish()
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

#[cfg(test)]
mod tests {
    use std::{fs, num::NonZeroU64};

    use ring::signature::Ed25519KeyPair;
    use situate_sync_protocol::{EntryBody, Scope, UnitRef, UuidV4};
    use uuid::Uuid;

    use super::*;

    #[test]
    fn reads_integration_state_written_before_local_resolution_intents() {
        let raw = br#"{"integrated":null,"offered":null,"integrated_at":25}"#;
        let reopened: Cursor = serde_json::from_slice(raw).unwrap();
        assert_eq!(reopened.integrated_at, Some(25));
        assert_eq!(reopened.resolution, None);
        assert_eq!(serde_json::to_vec(&reopened).unwrap(), raw);
    }

    #[test]
    fn reopens_only_committed_cursor_and_promotes_only_the_offered_head() {
        let data = tempfile::tempdir().unwrap();
        let target = PinScope {
            binding: Uuid::new_v4(),
            service: [1; 32],
            account: Uuid::new_v4(),
            device: Uuid::new_v4(),
            copy: Uuid::new_v4(),
        };
        let scope = Scope {
            service: target.service,
            account: UuidV4::from_bytes(*target.account.as_bytes()).unwrap(),
            copy: UuidV4::from_bytes(*target.copy.as_bytes()).unwrap(),
        };
        let signing = Ed25519KeyPair::from_seed_unchecked(&[2; 32]).unwrap();
        let head = |digest| {
            Head::new(
                [3; 32],
                UnitRef::new([4; 32], 256, [digest; 32]).unwrap(),
                vec![],
            )
            .unwrap()
        };
        let entry = |operation, digest| {
            EntryBody {
                actor: UuidV4::from_bytes(*target.device.as_bytes()).unwrap(),
                operation,
                transition: Transition::Publication {
                    counter: NonZeroU64::MIN,
                    previous: [5; 32],
                    head: head(digest),
                },
            }
            .sign(&scope, &signing)
            .unwrap()
        };
        let offer = Offer {
            operation: [6; 32],
            captured: Integrated {
                head: ExactHead::new(1, &head(7)),
                domains: [8; 32],
            },
        };
        let predecessor = Integrated {
            head: ExactHead::new(1, &head(9)),
            domains: [10; 32],
        };
        let resolution = LocalResolution {
            predecessor,
            before: [11; 32],
            after: offer.captured.domains,
        };
        let store = Store::acquire(data.path(), target).unwrap();
        store
            .save(Cursor {
                offered: Some(offer),
                resolution: Some(resolution),
                ..Cursor::default()
            })
            .unwrap();
        assert!(Store::acquire(data.path(), target).is_err());
        drop(store);
        let dir = data.path().join(DIRECTORY);
        let path = dir.join(target.binding.to_string());
        fs::copy(&path, dir.join(format!("{}.stage", target.binding))).unwrap();
        let store = Store::acquire(data.path(), target).unwrap();
        let pending = store.load().unwrap();
        assert!(pending.integrated.is_none() && pending.integrated_at.is_none());
        assert!(pending.can_publish_resolution(predecessor, offer.captured.domains));
        assert!(!pending.can_publish_resolution(predecessor, resolution.before));
        let mut unchanged = pending;
        assert!(!unchanged.discard_unapplied_resolution(resolution.after));
        assert!(unchanged.discard_unapplied_resolution(resolution.before));
        assert!(unchanged.resolution.is_none());
        assert!(!pending.can_publish_resolution(
            Integrated {
                head: ExactHead::new(1, &head(8)),
                ..predecessor
            },
            offer.captured.domains
        ));
        assert!(store.confirm(1, &entry([9; 32], 7)).is_err());
        assert!(store.confirm(1, &entry(offer.operation, 10)).is_err());
        assert!(store.confirm(2, &entry(offer.operation, 7)).is_err());
        assert!(store.load().unwrap().integrated.is_none());
        store.confirm(1, &entry(offer.operation, 7)).unwrap();
        let applied = store.load().unwrap();
        assert!(applied.integrated_at.is_some());
        assert!(applied.resolution.is_none());
        store.confirm(1, &entry(offer.operation, 7)).unwrap();
        drop(store);
        let store = Store::acquire(data.path(), target).unwrap();
        assert_eq!(store.load().unwrap(), applied);
        assert_eq!(applied.integrated, Some(offer.captured));
        drop(store);
        let foreign = PinScope {
            copy: Uuid::new_v4(),
            ..target
        };
        assert!(
            Store::acquire(data.path(), foreign)
                .unwrap()
                .load()
                .is_err()
        );
        let mut bytes = fs::read(&path).unwrap();
        bytes[33] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(Store::acquire(data.path(), target).unwrap().load().is_err());
    }
}
