use crate::{
    MigrationError, MigrationErrorKind, MigrationId, MigrationWorkspace, Result, filesystem,
};

pub struct Migration;

pub(crate) fn has_history_inputs(managed: &cap_std::fs::Dir) -> Result<bool> {
    Ok(filesystem::exists(managed, "history.git")?
        || filesystem::exists(managed, "conversations")?
        || filesystem::exists(managed, "ai-connection.json")?
        || filesystem::exists(managed, "ai-connection-keys.json")?
        || filesystem::exists(managed, "ai-settings.json")?
        || filesystem::exists(managed, "chat-model.json")?
        || filesystem::names(managed)?
            .iter()
            .any(|name| name.starts_with("native-conversation-") && name.ends_with(".json")))
}

impl crate::Migration for Migration {
    const VERSION: MigrationId = MigrationId(4);
    const MINIMUM_APP_VERSION: Option<&'static str> = Some("2026.12.42");
    // The first workspace commit includes the portable compatibility record.
    const AFTER_METADATA: bool = true;

    fn apply(workspace: &MigrationWorkspace<'_>) -> Result<()> {
        if let Some(convert) = workspace.workspace_history {
            convert(workspace.root)?;
        } else if has_history_inputs(workspace.managed)? {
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
