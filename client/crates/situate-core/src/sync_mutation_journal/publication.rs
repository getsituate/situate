use super::*;

const PUBLISH: u8 = 4;

impl MutationJournal {
    /// Synchronize the ciphertext spool before publishing the pending request that names it.
    /// The caller must write only sealed units, in the order and lengths bound by the packet.
    /// A failed prepare never authorizes dispatch; reopen to reconcile an uncertain barrier.
    pub fn prepare_publication(
        &self,
        request: &PendingMutation,
        write_units: impl FnOnce(&mut File) -> io::Result<()>,
    ) -> io::Result<()> {
        self.check_publication(request)?;
        let _lock = self.acquire()?;
        self.recover_stage()?;
        if self.read_pending()?.is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let spool = self.publication_spool();
        self.discard_stage(&spool)?;
        let mut options = private_options();
        options.write(true).create_new(true);
        let mut file = self.dir.open_with(&spool, &options)?.into_std();
        write_units(&mut file)?;
        let mut batch = SyncBatch::default();
        batch.sync_file(file)?;
        batch.sync_directory(&self.dir)?;
        batch.finish()?;
        self.publish_pending(request)?;
        self.flush()
    }

    /// Reopen only the spool for the exact pending packet. The caller must validate
    /// its length and unit references against the signed head before dispatch.
    pub fn open_publication_spool(&self, original: &PendingMutation) -> io::Result<File> {
        self.check_publication(original)?;
        let _lock = self.acquire()?;
        if self.read_pending()?.as_ref() != Some(original) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let spool = self.publication_spool();
        let metadata = self.dir.symlink_metadata(&spool)?;
        let file = self.open_record(&spool, &metadata)?;
        self.flush()?;
        Ok(file.into_std())
    }

    /// Retire the durable intent before deleting its only retry bytes. A crash
    /// after retirement can leave an orphan spool; a later prepare reclaims it.
    pub fn resolve_publication(
        &self,
        original: &PendingMutation,
        _resolution: Resolution,
    ) -> io::Result<()> {
        self.check_publication(original)?;
        let _lock = self.acquire()?;
        self.recover_stage()?;
        match self.read_pending()? {
            Some(record) if record == *original => self.dir.remove_file(&self.record)?,
            Some(_) => return Err(io::ErrorKind::AlreadyExists.into()),
            None => (),
        }
        self.flush()?;
        self.discard_stage(&self.publication_spool())?;
        self.flush()
    }

    fn check_publication(&self, request: &PendingMutation) -> io::Result<()> {
        if request.binding != self.binding || request.key.action != PUBLISH {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(())
    }

    fn publication_spool(&self) -> String {
        format!("{}.publication", self.binding)
    }
}
