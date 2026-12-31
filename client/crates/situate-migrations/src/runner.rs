use crate::{
    MigrationDescriptor, MigrationError, MigrationErrorKind, MigrationWorkspace,
    PluginHistoryMigration, Result, WorkspaceHistoryMigration, backup, filesystem as fs, metadata,
    migrations::m0004_workspace_history::has_history_inputs, registry,
};
use cap_std::{ambient_authority, fs::Dir};
use std::{
    fs::File,
    path::{Path, PathBuf},
};

/// Retain this lease in the admitted session and every in-flight authorization.
/// Closing a view must not release it while workspace execution continues.
#[derive(Debug)]
pub struct WorkspaceLease {
    lock: File,
    root: Dir,
    managed: Dir,
    path: PathBuf,
}
impl WorkspaceLease {
    /// Recheck pathname binding and pending recovery before reusing an admitted session.
    pub fn validate(&self) -> Result<()> {
        validate_opened(&self.path, &self.root, &self.managed)?;
        let control = fs::child(&self.managed, fs::CONTROL)?;
        let lock = fs::open_read(&control, "workspace.lock")?.into_std();
        if same_file::Handle::from_file(self.lock.try_clone()?)?
            != same_file::Handle::from_file(lock)?
        {
            return Err(MigrationError::new(MigrationErrorKind::UnsafePath));
        }
        if !current(&self.managed, &control, registry::MIGRATIONS)? {
            return Err(MigrationError::new(MigrationErrorKind::Busy));
        }
        Ok(())
    }

    pub fn matches_opened(&self, root: &Dir, managed: &Dir) -> Result<()> {
        if !same_dir(&self.root, root)? || !same_dir(&self.managed, managed)? {
            return Err(MigrationError::new(MigrationErrorKind::UnsafePath));
        }
        self.validate()
    }
}

fn same_dir(a: &Dir, b: &Dir) -> Result<bool> {
    Ok(
        same_file::Handle::from_file(a.try_clone()?.into_std_file())?
            == same_file::Handle::from_file(b.try_clone()?.into_std_file())?,
    )
}

fn validate_opened(path: &Path, root: &Dir, managed: &Dir) -> Result<()> {
    let named = Dir::open_ambient_dir(path, ambient_authority())?;
    if !same_dir(root, &named)? || !same_dir(managed, &fs::child(&named, ".situate")?)? {
        return Err(MigrationError::new(MigrationErrorKind::UnsafePath));
    }
    Ok(())
}

impl Drop for WorkspaceLease {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}
fn current(managed: &Dir, control: &Dir, migrations: &[MigrationDescriptor]) -> Result<bool> {
    if backup::pending(control)? {
        return Ok(false);
    }
    let Some(value) = metadata::load(managed)? else {
        return Ok(false);
    };
    let position = metadata::require_reader(&value, migrations)?;
    Ok(position >= migrations.last().map_or(0, |m| m.version.0) && !backup::pending(control)?)
}

/// Check a coordinated provider read without creating locks, running migrations
/// or attempting recovery. A write still requires a prepared workspace lease.
pub fn inspect_provider(root: &Path) -> Result<()> {
    registry::validate(registry::MIGRATIONS)?;
    let root = Dir::open_ambient_dir(root, ambient_authority())?;
    let managed = fs::child(&root, ".situate")?;
    if fs::exists(&managed, fs::CONTROL)? && backup::pending(&fs::child(&managed, fs::CONTROL)?)? {
        return Err(MigrationError::new(MigrationErrorKind::Busy));
    }
    if let Some(value) = metadata::load(&managed)? {
        metadata::require_reader(&value, registry::MIGRATIONS)?;
    }
    Ok(())
}

#[derive(Default)]
pub struct MigrationHooks<'a> {
    pub plugin_history: Option<PluginHistoryMigration>,
    pub workspace_history: Option<&'a WorkspaceHistoryMigration<'a>>,
    /// Called once before migration or recovery work, never for a current workspace.
    pub on_start: Option<&'a dyn Fn()>,
}

impl MigrationHooks<'_> {
    pub fn prepare(&self, root: &Path) -> Result<WorkspaceLease> {
        admit(root, registry::MIGRATIONS, false, self)
    }

    pub fn prepare_opened(&self, path: &Path, root: &Dir, managed: &Dir) -> Result<WorkspaceLease> {
        let path = std::path::absolute(path)?;
        validate_opened(&path, root, managed)?;
        let lease = admit_opened(path, root, managed, registry::MIGRATIONS, false, self)?;
        lease.validate()?;
        Ok(lease)
    }
}

/// Prepare an authorized workspace root before any normal managed-data access.
/// Lock contention fails busy; this call never waits for another workspace owner.
/// Existing metadata-free markers are legacy input, not empty workspaces.
pub fn prepare(root: &Path) -> Result<WorkspaceLease> {
    MigrationHooks::default().prepare(root)
}

/// Prepare a workspace with a history adapter for pinned plugin revisions.
/// The adapter runs inside the migration's exclusive lease and managed-data backup.
pub fn prepare_with_plugin_history(
    root: &Path,
    migrate: PluginHistoryMigration,
) -> Result<WorkspaceLease> {
    MigrationHooks {
        plugin_history: Some(migrate),
        ..Default::default()
    }
    .prepare(root)
}

/// Prepare an existing workspace. Both adapters run under the same backup and exclusive lease.
pub fn prepare_with_history(
    root: &Path,
    plugin: PluginHistoryMigration,
    workspace: impl Fn(&Path) -> Result<()>,
) -> Result<WorkspaceLease> {
    MigrationHooks {
        plugin_history: Some(plugin),
        workspace_history: Some(&workspace),
        on_start: None,
    }
    .prepare(root)
}

/// Prepare the supplied workspace and marker rather than opening a new pair by name.
pub fn prepare_opened_with_plugin_history(
    path: &Path,
    root: &Dir,
    managed: &Dir,
    migrate: PluginHistoryMigration,
) -> Result<WorkspaceLease> {
    MigrationHooks {
        plugin_history: Some(migrate),
        ..Default::default()
    }
    .prepare_opened(path, root, managed)
}

/// Prepare an already opened workspace with both history adapters.
pub fn prepare_opened_with_history(
    path: &Path,
    root: &Dir,
    managed: &Dir,
    plugin: PluginHistoryMigration,
    workspace: impl Fn(&Path) -> Result<()>,
) -> Result<WorkspaceLease> {
    MigrationHooks {
        plugin_history: Some(plugin),
        workspace_history: Some(&workspace),
        on_start: None,
    }
    .prepare_opened(path, root, managed)
}

#[cfg(test)]
pub(crate) fn prepare_with(
    root: &Path,
    migrations: &[MigrationDescriptor],
) -> Result<WorkspaceLease> {
    admit(root, migrations, false, &MigrationHooks::default())
}

/// Admit a closed, already-current workspace with no pending migration or recovery.
pub fn lock_current_exclusively(root: &Path) -> Result<WorkspaceLease> {
    admit(root, registry::MIGRATIONS, true, &MigrationHooks::default())
}

fn admit(
    root: &Path,
    migrations: &[MigrationDescriptor],
    exclusive: bool,
    hooks: &MigrationHooks<'_>,
) -> Result<WorkspaceLease> {
    let path = std::path::absolute(root)?;
    let root = Dir::open_ambient_dir(&path, ambient_authority())?;
    let managed = fs::child(&root, ".situate")?;
    admit_opened(path, &root, &managed, migrations, exclusive, hooks)
}

fn admit_opened(
    path: PathBuf,
    root: &Dir,
    managed: &Dir,
    migrations: &[MigrationDescriptor],
    exclusive: bool,
    hooks: &MigrationHooks<'_>,
) -> Result<WorkspaceLease> {
    registry::validate(migrations)?;
    if !fs::exists(managed, fs::CONTROL)?
        && let Some(value) = metadata::load(managed)?
    {
        metadata::require_reader(&value, migrations)?;
    }
    let control = if exclusive {
        fs::child(managed, fs::CONTROL)?
    } else {
        fs::ensure_child(managed, fs::CONTROL)?
    };
    let lock = control
        .open_with(
            "workspace.lock",
            fs::options().read(true).write(true).create(!exclusive),
        )?
        .into_std();
    if !lock.metadata()?.is_file() {
        return Err(MigrationError::new(MigrationErrorKind::UnsafePath));
    }
    if exclusive {
        lock.try_lock()
    } else {
        lock.try_lock_shared()
    }
    .map_err(|_| MigrationError::new(MigrationErrorKind::Busy))?;
    let lease = WorkspaceLease {
        lock,
        root: root.try_clone()?,
        managed: managed.try_clone()?,
        path,
    };
    let mut notify = hooks.on_start;
    if fs::exists(&control, backup::RECOVERABLE)? {
        if let Some(start) = notify.take() {
            start();
        }
        if let Some(value) = backup::verify(&control)?.metadata {
            metadata::require_reader(&value, migrations)?;
        }
    }
    if current(managed, &control, migrations)? {
        return Ok(lease);
    }
    if exclusive {
        return Err(MigrationError::new(MigrationErrorKind::Busy));
    }
    // Windows cannot acquire an exclusive lock over our own shared lock.
    // Recheck state after acquiring it; another opener may have migrated in the gap.
    #[cfg(windows)]
    lease.lock.unlock()?;
    lease
        .lock
        .try_lock()
        .map_err(|_| MigrationError::new(MigrationErrorKind::Busy))?;
    if !current(managed, &control, migrations)? {
        if let Some(start) = notify {
            start();
        }
        let workspace = MigrationWorkspace {
            managed,
            root: &lease.path,
            plugin_history: hooks.plugin_history,
            workspace_history: hooks.workspace_history,
        };
        run(&workspace, &lease.root, &control, migrations)?;
    }
    #[cfg(windows)]
    lease.lock.unlock()?;
    lease
        .lock
        .try_lock_shared()
        .map_err(|_| MigrationError::new(MigrationErrorKind::Busy))?;
    if !current(managed, &control, migrations)? {
        return Err(MigrationError::new(MigrationErrorKind::Busy));
    }
    Ok(lease)
}
fn run(
    workspace: &MigrationWorkspace<'_>,
    root: &Dir,
    control: &Dir,
    migrations: &[MigrationDescriptor],
) -> Result<()> {
    let managed = workspace.managed;
    let recoverable = fs::exists(control, backup::RECOVERABLE)?;
    if recoverable && fs::exists(control, backup::RETIRED)? {
        return Err(MigrationError::new(MigrationErrorKind::RestorationFailed));
    }
    if recoverable {
        if let Some(value) = backup::verify(control)?.metadata {
            metadata::require_reader(&value, migrations)?;
        }
        backup::restore(managed, control)
            .map_err(|error| error.with_kind(MigrationErrorKind::RestorationFailed))?;
    }
    let mut value = metadata::load(managed)?.unwrap_or_else(metadata::initial);
    let position = metadata::require_reader(&value, migrations)?;
    if !recoverable {
        backup::cleanup(control)
            .map_err(|error| error.with_kind(MigrationErrorKind::CleanupFailed))?;
    }
    let pending: Vec<_> = migrations
        .iter()
        .filter(|m| m.version.0 > position)
        .collect();
    if pending.is_empty() {
        if recoverable {
            backup::retire(control)
                .map_err(|error| error.with_kind(MigrationErrorKind::CleanupFailed))?;
        }
        return Ok(());
    }
    // Do not replace managed files through a needless backup/restore cycle
    // when the caller cannot convert existing history.
    if workspace.workspace_history.is_none()
        && ((pending.iter().any(|m| m.version.0 == 4)
            && (metadata::parse(&value)?.is_development_four() || has_history_inputs(managed)?))
            || (pending.iter().any(|m| m.version.0 == 5)
                && crate::migrations::m0005_plugin_refs::needs_adapter(managed)?))
    {
        return Err(MigrationError::new(MigrationErrorKind::MigrationFailed));
    }
    if !recoverable {
        backup::create(managed, control)?;
    }
    let converted = (|| {
        let step = |migration: &MigrationDescriptor| -> Result<()> {
            validate_opened(workspace.root, root, managed)?;
            fs::checkpoint("step-before")?;
            (migration.apply)(workspace)?;
            fs::checkpoint("step-applied")?;
            (migration.validate)(workspace)?;
            fs::checkpoint("step-validated")
        };
        let persist = |value: &mut serde_json::Value, position| -> Result<()> {
            metadata::advance(value, position, migrations);
            metadata::save(managed, value)?;
            fs::sync(managed)?;
            fs::checkpoint("metadata-durable")
        };
        // A later migration may depend on the checkpoint. Never reorder
        // numbered conversions when upgrading across multiple epochs.
        for migration in &pending {
            if migration.after_metadata {
                persist(&mut value, migration.version.0)?;
            }
            step(migration)?;
            if migration.after_metadata && metadata::load(managed)?.as_ref() != Some(&value) {
                return Err(MigrationError::new(MigrationErrorKind::InvalidMetadata));
            }
        }
        if let Some(last) = pending.last()
            && !last.after_metadata
        {
            persist(&mut value, last.version.0)?;
        }
        validate_opened(workspace.root, root, managed)?;
        if metadata::load(managed)?.as_ref() != Some(&value) {
            return Err(MigrationError::new(MigrationErrorKind::InvalidMetadata));
        }
        Ok(())
    })();
    if let Err(error) = converted {
        backup::restore(managed, control)
            .map_err(|error| error.with_kind(MigrationErrorKind::RestorationFailed))?;
        return Err(error.with_kind(MigrationErrorKind::MigrationFailed));
    }
    backup::retire(control).map_err(|error| error.with_kind(MigrationErrorKind::CleanupFailed))
}

/// Initialize only a caller-owned, unpublished workspace staging directory.
/// This does not run conversions over an existing workspace or overwrite metadata.
pub fn initialize_fresh(managed: &Dir) -> Result<()> {
    registry::validate(registry::MIGRATIONS)?;
    if metadata::load(managed)?.is_some()
        || fs::exists(managed, fs::CONTROL)?
        || has_history_inputs(managed)?
    {
        return Err(MigrationError::new(MigrationErrorKind::InvalidMetadata));
    }
    let mut value = metadata::initial();
    let position = registry::MIGRATIONS.last().map_or(0, |m| m.version.0);
    metadata::advance(&mut value, position, registry::MIGRATIONS);
    metadata::save(managed, &value)
}
