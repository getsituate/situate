use super::*;
use crate::sync_account::setup::exchange::cursor::Store;
use situate_core::sync_portable_inventory::CompleteWorkspace;

pub(in crate::sync_account) fn check_restore_destination(
    data: &Path,
    destination: &str,
    workspace: &CompleteWorkspace,
    service: [u8; 32],
) -> io::Result<()> {
    let (root, marker) = workspace.installation_directories()?;
    let store = BindingStore::new(
        data,
        &situate_core::workspaces::sync_destination(Path::new(destination))
            .map_err(io::Error::other)?
            .id,
        Source::read_opened(root, marker)?,
        service,
    )?;
    if let Some(old) = store.read_active()? {
        store.with_displaced(data, &old, |_, _| Ok(()))?;
    }
    Ok(())
}

#[cfg(test)]
pub(in crate::sync_account) fn seed_displaced_restore(
    installed: &InstalledAdmission<'_>,
    baseline: crate::sync_account::setup::exchange::Integrated,
    previous_root: &Path,
) -> std::path::PathBuf {
    let (store, _) = restored_record(installed).unwrap();
    let data = installed.app_data_path();
    let previous = Pin {
        scope: PinScope {
            binding: Uuid::new_v4(),
            service: [67; 32],
            account: Uuid::new_v4(),
            copy: Uuid::new_v4(),
            device: Uuid::new_v4(),
        },
        ..*installed.pin()
    };
    let scope = previous.scope;
    let mut old = Binding {
        source: Source::read(previous_root).unwrap(),
        id: scope.binding,
        service: scope.service,
        account: scope.account,
        device: scope.device,
        origin: Origin::Restored {
            copy: scope.copy,
            installed: Some(InstalledRevision {
                counter: previous.counter,
                entry_hash: previous.entry_hash,
                revision: previous.head_revision.unwrap(),
            }),
        },
    };
    store.persist(&old).unwrap();
    let active = data.join(BINDINGS).join(&store.file);
    let bytes = std::fs::read(&active).unwrap();
    assert!(attach_restored(installed).is_err());
    PinStore::open(data, scope)
        .unwrap()
        .initialize_new(&previous)
        .unwrap();
    Store::acquire(data, scope)
        .unwrap()
        .record_installed(&previous, baseline)
        .unwrap();
    let held = store.dispatch_lease().unwrap();
    assert!(attach_restored(installed).is_err());
    drop(held);
    assert_eq!(std::fs::read(&active).unwrap(), bytes);
    old.source = store.source.clone();
    std::fs::write(&active, serde_json::to_vec(&old).unwrap()).unwrap();
    assert!(attach_restored(installed).is_err());
    old.source = Source::read(previous_root).unwrap();
    old.source.workspace = Uuid::new_v4().to_string();
    std::fs::write(&active, serde_json::to_vec(&old).unwrap()).unwrap();
    assert!(attach_restored(installed).is_err());
    std::fs::write(&active, bytes).unwrap();
    data.join(BINDINGS)
        .join(format!("{}{}", store.retired_prefix(), old.id))
}

impl BindingStore {
    pub(super) fn attach(
        &self,
        installed: &InstalledAdmission<'_>,
        record: &Binding,
    ) -> io::Result<()> {
        if let Some(old) = self.read_active()? {
            if old == *record {
                return Ok(());
            }
            if old.id == record.id {
                return Err(invalid());
            }
            self.with_displaced(installed.app_data_path(), &old, |dir, archive| {
                installed.verify()?;
                rename_noreplace(dir, &self.file, dir, archive)?;
                self.flush_current(dir)
            })?;
        }
        installed.verify()?;
        self.persist(record)
    }

    fn with_displaced(
        &self,
        data: &Path,
        old: &Binding,
        action: impl FnOnce(&Dir, &str) -> io::Result<()>,
    ) -> io::Result<()> {
        let Origin::Restored {
            copy,
            installed: Some(_),
        } = old.origin
        else {
            return Err(invalid());
        };
        // A matching workspace ID alone does not establish a replacement.
        // Both filesystem identities must belong to a different installation.
        if old.source.workspace != self.source.workspace
            || old.source.directory == self.source.directory
            || old.source.marker.is_none()
            || old.source.marker == self.source.marker
            || directory_id(&open_dir(data)?)? != directory_id(&self.base)?
        {
            return Err(invalid());
        }
        let _lease = self.lease(true)?;
        let dir = self.directory(false)?;
        let archive = format!("{}{}", self.retired_prefix(), old.id);
        MutationJournal::open(data, old.id)?.with_preserved_state(
            |pending, completion, reservation| {
                if pending.is_some()
                    || completion.is_some()
                    || !matches!(reservation, ReservationJournalState::Empty)
                {
                    return Err(invalid());
                }
                old.phase_with_pin(data, PinStore::try_load_preserved)?;
                let cursor = Store::acquire(data, old.pin_scope(copy))?;
                if !cursor.load()?.is_settled()
                    || self.read_record(&dir, &self.file)?.as_ref() != Some(old)
                    || self.read_record(&dir, &archive)?.is_some()
                {
                    return Err(invalid());
                }
                action(&dir, &archive)
            },
        )
    }
}
