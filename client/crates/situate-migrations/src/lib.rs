mod backup;
mod filesystem;
mod metadata;
mod migration;
mod migrations;
mod registry;
mod runner;

pub use filesystem::directory_for_sync;
pub use metadata::{
    FILE as WORKSPACE_METADATA_FILE, LIMIT as WORKSPACE_METADATA_LIMIT, restore_portable_bootstrap,
    validate_portable_bootstrap,
};
pub use migration::{
    ManifestConversion, Migration, MigrationDescriptor, MigrationId, MigrationWorkspace,
    PluginHistoryMigration, WorkspaceHistoryMigration,
};
pub use registry::MIGRATIONS;
pub use runner::{
    MigrationHooks, WorkspaceLease, initialize_fresh, inspect_provider, lock_current_exclusively,
    prepare, prepare_opened_with_history, prepare_opened_with_plugin_history, prepare_with_history,
    prepare_with_plugin_history,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MigrationErrorKind {
    UpdateRequired,
    ReaderUpdateRequired,
    Busy,
    MigrationFailed,
    RestorationFailed,
    CleanupFailed,
    InvalidMetadata,
    InvalidRegistry,
    Io,
    UnsafePath,
}

#[derive(Debug)]
pub struct MigrationError {
    kind: MigrationErrorKind,
    required: Option<String>,
    source: Option<std::io::Error>,
}

impl MigrationError {
    pub fn kind(&self) -> MigrationErrorKind {
        self.kind
    }
    pub fn required_app_version(&self) -> Option<&str> {
        self.required.as_deref()
    }
    pub(crate) fn new(kind: MigrationErrorKind) -> Self {
        Self {
            kind,
            required: None,
            source: None,
        }
    }
    pub(crate) fn with_kind(mut self, kind: MigrationErrorKind) -> Self {
        self.kind = kind;
        if kind != MigrationErrorKind::UpdateRequired {
            self.required = None;
        }
        self
    }
    pub(crate) fn update(version: &str) -> Self {
        Self {
            kind: MigrationErrorKind::UpdateRequired,
            required: Some(version.into()),
            source: None,
        }
    }
}
impl std::fmt::Display for MigrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "workspace migration: {:?}", self.kind)
    }
}
impl std::error::Error for MigrationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_ref().map(|error| error as _)
    }
}
impl From<std::io::Error> for MigrationError {
    fn from(source: std::io::Error) -> Self {
        Self {
            kind: MigrationErrorKind::Io,
            required: None,
            source: Some(source),
        }
    }
}
pub type Result<T> = std::result::Result<T, MigrationError>;

#[cfg(test)]
#[path = "../tests/support/runner_cases.rs"]
mod runner_cases;
