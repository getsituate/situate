//! Portable recovery records for the workspace file editor.

use super::*;
use std::collections::BTreeMap;

const MAGIC: &[u8] = b"SDR\x01";
const MAX_RECORDS: usize = 1024;
const MAX_RECORD_BYTES: usize = 16 * 1024 * 1024;
const MAX_BUNDLE_BYTES: usize = 32 * 1024 * 1024;
const FRAME_BYTES: usize = size_of::<u32>();
const HEADER_BYTES: usize = MAGIC.len() + FRAME_BYTES;

type Records<B> = BTreeMap<String, B>;

/// Captures only `.situate/drafts` from a quiescent workspace. No lock is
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
    Ok(bundle)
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

    #[cfg(target_os = "macos")]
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
    for ancestor in parent.ancestors() {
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
    let drafts = match child_dir(&marker, "drafts") {
        Ok(drafts) => drafts,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            require_absent(&marker, "drafts", "native.content.path.unsafe")?;
            return Ok(BTreeMap::new());
        }
        Err(error) => return Err(error.into()),
    };
    read_records(&drafts)
}

fn read_records(drafts: &Dir) -> Result<Records<Vec<u8>>> {
    let mut records = BTreeMap::new();
    let mut remaining = MAX_BUNDLE_BYTES - HEADER_BYTES;
    for entry in drafts.entries()? {
        let entry = entry?;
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
