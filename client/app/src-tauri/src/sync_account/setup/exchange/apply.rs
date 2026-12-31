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
) -> Result<Cursor, ExchangeError> {
    with_current(session, binding, &checkpoint, capture, |_, _, store| {
        if let Some(plan) = plan {
            plan.apply(store).map_err(apply_error)?;
        }
        checkpoint.retain(store)?;
        checkpoint.integrate(incoming)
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

    fn integrate(&self, incoming: Integrated) -> Result<Cursor, ExchangeError> {
        let mut next = self.old.clone();
        next.integrate(incoming);
        next.offered = None;
        next.resolution = None;
        self.cursor.save(next.clone())?;
        Ok(next)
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
        if let Some(digest) = resolution.chat_receipt {
            Storage::open(root, id)
                .map_err(std::io::Error::other)?
                .watch_received_copy(&digest)
                .map_err(std::io::Error::other)?;
        }
        checkpoint.cursor.save(Cursor {
            offered: None,
            resolution: Some(resolution),
            ..checkpoint.old.clone()
        })?;
        #[cfg(test)]
        if super::INTERRUPT_BEFORE_CHAT_INSTALL
            .try_with(|_| ())
            .is_ok()
        {
            return Err(ExchangeError::ApplyInterrupted);
        }
        install(root, id)?;
        #[cfg(test)]
        if super::INTERRUPT_CHAT_COMMIT.try_with(|_| ()).is_ok() {
            return Err(ExchangeError::ApplyInterrupted);
        }
        #[cfg(sync_smoke)]
        if matches!(
            resolution.kind,
            ResolutionKind::ConversationAddition
                | ResolutionKind::ConversationStep
                | ResolutionKind::ConversationFork(_)
        ) && resolution.partial_base.is_some()
        {
            crate::native_smoke::sync::before_receive_commit();
        }
        checkpoint.finish_receive(store, resolution)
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
            ..checkpoint.old.clone()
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
        let mut next = self.old.clone();
        next.finish_receive(resolution);
        Ok(self.cursor.save(next)?)
    }
}

fn conversation_result(
    storage: &Storage,
    kind: ResolutionKind,
) -> Result<super::Exchange, ExchangeError> {
    if matches!(
        kind,
        ResolutionKind::ConversationAddition | ResolutionKind::ConversationStep
    ) {
        return Ok(super::Exchange::ConversationIntegrated);
    }
    let Some(copy) = storage
        .list_conversations_for_navigation()
        .map_err(std::io::Error::other)?
        .into_iter()
        .find(|chat| ResolutionKind::conversation(Some(&chat.id)) == kind)
    else {
        // The installed alias survives deletion of the physical chat named by the notice.
        return Ok(super::Exchange::ConversationIntegrated);
    };
    Ok(super::Exchange::ConversationForked {
        id: copy.id,
        title: copy.title,
    })
}

#[test]
fn resuming_an_installed_fork_identifies_the_copy_without_storing_its_title() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".situate")).unwrap();
    let storage = Storage::open(&dir.path().canonicalize().unwrap(), "receiver").unwrap();
    storage.create_conversation("original", "Original").unwrap();
    storage.create_conversation("preserved", "My edit").unwrap();
    storage
        .set_conversation_archived("preserved", true)
        .unwrap();
    let kind = ResolutionKind::conversation(Some("preserved"));
    let saved = serde_json::to_string(&kind).unwrap();
    assert!(!saved.contains("My edit"));
    let reopened = serde_json::from_str(&saved).unwrap();
    assert!(matches!(conversation_result(&storage, reopened).unwrap(),
        super::Exchange::ConversationForked { id, title } if id == "preserved" && title == "My edit"));
    let previous = serde_json::from_str(r#""conversationAddition""#).unwrap();
    assert!(matches!(
        conversation_result(&storage, previous).unwrap(),
        super::Exchange::ConversationIntegrated
    ));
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
            ResolutionKind::ConversationAddition
            | ResolutionKind::ConversationStep
            | ResolutionKind::ConversationFork(_) => {
                let storage = Storage::open(root, id).map_err(std::io::Error::other)?;
                confirm_conversation_addition(
                    &storage,
                    capture.snapshot.records.conversations.stream_digest()?,
                    MAX_STAGED_BYTES,
                )?;
                conversation_result(&storage, resolution.kind)?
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
            ..checkpoint.old.clone()
        })?;
        match plan.apply(store) {
            Err(ApplyError::Stale) => {
                checkpoint.cursor.save(checkpoint.old.clone())?;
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
        cursor,
        ref old,
        pin,
        ..
    } = *checkpoint;
    let stamp = session
        .workspaces
        .checkpoint_stamp(session.window, session.authorization, session.quit_pending)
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
                if &cursor.load()? != old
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
