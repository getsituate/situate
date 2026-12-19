use std::{io, path::Path};

use situate_core::{sync_git_snapshot::allows_retained_ref, sync_pack::PackPreflightLimits};
use situate_sync_protocol::{
    MAX_UNIT_BYTES,
    manifest::{Manifest, ManifestPolicy},
};

pub(super) const MAX_STAGED_BYTES: u64 = situate_core::sync_pack::WORKSPACE_STORAGE_BYTES;
pub(super) const WORKSPACE_HEADER: u64 = 1;
pub(super) const CONVERSATIONS: u64 = 2;
pub(super) const CONVERSATION_STREAM_VERSION: u64 = 2;
pub(super) const PLUGINS: u64 = 3;
pub(super) const FILE_DRAFTS: u64 = 4;
pub(super) const SINGLETON_EXPORT_ID: [u8; 32] = [0; 32];
pub(super) const EXPORT_BYTE_LIMITS: [u64; 4] = [24 << 20, MAX_STAGED_BYTES, 64 << 20, 32 << 20];
pub(super) const MAX_GIT_PACKS: usize = 128;
pub(super) const PACK_LIMITS: PackPreflightLimits = PackPreflightLimits {
    pack_bytes: 64 << 20,
    objects: 100_000,
    object_bytes: 64 << 20,
    inflated_bytes: 256 << 20,
};
pub(super) const EXPORTS: [(u64, u64); 4] = [
    (WORKSPACE_HEADER, 1),
    (CONVERSATIONS, CONVERSATION_STREAM_VERSION),
    (PLUGINS, 1),
    (FILE_DRAFTS, 1),
];

pub(super) fn manifest_policy(max_payload_bytes: u64) -> ManifestPolicy<'static> {
    ManifestPolicy {
        max_manifest_bytes: MAX_UNIT_BYTES,
        max_retained_refs: 10_000,
        max_ref_name_bytes: 128,
        max_payload_bytes,
        allows_retained_ref: &allows_retained_ref,
        supported_exports: &EXPORTS,
    }
}

/// Absence is explicit in the owner record, not an omitted export. Otherwise a
/// signed but partial inventory could be mistaken for an empty domain.
pub(super) fn lists_every_domain(manifest: &Manifest) -> bool {
    (1..=MAX_GIT_PACKS).contains(&manifest.packs.len())
        && manifest.exports.len() == EXPORTS.len()
        && manifest
            .exports
            .iter()
            .zip(EXPORTS)
            .all(|(export, (format, version))| {
                (export.format, export.version, export.id) == (format, version, SINGLETON_EXPORT_ID)
            })
}

pub(super) fn fits_domain_limits(manifest: &Manifest) -> bool {
    let pack_budget = if manifest.exports.is_empty() {
        MAX_STAGED_BYTES
    } else {
        PACK_LIMITS.pack_bytes
    };
    manifest
        .packs
        .iter()
        .all(|pack| pack.byte_length <= PACK_LIMITS.pack_bytes)
        && manifest
            .packs
            .iter()
            .try_fold(0_u64, |total, pack| total.checked_add(pack.byte_length))
            .is_some_and(|total| total <= pack_budget)
        && manifest
            .exports
            .iter()
            .zip(EXPORT_BYTE_LIMITS)
            .all(|(export, limit)| export.payload.byte_length <= limit)
}

#[cfg(unix)]
pub(super) fn private_data_root(data: &Path) -> io::Result<std::path::PathBuf> {
    let parent = data.canonicalize()?;
    for ancestor in parent.ancestors() {
        match ancestor.join(".situate").symlink_metadata() {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Synchronization staging cannot be inside a workspace",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(parent)
}

#[cfg(unix)]
pub(super) fn staging_dir(data: &Path, prefix: &str) -> io::Result<tempfile::TempDir> {
    use std::{fs, os::unix::fs::PermissionsExt};

    tempfile::Builder::new()
        .prefix(prefix)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(private_data_root(data)?)
}

#[cfg(not(unix))]
pub(super) fn staging_dir(_data: &Path, _prefix: &str) -> io::Result<tempfile::TempDir> {
    Err(io::ErrorKind::Unsupported.into())
}
