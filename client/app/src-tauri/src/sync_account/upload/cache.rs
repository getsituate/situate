use super::*;
use situate_core::content::{OwnerInputs, PluginBasis};

#[cfg(test)]
mod tests;

pub(super) struct Cached {
    inputs: OwnerInputs,
    plugins: Option<(PluginBasis, Vec<u8>)>,
}

impl CaptureBasis {
    pub(super) fn records(
        &mut self,
        git: &mut GitHistorySelection,
        root: &Path,
        scope: &str,
        staging: &Path,
        trees: &sync_portable_conversations::ChatTrees,
    ) -> Result<(WorkspaceRecords, Option<Cached>), PrepareError> {
        let storage = Storage::open(root, scope).map_err(io::Error::other)?;
        let inputs = git.owner_inputs(&storage).map_err(PrepareError::Content)?;
        let previous = self.owners.as_ref();
        let limit = ConversationExport::capture_limit(staging)?;
        let snapshot = || {
            if self.recorded {
                trees.known_snapshot(&storage, limit)
            } else {
                trees.git_snapshot(&storage, limit)
            }
            .map_err(conversation_error)
        };
        let conversations = ConversationExport::from_snapshot(snapshot()?);
        #[cfg(test)]
        open_workspace_tests::before_records();
        let cached_plugins = previous
            .filter(|old| inputs.same_plugins(&old.inputs))
            .and_then(|old| old.plugins.as_ref())
            .filter(|(basis, _)| git.reuse_plugin_objects(basis))
            .cloned();
        let (plugins, plugin_basis) = match cached_plugins {
            Some((basis, bytes)) => (bytes, Some(basis)),
            None => {
                #[cfg(test)]
                {
                    self.plugin_captures += 1;
                }
                git.capture_plugins()?
            }
        };
        let records = WorkspaceRecords {
            conversations,
            header: sync_portable_inventory::capture_header(root)?,
            plugins,
            file_drafts: portable_drafts::capture(root).map_err(PrepareError::Content)?,
        };
        sync_portable_inventory::validate_workspace_inventory(root)?;
        let after = git.owner_inputs(&storage).map_err(PrepareError::Content)?;
        let plugins_stable = inputs.same_plugins(&after) && plugin_basis.is_some();
        if records.conversations.digest != snapshot()?.digest()
            || (!plugins_stable
                && records.plugins != sync_portable_plugins::capture_portable(root)?)
            || records.header != sync_portable_inventory::capture_header(root)?
            || records.file_drafts
                != portable_drafts::capture(root).map_err(PrepareError::Content)?
        {
            return Err(PrepareError::SourceChanged);
        }
        let plugins = plugin_basis
            .filter(|_| plugins_stable)
            .map(|basis| (basis, records.plugins.clone()));
        let next = Cached { inputs, plugins };
        Ok((records, Some(next)))
    }
}
