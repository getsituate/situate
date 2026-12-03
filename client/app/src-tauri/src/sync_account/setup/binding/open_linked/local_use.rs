use super::*;

impl OpenLinkedBinding {
    pub(in crate::sync_account) fn sync_enabled(&self) -> io::Result<bool> {
        self.recheck()?;
        let enabled = self.candidate.store.sync_enabled(self.id())?;
        self.recheck()?;
        Ok(enabled)
    }

    pub(in crate::sync_account) fn set_sync_enabled(&self, enabled: bool) -> io::Result<()> {
        self.recheck()?;
        let store = &self.candidate.store;
        let dir = store.directory(false)?;
        let record = self.pause_record();
        match (enabled, paused(&dir, &record)?) {
            (true, true) => dir.remove_file(&record)?,
            (false, false) => {
                let mut options = OpenOptions::new();
                options.write(true).create_new(true).mode(0o600);
                let file = dir.open_with(&record, &options)?.into_std();
                validate_record(&file.metadata()?)?;
                require_no_acl(&file)?;
                file.sync_all()?;
            }
            _ => (),
        }
        store.flush_current(&dir)?;
        self.recheck()?;
        if paused(&dir, &record)? == enabled {
            return Err(invalid());
        }
        Ok(())
    }

    fn pause_record(&self) -> String {
        format!("{}.paused", self.id())
    }
}

impl BindingStore {
    pub(in crate::sync_account::setup) fn sync_enabled(&self, binding: Uuid) -> io::Result<bool> {
        Ok(!paused(
            &self.directory(false)?,
            &format!("{binding}.paused"),
        )?)
    }
}

fn paused(dir: &Dir, record: &str) -> io::Result<bool> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .custom_flags(libc::O_NONBLOCK);
    let file = match dir.open_with(record, &options) {
        Ok(file) => file.into_std(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    validate_record(&metadata)?;
    require_no_acl(&file)?;
    if metadata.len() != 0 {
        return Err(invalid());
    }
    Ok(true)
}
