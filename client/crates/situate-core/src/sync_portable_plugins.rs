//! Portable plugin storage and detached activation records.

use crate::plugins::portable::Records;
use cap_std::{ambient_authority, fs::Dir};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};

mod source_ancestry;
pub use source_ancestry::{
    DetachedSourceAncestry, DetachedSourceRevision, detached_source_ancestry,
};

const MAX_WIRE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    version: u8,
    records: Records,
}

/// Capture a closed, quiescent workspace without opening plugin runtime or migrating
/// its storage. The two observations detect drift but do not constitute a snapshot.
/// Device-local credentials and host preferences are not part of this bundle.
/// Unrecognized or incomplete state blocks the entire capture. Only bounded,
/// single-branch loose histories and recognized package formats are supported.
pub fn capture(root: &Path) -> io::Result<Vec<u8>> {
    let records = Records::capture(root)?;
    if records != Records::capture(root)? {
        return Err(io::Error::other("Plugin records changed during capture"));
    }
    records.validate()?;
    let bytes = serde_json::to_vec(&Bundle {
        version: 1,
        records,
    })
    .map_err(io::Error::other)?;
    check_size(&bytes)?;
    Ok(bytes)
}

/// Owns an unregistered stage until dropped. A process crash can leave private
/// files behind. This stage is not a workspace and must not be used to authorize
/// execution; activation records are retained separately from plugin storage.
#[derive(Debug)]
pub struct StagedPlugins(tempfile::TempDir);

impl StagedPlugins {
    /// Contains `plugins/` (when present) and detached `activation/` evidence
    /// (when present). Neither is installed or applied by reconstruction.
    pub fn path(&self) -> &Path {
        self.0.path()
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn defer_cleanup(&mut self) {
        self.0.disable_cleanup(true);
    }
}

/// Reconstruct bytes into a fresh private directory without opening or activating
/// a workspace. The staging parent must be stable, application-owned, private and
/// outside all workspaces. This checks local record shape, not network provenance.
pub fn reconstruct(bytes: &[u8], private_staging: &Path) -> io::Result<StagedPlugins> {
    let bundle = decode(bytes)?;
    bundle.records.validate()?;
    let parent = private_staging.canonicalize()?;
    for ancestor in parent.ancestors() {
        match ancestor.join(".situate").symlink_metadata() {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Plugin staging must be outside workspaces",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(".portable-plugins-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let stage = builder.tempdir_in(parent)?;
    let dir = Dir::open_ambient_dir(stage.path(), ambient_authority())?;
    bundle.records.write_to_fresh_stage(&dir)?;
    Ok(StagedPlugins(stage))
}

fn decode(bytes: &[u8]) -> io::Result<Bundle> {
    check_size(bytes)?;
    let bundle: Bundle = serde_json::from_slice(bytes).map_err(|_| invalid_bundle())?;
    if bundle.version != 1 {
        return Err(invalid_bundle());
    }
    Ok(bundle)
}

fn invalid_bundle() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid portable plugin bundle")
}

fn check_size(bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > MAX_WIRE_BYTES {
        return Err(invalid_bundle());
    }
    Ok(())
}

#[cfg(test)]
#[path = "sync_portable_plugins/tests.rs"]
mod tests;
