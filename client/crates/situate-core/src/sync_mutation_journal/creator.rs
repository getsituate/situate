use situate_sync_protocol::MAX_GENESIS_REQUEST_BYTES;

use super::*;

const PROVISIONING_MAGIC: &[u8; 8] = b"SITSYNG\0";
const COMPLETED_MAGIC: &[u8; 8] = b"SITSYND\0";
const GENESIS: u8 = 0;

type EntryHash = [u8; 32];

impl MutationJournal {
    /// A cleanup marker is not a pending request and cannot authorize dispatch.
    pub fn creator_provisioning(&self) -> io::Result<Option<PendingMutation>> {
        let _lock = self.acquire()?;
        let marker = self.read_creator_provisioning()?;
        self.flush()?;
        Ok(marker)
    }

    /// Persist the exact sealed packet before writing any of its vault slots.
    /// The caller serializes provisioning and cleanup with pin and vault access.
    pub fn record_creator_provisioning(&self, original: &PendingMutation) -> io::Result<()> {
        self.check_creator_request(original)?;
        let _lock = self.acquire()?;
        let stage = self.creator_slot("creator-provisioning-stage");
        self.discard_stage(&stage)?;
        if self.read_pending()?.is_some() || self.read_creator_completion()?.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        match self.read_creator_provisioning()? {
            Some(saved) if saved == *original => (),
            Some(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            None => self.publish(
                &stage,
                &self.creator_slot("creator-provisioning"),
                &original.header(PROVISIONING_MAGIC),
                original.body(),
            )?,
        }
        self.flush()
    }

    /// Retire the marker only after either arming the exact request durably or
    /// proving its slots are unreferenced and successfully deleting them.
    pub fn clear_creator_provisioning(&self, original: &PendingMutation) -> io::Result<()> {
        self.check_creator_request(original)?;
        let _lock = self.acquire()?;
        match self.read_creator_provisioning()? {
            Some(saved) if saved == *original => self
                .dir
                .remove_file(self.creator_slot("creator-provisioning"))?,
            Some(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            None => (),
        }
        self.flush()
    }

    /// Locate the original device key slots, not proof of current membership.
    /// Completion records are immutable; pending and staged packets are not candidates.
    pub fn creator_binding(
        app_data: &Path,
        service: [u8; 32],
        account: Uuid,
        copy: Uuid,
        device: Uuid,
    ) -> io::Result<Option<Uuid>> {
        let dir = Self::directory(app_data)?;
        let mut found = None;
        for entry in dir.entries()? {
            let name = entry?.file_name();
            let Some(id) = name
                .to_str()
                .and_then(|s| s.strip_suffix(".creator-completed"))
            else {
                continue;
            };
            let Ok(binding) = Uuid::parse_str(id) else {
                continue;
            };
            if !v4(binding) || binding.to_string() != id {
                continue;
            }
            let journal = Self::in_directory(dir.try_clone()?, binding);
            let (key, _) = journal
                .read_creator_completion()?
                .ok_or(io::ErrorKind::InvalidData)?;
            if key.service != service
                || key.account != account
                || key.copy != Some(copy)
                || key.device != device
            {
                continue;
            }
            if found.replace(binding).is_some() {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(found)
    }

    pub fn creator_completion(&self) -> io::Result<Option<(MutationKey, EntryHash)>> {
        let _lock = self.acquire()?;
        let completion = self.read_creator_completion()?;
        self.flush()?;
        Ok(completion)
    }

    /// After receipt/log verification and durable pinning, preserve the exact
    /// operation and authenticated genesis hash before removing the pending packet.
    pub fn record_creator_completion(
        &self,
        original: &PendingMutation,
        entry_hash: EntryHash,
    ) -> io::Result<()> {
        self.check_creator_request(original)?;
        let _lock = self.acquire()?;
        let stage = self.creator_slot("creator-completed-stage");
        self.discard_stage(&stage)?;
        if self.read_pending()?.as_ref() != Some(original) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        match self.read_creator_completion()? {
            Some(saved) if saved == (original.key(), entry_hash) => (),
            Some(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            None => self.publish(
                &stage,
                &self.creator_slot("creator-completed"),
                &original.header(COMPLETED_MAGIC),
                &entry_hash,
            )?,
        }
        self.flush()?;
        self.dir.remove_file(&self.record)?;
        self.flush()
    }

    fn creator_slot(&self, suffix: &str) -> String {
        format!("{}.{suffix}", self.binding)
    }

    fn check_creator_request(&self, request: &PendingMutation) -> io::Result<()> {
        if request.binding != self.binding
            || request.key().action != GENESIS
            || request.body().len() > MAX_GENESIS_REQUEST_BYTES
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(())
    }

    fn read_creator_provisioning(&self) -> io::Result<Option<PendingMutation>> {
        let record = self.read_record(
            &self.creator_slot("creator-provisioning"),
            PROVISIONING_MAGIC,
            MAX_GENESIS_REQUEST_BYTES,
        )?;
        if record
            .as_ref()
            .is_some_and(|saved| saved.key().action != GENESIS)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(record)
    }

    pub(super) fn read_creator_completion(&self) -> io::Result<Option<(MutationKey, EntryHash)>> {
        self.read_record(&self.creator_slot("creator-completed"), COMPLETED_MAGIC, 32)?
            .map(|saved| {
                let hash: EntryHash = saved
                    .body()
                    .try_into()
                    .map_err(|_| io::ErrorKind::InvalidData)?;
                if saved.key().action != GENESIS {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                Ok((saved.key(), hash))
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creator_lookup_requires_one_completed_genesis_for_the_exact_device_and_copy() {
        let data = tempfile::tempdir().unwrap();
        let copy = Uuid::new_v4();
        let key = MutationKey {
            action: GENESIS,
            operation: [1; 32],
            service: [2; 32],
            account: Uuid::new_v4(),
            copy: Some(copy),
            device: Uuid::new_v4(),
        };
        let find = |key: MutationKey| {
            MutationJournal::creator_binding(
                data.path(),
                key.service,
                key.account,
                key.copy.unwrap(),
                key.device,
            )
        };
        let prepare = |binding| {
            let journal = MutationJournal::open(data.path(), binding).unwrap();
            let packet = PendingMutation::new(binding, key, vec![1]).unwrap();
            journal.prepare(&packet).unwrap();
            (journal, packet)
        };
        let creator = Uuid::new_v4();
        let (journal, packet) = prepare(creator);
        assert_eq!(find(key).unwrap(), None);
        journal.record_creator_completion(&packet, [3; 32]).unwrap();
        assert_eq!(find(key).unwrap(), Some(creator));
        for other in [
            MutationKey {
                service: [4; 32],
                ..key
            },
            MutationKey {
                account: Uuid::new_v4(),
                ..key
            },
            MutationKey {
                copy: Some(Uuid::new_v4()),
                ..key
            },
            MutationKey {
                device: Uuid::new_v4(),
                ..key
            },
        ] {
            assert_eq!(find(other).unwrap(), None);
        }
        let (duplicate, packet) = prepare(Uuid::new_v4());
        duplicate
            .record_creator_completion(&packet, [3; 32])
            .unwrap();
        assert_eq!(find(key).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn completion_rename_leaves_an_exact_retry_until_pending_removal() {
        let data = tempfile::tempdir().unwrap();
        let binding = Uuid::new_v4();
        let journal = MutationJournal::open(data.path(), binding).unwrap();
        let key = MutationKey {
            action: GENESIS,
            operation: [1; 32],
            service: [2; 32],
            account: Uuid::new_v4(),
            copy: Some(Uuid::new_v4()),
            device: Uuid::new_v4(),
        };
        let packet = PendingMutation::new(binding, key, b"sealed packet".to_vec()).unwrap();
        let hash = [3; 32];
        journal.prepare(&packet).unwrap();
        let stage = journal.creator_slot("creator-completed-stage");
        let record = journal.creator_slot("creator-completed");
        let header = packet.header(COMPLETED_MAGIC);
        journal.publish(&stage, &record, &header, &hash).unwrap();
        journal.flush().unwrap();
        drop(journal);

        let journal = MutationJournal::open(data.path(), binding).unwrap();
        assert!(journal.creator_completion().unwrap() == Some((key, hash)));
        assert!(journal.pending().unwrap().as_ref() == Some(&packet));
        assert!(journal.record_creator_completion(&packet, [4; 32]).is_err());
        assert!(journal.pending().unwrap().as_ref() == Some(&packet));
        journal.record_creator_completion(&packet, hash).unwrap();

        let journal = MutationJournal::open(data.path(), binding).unwrap();
        assert!(journal.pending().unwrap().is_none());
        assert!(journal.creator_completion().unwrap() == Some((key, hash)));
    }
}
