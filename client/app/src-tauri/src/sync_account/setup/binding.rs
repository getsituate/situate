use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use situate_core::{
    sync_mutation_journal::{MutationJournal, ReservationJournalState},
    sync_pin::{Pin, PinScope, PinStore},
    workspace_identity, workspaces,
};
use situate_sync_protocol::{
    Id, ReservationReceipt, ReservationRejection, ReservationResponse, Scope, SessionIdentity,
    UuidV4,
};
use uuid::Uuid;

use super::creator::CreatorTarget;
use crate::sync_account::{portable::private_data_root, reservation::ReservationOwner};

const MAX_RECORD_BYTES: u64 = 4096;

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    workspace: String,
    id: Uuid,
    service: Id,
    account: Uuid,
    device: Uuid,
    origin: Origin,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Origin {
    Creator { reservation: Id },
    Restored { copy: Uuid },
}

pub(super) struct BindingStore {
    file: PathBuf,
    workspace: String,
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
    pub(super) fn new(data: &Path, location: &str, workspace: String, service: Id) -> Self {
        let local = Sha256::digest(location.as_bytes());
        let name = format!("{local:x}.json");
        Self {
            file: data.join("sync-bindings-v1").join(name),
            workspace,
            service,
        }
    }

    pub(super) fn load(&self) -> io::Result<Option<Binding>> {
        let file = match File::open(&self.file) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAX_RECORD_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(invalid());
        }
        let binding: Binding = serde_json::from_slice(&bytes)?;
        if binding.workspace != self.workspace
            || binding.service != self.service
            || UuidV4::from_bytes(*binding.id.as_bytes()).is_err()
            || match binding.origin {
                Origin::Creator { reservation } => reservation == [0; 32],
                Origin::Restored { copy } => UuidV4::from_bytes(*copy.as_bytes()).is_err(),
            }
        {
            return Err(invalid());
        }
        binding.owner()?;
        self.flush()?;
        Ok(Some(binding))
    }

    pub(super) fn create(&self, owner: ReservationOwner, reservation: Id) -> io::Result<Binding> {
        if owner.service != self.service || reservation == [0; 32] {
            return Err(invalid());
        }
        let record = Binding {
            workspace: self.workspace.clone(),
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
        let dir = self.file.parent().ok_or_else(invalid)?;
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut temp, record)?;
        temp.write_all(b"\n")?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(&self.file)?;
        self.flush()
    }

    fn flush(&self) -> io::Result<()> {
        let dir = self.file.parent().ok_or_else(invalid)?;
        File::open(dir)?.sync_all()?;
        File::open(dir.parent().ok_or_else(invalid)?)?.sync_all()
    }
}

/// The path must come from the verified install of the revision named by `pin`.
#[allow(
    dead_code,
    reason = "The restore coordinator owns the installation handoff."
)]
pub(in crate::sync_account) fn attach_restored(
    app_data: &Path,
    installed_path: &Path,
    pin: &Pin,
) -> io::Result<()> {
    let data = private_data_root(app_data)?;
    if pin.head_revision.is_none()
        || pin.key_ref.is_none()
        || PinStore::open(&data, pin.scope)?.load()? != *pin
    {
        return Err(invalid());
    }
    let location = workspaces::inspect(installed_path).map_err(io::Error::other)?;
    let identity = workspace_identity::read(Path::new(&location.handle)).ok_or_else(invalid)?;
    let store = BindingStore::new(&data, &location.id, identity, pin.scope.service);
    let record = Binding {
        workspace: store.workspace.clone(),
        id: pin.scope.binding,
        service: pin.scope.service,
        account: pin.scope.account,
        device: pin.scope.device,
        origin: Origin::Restored {
            copy: pin.scope.copy,
        },
    };
    record.owner()?;
    match store.load()? {
        Some(existing) if existing == record => Ok(()),
        Some(_) => Err(io::ErrorKind::AlreadyExists.into()),
        None => store.persist(&record),
    }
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
        if let Origin::Restored { copy } = self.origin {
            let scope = PinScope {
                binding: self.id,
                service: self.service,
                account: self.account,
                copy,
                device: self.device,
            };
            let pin = PinStore::open(data, scope)?.load()?;
            if pin.head_revision.is_some() && pin.key_ref.is_some() {
                return Ok(Phase::Linked);
            }
            return Err(invalid());
        }
        let journal = MutationJournal::open(data, self.id)?;
        let owner = self.owner()?;
        let reservation = self.reservation()?;
        let expected = owner.key(reservation);
        let pending = journal.pending()?;
        let complete = journal.creator_completion()?;
        let copy = match journal.reservation_state()? {
            ReservationJournalState::Empty if pending.is_none() && complete.is_none() => {
                return Ok(Phase::Reserve);
            }
            ReservationJournalState::Pending(original)
                if original.key() == expected
                    && pending.as_ref() == Some(&original)
                    && complete.is_none() =>
            {
                return Ok(Phase::Reserve);
            }
            ReservationJournalState::Resolved { key, body } if key == expected => {
                let request = owner.request(reservation);
                if pending.as_ref().is_some_and(|packet| {
                    packet.key() == expected && packet.body() == request.encode()
                }) && complete.is_none()
                {
                    return Ok(Phase::Reserve);
                }
                match ReservationResponse::decode(request, &body) {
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
        let pin = match PinStore::open(data, scope)?.load() {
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
                (Some(packet), 0 | 1, _)
                    if packet.key().action == 4 && matches_scope(packet.key(), scope) =>
                {
                    Ok(Phase::ResumeUpload(target))
                }
                (None, 1, Some(_)) => Ok(Phase::Published),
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
    use std::num::NonZeroU64;

    use situate_core::{
        sync_mutation_journal::{MutationKey, PendingMutation, Resolution},
        sync_pin::KeyRef,
    };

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

    #[test]
    fn binding_survives_reopen_without_following_a_copied_or_replaced_folder() {
        let dir = tempfile::tempdir().unwrap();
        let owner = owner();
        let store = |location, workspace: &str, service| {
            BindingStore::new(dir.path(), location, workspace.into(), service)
        };
        let original = store("path:first", "workspace-1", owner.service);
        assert!(original.load().unwrap().is_none());
        let written = original.create(owner, [3; 32]).unwrap();
        let reopened = store("path:first", "workspace-1", owner.service);
        assert!(reopened.create(owner, [4; 32]).is_err());
        assert_eq!(reopened.load().unwrap(), Some(written));
        assert!(
            store("path:copy", "workspace-1", owner.service)
                .load()
                .unwrap()
                .is_none()
        );
        assert!(
            store("path:first", "workspace-2", owner.service)
                .load()
                .is_err()
        );
        assert!(store("path:first", "workspace-1", [4; 32]).load().is_err());
    }

    #[test]
    fn attaching_an_installed_copy_keeps_its_pin_scope_and_cannot_replace_another_binding() {
        let data = tempfile::tempdir().unwrap();
        let installed = tempfile::tempdir().unwrap();
        fs::create_dir(installed.path().join(".situate")).unwrap();
        let identity = workspace_identity::admit(installed.path()).unwrap();
        let owner = owner();
        let location = workspaces::inspect(installed.path()).unwrap();
        let store = BindingStore::new(data.path(), &location.id, identity, owner.service);
        let scope = PinScope {
            binding: Uuid::new_v4(),
            service: owner.service,
            account: Uuid::from_bytes(*owner.identity.account.as_bytes()),
            copy: Uuid::new_v4(),
            device: Uuid::from_bytes(*owner.identity.device.as_bytes()),
        };
        let pin = Pin {
            scope,
            genesis_key: [5; 32],
            counter: 1,
            entry_hash: [6; 32],
            epoch: NonZeroU64::MIN,
            recovery_generation: NonZeroU64::MIN,
            head_revision: Some([7; 32]),
            key_ref: KeyRef::new(Uuid::new_v4()),
        };
        assert!(attach_restored(data.path(), installed.path(), &pin).is_err());
        assert!(store.load().unwrap().is_none());
        PinStore::open(data.path(), scope)
            .unwrap()
            .initialize_new(&pin)
            .unwrap();
        attach_restored(data.path(), installed.path(), &pin).unwrap();
        attach_restored(data.path(), installed.path(), &pin).unwrap();
        let linked = store.load().unwrap().unwrap();
        assert_eq!(linked.id(), pin.scope.binding);
        assert_eq!(linked.owner().unwrap().identity, owner.identity);
        assert!(matches!(linked.phase(data.path()), Ok(Phase::Linked)));
        let competitor = Pin {
            scope: PinScope {
                binding: Uuid::new_v4(),
                ..scope
            },
            ..pin
        };
        PinStore::open(data.path(), competitor.scope)
            .unwrap()
            .initialize_new(&competitor)
            .unwrap();
        assert_eq!(
            attach_restored(data.path(), installed.path(), &competitor)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(store.load().unwrap(), Some(linked));
    }

    #[test]
    fn publication_is_not_complete_while_its_original_request_is_pending() {
        let dir = tempfile::tempdir().unwrap();
        let owner = owner();
        let binding = BindingStore::new(
            dir.path(),
            "path:first",
            "workspace-1".into(),
            owner.service,
        )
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
        let pins = PinStore::open(dir.path(), scope).unwrap();
        let pin = Pin {
            scope,
            genesis_key: [5; 32],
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
        let publication = PendingMutation::new(
            binding.id(),
            MutationKey {
                action: 4,
                operation: [7; 32],
                ..genesis.key()
            },
            b"synthetic publication".to_vec(),
        )
        .unwrap();
        journal
            .prepare_publication(&publication, |file| file.write_all(b"synthetic ciphertext"))
            .unwrap();
        let advanced = Pin {
            counter: 1,
            entry_hash: [8; 32],
            head_revision: Some([9; 32]),
            ..pin
        };
        pins.compare_and_replace(&pin, &advanced).unwrap();
        assert!(matches!(
            binding.phase(dir.path()),
            Ok(Phase::ResumeUpload(_))
        ));
        journal
            .resolve_publication(&publication, Resolution::VerifiedAndPinnedCommit)
            .unwrap();
        assert!(matches!(binding.phase(dir.path()), Ok(Phase::Published)));
    }
}
