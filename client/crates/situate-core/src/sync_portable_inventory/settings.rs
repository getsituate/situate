use super::*;

pub struct WorkspaceSettingsChange {
    original: Vec<u8>,
    postimage: Vec<u8>,
    file: &'static str,
    before: Option<String>,
    after: String,
}

impl StagedWorkspaceHeader {
    /// Plans the next atomic settings write without replacing workspace identity or lifecycle state.
    pub fn plan_settings(&self, original: &[u8]) -> io::Result<Option<WorkspaceSettingsChange>> {
        let mut local: WorkspaceHeader =
            serde_json::from_slice(original).map_err(io::Error::other)?;
        local.validate(None)?;
        let remote =
            WorkspaceHeader::read(&open_root(self.path())?.open_dir_nofollow(STAGED_MARKER)?)?;
        if local.identity != remote.identity
            || local.compatibility != remote.compatibility
            || local.onboarding != remote.onboarding
        {
            return Ok(None);
        }
        let records = [
            (appearance::FILE, &mut local.appearance, remote.appearance),
            (
                localization::FILE,
                &mut local.localization,
                remote.localization,
            ),
            (
                keyboard_shortcuts::FILE,
                &mut local.keyboard_shortcuts,
                remote.keyboard_shortcuts,
            ),
        ];
        if records
            .iter()
            .any(|(_, before, after)| before.is_some() && after.is_none())
        {
            return Ok(None);
        }
        let Some((file, record, Some(after))) = records
            .into_iter()
            .find(|(_, before, after)| **before != *after)
        else {
            return Ok(None);
        };
        let before = record.replace(after.clone());
        let postimage = serde_json::to_vec(&local).map_err(io::Error::other)?;
        if postimage.len() > MAX_HEADER_BYTES {
            return Ok(None);
        }
        Ok(Some(WorkspaceSettingsChange {
            original: original.to_vec(),
            postimage,
            file,
            before,
            after,
        }))
    }
}

impl WorkspaceSettingsChange {
    pub fn postimage(&self) -> &[u8] {
        &self.postimage
    }

    pub fn install(self, root: &Path) -> io::Result<()> {
        let store = appearance::Storage::open(root).map_err(io::Error::other)?;
        let _appearance = store
            .lock_named(appearance::LOCK)
            .map_err(io::Error::other)?;
        let _localization = store
            .lock_named(localization::LOCK)
            .map_err(io::Error::other)?;
        let _shortcuts = store
            .lock_named(keyboard_shortcuts::LOCK)
            .map_err(io::Error::other)?;
        if !store.writable_named(self.file) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if capture_header(root)? != self.original {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        store
            .save_named(
                self.file,
                self.after.as_bytes(),
                self.before.as_deref().map(str::as_bytes),
            )
            .map_err(io::Error::other)?;
        if capture_header(root)? != self.postimage {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    }
}

pub fn confirm_settings(root: &Path, expected: &[u8]) -> io::Result<()> {
    if capture_header(root)? != expected {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    durable_storage::sync_directory(&durable_storage::open_workspace_marker(root)?)
}
