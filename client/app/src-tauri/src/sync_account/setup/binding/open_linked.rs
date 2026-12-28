use std::path::PathBuf;

use super::*;
use crate::sync_account::portable::private_data_root;
#[cfg(any(target_vendor = "apple", windows))]
use crate::sync_account::{
    recipient_keys::{self, RecipientKeys},
    setup::creator::{lookup_creator_device_keys, published_creator_pin},
};
#[cfg(any(target_vendor = "apple", windows))]
use situate_core::sync_pin::Pin;

mod local_use;

pub(in crate::sync_account) struct OpenBindingCandidate {
    data: PathBuf,
    workspace: PathBuf,
    store: BindingStore,
    source: Source,
    binding: Binding,
}

impl OpenBindingCandidate {
    pub(in crate::sync_account) fn load(
        app_data: &Path,
        location: &str,
        workspace: &Path,
        service: Id,
    ) -> io::Result<Self> {
        let data = private_data_root(app_data)?;
        let source = Source::read(workspace)?;
        let store = BindingStore::new(&data, location, source.clone(), service)?;
        let binding = store.load()?.ok_or(io::ErrorKind::NotFound)?;
        Ok(Self {
            data,
            workspace: workspace.to_owned(),
            store,
            source,
            binding,
        })
    }

    pub(in crate::sync_account) fn published_references(&self) -> io::Result<(Scope, UuidV4)> {
        self.recheck()?;
        let references = self.binding.published_scope(&self.data)?;
        self.recheck()?;
        Ok(references)
    }

    fn recheck(&self) -> io::Result<()> {
        if Source::read(&self.workspace)? != self.source
            || self.store.load()?.as_ref() != Some(&self.binding)
            || directory_id(&open_dir(&self.data)?)? != directory_id(&self.store.base)?
            || Source::read(&self.workspace)? != self.source
        {
            return Err(invalid());
        }
        Ok(())
    }
}

pub(in crate::sync_account) struct OpenLinkedBinding {
    candidate: OpenBindingCandidate,
    scope: Scope,
    actor: UuidV4,
}

#[allow(
    dead_code,
    reason = "Native linked-workspace consumers use different binding metadata."
)]
impl OpenLinkedBinding {
    pub(in crate::sync_account) fn load(
        app_data: &Path,
        location: &str,
        workspace: &Path,
        service: Id,
    ) -> io::Result<Self> {
        let candidate = OpenBindingCandidate::load(app_data, location, workspace, service)?;
        let (scope, actor) = candidate.published_references()?;
        Ok(Self {
            candidate,
            scope,
            actor,
        })
    }

    pub(in crate::sync_account) fn id(&self) -> Uuid {
        self.candidate.binding.id()
    }

    pub(in crate::sync_account) fn scope(&self) -> Scope {
        self.scope
    }

    pub(in crate::sync_account) fn actor(&self) -> UuidV4 {
        self.actor
    }

    pub(in crate::sync_account) fn data(&self) -> &Path {
        &self.candidate.data
    }

    pub(in crate::sync_account) fn workspace_identity(&self) -> &str {
        &self.candidate.source.workspace
    }

    pub(in crate::sync_account) fn is_creator(&self) -> bool {
        matches!(self.candidate.binding.origin, Origin::Creator { .. })
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(in crate::sync_account) fn creator_key_pin(&self, pin: Pin) -> io::Result<Option<Pin>> {
        if pin.scope != self.pin_scope() {
            return Err(invalid());
        }
        if self.is_creator() {
            return Ok(Some(pin));
        }
        // A second folder has its own checkpoint but the same device identity.
        let original = published_creator_pin(self.data(), pin.scope)?;
        if original.is_some_and(|p| p.genesis_key != pin.genesis_key || p.epoch != pin.epoch) {
            return Err(invalid());
        }
        Ok(original)
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(in crate::sync_account) fn device_keys(&self, pin: Pin) -> io::Result<RecipientKeys> {
        if let Some(original) = self.creator_key_pin(pin)? {
            let keys = lookup_creator_device_keys(&original).map_err(io::Error::other)?;
            return Ok(RecipientKeys {
                signing: keys.signing,
                hpke: keys.hpke,
            });
        }
        RecipientKeys::load(&recipient_keys::VAULT, self.scope(), self.actor(), false)
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(in crate::sync_account::setup) fn workspace_path(&self) -> &Path {
        &self.candidate.workspace
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(in crate::sync_account::setup) fn pin_scope(&self) -> PinScope {
        PinScope {
            binding: self.id(),
            service: self.scope.service,
            account: self.candidate.binding.account,
            copy: Uuid::from_bytes(*self.scope.copy.as_bytes()),
            device: self.candidate.binding.device,
        }
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(in crate::sync_account::setup) fn replace_after_restart(&self, pin: Pin) -> io::Result<()> {
        let old = self.pin_scope();
        if pin.scope.binding == old.binding
            || pin.scope.copy == old.copy
            || pin.scope
                != (PinScope {
                    binding: pin.scope.binding,
                    copy: pin.scope.copy,
                    ..old
                })
            || pin.counter != 1
            || pin.key_ref.is_none()
        {
            return Err(invalid());
        }
        let record = Binding {
            source: self.candidate.source.clone(),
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
        let store = &self.candidate.store;
        store.persist_with(&record, |dir, stage| {
            store.flush_current(dir)?;
            self.recheck()?;
            dir.rename(stage, dir, &store.file)
        })
    }

    pub(in crate::sync_account::setup) fn is_retired(&self) -> bool {
        self.candidate
            .store
            .is_retired(&self.candidate.binding)
            .unwrap_or(false)
    }

    pub(in crate::sync_account) fn dispatch_lease(&self) -> io::Result<File> {
        let lease = self.candidate.store.dispatch_lease()?;
        self.recheck()?;
        Ok(lease)
    }

    pub(in crate::sync_account) fn recheck(&self) -> io::Result<()> {
        self.candidate.recheck()
    }
}

impl Binding {
    fn published_scope(&self, data: &Path) -> io::Result<(Scope, UuidV4)> {
        let owner = self.owner()?;
        let copy = match self.origin {
            Origin::Restored { copy, .. } => {
                if !matches!(self.phase(data)?, Phase::Linked) {
                    return Err(invalid());
                }
                UuidV4::from_bytes(*copy.as_bytes()).map_err(|_| invalid())?
            }
            Origin::Creator { reservation } => {
                if !matches!(self.phase(data)?, Phase::Published) {
                    return Err(io::ErrorKind::NotFound.into());
                }
                let journal = MutationJournal::open(data, self.id)?;
                let ReservationJournalState::Resolved { key, body } =
                    journal.reservation_state()?
                else {
                    return Err(invalid());
                };
                if key != owner.key(reservation) {
                    return Err(invalid());
                }
                let Ok(ReservationResponse::Receipt(ReservationReceipt::Committed { copy })) =
                    ReservationResponse::decode(owner.request(reservation), &body)
                else {
                    return Err(invalid());
                };
                let scope = PinScope {
                    binding: self.id,
                    service: self.service,
                    account: self.account,
                    copy: Uuid::from_bytes(*copy.as_bytes()),
                    device: self.device,
                };
                let (genesis, _) = journal.creator_completion()?.ok_or_else(invalid)?;
                let pin = PinStore::open(data, scope)?.load()?;
                if genesis.action != 0
                    || !matches_scope(genesis, scope)
                    || pin.counter == 0
                    || pin.head_revision.is_none()
                    || pin.key_ref.is_none()
                {
                    return Err(invalid());
                }
                copy
            }
        };
        Ok((
            Scope {
                service: self.service,
                account: owner.identity.account,
                copy,
            },
            owner.identity.device,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use situate_core::{
        sync_mutation_journal::{MutationKey, PendingMutation},
        sync_pin::{KeyRef, Pin},
    };
    use std::{fs, num::NonZeroU64};

    #[test]
    fn restored_selection_requires_its_installed_pin_and_original_app_data() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let data = root.join("data");
        fs::create_dir(&data).unwrap();
        let workspace = root.join("workspace");
        fs::create_dir_all(workspace.join(".situate")).unwrap();
        workspace_identity::admit(&workspace).unwrap();
        let location = "path:restored-fixture";
        let scope = PinScope {
            binding: Uuid::new_v4(),
            service: [2; 32],
            account: Uuid::new_v4(),
            copy: Uuid::new_v4(),
            device: Uuid::new_v4(),
        };
        let installed = InstalledRevision {
            counter: 1,
            entry_hash: [6; 32],
            revision: [8; 32],
        };
        let source = Source::read(&workspace).unwrap();
        let store = BindingStore::new(&data, location, source.clone(), scope.service).unwrap();
        store
            .persist(&Binding {
                source,
                id: scope.binding,
                service: scope.service,
                account: scope.account,
                device: scope.device,
                origin: Origin::Restored {
                    copy: scope.copy,
                    installed: Some(installed),
                },
            })
            .unwrap();
        let open = || OpenLinkedBinding::load(&data, location, &workspace, scope.service);
        assert!(open().is_err());
        PinStore::open(&data, scope)
            .unwrap()
            .initialize_new(&Pin {
                scope,
                genesis_key: [5; 32],
                counter: 1,
                entry_hash: [6; 32],
                epoch: NonZeroU64::MIN,
                recovery_generation: NonZeroU64::MIN,
                head_revision: Some([8; 32]),
                key_ref: KeyRef::new(Uuid::new_v4()),
            })
            .unwrap();
        let held = open().unwrap();
        assert!(!held.is_creator());
        assert_eq!(held.id(), scope.binding);
        assert_eq!(held.scope().copy.as_bytes(), scope.copy.as_bytes());
        assert_eq!(held.actor().as_bytes(), scope.device.as_bytes());
        assert!(held.sync_enabled().unwrap());
        let saved = PinStore::open(&data, scope).unwrap().load().unwrap();
        #[cfg(any(target_vendor = "apple", windows))]
        assert!(held.creator_key_pin(saved).unwrap().is_none());
        held.set_sync_enabled(false).unwrap();
        assert!(!open().unwrap().sync_enabled().unwrap());
        assert!(PinStore::open(&data, scope).unwrap().load().unwrap() == saved);
        open().unwrap().set_sync_enabled(true).unwrap();
        assert!(held.sync_enabled().unwrap());

        let clone = root.join("clone");
        fs::create_dir_all(clone.join(".situate")).unwrap();
        fs::copy(
            workspace.join(".situate/workspace.json"),
            clone.join(".situate/workspace.json"),
        )
        .unwrap();
        assert_eq!(
            workspace_identity::read(&workspace),
            workspace_identity::read(&clone)
        );
        assert!(OpenLinkedBinding::load(&data, "path:clone", &clone, scope.service).is_err());
        assert!(OpenLinkedBinding::load(&data, location, &clone, scope.service).is_err());
        assert!(held.recheck().is_ok());

        #[cfg(windows)]
        {
            assert_eq!(
                fs::rename(&data, root.join("old-data"))
                    .unwrap_err()
                    .raw_os_error(),
                Some(32)
            );
            held.recheck().unwrap();
            drop(held);
            drop(store);
            fs::rename(&data, root.join("old-data")).unwrap();
            fs::create_dir(&data).unwrap();
            assert!(open().is_err());
        }
        #[cfg(not(windows))]
        {
            fs::rename(&data, root.join("old-data")).unwrap();
            fs::create_dir(&data).unwrap();
            assert!(held.recheck().is_err());
        }
    }

    #[test]
    fn creator_selection_requires_published_binding_and_rejects_replaced_directory() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let data = root.join("data");
        fs::create_dir(&data).unwrap();
        let workspace = root.join("workspace");
        fs::create_dir_all(workspace.join(".situate")).unwrap();
        workspace_identity::admit(&workspace).unwrap();
        let location = "path:fixture";
        let service = [8; 32];
        let v4 = || UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap();
        let owner = ReservationOwner {
            service,
            identity: SessionIdentity {
                account: v4(),
                device: v4(),
            },
        };
        let copy = v4();
        let open = || OpenLinkedBinding::load(&data, location, &workspace, service);
        assert_eq!(open().err().unwrap().kind(), io::ErrorKind::NotFound);
        let binding =
            BindingStore::new(&data, location, Source::read(&workspace).unwrap(), service)
                .unwrap()
                .create(owner, [3; 32])
                .unwrap();
        let journal = MutationJournal::open(&data, binding.id()).unwrap();
        let reservation = binding.reservation().unwrap();
        let request = owner.request(reservation);
        let pending =
            PendingMutation::new(binding.id(), owner.key(reservation), request.encode()).unwrap();
        journal.prepare_reservation(&pending).unwrap();
        let recorded = ReservationResponse::Receipt(ReservationReceipt::Committed { copy })
            .encode(request)
            .unwrap();
        journal
            .record_reservation_receipt(&pending, &recorded)
            .unwrap();
        assert!(open().is_err());

        let scope = PinScope {
            binding: binding.id(),
            service,
            account: Uuid::from_bytes(*owner.identity.account.as_bytes()),
            copy: Uuid::from_bytes(*copy.as_bytes()),
            device: Uuid::from_bytes(*owner.identity.device.as_bytes()),
        };
        let genesis = PendingMutation::new(
            binding.id(),
            MutationKey {
                action: 0,
                operation: [4; 32],
                copy: Some(scope.copy),
                ..owner.key(reservation)
            },
            vec![1],
        )
        .unwrap();
        journal.prepare(&genesis).unwrap();
        let pins = PinStore::open(&data, scope).unwrap();
        let first = Pin {
            scope,
            genesis_key: [5; 32],
            counter: 0,
            entry_hash: [6; 32],
            epoch: NonZeroU64::MIN,
            recovery_generation: NonZeroU64::MIN,
            head_revision: None,
            key_ref: KeyRef::new(Uuid::new_v4()),
        };
        pins.initialize_new(&first).unwrap();
        journal
            .record_creator_completion(&genesis, first.entry_hash)
            .unwrap();
        assert!(open().is_err());
        let published = Pin {
            counter: 1,
            entry_hash: [7; 32],
            head_revision: Some([9; 32]),
            ..first
        };
        pins.compare_and_replace(&first, &published).unwrap();
        assert_eq!(open().unwrap().scope().copy, copy);
        let journal_lock = File::open(
            data.join("sync-mutation-journal")
                .join(format!("{}.lock", binding.id())),
        )
        .unwrap();
        journal_lock.lock().unwrap();
        assert_eq!(open().err().unwrap().kind(), io::ErrorKind::WouldBlock);
        drop(journal_lock);
        assert_eq!(open().unwrap().scope().copy, copy);

        let advanced = Pin {
            counter: 2,
            entry_hash: [8; 32],
            ..published
        };
        pins.compare_and_replace(&published, &advanced).unwrap();
        let held = open().unwrap();
        assert_eq!(held.scope().copy, copy);
        assert_eq!(held.actor(), owner.identity.device);
        assert!(held.is_creator());
        assert_eq!(held.data(), data);
        assert_eq!(
            held.workspace_identity(),
            workspace_identity::read(&workspace).unwrap()
        );
        held.recheck().unwrap();

        let backup = root.join("original");
        fs::rename(&workspace, &backup).unwrap();
        fs::create_dir_all(workspace.join(".situate")).unwrap();
        fs::copy(
            backup.join(".situate/workspace.json"),
            workspace.join(".situate/workspace.json"),
        )
        .unwrap();
        assert!(held.recheck().is_err());
        assert!(open().is_err());
    }
}
