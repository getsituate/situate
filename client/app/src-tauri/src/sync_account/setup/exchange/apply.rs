use situate_core::{
    content::{
        ContentError, ContentStore,
        sync_apply::{ApplyError, FileIntegration},
    },
    sync_mutation_journal::MutationJournal,
    sync_pin::{Pin, PinStore},
};

use super::{
    ExchangeError, Integrated, OpenLinkedBinding, OpenSession, Store,
    cursor::{Cursor, LocalResolution},
    recheck_binding,
};
use crate::sync_account::upload::{OpenWorkspaceCapture, PrepareError};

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
}

/// The selected account and binding cursor remain leased, but no Records request runs here.
pub(super) fn integrate(
    session: &OpenSession<'_>,
    binding: &OpenLinkedBinding,
    checkpoint: Checkpoint<'_>,
    incoming: Integrated,
    capture: &OpenWorkspaceCapture,
    plan: Option<FileIntegration<'_>>,
) -> Result<(), ExchangeError> {
    with_current(session, binding, &checkpoint, capture, |store| {
        if let Some(plan) = plan {
            plan.apply(store).map_err(apply_error)?;
        }
        let mut next = checkpoint.old;
        next.integrate(incoming);
        next.offered = None;
        next.resolution = None;
        checkpoint.cursor.save(next)?;
        Ok(())
    })
}

pub(super) fn resolve_locally(
    session: &OpenSession<'_>,
    binding: &OpenLinkedBinding,
    checkpoint: Checkpoint<'_>,
    capture: &OpenWorkspaceCapture,
    plan: FileIntegration<'_>,
    resolution: LocalResolution,
) -> Result<(), ExchangeError> {
    with_current(session, binding, &checkpoint, capture, |store| {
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

fn with_current(
    session: &OpenSession<'_>,
    binding: &OpenLinkedBinding,
    checkpoint: &Checkpoint<'_>,
    capture: &OpenWorkspaceCapture,
    action: impl FnOnce(&mut ContentStore) -> Result<(), ExchangeError>,
) -> Result<(), ExchangeError> {
    let Checkpoint { cursor, old, pin } = *checkpoint;
    session
        .workspaces
        .with_sync_writer(
            session.window,
            session.authorization,
            session.quit_pending,
            |root, workspace_id, store| {
                if cursor.load()? != old
                    || MutationJournal::open(binding.data(), binding.id())?
                        .pending()?
                        .is_some()
                {
                    return Err(ExchangeError::Apply(ApplyError::Stale));
                }
                // Rechecking the exact selection also rejects any interrupted core apply marker.
                capture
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
                    action(store)
                })
            },
        )
        .map_err(capture_error)?
}
