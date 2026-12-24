use std::{io, path::Path};

use situate_core::{sync_git_snapshot::allows_retained_ref, sync_pack::PackPreflightLimits};
use situate_sync_protocol::{
    MAX_UNIT_BYTES,
    manifest::{Manifest, ManifestPolicy},
};

pub(super) const MAX_STAGED_BYTES: u64 = situate_core::sync_pack::WORKSPACE_STORAGE_BYTES;
pub(super) const PACK_LIMITS: PackPreflightLimits = PackPreflightLimits {
    pack_bytes: 64 << 20,
    objects: 100_000,
    object_bytes: 64 << 20,
    inflated_bytes: 256 << 20,
};
pub(super) fn manifest_policy(max_payload_bytes: u64) -> ManifestPolicy<'static> {
    ManifestPolicy {
        max_manifest_bytes: MAX_UNIT_BYTES,
        max_retained_refs: 10_000,
        max_ref_name_bytes: 128,
        max_payload_bytes,
        allows_retained_ref: &allows_retained_ref,
    }
}

pub(super) fn fits_pack_limits(manifest: &Manifest) -> bool {
    manifest
        .packs
        .iter()
        .all(|pack| pack.byte_length <= PACK_LIMITS.pack_bytes)
}

pub(super) fn private_data_root(data: &Path) -> io::Result<std::path::PathBuf> {
    #[cfg(windows)]
    {
        use situate_host::{SyncStorage, SyncStorageHost};
        SyncStorage::open_directory(data)?;
    }
    let parent = data.canonicalize()?;
    #[cfg(target_os = "ios")]
    let ancestors = situate_host::fs::storage_ancestors(&parent)?;
    #[cfg(not(target_os = "ios"))]
    let ancestors = parent.ancestors();
    for ancestor in ancestors {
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

#[cfg(windows)]
pub(super) fn staging_dir(data: &Path, prefix: &str) -> io::Result<tempfile::TempDir> {
    use situate_host::{SyncStorage, SyncStorageHost};

    let stage = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(private_data_root(data)?)?;
    SyncStorage::open_directory(stage.path())?;
    Ok(stage)
}
