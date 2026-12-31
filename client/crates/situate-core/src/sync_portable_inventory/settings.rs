use super::*;

// Reader 5 changed the local plugin layout, not the settings domain. Keep
// pre-upgrade cursor and pending-write fingerprints comparable. The signed
// Git tree and admission gate still use the actual compatibility record.
fn previous_bootstrap(record: &str) -> Option<String> {
    let mut value: serde_json::Value = serde_json::from_str(record).ok()?;
    if value["minimumReaderEpoch"] != 5 {
        return None;
    }
    validate_portable_bootstrap(record.as_bytes(), None).ok()?;
    value["minimumReaderEpoch"] = 4.into();
    value["lastAppliedMigration"] = 4.into();
    value["minimumAppVersion"] = "2026.12.42".into();
    Some(value.to_string())
}

fn same_workspace(local: &WorkspaceHeader, remote: &WorkspaceHeader) -> bool {
    local.identity == remote.identity
        && (local.compatibility == remote.compatibility
            || previous_bootstrap(&local.compatibility).as_deref() == Some(&remote.compatibility))
}

pub fn header_digests(bytes: &[u8]) -> ([u8; 32], Option<[u8; 32]>) {
    use ring::digest::{SHA256, digest};
    let hash = |input: &[u8]| digest(&SHA256, input).as_ref().try_into().unwrap();
    if let Ok(mut header) = serde_json::from_slice::<WorkspaceHeader>(bytes) {
        let reads = header
            .read_replies
            .take()
            .map(|value| hash(value.as_bytes()));
        if let Some(previous) = previous_bootstrap(&header.compatibility) {
            header.compatibility = previous;
        } else if reads.is_none() {
            return (hash(bytes), None);
        }
        return (hash(&serde_json::to_vec(&header).unwrap()), reads);
    }
    (hash(bytes), None)
}

pub struct ReadMerge {
    before: Option<String>,
    after: Vec<u8>,
}

impl ReadMerge {
    pub fn plan(local: &[u8], incoming: &[u8]) -> io::Result<Option<Self>> {
        let mut local: WorkspaceHeader = serde_json::from_slice(local)?;
        let incoming: WorkspaceHeader = serde_json::from_slice(incoming)?;
        if !same_workspace(&local, &incoming) {
            return Err(invalid("Mismatched workspace records"));
        }
        fn keys(record: &Option<String>) -> &[u8] {
            record.as_deref().unwrap_or_default().as_bytes()
        }
        let left = read_replies::validate(keys(&local.read_replies))?;
        let right = read_replies::validate(keys(&incoming.read_replies))?;
        let mut after = Vec::new();
        let mut remaining = left;
        for key in right {
            let at = remaining.partition_point(|current| current < key);
            after.extend_from_slice(remaining[..at].as_flattened());
            remaining = &remaining[at..];
            if remaining.first() != Some(key) {
                after.extend_from_slice(key);
            }
        }
        after.extend_from_slice(remaining.as_flattened());
        if after == left.as_flattened() {
            return Ok(None);
        }
        read_replies::validate(&after)?;
        let before = local
            .read_replies
            .replace(String::from_utf8(after).map_err(io::Error::other)?);
        encode_header(&local)?;
        Ok(Some(Self {
            before,
            after: local.read_replies.unwrap().into_bytes(),
        }))
    }

    pub fn install(self, storage: &crate::ai_storage::Storage) -> io::Result<()> {
        let _lock = storage.lock_conversation(true).map_err(io::Error::other)?;
        if storage
            .read_named(read_replies::FILE, read_replies::LIMIT)
            .map_err(io::Error::other)?
            .as_deref()
            != self.before.as_deref().map(str::as_bytes)
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        storage
            .save_read_replies(&self.after)
            .map_err(io::Error::other)
    }
}

pub struct WorkspaceSettingsChange {
    original: Vec<u8>,
    postimage: Vec<u8>,
    file: &'static str,
    before: Option<String>,
    after: String,
}

#[cfg(test)]
impl StagedWorkspaceHeader {
    pub fn plan_settings(&self, original: &[u8]) -> io::Result<Option<WorkspaceSettingsChange>> {
        WorkspaceHeader::read(&self.marker)?.plan_settings(original)
    }
}

impl WorkspaceHeader {
    /// Plans the next atomic settings write without replacing workspace identity or lifecycle state.
    pub fn plan_settings(&self, original: &[u8]) -> io::Result<Option<WorkspaceSettingsChange>> {
        let mut local: WorkspaceHeader =
            serde_json::from_slice(original).map_err(io::Error::other)?;
        local.validate(None)?;
        if !same_workspace(&local, self) || local.onboarding != self.onboarding {
            return Ok(None);
        }
        let records = [
            (appearance::FILE, &mut local.appearance, &self.appearance),
            (
                localization::FILE,
                &mut local.localization,
                &self.localization,
            ),
            (
                keyboard_shortcuts::FILE,
                &mut local.keyboard_shortcuts,
                &self.keyboard_shortcuts,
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
            .find(|(_, before, after)| **before != **after)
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
            after: after.clone(),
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
