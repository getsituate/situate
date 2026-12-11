//! Portable plugin storage and detached activation records.

use crate::durable_storage::{open_workspace_marker, rename_noreplace, sync_directory};
use crate::plugins::portable::{ExistingPluginChange, Records};
use cap_fs_ext::DirExt;
use cap_std::{ambient_authority, fs::Dir};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, io, path::Path};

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
    capture_records(root, true)
}

pub fn capture_portable(root: &Path) -> io::Result<Vec<u8>> {
    capture_records(root, false)
}

fn capture_records(root: &Path, include_activation: bool) -> io::Result<Vec<u8>> {
    let records = Records::capture(root, include_activation)?;
    if records != Records::capture(root, include_activation)? {
        return Err(io::Error::other("Plugin records changed during capture"));
    }
    records.validate()?;
    encode(records)
}

/// Accepts the historical v1 bundle without interpreting its device's activation
/// as part of the comparable plugin state. The original bundle is still needed
/// to verify its signed payload digest or to retain detached receipts on restore.
pub fn portable_projection(verified_bundle: &[u8]) -> io::Result<Vec<u8>> {
    let bundle = decode(verified_bundle)?;
    bundle.records.validate()?;
    encode(bundle.records.without_activation())
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PluginProjection {
    pub wire: [u8; 32],
    pub portable: [u8; 32],
}

pub fn projection_digests(bytes: &[u8]) -> io::Result<PluginProjection> {
    use ring::digest::{SHA256, digest};
    fn sha256(bytes: &[u8]) -> [u8; 32] {
        let hash = digest(&SHA256, bytes);
        hash.as_ref().try_into().expect("SHA256 digest length")
    }
    let projected = zeroize::Zeroizing::new(portable_projection(bytes)?);
    Ok(PluginProjection {
        wire: sha256(bytes),
        portable: sha256(&projected),
    })
}

fn encode(records: Records) -> io::Result<Vec<u8>> {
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
pub struct StagedPlugins {
    stage: tempfile::TempDir,
    records: Option<Records>,
}

impl std::fmt::Debug for StagedPlugins {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StagedPlugins")
            .finish_non_exhaustive()
    }
}

impl StagedPlugins {
    /// Contains `plugins/` (when present) and detached `activation/` evidence
    /// (when present). Neither is installed or applied by reconstruction.
    pub fn path(&self) -> &Path {
        self.stage.path()
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn defer_cleanup(&mut self) {
        self.stage.disable_cleanup(true);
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
    let canonical = serde_json::to_vec(&bundle).map_err(io::Error::other)? == bytes;
    Ok(StagedPlugins {
        stage,
        records: canonical.then_some(bundle.records),
    })
}

pub struct PluginChange<'a> {
    stage: &'a StagedPlugins,
    id: String,
    original: &'a [u8],
    operation: PluginInstall,
    target: Cow<'a, Records>,
}

enum PluginInstall {
    Add,
    #[cfg(target_os = "macos")]
    UpdateSource(Records),
    UpdateSchedules {
        previous: Vec<u8>,
        next: Vec<u8>,
    },
}

impl StagedPlugins {
    pub fn plan_change<'a>(&'a self, original: &'a [u8]) -> io::Result<Option<PluginChange<'a>>> {
        self.records
            .as_ref()
            .map(|records| self.plan(original, Cow::Borrowed(records)))
            .transpose()
            .map(Option::flatten)
    }

    pub fn plan_portable_change<'a>(
        &'a self,
        root: &Path,
        original: &'a [u8],
    ) -> io::Result<Option<PluginChange<'a>>> {
        let Some(records) = &self.records else {
            return Ok(None);
        };
        let Some(change) = self.plan(original, Cow::Owned(records.clone().without_activation()))?
        else {
            return Ok(None);
        };
        if change.blocked_by_activation(root)? {
            return Ok(None);
        }
        Ok(Some(change))
    }

    fn plan<'a>(
        &'a self,
        original: &'a [u8],
        records: Cow<'a, Records>,
    ) -> io::Result<Option<PluginChange<'a>>> {
        let before = decode(original)?;
        let (id, operation) = if let Some(id) = records.added_inactive_package(&before.records)? {
            (id, PluginInstall::Add)
        } else {
            match records.existing_inactive_change(&before.records)? {
                #[cfg(target_os = "macos")]
                Some(ExistingPluginChange::Source { id }) => {
                    (id, PluginInstall::UpdateSource(before.records))
                }
                Some(ExistingPluginChange::Schedules { id, previous, next }) => {
                    (id, PluginInstall::UpdateSchedules { previous, next })
                }
                None => return Ok(None),
            }
        };
        Ok(Some(PluginChange {
            stage: self,
            id,
            operation,
            original,
            target: records,
        }))
    }
}

impl PluginChange<'_> {
    pub fn id(&self) -> &str {
        &self.id
    }

    fn includes_activation(&self) -> bool {
        matches!(self.target, Cow::Borrowed(_))
    }

    fn blocked_by_activation(&self, root: &Path) -> io::Result<bool> {
        if self.includes_activation() || matches!(self.operation, PluginInstall::Add) {
            return Ok(false);
        }
        crate::plugins::runtime::may_be_active(root, &self.id).map_err(io::Error::other)
    }

    /// The caller holds the workspace operation lease, including scheduling and plugin writers.
    pub fn install(self, root: &Path) -> io::Result<()> {
        let storage = crate::ai_storage::Storage::open(root, "portable-plugin-install")
            .map_err(io::Error::other)?;
        let _lock = storage
            .lock_named("plugin-state.lock")
            .map_err(io::Error::other)?;
        let include_activation = self.includes_activation();
        if self.blocked_by_activation(root)?
            || capture_records(root, include_activation)? != self.original
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let marker = open_workspace_marker(root)?;
        let source = Dir::open_ambient_dir(self.stage.path(), ambient_authority())?;
        match self.operation {
            PluginInstall::Add => install_new_package(&marker, &source, &self.id)?,
            #[cfg(target_os = "macos")]
            PluginInstall::UpdateSource(before) => {
                let plugins = marker.open_dir_nofollow("plugins")?;
                if !before.package_contains_only_portable_entries(
                    &plugins.open_dir_nofollow(&self.id)?,
                    &self.id,
                )? {
                    return Err(io::ErrorKind::Unsupported.into());
                }
                let packages = source.open_dir_nofollow("plugins")?;
                retain_displaced_package(&marker, &packages, &plugins, &self.id)?;
            }
            PluginInstall::UpdateSchedules { previous, next } => {
                let runtime = marker
                    .open_dir_nofollow("plugins")?
                    .open_dir_nofollow(&self.id)?
                    .open_dir_nofollow(".runtime")?;
                Records::install_schedule_change(&runtime, &previous, &next)?;
            }
        }
        confirm_plugin_addition(root)?;
        let installed = Records::capture(root, include_activation)?;
        if installed != *self.target {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    }
}

fn install_new_package(marker: &Dir, source: &Dir, id: &str) -> io::Result<()> {
    match marker.open_dir_nofollow("plugins") {
        Ok(plugins) => {
            for entry in plugins.entries()? {
                if entry?.file_name().eq_ignore_ascii_case(id) {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
            }
            let packages = source.open_dir_nofollow("plugins")?;
            rename_noreplace(&packages, id, &plugins, id)?;
            sync_directory(&packages)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            rename_noreplace(source, "plugins", marker, "plugins")
        }
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "macos")]
const SOURCE_RECOVERY: &str = "plugin-source-recovery";

#[cfg(target_os = "macos")]
fn open_source_recovery(marker: &Dir) -> io::Result<Dir> {
    use cap_std::fs::MetadataExt;
    let recovery = marker.open_dir_nofollow(SOURCE_RECOVERY)?;
    let metadata = recovery.dir_metadata()?;
    // The displaced directory can contain data written through an external editor.
    if metadata.mode() & 0o077 != 0 || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(recovery)
}

#[cfg(target_os = "macos")]
fn retain_displaced_package(marker: &Dir, staged: &Dir, active: &Dir, id: &str) -> io::Result<()> {
    let mut builder = cap_std::fs::DirBuilder::new();
    situate_host::fs::private_dir_builder(&mut builder);
    match marker.create_dir_with(SOURCE_RECOVERY, &builder) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error),
    }
    let recovery = open_source_recovery(marker)?;
    let slot = format!("{id}-{}", uuid::Uuid::new_v4());
    // Move the candidate to durable local storage first: after the swap, open
    // external file handles may still write to the displaced package in this slot.
    rename_noreplace(staged, id, &recovery, &slot)?;
    sync_directory(staged)?;
    sync_directory(&recovery)?;
    sync_directory(marker)?;
    crate::durable_storage::exchange_directory_names(&recovery, &slot, active, id)?;
    sync_directory(&recovery)?;
    sync_directory(active)
}

pub fn confirm_plugin_addition(root: &Path) -> io::Result<()> {
    let marker = open_workspace_marker(root)?;
    #[cfg(target_os = "macos")]
    match open_source_recovery(&marker) {
        Ok(recovery) => sync_directory(&recovery)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    let plugins = marker.open_dir_nofollow("plugins")?;
    for entry in plugins.entries()? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let package = plugins.open_dir_nofollow(entry.file_name())?;
        match package.open_dir_nofollow(".runtime") {
            Ok(runtime) => sync_directory(&runtime)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
    }
    sync_directory(&plugins)?;
    sync_directory(&marker)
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
