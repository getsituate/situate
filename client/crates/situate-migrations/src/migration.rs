use crate::{MigrationError, MigrationErrorKind, Result, filesystem};
use cap_fs_ext::OpenOptionsMaybeDirExt;
use cap_std::fs::Dir;
use std::path::{Component, Path};

#[derive(
    Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct MigrationId(pub u64);

/// One numbered conversion; recovery and progress publication belong to the runner.
///
/// A conversion without a number cannot be registered:
/// ```compile_fail
/// use situate_migrations::{Migration, MigrationWorkspace, MigrationError};
/// struct Unnumbered;
/// impl Migration for Unnumbered {
///     const MINIMUM_APP_VERSION: Option<&'static str> = None;
///     fn apply(_: &MigrationWorkspace<'_>) -> Result<(), MigrationError> { Ok(()) }
///     fn validate(_: &MigrationWorkspace<'_>) -> Result<(), MigrationError> { Ok(()) }
/// }
/// ```
pub trait Migration {
    const VERSION: MigrationId;
    const MINIMUM_APP_VERSION: Option<&'static str>;
    const RELEASE_ASSIGNED_MINIMUM: bool = false;
    /// Run after the final compatibility record is durable, while rollback is still possible.
    const AFTER_METADATA: bool = false;
    fn apply(workspace: &MigrationWorkspace<'_>) -> Result<()>;
    fn validate(workspace: &MigrationWorkspace<'_>) -> Result<()>;
}

#[derive(Clone, Copy)]
pub struct MigrationDescriptor {
    pub version: MigrationId,
    pub minimum_app_version: Option<&'static str>,
    pub(crate) release_assigned_minimum: bool,
    pub(crate) after_metadata: bool,
    pub(crate) apply: fn(&MigrationWorkspace<'_>) -> Result<()>,
    pub(crate) validate: fn(&MigrationWorkspace<'_>) -> Result<()>,
}
impl MigrationDescriptor {
    pub const fn of<M: Migration>() -> Self {
        Self {
            version: M::VERSION,
            minimum_app_version: M::MINIMUM_APP_VERSION,
            release_assigned_minimum: M::RELEASE_ASSIGNED_MINIMUM,
            after_metadata: M::AFTER_METADATA,
            apply: M::apply,
            validate: M::validate,
        }
    }
}

/// Converts managed history under the exclusive migration lease. The adapter
/// must leave user files and the migration control directory untouched.
pub type WorkspaceHistoryMigration<'a> = dyn Fn(&Path) -> Result<()> + 'a;
pub type ManifestConversion = fn(&[u8]) -> Result<Option<Vec<u8>>>;
pub type PluginHistoryMigration = fn(&Path, &str, &str, ManifestConversion) -> Result<String>;

/// A held capability for managed data only. Paths never include the workspace root.
pub struct MigrationWorkspace<'a> {
    pub(crate) managed: &'a Dir,
    pub(crate) root: &'a Path,
    pub(crate) plugin_history: Option<PluginHistoryMigration>,
    pub(crate) workspace_history: Option<&'a WorkspaceHistoryMigration<'a>>,
}
impl MigrationWorkspace<'_> {
    #[cfg(test)]
    pub(crate) fn without_history(managed: &Dir) -> MigrationWorkspace<'_> {
        MigrationWorkspace {
            managed,
            root: Path::new(""),
            plugin_history: None,
            workspace_history: None,
        }
    }
    fn parent(&self, path: &Path) -> Result<(Dir, String)> {
        let mut components: Vec<_> = path.components().collect();
        if components.is_empty()
            || components
                .iter()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(MigrationError::new(MigrationErrorKind::UnsafePath));
        }
        let first = components[0].as_os_str();
        if first.to_str().is_some_and(|name| {
            name.eq_ignore_ascii_case(filesystem::CONTROL)
                || name.eq_ignore_ascii_case(crate::metadata::FILE)
        }) {
            return Err(MigrationError::new(MigrationErrorKind::UnsafePath));
        }
        if filesystem::exists(
            self.managed,
            first
                .to_str()
                .ok_or_else(|| MigrationError::new(MigrationErrorKind::UnsafePath))?,
        )? {
            let mut options = filesystem::options();
            options.read(true).maybe_dir(true);
            let candidate = self
                .managed
                .open_with(Path::new(first), &options)?
                .into_std();
            let candidate = same_file::Handle::from_file(candidate)?;
            for reserved in [filesystem::CONTROL, crate::metadata::FILE] {
                if filesystem::exists(self.managed, reserved)? {
                    let protected = self.managed.open_with(reserved, &options)?.into_std();
                    if candidate == same_file::Handle::from_file(protected)? {
                        return Err(MigrationError::new(MigrationErrorKind::UnsafePath));
                    }
                }
            }
        }
        let name = components
            .pop()
            .unwrap()
            .as_os_str()
            .to_str()
            .ok_or_else(|| MigrationError::new(MigrationErrorKind::UnsafePath))?
            .to_owned();
        let mut dir = self.managed.try_clone()?;
        for component in components {
            dir = filesystem::child(&dir, component.as_os_str())?;
        }
        Ok((dir, name))
    }
    pub fn read(&self, path: impl AsRef<Path>) -> Result<Vec<u8>> {
        let (dir, name) = self.parent(path.as_ref())?;
        filesystem::read(&dir, &name)
    }
    pub fn write(&self, path: impl AsRef<Path>, bytes: &[u8]) -> Result<()> {
        let (dir, name) = self.parent(path.as_ref())?;
        filesystem::replace(&dir, &name, bytes)
    }
    pub fn remove_file(&self, path: impl AsRef<Path>) -> Result<()> {
        let (dir, name) = self.parent(path.as_ref())?;
        filesystem::regular(&dir, &name)?;
        dir.remove_file(&name)?;
        filesystem::sync(&dir)
    }
    pub fn create_dir(&self, path: impl AsRef<Path>) -> Result<()> {
        let (dir, name) = self.parent(path.as_ref())?;
        dir.create_dir(&name)?;
        filesystem::sync(&dir)
    }
    pub(crate) fn initialize_metadata(&self) -> Result<()> {
        if let Some(value) = crate::metadata::load(self.managed)? {
            if crate::metadata::parse(&value)?.position == 0 {
                return Ok(());
            }
            return Err(MigrationError::new(MigrationErrorKind::InvalidMetadata));
        }
        crate::metadata::save(self.managed, &crate::metadata::initial())
    }
}
