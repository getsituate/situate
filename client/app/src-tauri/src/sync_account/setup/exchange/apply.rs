use std::path::Path;

use situate_core::{
    ai_storage::Storage,
    content::{
        ContentError, ContentStore,
        portable_drafts::confirm_draft_recovery,
        sync_apply::{ApplyError, FileIntegration},
    },
    sync_mutation_journal::MutationJournal,
    sync_pin::{Pin, PinStore},
    sync_portable_conversations::confirm_conversation_addition,
    sync_portable_inventory::confirm_settings,
    sync_portable_plugins::confirm_plugin_addition,
};

use super::{
    ExchangeError, Integrated, OpenLinkedBinding, OpenSession, Store,
    cursor::{Cursor, LocalResolution, ResolutionKind},
    recheck_binding,
};
use crate::sync_account::{
    portable::MAX_STAGED_BYTES,
    upload::{PrepareError, WorkspaceCapture},
};

const INTERRUPTED: &str = "native.content.history.syncApplyInterrupted";
const RETAINED_CHANGED: &str = "native.content.history.syncRetainedFileChanged";

pub(super) fn capture_error(error: PrepareError) -> ExchangeError {
    match &error {
        PrepareError::Content(ContentError::History(message)) | PrepareError::Session(message)
            if matches!(message.as_str(), INTERRUPTED | RETAINED_CHANGED) =>
        {
            ExchangeError::ApplyInterrupted
        }
        _ => ExchangeError::Capture(error),
    }
}

pub(super) fn apply_error(error: ApplyError) -> ExchangeError {
    match &error {
        ApplyError::Interrupted => ExchangeError::ApplyInterrupted,
        ApplyError::Content(ContentError::History(message))
            if matches!(message.as_str(), INTERRUPTED | RETAINED_CHANGED) =>
        {
            ExchangeError::ApplyInterrupted
        }
        _ => ExchangeError::Apply(error),
    }
}

pub(super) struct Checkpoint<'a> {
    pub(super) cursor: &'a Store,
    pub(super) old: Cursor,
    pub(super) pin: Pin,
    pub(super) history: Option<&'a situate_core::sync_git_snapshot::workspace::WorkspaceHistory>,
}

/// The selected account and binding cursor remain leased, but no Records request runs here.
pub(super) fn integrate(
    session: &OpenSession<'_>,
    binding: &OpenLinkedBinding,
    checkpoint: Checkpoint<'_>,
    incoming: Integrated,
    capture: &WorkspaceCapture,
    plan: Option<FileIntegration<'_>>,
) -> Result<(), ExchangeError> {
    with_current(session, binding, &checkpoint, capture, |_, _, store| {
        if let Some(plan) = plan {
            plan.apply(store).map_err(apply_error)?;
        }
        checkpoint.retain(store)?;
        let initial = checkpoint.old == Cursor::default()
            && checkpoint.history.is_some()
            && incoming.domains.conversations == capture.snapshot.records.conversations.digest;
        let upgrade = if initial {
            capture
                .snapshot
                .records
                .conversations
                .snapshot()
                .map(|chats| chats.git_fingerprint())
                .transpose()?
        } else {
            None
        };
        checkpoint.integrate(incoming, upgrade)
    })
}

impl Checkpoint<'_> {
    fn retain(&self, store: &ContentStore) -> Result<(), ExchangeError> {
        if let Some(history) = self.history {
            store
                .retain_workspace_history(history)
                .map_err(PrepareError::Content)
                .map_err(capture_error)?;
        }
        Ok(())
    }

    fn integrate(
        &self,
        incoming: Integrated,
        upgrade: Option<[u8; 32]>,
    ) -> Result<(), ExchangeError> {
        let mut next = self.old;
        next.integrate(incoming);
        next.offered = None;
        next.resolution = None;
        if let Some(digest) = upgrade {
            next.upgrade_chats(incoming, digest);
        }
        Ok(self.cursor.save(next)?)
    }
}

// A union is idempotent. Leave the cursor untouched until the next capture
// verifies the complete result, including any intervening local reads.
pub(super) fn merge_reads(
    session: &OpenSession<'_>,
    binding: &OpenLinkedBinding,
    checkpoint: Checkpoint<'_>,
    capture: &WorkspaceCapture,
    plan: situate_core::sync_portable_inventory::ReadMerge,
) -> Result<(), ExchangeError> {
    with_current(session, binding, &checkpoint, capture, |root, id, _| {
        let storage = Storage::open(root, id).map_err(std::io::Error::other)?;
        plan.install(&storage)?;
        Ok(())
    })
}

pub(super) fn install_portable(
    session: &OpenSession<'_>,
    binding: &OpenLinkedBinding,
    checkpoint: Checkpoint<'_>,
    capture: &WorkspaceCapture,
    resolution: LocalResolution,
    install: impl FnOnce(&Path, &str) -> std::io::Result<()>,
) -> Result<(), ExchangeError> {
    with_current(session, binding, &checkpoint, capture, |root, id, store| {
        checkpoint.cursor.save(Cursor {
            offered: None,
            resolution: Some(resolution),
            ..checkpoint.old
        })?;
        install(root, id)?;
        #[cfg(feature = "native-smoke")]
        if resolution.kind == ResolutionKind::ConversationAddition
            && resolution.partial_base.is_some()
        {
            crate::native_smoke::sync::before_receive_commit();
        }
        checkpoint.finish_receive(store, resolution)
    })
}

pub(super) fn choose_source(
    session: &OpenSession<'_>,
    binding: &OpenLinkedBinding,
    checkpoint: Checkpoint<'_>,
    capture: &WorkspaceCapture,
    choice: &super::SourceSelection,
    incoming: &[u8],
) -> Result<String, ExchangeError> {
    use sha2::{Digest, Sha256};
    use situate_core::{sync_portable_plugins, workspace_history::WorkspaceSnapshot};
    let private = capture.staging.path();
    let original = &capture.snapshot.records.plugins;
    let source = session
        .authorization
        .sync_capture_root()
        .map_err(capture_error)?;
    let stage = sync_portable_plugins::reconstruct(incoming, private)?;
    let selected = stage.prepare_source_choice(&source, original, &choice.selected, private)?;
    let mut after = choice.local;
    after.plugins = Sha256::digest(&selected).into();
    let intent = LocalResolution {
        predecessor: choice.incoming,
        before: choice.local,
        after,
        kind: ResolutionKind::PluginChoice,
        partial_base: None,
    };
    let snapshot = WorkspaceSnapshot::capture_with_chats(
        &source,
        session.authorization.workspace_id(),
        private,
        session.authorization.chat_trees(),
    )
    .map_err(PrepareError::Content)
    .map_err(capture_error)?;
    with_current(session, binding, &checkpoint, capture, |root, _, store| {
        store
            .record_workspace(&snapshot)
            .map_err(PrepareError::Content)
            .map_err(capture_error)?;
        let plan = stage
            .plan_source_choice(root, original, &selected, private)?
            .ok_or(ExchangeError::Apply(ApplyError::Stale))?;
        let id = plan.id().to_owned();
        if id != choice.selected.plugin_id || after.plugins == choice.local.plugins {
            return Err(ExchangeError::Apply(ApplyError::Stale));
        }
        checkpoint.cursor.save(Cursor {
            resolution: Some(intent),
            ..checkpoint.old
        })?;
        plan.install(root)?;
        if sync_portable_plugins::capture_portable(root)? != selected {
            return Err(ExchangeError::ApplyInterrupted);
        }
        Ok(id)
    })
}

pub(super) fn install_fast_forward(
    session: &OpenSession<'_>,
    binding: &OpenLinkedBinding,
    checkpoint: Checkpoint<'_>,
    capture: &WorkspaceCapture,
    resolution: LocalResolution,
    plan: FileIntegration<'_>,
) -> Result<(), ExchangeError> {
    with_current(session, binding, &checkpoint, capture, |_, _, store| {
        checkpoint.cursor.save(Cursor {
            offered: None,
            resolution: Some(resolution),
            ..checkpoint.old
        })?;
        plan.apply(store).map_err(apply_error)?;
        checkpoint.finish_receive(store, resolution)
    })
}

impl Checkpoint<'_> {
    fn finish_receive(
        &self,
        store: &ContentStore,
        resolution: LocalResolution,
    ) -> Result<(), ExchangeError> {
        if resolution.partial_base.is_none()
            && resolution.after.files == resolution.predecessor.domains.files
        {
            self.retain(store)?;
        }
        let mut next = self.old;
        next.finish_receive(resolution);
        Ok(self.cursor.save(next)?)
    }
}

pub(super) fn resume_portable(
    session: &OpenSession<'_>,
    binding: &OpenLinkedBinding,
    checkpoint: Checkpoint<'_>,
    capture: &WorkspaceCapture,
    resolution: LocalResolution,
) -> Result<super::Exchange, ExchangeError> {
    with_current(session, binding, &checkpoint, capture, |root, id, store| {
        let result = match resolution.kind {
            ResolutionKind::ConversationAddition => {
                let storage = Storage::open(root, id).map_err(std::io::Error::other)?;
                confirm_conversation_addition(
                    &storage,
                    capture.snapshot.records.conversations.stream_digest()?,
                    MAX_STAGED_BYTES,
                )?;
                super::Exchange::ConversationIntegrated
            }
            ResolutionKind::Settings => {
                confirm_settings(root, &capture.snapshot.records.header)?;
                super::Exchange::SettingsIntegrated
            }
            ResolutionKind::PluginAddition => {
                confirm_plugin_addition(root)?;
                super::Exchange::Integrated
            }
            ResolutionKind::DraftRecovery => {
                confirm_draft_recovery(root)
                    .map_err(ApplyError::from)
                    .map_err(apply_error)?;
                super::Exchange::Integrated
            }
            ResolutionKind::FileFastForward => super::Exchange::Integrated,
            ResolutionKind::Files | ResolutionKind::PluginChoice => {
                return Err(ExchangeError::Apply(ApplyError::Stale));
            }
        };
        checkpoint.finish_receive(store, resolution)?;
        Ok(result)
    })
}

pub(super) fn resolve_locally(
    session: &OpenSession<'_>,
    binding: &OpenLinkedBinding,
    checkpoint: Checkpoint<'_>,
    capture: &WorkspaceCapture,
    plan: FileIntegration<'_>,
    resolution: LocalResolution,
) -> Result<(), ExchangeError> {
    with_current(session, binding, &checkpoint, capture, |_, _, store| {
        checkpoint.cursor.save(Cursor {
            offered: None,
            resolution: Some(resolution),
            ..checkpoint.old
        })?;
        match plan.apply(store) {
            Err(ApplyError::Stale) => {
                checkpoint.cursor.save(checkpoint.old)?;
                Err(ExchangeError::Apply(ApplyError::Stale))
            }
            result => result.map_err(apply_error),
        }
    })
}

fn with_current<T>(
    session: &OpenSession<'_>,
    binding: &OpenLinkedBinding,
    checkpoint: &Checkpoint<'_>,
    capture: &WorkspaceCapture,
    action: impl FnOnce(&Path, &str, &mut ContentStore) -> Result<T, ExchangeError>,
) -> Result<T, ExchangeError> {
    let Checkpoint {
        cursor, old, pin, ..
    } = *checkpoint;
    let stamp = session
        .workspaces
        .sync_capture_stamp(session.window, session.authorization, session.quit_pending)
        .map_err(capture_error)?;
    if stamp.files != capture.stamp.files {
        return Err(capture_error(PrepareError::SourceChanged));
    }
    let source = session
        .authorization
        .sync_capture_root()
        .map_err(capture_error)?;
    session
        .workspaces
        .with_sync_writer(
            session.window,
            session.authorization,
            session.quit_pending,
            &stamp,
            |root, workspace_id, store| {
                if root != source
                    || !store
                        .git_selection_roots_match(&capture.snapshot.git)
                        .map_err(PrepareError::Content)
                        .map_err(capture_error)?
                {
                    return Err(capture_error(PrepareError::SourceChanged));
                }
                if cursor.load()? != old
                    || MutationJournal::open(binding.data(), binding.id())?
                        .pending()?
                        .is_some()
                {
                    return Err(ExchangeError::Apply(ApplyError::Stale));
                }
                // Portable owners and external editors do not all use the session version.
                capture
                    .snapshot
                    .verify(root, workspace_id, store)
                    .map_err(capture_error)?;
                if (session.quit_pending)()
                    || session.authorization.check_sync_capture_open().is_err()
                {
                    return Err(ExchangeError::Closed);
                }
                // Restore admission can hold the pin before opening the workspace. Do not wait here.
                PinStore::open(binding.data(), pin.scope)?.try_with_stable_pin(|current| {
                    if current != pin {
                        return Err(ExchangeError::Apply(ApplyError::Stale));
                    }
                    recheck_binding(binding)?;
                    action(root, workspace_id, store)
                })
            },
        )
        .map_err(capture_error)?
}
