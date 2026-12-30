//! Portable plugin storage and detached activation records.

use crate::durable_storage::{open_workspace_marker, rename_noreplace, sync_directory};
pub(crate) use crate::plugins::portable::shared::write_checkpoint;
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

/// Project a canonical, inactive capture into a private workspace repository.
pub fn write_git_tree(repo: &git2::Repository, portable: &[u8]) -> io::Result<git2::Oid> {
    project(repo, portable).map(|(tree, _)| tree)
}

/// Appends immutable package commits to the private workspace ODB without
/// installing refs. The publisher must retain the sorted, unique source tips
/// and migration targets as parents, independently of the ordinary file tip.
pub fn write_workspace_tree(
    repo: &git2::Repository,
    portable: &[u8],
) -> io::Result<(git2::Oid, Vec<git2::Oid>)> {
    project(repo, portable)
}

fn project(repo: &git2::Repository, portable: &[u8]) -> io::Result<(git2::Oid, Vec<git2::Oid>)> {
    let bundle = decode(portable)?;
    if serde_json::to_vec(&bundle).map_err(io::Error::other)? != portable {
        return Err(invalid_bundle());
    }
    let tree = bundle.records.write_git_tree(repo)?;
    let (restored, parents) = Records::read_git_tree(repo, tree)?;
    if restored != bundle.records {
        return Err(invalid_bundle());
    }
    Ok((tree, parents))
}

/// Recover the validated bytes consumed by the private plugin staging path.
pub fn read_git_tree(repo: &git2::Repository, tree: git2::Oid) -> io::Result<Vec<u8>> {
    encode(Records::read_git_tree(repo, tree)?.0)
}

/// Only accept sources bound to the exact parent list of this publication.
pub fn read_workspace_tree(
    repo: &git2::Repository,
    tree: git2::Oid,
    parents: &[git2::Oid],
) -> io::Result<Vec<u8>> {
    let (records, expected) = Records::read_git_tree(repo, tree)?;
    if expected != parents {
        return Err(invalid_bundle());
    }
    encode(records)
}

/// Prepare an explicitly selected source revision as a new change on the
/// current branch. Resolve the selection against the installed package and
/// its workspace checkpoints. The installer must recheck the local capture;
/// activating a restored revision still requires the normal checks.
pub fn prepare_source_restore(
    root: &Path,
    current: &[u8],
    selection: &crate::plugins::sources::PackageRevision,
    private_staging: &Path,
) -> io::Result<Vec<u8>> {
    if capture_portable(root)? != current {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let before = decode(current)?.records;
    let history = if before.contains_revision(&selection.plugin_id, &selection.revision)? {
        before.clone()
    } else {
        crate::plugins::sources::workspace::retained(
            root,
            &selection.plugin_id,
            &selection.revision,
        )
        .map_err(io::Error::other)?
        .0
    };
    append_source(before, &history, selection, private_staging)
}

fn append_source(
    before: Records,
    history: &Records,
    selection: &crate::plugins::sources::PackageRevision,
    private_staging: &Path,
) -> io::Result<Vec<u8>> {
    let records = before.restore_source(selection, history)?;
    let stage = reconstruct(&encode(records)?, private_staging)?;
    let root = stage.path();
    let marker = root.join(".situate");
    std::fs::create_dir(&marker)?;
    std::fs::rename(root.join("plugins"), marker.join("plugins"))?;
    let package = marker.join("plugins").join(&selection.plugin_id);
    let code = package.join("code");
    let store = crate::content::ContentStore::open_with_history(&code, &package.join(".situate"))
        .map_err(io::Error::other)?;
    drop(store);
    capture_portable(root)
}

fn capture_records(root: &Path, include_activation: bool) -> io::Result<Vec<u8>> {
    capture_tracking(root, include_activation, |_| {})
}

pub(crate) fn capture_tracking(
    root: &Path,
    include_activation: bool,
    track: impl FnMut(git2::Oid),
) -> io::Result<Vec<u8>> {
    let records = Records::capture_tracking(root, include_activation, track)?;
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

    #[cfg(any(target_vendor = "apple", windows))]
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
    for ancestor in crate::durable_storage::storage_ancestors(&parent)? {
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

pub struct PluginStep<'a> {
    pub change: PluginChange<'a>,
    pub postimage: Vec<u8>,
    pub complete: bool,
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
    Copy(StagedPlugins),
    #[cfg(any(target_vendor = "apple", windows))]
    Retire {
        before: Records,
    },
    #[cfg(any(target_vendor = "apple", windows))]
    UpdateSource {
        before: Records,
        verified_update: bool,
        merged: Option<StagedPlugins>,
    },
    UpdateSchedules {
        previous: Vec<u8>,
        next: Vec<u8>,
    },
}

impl StagedPlugins {
    pub fn plan_change<'a>(&'a self, original: &'a [u8]) -> io::Result<Option<PluginChange<'a>>> {
        self.records
            .as_ref()
            .map(|records| self.plan(original, Cow::Borrowed(records), false))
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
        let Some(change) = self.plan(
            original,
            Cow::Owned(records.clone().without_activation()),
            false,
        )?
        else {
            return Ok(None);
        };
        if change.blocked_by_activation(root)? {
            return Ok(None);
        }
        Ok(Some(change))
    }

    pub fn plan_portable_step<'a>(
        &'a self,
        root: &Path,
        original: &'a [u8],
        base: &[u8],
    ) -> io::Result<Option<PluginStep<'a>>> {
        let Some(records) = &self.records else {
            return Ok(None);
        };
        let before = decode(original)?.records;
        let baseline = (base != original).then(|| decode(base)).transpose()?;
        let baseline = baseline.as_ref().map_or(&before, |b| &b.records);
        let incoming = records.clone().without_activation();
        use crate::plugins::portable::conflict::Action;
        let pending = incoming.pending(&before, baseline)?;
        let complete = pending.len() == 1;
        for step in pending {
            if matches!(step.action, Action::Wait) {
                continue;
            }
            let candidate = step.candidate(&before)?;
            candidate.validate()?;
            let postimage = encode(candidate.clone())?;
            let change = match step.action {
                Action::Receive | Action::Merge => {
                    let Some(mut change) = self.plan(original, Cow::Owned(candidate), true)? else {
                        continue;
                    };
                    #[cfg(any(target_vendor = "apple", windows))]
                    if matches!(step.action, Action::Merge)
                        && let PluginInstall::UpdateSource { merged, .. } = &mut change.operation
                    {
                        *merged = Some(reconstruct(&postimage, self.path())?);
                    }
                    change
                }
                Action::Copy(id) => {
                    if candidate.added_inactive_package(&before)?.as_ref() != Some(&id) {
                        return Err(invalid_bundle());
                    }
                    let copy = reconstruct(&postimage, self.path())?;
                    PluginChange {
                        stage: self,
                        original,
                        id,
                        operation: PluginInstall::Copy(copy),
                        target: Cow::Owned(candidate),
                    }
                }
                #[cfg(any(target_vendor = "apple", windows))]
                Action::Replace | Action::Retire => {
                    let operation = if matches!(step.action, Action::Retire) {
                        PluginInstall::Retire {
                            before: before.clone(),
                        }
                    } else {
                        PluginInstall::UpdateSource {
                            before: before.clone(),
                            verified_update: false,
                            merged: None,
                        }
                    };
                    PluginChange {
                        stage: self,
                        original,
                        id: step.id.to_owned(),
                        operation,
                        target: Cow::Owned(candidate),
                    }
                }
                _ => continue,
            };
            if !change.blocked_by_activation(root)? && change.can_replace_package(root)? {
                return Ok(Some(PluginStep {
                    change,
                    postimage,
                    complete,
                }));
            }
        }
        Ok(None)
    }

    fn plan<'a>(
        &'a self,
        original: &'a [u8],
        records: Cow<'a, Records>,
        at_verified_base: bool,
    ) -> io::Result<Option<PluginChange<'a>>> {
        let before = decode(original)?;
        let (id, operation) = if let Some(id) = records.added_inactive_package(&before.records)? {
            (id, PluginInstall::Add)
        } else {
            match records.existing_inactive_change(&before.records, at_verified_base)? {
                #[cfg(any(target_vendor = "apple", windows))]
                Some(ExistingPluginChange::Source { id }) => (
                    id,
                    PluginInstall::UpdateSource {
                        before: before.records,
                        verified_update: at_verified_base,
                        merged: None,
                    },
                ),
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

    pub fn copy_name(&self) -> Option<String> {
        matches!(self.operation, PluginInstall::Copy(_) | PluginInstall::Add)
            .then(|| self.target.copy_name(&self.id))
            .flatten()
    }

    pub fn copied_drafts(&self) -> Vec<(String, String)> {
        if matches!(self.operation, PluginInstall::Copy(_) | PluginInstall::Add) {
            self.target.copied_drafts(&self.id)
        } else {
            Vec::new()
        }
    }

    fn can_replace_package(&self, _root: &Path) -> io::Result<bool> {
        #[cfg(any(target_vendor = "apple", windows))]
        if let PluginInstall::UpdateSource { before, .. } | PluginInstall::Retire { before } =
            &self.operation
        {
            let plugins = open_workspace_marker(_root)?.open_dir_nofollow("plugins")?;
            return before.package_contains_only_portable_entries(
                &plugins.open_dir_nofollow(&self.id)?,
                &self.id,
            );
        }
        Ok(true)
    }

    fn includes_activation(&self) -> bool {
        matches!(self.target, Cow::Borrowed(_))
    }

    fn blocked_by_activation(&self, root: &Path) -> io::Result<bool> {
        if matches!(self.operation, PluginInstall::Add | PluginInstall::Copy(_)) {
            return self.target.has_local_access(root, &self.id);
        }
        if self.includes_activation() {
            return Ok(false);
        }
        #[cfg(any(target_vendor = "apple", windows))]
        if matches!(self.operation, PluginInstall::Retire { .. }) {
            let listing = crate::plugins::runtime::inspect(root).map_err(io::Error::other)?;
            if listing.is_none_or(|listing| {
                listing.plugins.iter().any(|p| {
                    p.id != self.id
                        && p.manifest.as_ref().is_none_or(|m| {
                            m.dependencies.iter().flatten().any(|dep| dep == &self.id)
                        })
                })
            }) {
                return Ok(true);
            }
        }
        use crate::plugins::runtime::{ReceiveState, receive_state};
        match receive_state(root, &self.id).map_err(io::Error::other)? {
            ReceiveState::Inactive => Ok(false),
            #[cfg(any(target_vendor = "apple", windows))]
            ReceiveState::Pinned(revision) => {
                let PluginInstall::UpdateSource {
                    before,
                    verified_update: true,
                    ..
                } = &self.operation
                else {
                    return Ok(true);
                };
                // The old executor still reads live configuration and data.
                // Only advance the source and its checked selection under it.
                if !matches!(
                    self.target.existing_inactive_change(before, false)?,
                    Some(ExistingPluginChange::Source { .. })
                ) {
                    return Ok(true);
                }
                let mut retained = false;
                let pin = git2::Oid::from_str(&revision).map_err(io::Error::other)?;
                self.target
                    .validate_with_source_history(|id, _, repo, head| {
                        if id == self.id {
                            retained =
                                head == pin || repo.graph_descendant_of(head, pin).unwrap_or(false);
                        }
                        Ok(())
                    })?;
                Ok(!retained)
            }
            _ => Ok(true),
        }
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
        let stage = match &self.operation {
            PluginInstall::Copy(copy) => copy,
            #[cfg(any(target_vendor = "apple", windows))]
            PluginInstall::UpdateSource {
                merged: Some(stage),
                ..
            } => stage,
            _ => self.stage,
        };
        let source = Dir::open_ambient_dir(stage.path(), ambient_authority())?;
        match self.operation {
            PluginInstall::Add | PluginInstall::Copy(_) => {
                let packages = source.open_dir_nofollow("plugins")?;
                if !self
                    .target
                    .matches_staged_package(&packages.open_dir_nofollow(&self.id)?, &self.id)?
                {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                crate::plugins::portable::shared::import_staged_package(
                    root, &marker, &packages, &self.id,
                )?;
                install_new_package(&marker, &source, &packages, &self.id)?;
            }
            #[cfg(any(target_vendor = "apple", windows))]
            PluginInstall::Retire { before } => {
                let plugins = marker.open_dir_nofollow("plugins")?;
                if !before.package_contains_only_portable_entries(
                    &plugins.open_dir_nofollow(&self.id)?,
                    &self.id,
                )? {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                let recovery = ensure_source_recovery(&marker)?;
                let slot = format!("{}-{}", self.id, uuid::Uuid::new_v4());
                rename_noreplace(&plugins, &self.id, &recovery, &slot)?;
                sync_directory(&recovery)?;
                sync_directory(&plugins)?;
            }
            #[cfg(any(target_vendor = "apple", windows))]
            PluginInstall::UpdateSource { before, .. } => {
                let plugins = marker.open_dir_nofollow("plugins")?;
                if !before.package_contains_only_portable_entries(
                    &plugins.open_dir_nofollow(&self.id)?,
                    &self.id,
                )? {
                    return Err(io::ErrorKind::Unsupported.into());
                }
                let packages = source.open_dir_nofollow("plugins")?;
                if !self
                    .target
                    .matches_staged_package(&packages.open_dir_nofollow(&self.id)?, &self.id)?
                {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                crate::plugins::portable::shared::import_staged_package(
                    root, &marker, &packages, &self.id,
                )?;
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

fn install_new_package(marker: &Dir, source: &Dir, packages: &Dir, id: &str) -> io::Result<()> {
    match marker.open_dir_nofollow("plugins") {
        Ok(plugins) => {
            for entry in plugins.entries()? {
                if entry?.file_name().eq_ignore_ascii_case(id) {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
            }
            rename_noreplace(packages, id, &plugins, id)?;
            sync_directory(packages)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // Publish the first inventory atomically, without the other staged packages.
            source.create_dir("first")?;
            let first = source.open_dir_nofollow("first")?;
            rename_noreplace(packages, id, &first, id)?;
            sync_directory(packages)?;
            sync_directory(&first)?;
            drop(first);
            rename_noreplace(source, "first", marker, "plugins")
        }
        Err(error) => Err(error),
    }
}

#[cfg(any(target_vendor = "apple", windows))]
const SOURCE_RECOVERY: &str = "plugin-source-recovery";

#[cfg(any(target_vendor = "apple", windows))]
fn open_source_recovery(marker: &Dir) -> io::Result<Dir> {
    use situate_host::{SyncStorage, SyncStorageHost};
    let recovery = marker.open_dir_nofollow(SOURCE_RECOVERY)?;
    // The displaced directory can contain data written through an external editor.
    SyncStorage::check_directory(&recovery.try_clone()?.into_std_file())?;
    Ok(recovery)
}

#[cfg(any(target_vendor = "apple", windows))]
fn ensure_source_recovery(marker: &Dir) -> io::Result<Dir> {
    let mut builder = cap_std::fs::DirBuilder::new();
    situate_host::fs::private_dir_builder(&mut builder);
    match marker.create_dir_with(SOURCE_RECOVERY, &builder) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error),
    }
    sync_directory(marker)?;
    open_source_recovery(marker)
}

#[cfg(any(target_vendor = "apple", windows))]
fn retain_displaced_package(marker: &Dir, staged: &Dir, active: &Dir, id: &str) -> io::Result<()> {
    let recovery = ensure_source_recovery(marker)?;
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
    #[cfg(any(target_vendor = "apple", windows))]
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
