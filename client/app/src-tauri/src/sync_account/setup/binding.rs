use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Component, Path},
    time::UNIX_EPOCH,
};

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, DirBuilder, OpenOptions},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
#[cfg(any(target_vendor = "apple", windows))]
use situate_core::sync_portable_inventory::InstalledAdmission;
use situate_core::{
    sync_mutation_journal::{
        MutationJournal, MutationKey, PendingMutation, ReservationJournalState,
    },
    sync_pin::{Pin, PinScope, PinStore},
    workspace_identity,
};
use situate_host::{
    SyncStorage, SyncStorageHost,
    fs::{
        directory_for_sync, nonblocking_file_options, private_dir_builder, private_file_options,
        rename_noreplace, storage_root,
    },
};
use situate_sync_protocol::{
    Id, PublicationRequest, ReservationReceipt, ReservationRejection, ReservationResponse, Scope,
    SessionIdentity, UuidV4,
};
use uuid::Uuid;

use super::creator::CreatorTarget;
use crate::sync_account::reservation::ReservationOwner;

mod open_linked;
#[cfg(any(target_vendor = "apple", windows))]
mod restore;
mod retirement;
#[cfg(any(target_vendor = "apple", windows))]
pub(in crate::sync_account) use open_linked::OpenBindingCandidate;
#[cfg(any(target_vendor = "apple", windows, test))]
pub(in crate::sync_account) use open_linked::OpenLinkedBinding;
#[cfg(any(target_vendor = "apple", windows))]
pub(in crate::sync_account) use restore::check_restore_destination;
#[cfg(all(test, any(target_os = "macos", windows)))]
pub(in crate::sync_account) use restore::seed_displaced_restore;
#[cfg(any(target_vendor = "apple", windows, test))]
pub(super) use retirement::PreviousBinding;

const MAX_RECORD_BYTES: u64 = 4096;
const BINDINGS: &str = "sync-bindings-v1";

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    source: Source,
    id: Uuid,
    service: Id,
    account: Uuid,
    device: Uuid,
    origin: Origin,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Origin {
    Creator {
        reservation: Id,
    },
    Restored {
        copy: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        installed: Option<InstalledRevision>,
    },
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct InstalledRevision {
    counter: u64,
    entry_hash: Id,
    revision: Id,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DirectoryId {
    device: u64,
    inode: <SyncStorage as SyncStorageHost>::ObjectId,
    created: (u64, u32),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    workspace: String,
    directory: DirectoryId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    marker: Option<DirectoryId>,
}

impl Source {
    pub(super) fn read(path: &Path) -> io::Result<Self> {
        let root = open_dir(path)?;
        let marker = root.open_dir_nofollow(".situate")?;
        let source = Self::read_opened(&root, &marker)?;
        let named = open_dir(path)?;
        if source.directory != directory_id(&named)?
            || source.marker.as_ref() != Some(&directory_id(&named.open_dir_nofollow(".situate")?)?)
        {
            return Err(invalid());
        }
        Ok(source)
    }

    fn read_opened(root: &Dir, marker: &Dir) -> io::Result<Self> {
        Ok(Self {
            workspace: workspace_identity::read_marker(marker)?.ok_or_else(invalid)?,
            directory: directory_id(root)?,
            marker: Some(directory_id(marker)?),
        })
    }

    fn matches(&self, current: &Self) -> bool {
        self.workspace == current.workspace
            && self.directory == current.directory
            && (self.marker.is_none() || self.marker == current.marker)
    }
}

pub(super) struct BindingStore {
    base: Dir,
    file: String,
    source: Source,
    service: Id,
}

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Reserve,
    ReservationRejected(ReservationRejection),
    ShowKey(CreatorTarget),
    Genesis(CreatorTarget, Id),
    FirstUpload(CreatorTarget),
    ResumeUpload(CreatorTarget),
    Published,
    Linked,
}

impl BindingStore {
    pub(super) fn new(
        data: &Path,
        location: &str,
        source: Source,
        service: Id,
    ) -> io::Result<Self> {
        Ok(Self::at_root(open_dir(data)?, location, source, service))
    }

    fn at_root(base: Dir, location: &str, source: Source, service: Id) -> Self {
        let local = Sha256::digest(location.as_bytes());
        Self {
            base,
            file: format!("{local:x}.json"),
            source,
            service,
        }
    }

    pub(super) fn load(&self) -> io::Result<Option<Binding>> {
        let binding = self.read_active()?;
        if binding.as_ref().is_some_and(|binding| {
            binding.service != self.service || !binding.source.matches(&self.source)
        }) {
            return Err(invalid());
        }
        Ok(binding)
    }

    // Inspection may see a replacement copy. Only load() admits a binding for synchronization.
    fn read_active(&self) -> io::Result<Option<Binding>> {
        let dir = match self.directory(false) {
            Ok(dir) => dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        self.read_record(&dir, &self.file)
    }

    fn read_record(&self, dir: &Dir, name: &str) -> io::Result<Option<Binding>> {
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        nonblocking_file_options(&mut options);
        let file = match dir.open_with(name, &options) {
            Ok(file) => file.into_std(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.flush_current(dir)?;
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let before = validate_record(&file)?;
        let mut bytes = Vec::new();
        (&file).take(MAX_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
        let after = validate_record(&file)?;
        let current = dir.open_with(name, &options)?.into_std();
        if bytes.len() as u64 > MAX_RECORD_BYTES
            || before != after
            || SyncStorage::identity(&current)? != SyncStorage::identity(&file)?
        {
            return Err(invalid());
        }
        let binding: Binding = serde_json::from_slice(&bytes)?;
        if binding.source.workspace != self.source.workspace
            || (binding.source.directory == self.source.directory
                && !binding.source.matches(&self.source))
            || binding.service == [0; 32]
            || UuidV4::from_bytes(*binding.id.as_bytes()).is_err()
            || match binding.origin {
                Origin::Creator { reservation } => reservation == [0; 32],
                Origin::Restored {
                    copy,
                    ref installed,
                } => {
                    UuidV4::from_bytes(*copy.as_bytes()).is_err()
                        || (installed.is_some() && binding.source.marker.is_none())
                }
            }
        {
            return Err(invalid());
        }
        binding.owner()?;
        self.flush_current(dir)?;
        Ok(Some(binding))
    }

    pub(super) fn create(&self, owner: ReservationOwner, reservation: Id) -> io::Result<Binding> {
        if owner.service != self.service || reservation == [0; 32] {
            return Err(invalid());
        }
        let record = Binding {
            source: self.source.clone(),
            id: Uuid::new_v4(),
            service: owner.service,
            account: Uuid::from_bytes(*owner.identity.account.as_bytes()),
            device: Uuid::from_bytes(*owner.identity.device.as_bytes()),
            origin: Origin::Creator { reservation },
        };
        self.persist(&record)?;
        Ok(record)
    }

    fn persist(&self, record: &Binding) -> io::Result<()> {
        self.persist_with(record, |dir, stage| {
            rename_noreplace(dir, stage, dir, &self.file)
        })
    }

    fn persist_with(
        &self,
        record: &Binding,
        install: impl FnOnce(&Dir, &str) -> io::Result<()>,
    ) -> io::Result<()> {
        let dir = self.directory(true)?;
        let stage = format!(".binding-{}", Uuid::new_v4());
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        private_file_options(&mut options);
        let mut file = dir.open_with(&stage, &options)?.into_std();
        let written = (|| {
            validate_record(&file)?;
            serde_json::to_writer(&mut file, record)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            install(&dir, &stage)?;
            self.flush_current(&dir)
        })();
        if written.is_err() {
            let _ = dir.remove_file(stage);
        }
        written
    }

    fn directory(&self, create: bool) -> io::Result<Dir> {
        if create {
            let mut builder = DirBuilder::new();
            private_dir_builder(&mut builder);
            match self.base.create_dir_with(BINDINGS, &builder) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error),
            }
        }
        let dir = self.base.open_dir_nofollow(BINDINGS)?;
        SyncStorage::check_directory(&dir.try_clone()?.into_std_file())?;
        Ok(dir)
    }

    fn flush_current(&self, dir: &Dir) -> io::Result<()> {
        directory_for_sync(dir)?.sync_all()?;
        directory_for_sync(&self.base)?.sync_all()?;
        if directory_id(dir)? != directory_id(&self.directory(false)?)? {
            return Err(invalid());
        }
        Ok(())
    }
}

fn open_dir(path: &Path) -> io::Result<Dir> {
    let (root, components) = storage_root(path)?;
    let mut dir = Dir::open_ambient_dir(root, ambient_authority())?;
    for component in components {
        let Component::Normal(name) = component else {
            return Err(invalid());
        };
        dir = dir.open_dir_nofollow(name)?;
    }
    Ok(dir)
}

fn directory_id(dir: &Dir) -> io::Result<DirectoryId> {
    let file = dir.try_clone()?.into_std_file();
    let (device, inode) = SyncStorage::identity(&file)?;
    let created = file
        .metadata()?
        .created()?
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    Ok(DirectoryId {
        device,
        inode,
        created: (created.as_secs(), created.subsec_nanos()),
    })
}

fn validate_record(file: &File) -> io::Result<u64> {
    SyncStorage::check_record(file)?;
    let len = file.metadata()?.len();
    if len > MAX_RECORD_BYTES {
        return Err(invalid());
    }
    Ok(len)
}

#[cfg(any(target_vendor = "apple", windows))]
fn restored_record(installed: &InstalledAdmission<'_>) -> io::Result<(BindingStore, Binding)> {
    installed.verify()?;
    let pin = installed.pin();
    let location = installed.location().map_err(io::Error::other)?;
    let source = Source::read_opened(installed.root(), installed.marker())?;
    let store = BindingStore::at_root(
        installed.app_data_root().try_clone()?,
        &location.id,
        source.clone(),
        pin.scope.service,
    );
    let record = Binding {
        source,
        id: pin.scope.binding,
        service: pin.scope.service,
        account: pin.scope.account,
        device: pin.scope.device,
        origin: Origin::Restored {
            copy: pin.scope.copy,
            installed: Some(InstalledRevision {
                counter: pin.counter,
                entry_hash: pin.entry_hash,
                revision: pin.head_revision.ok_or_else(invalid)?,
            }),
        },
    };
    record.owner()?;
    Ok((store, record))
}

#[cfg(any(target_vendor = "apple", windows))]
pub(in crate::sync_account) fn attach_restored(
    installed: &InstalledAdmission<'_>,
) -> io::Result<()> {
    let (store, record) = restored_record(installed)?;
    store.attach(installed, &record)?;
    installed.verify()
}

impl Binding {
    pub(super) fn id(&self) -> Uuid {
        self.id
    }

    pub(super) fn owner(&self) -> io::Result<ReservationOwner> {
        Ok(ReservationOwner {
            service: self.service,
            identity: SessionIdentity {
                account: UuidV4::from_bytes(*self.account.as_bytes()).map_err(|_| invalid())?,
                device: UuidV4::from_bytes(*self.device.as_bytes()).map_err(|_| invalid())?,
            },
        })
    }

    pub(super) fn reservation(&self) -> io::Result<Id> {
        match self.origin {
            Origin::Creator { reservation } => Ok(reservation),
            Origin::Restored { .. } => Err(invalid()),
        }
    }

    pub(super) fn phase(&self, data: &Path) -> io::Result<Phase> {
        self.phase_with_pin(data, PinStore::load)
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(super) fn close_setup_phase(&self, data: &Path) -> io::Result<Phase> {
        match self.origin {
            Origin::Restored { .. } => Ok(Phase::Linked),
            Origin::Creator { .. } => self.phase_with_pin(data, PinStore::try_load),
        }
    }

    fn phase_with_pin(
        &self,
        data: &Path,
        load: impl FnOnce(&PinStore) -> io::Result<Pin>,
    ) -> io::Result<Phase> {
        if let Origin::Restored { copy, installed } = &self.origin {
            let scope = PinScope {
                binding: self.id,
                service: self.service,
                account: self.account,
                copy: *copy,
                device: self.device,
            };
            let pin = load(&PinStore::open(data, scope)?)?;
            if installed.as_ref().is_some_and(|checkpoint| {
                pin.counter < checkpoint.counter
                    || (pin.counter == checkpoint.counter
                        && (pin.entry_hash != checkpoint.entry_hash
                            || pin.head_revision != Some(checkpoint.revision)))
            }) {
                return Err(invalid());
            }
            if pin.head_revision.is_some() && pin.key_ref.is_some() {
                return Ok(Phase::Linked);
            }
            return Err(invalid());
        }
        let journal = MutationJournal::open(data, self.id)?;
        self.creator_phase(
            data,
            load,
            journal.pending()?.as_ref(),
            journal.creator_completion()?,
            &journal.reservation_state()?,
        )
    }

    fn creator_phase(
        &self,
        data: &Path,
        load: impl FnOnce(&PinStore) -> io::Result<Pin>,
        pending: Option<&PendingMutation>,
        complete: Option<(MutationKey, Id)>,
        state: &ReservationJournalState,
    ) -> io::Result<Phase> {
        let owner = self.owner()?;
        let reservation = self.reservation()?;
        let expected = owner.key(reservation);
        let copy = match state {
            ReservationJournalState::Empty if pending.is_none() && complete.is_none() => {
                return Ok(Phase::Reserve);
            }
            ReservationJournalState::Pending(original)
                if original.key() == expected
                    && pending == Some(original)
                    && complete.is_none() =>
            {
                return Ok(Phase::Reserve);
            }
            ReservationJournalState::Resolved { key, body } if *key == expected => {
                let request = owner.request(reservation);
                if pending.is_some_and(|packet| {
                    packet.key() == expected && packet.body() == request.encode()
                }) && complete.is_none()
                {
                    return Ok(Phase::Reserve);
                }
                match ReservationResponse::decode(request, body) {
                    Ok(ReservationResponse::Receipt(ReservationReceipt::Committed { copy })) => {
                        copy
                    }
                    Ok(ReservationResponse::Receipt(ReservationReceipt::Rejected(reason)))
                        if pending.is_none() && complete.is_none() =>
                    {
                        return Ok(Phase::ReservationRejected(reason));
                    }
                    _ => return Err(invalid()),
                }
            }
            _ => return Err(invalid()),
        };
        let target = CreatorTarget {
            binding: self.id,
            scope: Scope {
                service: self.service,
                account: owner.identity.account,
                copy,
            },
            device: owner.identity.device,
        };
        let scope = target.pin_scope();
        let pin = match load(&PinStore::open(data, scope)?) {
            Ok(pin) => Some(pin),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if let Some((key, hash)) = complete {
            let pin = pin.ok_or_else(invalid)?;
            if key.action != 0
                || !matches_scope(key, scope)
                || (pin.counter == 0 && pin.entry_hash != hash)
            {
                return Err(invalid());
            }
            return match (pending, pin.counter, pin.head_revision) {
                (Some(packet), 0, None) if packet.key() == key => {
                    Ok(Phase::Genesis(target, key.operation))
                }
                (None, 0, None) => Ok(Phase::FirstUpload(target)),
                (Some(packet), _, _)
                    if packet.key().action == 4 && matches_scope(packet.key(), scope) =>
                {
                    let request =
                        PublicationRequest::decode(packet.body()).map_err(|_| invalid())?;
                    let entry = request.entry().ok_or_else(invalid)?;
                    if request.scope() != target.scope
                        || request.operation() != packet.key().operation
                        || entry.body().actor != target.device
                        || request.encode() != packet.body()
                    {
                        return Err(invalid());
                    }
                    if entry.body().counter() == 1 {
                        return match (pin.counter, pin.head_revision) {
                            (0, None) => Ok(Phase::ResumeUpload(target)),
                            (1, Some(_)) if pin.entry_hash == entry.hash(&target.scope) => {
                                Ok(Phase::ResumeUpload(target))
                            }
                            _ => Err(invalid()),
                        };
                    }
                    if pin.counter > 0 && pin.head_revision.is_some() && pin.key_ref.is_some() {
                        Ok(Phase::Published)
                    } else {
                        Err(invalid())
                    }
                }
                (packet, 1.., Some(_))
                    if pin.key_ref.is_some()
                        && packet.is_none_or(|packet| matches_scope(packet.key(), scope)) =>
                {
                    Ok(Phase::Published)
                }
                _ => Err(invalid()),
            };
        }
        match pending {
            Some(packet) if packet.key().action == 0 && matches_scope(packet.key(), scope) => {
                Ok(Phase::Genesis(target, packet.key().operation))
            }
            None if pin.is_none() => Ok(Phase::ShowKey(target)),
            _ => Err(invalid()),
        }
    }
}

fn matches_scope(key: situate_core::sync_mutation_journal::MutationKey, scope: PinScope) -> bool {
    key.service == scope.service
        && key.account == scope.account
        && key.copy == Some(scope.copy)
        && key.device == scope.device
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid workspace synchronization binding",
    )
}

#[cfg(test)]
mod tests {
    use std::{fs, num::NonZeroU64, path::PathBuf};

    use situate_core::{
        sync_mutation_journal::{MutationKey, PendingMutation, Resolution},
        sync_pin::{KeyRef, Pin},
        workspaces,
    };

    use crate::sync_account::setup_ipc::{
        Previous,
        PreviousReason::{self, AccessUnknown, ServiceChanged},
    };

    fn previous(binding_id: Uuid, reason: PreviousReason) -> Previous {
        Previous {
            binding_id,
            reason,
            folder_check: None,
        }
    }
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use situate_sync_protocol::{EntryBody, Head, Transition, UnitRef};

    use super::*;

    fn v4() -> UuidV4 {
        UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap()
    }

    fn owner() -> ReservationOwner {
        ReservationOwner {
            service: [2; 32],
            identity: SessionIdentity {
                account: v4(),
                device: v4(),
            },
        }
    }

    fn workspace(path: &Path) -> PathBuf {
        fs::create_dir_all(path.join(".situate")).unwrap();
        workspace_identity::admit(path).unwrap();
        path.canonicalize().unwrap()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_directory_identity_keeps_the_numeric_inode_on_disk() {
        let saved = serde_json::json!({
            "device": 17,
            "inode": 9223372036854775809_u64,
            "created": [123, 456]
        });
        let id: DirectoryId = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(id.inode, 9223372036854775809);
        assert_eq!(serde_json::to_value(id).unwrap(), saved);
    }

    #[test]
    fn binding_survives_reopen_but_does_not_follow_a_clone_over_the_same_path() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().canonicalize().unwrap();
        let first = workspace(&data.join("first"));
        let clone = workspace(&data.join("clone"));
        let marker = ".situate/workspace.json";
        fs::copy(first.join(marker), clone.join(marker)).unwrap();
        let owner = owner();
        let store = |path: &Path, service| {
            let location = workspaces::location(path).unwrap();
            BindingStore::new(&data, &location.id, Source::read(path).unwrap(), service).unwrap()
        };
        let original = store(&first, owner.service);
        assert!(original.load().unwrap().is_none());
        let written = original.create(owner, [3; 32]).unwrap();
        let reopened = store(&first, owner.service);
        assert!(reopened.create(owner, [4; 32]).is_err());
        assert_eq!(reopened.load().unwrap().as_ref(), Some(&written));
        assert!(store(&clone, owner.service).load().unwrap().is_none());
        assert!(store(&first, [4; 32]).load().is_err());
        fs::rename(&first, data.join("original")).unwrap();
        fs::rename(&clone, &first).unwrap();
        let replacement = store(&first, owner.service);
        assert_eq!(replacement.source.workspace, reopened.source.workspace);
        assert_ne!(replacement.source.directory, reopened.source.directory);
        assert!(replacement.load().is_err());
        let PreviousBinding::Unavailable(review) = replacement.previous_binding().unwrap() else {
            panic!("expected a changed folder");
        };
        assert_eq!(review.reason, PreviousReason::FolderChanged);
        assert_eq!(review.binding_id, written.id());
        assert!(review.folder_check.is_some());
        let foreign = store(&first, [4; 32]);
        assert!(foreign.load().is_err());
        let PreviousBinding::Unavailable(other_review) = foreign.previous_binding().unwrap() else {
            panic!("a changed folder takes precedence over a changed service");
        };
        assert_eq!(other_review.reason, PreviousReason::FolderChanged);
        let retire = |choice: &Previous| foreign.use_local(&data, &first, choice, || false);
        assert!(retire(&review).is_err());
        assert!(retire(&previous(written.id(), ServiceChanged)).is_err());
        assert!(retire(&previous(written.id(), PreviousReason::FolderChanged)).is_err());
        assert!(original.use_local(&data, &first, &review, || true).is_err());

        fs::rename(&first, &clone).unwrap();
        workspace(&first);
        let unrelated = store(&first, [4; 32]);
        assert!(unrelated.previous_binding().is_err());
        fs::copy(clone.join(marker), first.join(marker)).unwrap();
        let swapped = store(&first, [4; 32]);
        assert!(retire(&other_review).is_err());
        assert!(
            swapped
                .use_local(&data, &first, &other_review, || true)
                .is_err()
        );
        fs::remove_dir_all(&first).unwrap();
        fs::rename(&clone, &first).unwrap();
        fs::write(first.join("Note.md"), "unsynced").unwrap();
        let bytes = fs::read(data.join(BINDINGS).join(&foreign.file)).unwrap();
        retire(&other_review).unwrap();
        retire(&other_review).unwrap();
        let archived = format!(".previous-{}-{}", foreign.file, written.id());
        assert_eq!(fs::read(data.join(BINDINGS).join(archived)).unwrap(), bytes);
        assert_eq!(
            fs::read_to_string(first.join("Note.md")).unwrap(),
            "unsynced"
        );
        let local = store(&first, owner.service);
        assert!(matches!(
            local.previous_binding().unwrap(),
            PreviousBinding::Retired
        ));
        assert!(local.load().unwrap().is_none());
        let new = local.create(owner, [5; 32]).unwrap();
        assert_ne!(new.id(), written.id());
        assert!(retire(&other_review).is_err());
        assert_eq!(local.load().unwrap(), Some(new));
    }

    #[test]
    fn retirement_preserves_the_linked_checkpoint_and_rejects_old_tickets_after_new_setup() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().canonicalize().unwrap();
        let root = workspace(&data.join("workspace"));
        let source = Source::read(&root).unwrap();
        let other = [91; 32];
        let owner = owner();
        let open =
            |service| BindingStore::new(&data, "path:test", source.clone(), service).unwrap();
        let original = open(owner.service);
        let binding = Binding {
            source: source.clone(),
            id: Uuid::new_v4(),
            service: owner.service,
            account: Uuid::from_bytes(*owner.identity.account.as_bytes()),
            device: Uuid::from_bytes(*owner.identity.device.as_bytes()),
            origin: Origin::Restored {
                copy: Uuid::new_v4(),
                installed: None,
            },
        };
        original.persist(&binding).unwrap();
        let Origin::Restored { copy, .. } = binding.origin else {
            unreachable!()
        };
        let scope = PinScope {
            binding: binding.id(),
            service: owner.service,
            account: binding.account,
            device: binding.device,
            copy,
        };
        let pin = Pin {
            scope,
            genesis_key: [4; 32],
            counter: 1,
            entry_hash: [5; 32],
            epoch: NonZeroU64::MIN,
            recovery_generation: NonZeroU64::MIN,
            head_revision: Some([6; 32]),
            key_ref: KeyRef::new(Uuid::new_v4()),
        };
        let pins = PinStore::open(&data, scope).unwrap();
        pins.initialize_new(&pin).unwrap();
        use crate::sync_account::setup::cursor::{ExactHead, Integrated, Store};
        let cursor = Store::acquire(&data, scope).unwrap();
        cursor
            .record_installed(
                &pin,
                Integrated {
                    head: ExactHead::new(
                        1,
                        &Head::new(
                            [6; 32],
                            UnitRef::new([2; 32], 96, [3; 32]).unwrap(),
                            vec![],
                            None,
                            [7; 20],
                        )
                        .unwrap(),
                    ),
                    domains: Default::default(),
                },
            )
            .unwrap();
        let prior_cursor = cursor.load().unwrap();
        drop(cursor);
        let journal = MutationJournal::open(&data, binding.id()).unwrap();
        let intent = PendingMutation::new(
            binding.id(),
            MutationKey {
                action: 4,
                operation: [7; 32],
                service: owner.service,
                account: binding.account,
                device: binding.device,
                copy: Some(copy),
            },
            vec![8],
        )
        .unwrap();
        journal.prepare(&intent).unwrap();
        fs::write(root.join("Note.md"), "local edits").unwrap();
        let original_bytes = fs::read(data.join(BINDINGS).join(&original.file)).unwrap();
        let stale_runtime =
            OpenLinkedBinding::load(&data, "path:test", &root, owner.service).unwrap();
        let foreign = open(other);
        assert!(foreign.load().is_err());
        assert!(
            matches!(foreign.previous_binding().unwrap(), PreviousBinding::Unavailable(review) if review == previous(binding.id(), ServiceChanged))
        );
        let retire_foreign = || {
            foreign.use_local(
                &data,
                &root,
                &previous(binding.id(), ServiceChanged),
                || false,
            )
        };
        assert!(
            original
                .use_local(&data, &root, &previous(binding.id(), AccessUnknown), || {
                    false
                })
                .is_err()
        );
        assert!(
            original
                .use_local(
                    &data,
                    &root,
                    &previous(binding.id(), ServiceChanged),
                    || true
                )
                .is_err()
        );
        assert!(
            foreign
                .use_local(&data, &root, &previous(binding.id(), AccessUnknown), || {
                    true
                })
                .is_err()
        );
        assert!(
            foreign
                .use_local(
                    &data,
                    &root,
                    &previous(Uuid::new_v4(), ServiceChanged),
                    || false
                )
                .is_err()
        );
        let dispatch = stale_runtime.dispatch_lease().unwrap();
        assert_eq!(
            retire_foreign().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(dispatch);
        let journal_lock = File::open(
            data.join("sync-mutation-journal")
                .join(format!("{}.lock", binding.id())),
        )
        .unwrap();
        journal_lock.lock().unwrap();
        assert_eq!(
            retire_foreign().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(journal_lock);
        let cursor_lock = Store::acquire(&data, scope).unwrap();
        assert_eq!(
            retire_foreign().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(cursor_lock);

        original
            .use_local(&data, &root, &previous(binding.id(), AccessUnknown), || {
                true
            })
            .unwrap();
        assert!(stale_runtime.dispatch_lease().is_err());
        for namespace in [owner.service, other] {
            let reopened = open(namespace);
            assert!(reopened.load().unwrap().is_none());
            assert!(matches!(
                reopened.previous_binding().unwrap(),
                PreviousBinding::Retired
            ));
            reopened
                .use_local(&data, &root, &previous(binding.id(), AccessUnknown), || {
                    false
                })
                .unwrap();
        }
        assert!(pins.load().unwrap() == pin);
        assert_eq!(
            Store::acquire(&data, scope).unwrap().load().unwrap(),
            prior_cursor
        );
        assert!(journal.pending().unwrap().as_ref() == Some(&intent));
        assert_eq!(
            fs::read_to_string(root.join("Note.md")).unwrap(),
            "local edits"
        );
        let archives = fs::read_dir(data.join(BINDINGS))
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .unwrap()
                    .starts_with(".previous-")
            })
            .collect::<Vec<_>>();
        assert_eq!(archives.len(), 1);
        assert_eq!(fs::read(archives[0].path()).unwrap(), original_bytes);
        let next = foreign
            .create(
                ReservationOwner {
                    service: other,
                    ..owner
                },
                [9; 32],
            )
            .unwrap();
        assert_ne!(next.id(), binding.id());
        assert!(retire_foreign().is_err());
        assert_eq!(foreign.load().unwrap(), Some(next));
    }

    #[test]
    fn retirement_rejects_invalid_source_metadata_and_an_existing_archive() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().canonicalize().unwrap();
        let root = workspace(&data.join("workspace"));
        let owner = owner();
        let source = Source::read(&root).unwrap();
        let store = BindingStore::new(&data, "path:test", source.clone(), owner.service).unwrap();
        let foreign = BindingStore::new(&data, "path:test", source, [93; 32]).unwrap();
        let binding = store.create(owner, [3; 32]).unwrap();
        let active = data.join(BINDINGS).join(&store.file);
        let archive =
            data.join(BINDINGS)
                .join(format!(".previous-{}-{}", store.file, binding.id()));
        fs::write(&archive, "untouched").unwrap();
        let retire = || {
            foreign.use_local(
                &data,
                &root,
                &previous(binding.id(), ServiceChanged),
                || false,
            )
        };
        assert_eq!(retire().unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&archive).unwrap(), "untouched");
        assert_eq!(store.load().unwrap().as_ref(), Some(&binding));
        fs::remove_file(archive).unwrap();
        let staged = root.join("original");
        fs::rename(root.join(".situate"), &staged).unwrap();
        fs::create_dir(root.join(".situate")).unwrap();
        fs::copy(
            staged.join("workspace.json"),
            root.join(".situate/workspace.json"),
        )
        .unwrap();
        assert!(retire().is_err());
        let wrong_source =
            BindingStore::new(&data, "path:test", Source::read(&root).unwrap(), [93; 32]).unwrap();
        assert!(wrong_source.previous_binding().is_err());
        fs::remove_dir_all(root.join(".situate")).unwrap();
        fs::rename(staged, root.join(".situate")).unwrap();
        fs::write(&active, "corrupt").unwrap();
        assert!(foreign.previous_binding().is_err());
        assert!(retire().is_err());
        assert_eq!(fs::read_to_string(&active).unwrap(), "corrupt");
    }

    #[test]
    fn reopening_after_the_archive_rename_never_restores_the_active_binding() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().canonicalize().unwrap();
        let root = workspace(&data.join("workspace"));
        let owner = owner();
        let open = || {
            BindingStore::new(
                &data,
                "path:test",
                Source::read(&root).unwrap(),
                owner.service,
            )
            .unwrap()
        };
        let original = open();
        let binding = original.create(owner, [3; 32]).unwrap();
        let directory = data.join(BINDINGS);
        fs::rename(
            directory.join(&original.file),
            directory.join(format!(".previous-{}-{}", original.file, binding.id())),
        )
        .unwrap();
        drop(original);

        let reopened = open();
        assert!(reopened.load().unwrap().is_none());
        assert!(matches!(
            reopened.previous_binding().unwrap(),
            PreviousBinding::Retired
        ));
        reopened
            .use_local(&data, &root, &previous(binding.id(), AccessUnknown), || {
                panic!("completed retirement must not need runtime proof")
            })
            .unwrap();
        assert!(reopened.load().unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn binding_rejects_non_private_or_indirect_storage() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().canonicalize().unwrap();
        let root = workspace(&data.join("workspace"));
        let owner = owner();
        let store = BindingStore::new(
            &data,
            "path:test",
            Source::read(&root).unwrap(),
            owner.service,
        )
        .unwrap();
        let dir = data.join(BINDINGS);
        let other = data.join("other");
        fs::create_dir(&other).unwrap();
        symlink(&other, &dir).unwrap();
        assert!(store.load().is_err());
        assert!(store.create(owner, [3; 32]).is_err());
        assert!(fs::read_dir(&other).unwrap().next().is_none());
        fs::remove_file(&dir).unwrap();
        let saved = store.create(owner, [3; 32]).unwrap();
        let record = dir.join(&store.file);
        let link = data.join("record-link");
        fs::hard_link(&record, &link).unwrap();
        assert!(store.load().is_err());
        fs::remove_file(&link).unwrap();
        fs::set_permissions(&record, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(store.load().is_err());
        fs::set_permissions(&record, fs::Permissions::from_mode(0o600)).unwrap();
        fs::rename(&record, &link).unwrap();
        symlink(&link, &record).unwrap();
        assert!(store.load().is_err());
        fs::remove_file(&record).unwrap();
        fs::create_dir(&record).unwrap();
        assert!(store.load().is_err());
        fs::remove_dir(&record).unwrap();
        fs::rename(&link, &record).unwrap();
        assert_eq!(store.load().unwrap(), Some(saved));
    }

    #[test]
    fn switching_accounts_after_key_dismissal_preserves_the_original_reservation() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().canonicalize().unwrap();
        let root = workspace(&data.join("workspace"));
        let first = owner();
        let second = owner();
        let reopen = || {
            BindingStore::new(
                &data,
                "path:test",
                Source::read(&root).unwrap(),
                first.service,
            )
            .unwrap()
        };
        let original = reopen().create(first, [3; 32]).unwrap();
        let journal = MutationJournal::open(&data, original.id()).unwrap();
        let request = first.request([3; 32]);
        let intent =
            PendingMutation::new(original.id(), first.key([3; 32]), request.encode()).unwrap();
        journal.prepare_reservation(&intent).unwrap();
        let store = reopen();
        let switch = || store.switch_unconfirmed_account(&data, &root, &original, second, [4; 32]);
        assert!(switch().unwrap().is_none());
        let receipt = ReservationResponse::Receipt(ReservationReceipt::Committed { copy: v4() })
            .encode(request)
            .unwrap();
        journal
            .record_reservation_receipt(&intent, &receipt)
            .unwrap();

        let dispatch = store.dispatch_lease().unwrap();
        assert_eq!(switch().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(reopen().load().unwrap().as_ref(), Some(&original));
        drop(dispatch);

        let (replacement, lease) = switch().unwrap().unwrap();
        drop(lease);
        assert_ne!(replacement.id(), original.id());
        assert_eq!(replacement.owner().unwrap().identity, second.identity);
        assert_eq!(replacement.reservation().unwrap(), [4; 32]);
        assert!(matches!(replacement.phase(&data), Ok(Phase::Reserve)));
        assert!(store.is_retired(&original).unwrap());
        assert!(matches!(original.phase(&data), Ok(Phase::ShowKey(_))));
        assert!(switch().is_err());
        assert_eq!(reopen().load().unwrap(), Some(replacement));
    }

    #[test]
    fn publication_is_not_complete_while_its_original_request_is_pending() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().canonicalize().unwrap();
        let source = workspace(&data.join("workspace"));
        let owner = owner();
        let binding = BindingStore::new(
            &data,
            "path:first",
            Source::read(&source).unwrap(),
            owner.service,
        )
        .unwrap()
        .create(owner, [3; 32])
        .unwrap();
        let journal = MutationJournal::open(dir.path(), binding.id()).unwrap();
        let copy = v4();
        let reservation = binding.reservation().unwrap();
        let request = owner.request(reservation);
        let original =
            PendingMutation::new(binding.id(), owner.key(reservation), request.encode()).unwrap();
        journal.prepare_reservation(&original).unwrap();
        assert!(matches!(binding.phase(dir.path()), Ok(Phase::Reserve)));
        let receipt = ReservationResponse::Receipt(ReservationReceipt::Committed { copy })
            .encode(request)
            .unwrap();
        journal
            .record_reservation_receipt(&original, &receipt)
            .unwrap();
        let Phase::ShowKey(target) = binding.phase(dir.path()).unwrap() else {
            panic!("expected a reserved copy");
        };
        assert_eq!(target.scope.copy, copy);
        let scope = target.pin_scope();
        let genesis = MutationKey {
            action: 0,
            operation: [4; 32],
            copy: Some(scope.copy),
            ..owner.key(reservation)
        };
        let genesis =
            PendingMutation::new(binding.id(), genesis, b"synthetic genesis".to_vec()).unwrap();
        journal.prepare(&genesis).unwrap();
        assert!(
            matches!(binding.phase(dir.path()), Ok(Phase::Genesis(_, operation)) if operation == [4; 32])
        );
        let store = BindingStore::new(
            &data,
            "path:first",
            Source::read(&source).unwrap(),
            owner.service,
        )
        .unwrap();
        let other = ReservationOwner {
            identity: SessionIdentity {
                account: v4(),
                device: v4(),
            },
            ..owner
        };
        assert!(
            store
                .switch_unconfirmed_account(&data, &source, &binding, other, [8; 32])
                .unwrap()
                .is_none()
        );
        assert_eq!(store.load().unwrap().as_ref(), Some(&binding));
        assert_eq!(journal.pending().unwrap().unwrap().body(), genesis.body());
        let pins = PinStore::open(dir.path(), scope).unwrap();
        let signing = Ed25519KeyPair::from_seed_unchecked(&[5; 32]).unwrap();
        let pin = Pin {
            scope,
            genesis_key: signing.public_key().as_ref().try_into().unwrap(),
            counter: 0,
            entry_hash: [6; 32],
            epoch: NonZeroU64::MIN,
            recovery_generation: NonZeroU64::MIN,
            head_revision: None,
            key_ref: KeyRef::new(Uuid::new_v4()),
        };
        pins.initialize_new(&pin).unwrap();
        journal
            .record_creator_completion(&genesis, pin.entry_hash)
            .unwrap();
        assert!(matches!(
            binding.phase(dir.path()),
            Ok(Phase::FirstUpload(_))
        ));
        let make_publication = |counter, previous, label: u8| {
            let operation = [label; 32];
            let revision = [label + 1; 32];
            let head = Head::new(
                revision,
                UnitRef::new([12; 32], 96, [13; 32]).unwrap(),
                vec![UnitRef::new([14; 32], 96, [15; 32]).unwrap()],
                (counter > 1).then_some([7; 20]),
                [label; 20],
            )
            .unwrap();
            let entry = EntryBody {
                actor: target.device,
                operation,
                transition: Transition::Publication {
                    counter: NonZeroU64::new(counter).unwrap(),
                    previous,
                    head,
                },
            }
            .sign(&target.scope, &signing)
            .unwrap();
            let hash = entry.hash(&target.scope);
            let request = PublicationRequest::publish(target.scope, entry).unwrap();
            let pending = PendingMutation::new(
                binding.id(),
                MutationKey {
                    action: 4,
                    operation,
                    ..genesis.key()
                },
                request.encode(),
            )
            .unwrap();
            (pending, revision, hash)
        };
        let (publication, revision, hash) = make_publication(1, pin.entry_hash, 7);
        journal
            .prepare_publication(&publication, |file| file.write_all(b"synthetic ciphertext"))
            .unwrap();
        let advanced = Pin {
            counter: 1,
            entry_hash: hash,
            head_revision: Some(revision),
            ..pin
        };
        pins.compare_and_replace(&pin, &advanced).unwrap();
        assert!(matches!(
            binding.phase(dir.path()),
            Ok(Phase::ResumeUpload(_))
        ));
        let reopen = || OpenLinkedBinding::load(&data, "path:first", &source, owner.service);
        assert!(matches!(reopen(), Err(ref error) if error.kind() == io::ErrorKind::NotFound));
        journal
            .resolve_publication(&publication, Resolution::VerifiedAndPinnedCommit)
            .unwrap();
        assert!(matches!(binding.phase(dir.path()), Ok(Phase::Published)));
        let (following, revision, hash) = make_publication(2, advanced.entry_hash, 16);
        journal
            .prepare_publication(&following, |file| file.write_all(b"synthetic ciphertext"))
            .unwrap();
        assert!(matches!(binding.phase(dir.path()), Ok(Phase::Published)));
        assert_eq!(reopen().unwrap().scope(), target.scope);
        let later = Pin {
            counter: 2,
            entry_hash: hash,
            head_revision: Some(revision),
            ..advanced
        };
        pins.compare_and_replace(&advanced, &later).unwrap();
        assert!(matches!(binding.phase(dir.path()), Ok(Phase::Published)));
        assert_eq!(journal.pending().unwrap().unwrap().body(), following.body());
    }
}
