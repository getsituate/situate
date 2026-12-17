use crate::{
    MigrationError, MigrationErrorKind, MigrationId, MigrationWorkspace, Result, filesystem,
};

pub struct Migration;

impl crate::Migration for Migration {
    const VERSION: MigrationId = MigrationId(4);
    const MINIMUM_APP_VERSION: Option<&'static str> = Some("2026.12.39");
    // The first workspace commit includes the portable compatibility record.
    const AFTER_METADATA: bool = true;

    fn apply(workspace: &MigrationWorkspace<'_>) -> Result<()> {
        if let Some(convert) = workspace.workspace_history {
            convert(workspace.root)?;
        } else if filesystem::exists(workspace.managed, "history.git")? {
            return Err(MigrationError::new(MigrationErrorKind::MigrationFailed));
        }
        Ok(())
    }

    fn validate(workspace: &MigrationWorkspace<'_>) -> Result<()> {
        if filesystem::exists(workspace.managed, "history.git")? {
            filesystem::child(workspace.managed, "history.git")?;
        }
        Ok(())
    }
}
