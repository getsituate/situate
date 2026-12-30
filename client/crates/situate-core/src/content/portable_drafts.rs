//! Portable recovery records for the workspace file editor.

use super::*;
use std::collections::BTreeMap;

const MAGIC: &[u8] = b"SDR\x01";
pub(crate) const DETACHED: &str = "detached-drafts";
const MAX_RECORDS: usize = 1024;
const MAX_RECORD_BYTES: usize = 16 * 1024 * 1024;
const MAX_BUNDLE_BYTES: usize = 32 * 1024 * 1024;
const FRAME_BYTES: usize = size_of::<u32>();
const HEADER_BYTES: usize = MAGIC.len() + FRAME_BYTES;

type Records<B> = BTreeMap<String, B>;

/// Captures editor recovery records and detached drafts from a quiescent workspace. No lock is
/// acquired and no history is opened. Repeated reads detect visible drift but
/// are not an atomic snapshot. The caller must prevent cooperating writers
/// from changing this domain while assembling the rest of the revision.
///
/// The bundle is limited to 1024 records, 16 MiB per record and 32 MiB in total.
/// Unknown entries, versions and fields are refused rather than omitted.
pub fn capture(workspace: &Path) -> Result<Vec<u8>> {
    let root = Dir::open_ambient_dir(workspace, ambient_authority())?;
    let records = capture_records(&root)?;
    if capture_records(&root)? != records {
        return Err(invalid());
    }
    Ok(encode_bundle(records))
}

pub fn write_git_tree(repo: &Repository, bundle: &[u8]) -> Result<Oid> {
    let records = decode_bundle(bundle, BUNDLE_LIMITS)?;
    Ok(crate::sync_git_snapshot::records::write(
        repo,
        records.iter().map(|(name, bytes)| (name.as_str(), *bytes)),
    )?)
}

pub fn read_git_tree(repo: &Repository, id: Oid) -> Result<Vec<u8>> {
    let records = crate::sync_git_snapshot::records::read(
        repo,
        id,
        MAX_RECORDS,
        MAX_BUNDLE_BYTES - HEADER_BYTES,
        |name| is_draft_name(name).then_some(MAX_RECORD_BYTES),
    )?;
    for (name, bytes) in &records {
        if checked_name(bytes)? != *name {
            return Err(invalid());
        }
    }
    let bundle = encode_bundle(records);
    if bundle.len() > MAX_BUNDLE_BYTES {
        return Err(invalid());
    }
    Ok(bundle)
}

fn encode_bundle(records: Records<Vec<u8>>) -> Vec<u8> {
    let capacity = HEADER_BYTES
        + records
            .values()
            .map(|bytes| FRAME_BYTES + bytes.len())
            .sum::<usize>();
    let mut bundle = Vec::with_capacity(capacity);
    bundle.extend_from_slice(MAGIC);
    bundle.extend_from_slice(&(records.len() as u32).to_be_bytes());
    for bytes in records.into_values() {
        bundle.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        bundle.extend_from_slice(&bytes);
    }
    bundle
}

/// Detached recovery records. Dropping this handle removes the private tree;
/// a process crash can leave it on disk.
#[derive(Debug)]
pub struct StagedDraftRecovery {
    tree: tempfile::TempDir,
    empty: bool,
}

impl StagedDraftRecovery {
    pub fn is_empty(&self) -> bool {
        self.empty
    }

    pub fn recovery_root(&self) -> &Path {
        self.tree.path()
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn defer_cleanup(&mut self) {
        self.tree.disable_cleanup(true);
    }

    /// A v1 draft has only a path hint and optional base blob hash. Even an
    /// identical file at that path may be a replacement with a different identity.
    pub fn read(&self) -> Result<Vec<Draft>> {
        read_drafts(&Dir::open_ambient_dir(
            self.tree.path(),
            ambient_authority(),
        )?)
    }
}

/// Restores exact draft bytes to a new recovery-only tree. The staging parent
/// must be stable, application-owned, private, and outside all workspaces.
/// Authenticate the bundle separately. A nonempty stage must remain detached
/// from working files; this API cannot authorize admission of those drafts.
pub fn stage_recovery(bundle: &[u8], private_staging: &Path) -> Result<StagedDraftRecovery> {
    let records = decode_bundle(bundle, BUNDLE_LIMITS)?;
    let parent = private_staging.canonicalize()?;
    for ancestor in crate::durable_storage::storage_ancestors(&parent)? {
        match ancestor.join(".situate").symlink_metadata() {
            Ok(_) => return Err(ContentError::InvalidPath),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(".portable-file-drafts-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let tree = builder.tempdir_in(parent)?;
    let drafts = Dir::open_ambient_dir(tree.path(), ambient_authority())?;
    for (name, bytes) in &records {
        write_draft_record(&drafts, name, bytes, DraftPublication::Create)?;
    }
    sync_dir(&drafts)?;
    if !read_records(&drafts)?
        .iter()
        .map(|(name, bytes)| (name, bytes.as_slice()))
        .eq(records.iter().map(|(name, bytes)| (name, *bytes)))
    {
        return Err(invalid());
    }
    Ok(StagedDraftRecovery {
        tree,
        empty: records.is_empty(),
    })
}

fn capture_records(root: &Dir) -> Result<Records<Vec<u8>>> {
    let marker = child_dir(root, ".situate")?;
    let mut records = read_owner_records(&marker, "drafts")?;
    for (name, bytes) in read_owner_records(&marker, DETACHED)? {
        match records.entry(name) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(bytes);
            }
            std::collections::btree_map::Entry::Occupied(slot) if slot.get() == &bytes => {}
            std::collections::btree_map::Entry::Occupied(_) => return Err(invalid()),
        }
    }
    let bytes = HEADER_BYTES
        + records
            .values()
            .map(|record| FRAME_BYTES + record.len())
            .sum::<usize>();
    if records.len() > MAX_RECORDS || bytes > MAX_BUNDLE_BYTES {
        return Err(invalid());
    }
    Ok(records)
}

fn read_owner_records(marker: &Dir, name: &str) -> Result<Records<Vec<u8>>> {
    match child_dir(marker, name) {
        Ok(drafts) => read_local_records(&drafts),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            require_absent(marker, name, "native.content.path.unsafe")?;
            Ok(BTreeMap::new())
        }
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn read_local_records(drafts: &Dir) -> Result<Records<Vec<u8>>> {
    collect_records(drafts, crate::ignored_files::local_artifact)
}

fn read_records(drafts: &Dir) -> Result<Records<Vec<u8>>> {
    collect_records(drafts, |_| Ok(false))
}

fn collect_records(
    drafts: &Dir,
    skip: impl Fn(&cap_std::fs::DirEntry) -> io::Result<bool>,
) -> Result<Records<Vec<u8>>> {
    let mut records = BTreeMap::new();
    let mut remaining = MAX_BUNDLE_BYTES - HEADER_BYTES;
    for entry in drafts.entries()? {
        let entry = entry?;
        if skip(&entry)? {
            continue;
        }
        let name = entry.file_name().into_string().map_err(|_| invalid())?;
        if records.len() == MAX_RECORDS || !is_draft_name(&name) || !entry.file_type()?.is_file() {
            return Err(invalid());
        }
        remaining = remaining.checked_sub(FRAME_BYTES).ok_or_else(invalid)?;
        let bytes = read_record(drafts, &name, remaining.min(MAX_RECORD_BYTES))?;
        remaining -= bytes.len();
        if checked_name(&bytes)? != name || records.insert(name, bytes).is_some() {
            return Err(invalid());
        }
    }
    Ok(records)
}

fn read_record(drafts: &Dir, name: &str, limit: usize) -> Result<Vec<u8>> {
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No).nonblock(true);
    let file = drafts.open_with(name, &opts)?.into_std();
    let info = file.metadata()?;
    if !info.is_file()
        || info.len() > limit as u64
        || !situate_host::fs::is_single_link(&file, &info)?
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != info.len() {
        return Err(invalid());
    }
    Ok(bytes)
}

fn checked_name(bytes: &[u8]) -> Result<String> {
    let draft = decode_draft(bytes).map_err(|_| invalid())?;
    if let Some(base) = &draft.base
        && revision_for_text(&base.text)? != base.revision
    {
        return Err(ContentError::InvalidBase);
    }
    draft_name(&draft.path)
}

struct BundleLimits {
    count: usize,
    record_bytes: usize,
    bundle_bytes: usize,
}

const BUNDLE_LIMITS: BundleLimits = BundleLimits {
    count: MAX_RECORDS,
    record_bytes: MAX_RECORD_BYTES,
    bundle_bytes: MAX_BUNDLE_BYTES,
};

pub struct DraftRecoveryChange<'a> {
    stage: &'a StagedDraftRecovery,
    original: &'a [u8],
    name: String,
    replace: bool,
}

impl StagedDraftRecovery {
    pub fn plan_change<'a>(
        &'a self,
        original: &'a [u8],
    ) -> Result<Option<DraftRecoveryChange<'a>>> {
        let original_records = decode_bundle(original, BUNDLE_LIMITS)?;
        let stage = Dir::open_ambient_dir(self.recovery_root(), ambient_authority())?;
        let received = read_records(&stage)?;
        if original_records
            .keys()
            .any(|name| !received.contains_key(name))
        {
            return Ok(None);
        }
        let mut changed = received
            .iter()
            .filter(|(name, bytes)| original_records.get(*name).copied() != Some(bytes.as_slice()));
        let Some((name, _)) = changed.next() else {
            return Ok(None);
        };
        if changed.next().is_some() {
            return Ok(None);
        }
        let replace = if let Some(previous) = original_records.get(name) {
            let previous = decode_draft(previous)?;
            let next = decode_draft(received.get(name).ok_or_else(invalid)?)?;
            if previous.path != next.path || previous.base.is_none() || previous.base != next.base {
                return Ok(None);
            }
            true
        } else {
            false
        };
        Ok(Some(DraftRecoveryChange {
            stage: self,
            original,
            replace,
            name: name.clone(),
        }))
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn retain_in_workspace(&self, marker: &Dir) -> Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        let stage = Dir::open_ambient_dir(self.recovery_root(), ambient_authority())?;
        let drafts = detached_directory(marker)?;
        for (name, bytes) in read_records(&stage)? {
            write_draft_record(&drafts, &name, &bytes, DraftPublication::Create)?;
        }
        sync_dir(&drafts)?;
        sync_dir(marker)?;
        Ok(())
    }
}

impl DraftRecoveryChange<'_> {
    /// The caller holds the content writer. No draft is attached to a working file.
    pub fn install(self, root: &Path) -> Result<()> {
        if capture(root)? != self.original {
            return Err(io::Error::from(io::ErrorKind::WouldBlock).into());
        }
        let stage = Dir::open_ambient_dir(self.stage.recovery_root(), ambient_authority())?;
        let received = read_records(&stage)?;
        let marker = crate::durable_storage::open_workspace_marker(root)?;
        let drafts = detached_directory(&marker)?;
        let publication = if self.replace {
            let previous = decode_bundle(self.original, BUNDLE_LIMITS)?;
            if read_owner_records(&marker, "drafts")?.contains_key(&self.name)
                || read_local_records(&drafts)?
                    .get(&self.name)
                    .map(Vec::as_slice)
                    != previous.get(&self.name).copied()
            {
                return Err(io::Error::from(io::ErrorKind::WouldBlock).into());
            }
            DraftPublication::Replace
        } else {
            DraftPublication::Create
        };
        write_draft_record(
            &drafts,
            &self.name,
            received.get(&self.name).ok_or_else(invalid)?,
            publication,
        )?;
        confirm_draft_recovery(root)?;
        let root = Dir::open_ambient_dir(root, ambient_authority())?;
        if capture_records(&root)? != received {
            return Err(io::Error::from(io::ErrorKind::WouldBlock).into());
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReceivedDraft {
    pub path: String,
    pub text: String,
    pub revision: String,
}

impl ContentStore {
    pub fn has_received_drafts(&self) -> bool {
        child_dir(&self.marker, DETACHED)
            .and_then(|dir| dir.entries())
            .is_ok_and(|mut entries| {
                entries.any(|entry| {
                    !matches!(
                        entry.and_then(|e| crate::ignored_files::local_artifact(&e)),
                        Ok(true)
                    )
                })
            })
    }

    pub fn received_drafts(&self) -> Result<Vec<ReceivedDraft>> {
        read_owner_records(&self.marker, DETACHED)?
            .into_values()
            .map(|bytes| {
                let draft = decode_draft(&bytes)?;
                Ok(ReceivedDraft {
                    path: draft.path,
                    text: draft.text,
                    revision: draft_revision(bytes)?,
                })
            })
            .collect()
    }

    pub fn save_received_draft_copy(
        &mut self,
        path: &str,
        expected_revision: &str,
        destination: &str,
    ) -> Result<SaveOutcome> {
        let path_parts = validate_path(path)?;
        let destination_parts = validate_path(destination)?;
        if path_parts
            .iter()
            .map(|name| paths::sync_name_key(name))
            .eq(destination_parts
                .iter()
                .map(|name| paths::sync_name_key(name)))
        {
            return Err(ContentError::InvalidPath);
        }
        let name = draft_name(path)?;
        let mut records = read_owner_records(&self.marker, DETACHED)?;
        let bytes = records.remove(&name).ok_or_else(received_draft_changed)?;
        let draft = decode_draft(&bytes)?;
        if draft.path != path || draft_revision(bytes)? != expected_revision {
            return Err(received_draft_changed());
        }
        self.create_from_draft(path, destination, &draft.text)
    }
}

fn draft_revision(bytes: Vec<u8>) -> Result<String> {
    let utf8 = String::from_utf8(bytes).map_err(|_| invalid())?;
    revision_for_text(&utf8)
}

fn received_draft_changed() -> ContentError {
    ContentError::DraftPersistence("native.content.draft.receivedChanged".into())
}

pub fn confirm_draft_recovery(root: &Path) -> Result<()> {
    let marker = crate::durable_storage::open_workspace_marker(root)?;
    sync_dir(&child_dir(&marker, DETACHED)?)?;
    sync_dir(&marker)?;
    Ok(())
}

fn detached_directory(marker: &Dir) -> Result<Dir> {
    let mut builder = cap_std::fs::DirBuilder::new();
    situate_host::fs::private_dir_builder(&mut builder);
    match marker.create_dir_with(DETACHED, &builder) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error.into()),
    }
    Ok(child_dir(marker, DETACHED)?)
}

// The frames carry the original JSON bytes, not a serialization of Draft.
fn decode_bundle(bundle: &[u8], limits: BundleLimits) -> Result<Records<&[u8]>> {
    if bundle.len() > limits.bundle_bytes {
        return Err(invalid());
    }
    let body = bundle.strip_prefix(MAGIC).ok_or_else(invalid)?;
    let (count, mut rest) = body.split_first_chunk().ok_or_else(invalid)?;
    let count = u32::from_be_bytes(*count) as usize;
    if count > limits.count {
        return Err(invalid());
    }
    let mut records = BTreeMap::new();
    for _ in 0..count {
        let (frame, payload) = rest.split_first_chunk().ok_or_else(invalid)?;
        let length = u32::from_be_bytes(*frame) as usize;
        if length > limits.record_bytes {
            return Err(invalid());
        }
        let (bytes, tail) = payload.split_at_checked(length).ok_or_else(invalid)?;
        let name = checked_name(bytes)?;
        if records
            .last_key_value()
            .is_some_and(|(previous, _)| previous >= &name)
        {
            return Err(invalid());
        }
        records.insert(name, bytes);
        rest = tail;
    }
    if !rest.is_empty() {
        return Err(invalid());
    }
    Ok(records)
}

fn invalid() -> ContentError {
    ContentError::DraftPersistence("native.content.draft.unsupported".into())
}

#[cfg(test)]
mod tests;
