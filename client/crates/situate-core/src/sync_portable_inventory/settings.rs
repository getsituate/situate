use super::*;

/// Keep earlier cursors byte-compatible when a workspace has no receipts.
pub fn header_digests(bytes: &[u8]) -> ([u8; 32], Option<[u8; 32]>) {
    use ring::digest::{SHA256, digest};
    let hash = |input: &[u8]| digest(&SHA256, input).as_ref().try_into().unwrap();
    if let Ok(mut header) = serde_json::from_slice::<WorkspaceHeader>(bytes)
        && let Some(reads) = header.read_replies.take()
    {
        return (
            hash(&serde_json::to_vec(&header).unwrap()),
            Some(hash(reads.as_bytes())),
        );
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
        if local.identity != incoming.identity || local.compatibility != incoming.compatibility {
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
