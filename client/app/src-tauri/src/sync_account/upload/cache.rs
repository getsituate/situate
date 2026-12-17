use super::*;
use situate_core::content::{OwnerInputs, PluginBasis};
use std::os::unix::fs::FileExt;

#[cfg(test)]
mod tests;

/// Retained by one open exchange only. Never share a stream cursor with a
/// detached conflict review or assume an anonymous file still has its bytes.
pub(super) struct Cached {
    inputs: OwnerInputs,
    conversations: Option<ConversationExport>,
    plugins: Option<(PluginBasis, Vec<u8>)>,
}

impl ConversationExport {
    fn copy_verified(&self, staging: &Path) -> io::Result<Option<Self>> {
        let mut file = tempfile::tempfile_in(staging)?;
        Ok(self.verify_into(&mut file)?.then_some(Self {
            file,
            digest: self.digest,
        }))
    }

    pub(in crate::sync_account) fn verify_into(&self, mut out: impl Write) -> io::Result<bool> {
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        let mut buffer = vec![0; 128 * 1024];
        let mut offset = 0;
        loop {
            let count = self.file.read_at(&mut buffer, offset)?;
            if count == 0 {
                break;
            }
            offset += count as u64;
            if offset > MAX_STAGED_BYTES {
                return Ok(false);
            }
            hash.update(&buffer[..count]);
            out.write_all(&buffer[..count])?;
        }
        Ok(hash.finish().as_ref() == self.digest)
    }
}

impl CaptureBasis {
    pub(super) fn records(
        &mut self,
        git: &mut GitHistorySelection,
        root: &Path,
        scope: &str,
        staging: &Path,
    ) -> Result<(WorkspaceRecords, Option<Cached>), PrepareError> {
        let storage = Storage::open(root, scope).map_err(io::Error::other)?;
        let inputs = git.owner_inputs(&storage).map_err(PrepareError::Content)?;
        let previous = self.owners.as_ref();
        #[cfg(test)]
        open_workspace_tests::before_records();
        let cached_chat = previous
            .filter(|old| inputs.same_conversations(&old.inputs))
            .and_then(|old| old.conversations.as_ref())
            .and_then(|chat| chat.copy_verified(staging).ok().flatten());
        let conversations = match cached_chat {
            Some(export) => export,
            None => {
                #[cfg(test)]
                {
                    self.exports[0] += 1;
                }
                ConversationExport::capture(&storage, staging)?
            }
        };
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
                    self.exports[1] += 1;
                }
                git.capture_plugins()?
            }
        };
        let records = WorkspaceRecords {
            header: sync_portable_inventory::capture_header(root)?,
            conversations,
            plugins,
            file_drafts: portable_drafts::capture(root).map_err(PrepareError::Content)?,
        };
        sync_portable_inventory::validate_workspace_inventory(root)?;
        let after = git.owner_inputs(&storage).map_err(PrepareError::Content)?;
        let chat_stable = inputs.same_conversations(&after);
        let plugins_stable = inputs.same_plugins(&after) && plugin_basis.is_some();
        if (!chat_stable && !records.conversations.matches(&storage)?)
            || (!plugins_stable
                && records.plugins != sync_portable_plugins::capture_portable(root)?)
            || records.header != sync_portable_inventory::capture_header(root)?
            || records.file_drafts
                != portable_drafts::capture(root).map_err(PrepareError::Content)?
        {
            return Err(PrepareError::SourceChanged);
        }
        let conversations = if chat_stable {
            records
                .conversations
                .file
                .try_clone()
                .ok()
                .map(|file| ConversationExport {
                    file,
                    digest: records.conversations.digest,
                })
        } else {
            None
        };
        let plugins = plugin_basis
            .filter(|_| plugins_stable)
            .map(|basis| (basis, records.plugins.clone()));
        let next = Cached {
            inputs,
            conversations,
            plugins,
        };
        Ok((records, Some(next)))
    }
}
