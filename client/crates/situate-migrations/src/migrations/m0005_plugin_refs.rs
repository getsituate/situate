use crate::{
    MigrationError, MigrationErrorKind, MigrationId, MigrationWorkspace, Result, filesystem,
};

pub struct Migration;

pub(crate) fn needs_adapter(managed: &cap_std::fs::Dir) -> Result<bool> {
    Ok(filesystem::exists(managed, "history.git")?
        || filesystem::exists(managed, "plugins")?
        || filesystem::exists(managed, "plugin-source-recovery")?)
}

impl crate::Migration for Migration {
    const VERSION: MigrationId = MigrationId(5);
    const MINIMUM_APP_VERSION: Option<&'static str> = Some("2026.12.72");
    const AFTER_METADATA: bool = true;

    fn apply(workspace: &MigrationWorkspace<'_>) -> Result<()> {
        if needs_adapter(workspace.managed)? {
            let convert = workspace
                .workspace_history
                .ok_or_else(|| MigrationError::new(MigrationErrorKind::MigrationFailed))?;
            convert(workspace.root)?;
        }
        Ok(())
    }

    fn validate(workspace: &MigrationWorkspace<'_>) -> Result<()> {
        if needs_adapter(workspace.managed)? {
            filesystem::child(workspace.managed, "history.git")?;
        }
        Ok(())
    }
}
