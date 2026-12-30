use super::*;
use crate::sync_account::{
    setup::cursor::Store,
    setup_ipc::{Previous, PreviousReason},
};

pub(in crate::sync_account::setup) enum PreviousBinding {
    None,
    Current(Box<Binding>),
    Unavailable(Previous),
    Retired,
}

impl BindingStore {
    fn unavailable(&self, binding: &Binding) -> io::Result<Option<Previous>> {
        let binding_id = binding.id;
        if !binding.source.matches(&self.source) {
            // Bind the confirmation to both the archived record and the copy shown in Settings.
            let check = Sha256::digest(serde_json::to_vec(&(binding, &self.source, self.service))?);
            return Ok(Some(Previous {
                binding_id,
                reason: PreviousReason::FolderChanged,
                folder_check: Some(format!("{check:x}")),
            }));
        }
        Ok((binding.service != self.service).then_some(Previous {
            binding_id,
            reason: PreviousReason::ServiceChanged,
            folder_check: None,
        }))
    }

    pub(in crate::sync_account::setup) fn previous_binding(&self) -> io::Result<PreviousBinding> {
        if let Some(binding) = self.read_active()? {
            return Ok(match self.unavailable(&binding)? {
                Some(previous) => PreviousBinding::Unavailable(previous),
                None => PreviousBinding::Current(Box::new(binding)),
            });
        }
        let dir = match self.directory(false) {
            Ok(dir) => dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(PreviousBinding::None);
            }
            Err(error) => return Err(error),
        };
        let prefix = self.retired_prefix();
        let mut retired = false;
        for entry in dir.entries()? {
            let name = entry?.file_name();
            let Some(name) = name.to_str() else { continue };
            if let Some(id) = name.strip_prefix(&prefix) {
                let binding = self.read_record(&dir, name)?.ok_or_else(invalid)?;
                if Uuid::parse_str(id).ok() != Some(binding.id) {
                    return Err(invalid());
                }
                retired = true;
            }
        }
        Ok(if retired {
            PreviousBinding::Retired
        } else {
            PreviousBinding::None
        })
    }

    pub(in crate::sync_account::setup) fn dispatch_lease(&self) -> io::Result<File> {
        self.lease(false)
    }

    pub(super) fn lease(&self, exclusive: bool) -> io::Result<File> {
        let dir = self.directory(true)?;
        let mut options = OpenOptions::new();
        options
            .read(true)
            .write(true)
            .create(true)
            .follow(FollowSymlinks::No);
        private_file_options(&mut options);
        nonblocking_file_options(&mut options);
        let file = dir
            .open_with(format!("{}.lock", self.file), &options)?
            .into_std();
        if validate_record(&file)? != 0 {
            return Err(invalid());
        }
        if exclusive {
            file.try_lock().map_err(io::Error::from)?;
        } else {
            file.try_lock_shared().map_err(io::Error::from)?;
        }
        self.flush_current(&dir)?;
        Ok(file)
    }

    pub(in crate::sync_account::setup) fn switch_unconfirmed_account(
        &self,
        data: &Path,
        workspace: &Path,
        old: &Binding,
        owner: ReservationOwner,
        reservation: Id,
    ) -> io::Result<Option<(Binding, File)>> {
        let lease = self.lease(true)?;
        if owner.service != self.service
            || owner.identity == old.owner()?.identity
            || reservation == [0; 32]
            || directory_id(&open_dir(data)?)? != directory_id(&self.base)?
        {
            return Err(invalid());
        }
        if !matches!(old.origin, Origin::Creator { .. }) {
            return Ok(None);
        }
        let journal = MutationJournal::open(data, old.id)?;
        journal.with_preserved_state(|pending, completion, receipt| {
            let phase = old.creator_phase(
                data,
                PinStore::try_load_preserved,
                pending,
                completion,
                receipt,
            )?;
            if !matches!(phase, Phase::ShowKey(_)) {
                return Ok(None);
            }
            if Source::read(workspace)? != self.source || self.load()?.as_ref() != Some(old) {
                return Err(invalid());
            }
            let dir = self.directory(false)?;
            let archive = format!("{}{}", self.retired_prefix(), old.id);
            rename_noreplace(&dir, &self.file, &dir, &archive)?;
            self.flush_current(&dir)?;
            Ok(Some((self.create(owner, reservation)?, lease)))
        })
    }

    pub(in crate::sync_account::setup) fn use_local(
        &self,
        data: &Path,
        workspace: &Path,
        previous: &Previous,
        same_service_is_blocked: impl FnOnce() -> bool,
    ) -> io::Result<()> {
        let binding_id = previous.binding_id;
        let _lease = self.lease(true)?;
        let dir = self.directory(false)?;
        let archived = format!("{}{binding_id}", self.retired_prefix());
        let recheck_source = || {
            if Source::read(workspace)? != self.source
                || directory_id(&open_dir(data)?)? != directory_id(&self.base)?
            {
                return Err(invalid());
            }
            Ok(())
        };
        recheck_source()?;
        let Some(binding) = self.read_record(&dir, &self.file)? else {
            // Retrying an uncertain outcome may acknowledge the same rename, but not a new binding.
            return match self.read_record(&dir, &archived)? {
                Some(saved)
                    if saved.id == binding_id
                        && (previous.reason != PreviousReason::FolderChanged
                            || self.unavailable(&saved)?.as_ref() == Some(previous)) =>
                {
                    Ok(())
                }
                _ => Err(invalid()),
            };
        };
        if binding.id != binding_id {
            return Err(invalid());
        }
        let unavailable = self.unavailable(&binding)?;
        let allowed = match &unavailable {
            Some(expected) => previous == expected,
            None => {
                previous.folder_check.is_none()
                    && !matches!(
                        previous.reason,
                        PreviousReason::ServiceChanged | PreviousReason::FolderChanged
                    )
                    && self.sync_enabled(binding.id)?
                    && same_service_is_blocked()
            }
        };
        if !allowed {
            return Err(invalid());
        }
        let journal = MutationJournal::open(data, binding.id)?;
        journal.with_preserved_state(|pending, completion, reservation| {
            let cursor_scope = match binding.origin {
                Origin::Restored { copy, .. } => {
                    binding.phase_with_pin(data, PinStore::try_load_preserved)?;
                    let scope = binding.pin_scope(copy);
                    if pending.is_some_and(|packet| !matches_scope(packet.key(), scope)) {
                        return Err(invalid());
                    }
                    Some(scope)
                }
                Origin::Creator {
                    reservation: operation,
                } => {
                    let phase = binding.creator_phase(
                        data,
                        PinStore::try_load_preserved,
                        pending,
                        completion,
                        reservation,
                    )?;
                    if matches!(phase, Phase::Published) {
                        let ReservationJournalState::Resolved { body, .. } = reservation else {
                            return Err(invalid());
                        };
                        let Ok(ReservationResponse::Receipt(ReservationReceipt::Committed {
                            copy,
                        })) =
                            ReservationResponse::decode(binding.owner()?.request(operation), body)
                        else {
                            return Err(invalid());
                        };
                        Some(binding.pin_scope(Uuid::from_bytes(*copy.as_bytes())))
                    } else if unavailable.is_some() {
                        None
                    } else {
                        return Err(invalid());
                    }
                }
            };
            let _cursor = cursor_scope
                .map(|scope| {
                    let cursor = Store::acquire(data, scope)?;
                    cursor.load()?;
                    Ok::<_, io::Error>(cursor)
                })
                .transpose()?;
            recheck_source()?;
            if self.read_record(&dir, &self.file)?.as_ref() != Some(&binding) {
                return Err(invalid());
            }
            rename_noreplace(&dir, &self.file, &dir, &archived)?;
            self.flush_current(&dir)
        })
    }

    pub(super) fn is_retired(&self, binding: &Binding) -> io::Result<bool> {
        let dir = self.directory(false)?;
        let name = format!("{}{}", self.retired_prefix(), binding.id);
        Ok(self.read_record(&dir, &name)?.as_ref() == Some(binding))
    }

    pub(super) fn retired_prefix(&self) -> String {
        format!(".previous-{}-", self.file)
    }
}

impl Binding {
    pub(super) fn pin_scope(&self, copy: Uuid) -> PinScope {
        PinScope {
            binding: self.id,
            service: self.service,
            account: self.account,
            copy,
            device: self.device,
        }
    }
}
