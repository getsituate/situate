use std::{io, path::Path, sync::Arc};

use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::Ed25519KeyPair,
};
use situate_core::{
    content::sync_apply::{
        ApplyError, prepare_fast_forward, prepare_resolved_addition,
        prepare_workspace_fast_forward, prepare_workspace_merge,
    },
    sync_mutation_journal::MutationJournal,
    sync_pack::StagedPack,
    sync_pin::{Pin, PinStore},
};
use situate_sync_protocol::{Id, RecoveryLogRequest, ReservationRejection, SessionIdentity};

use super::binding::OpenLinkedBinding;
use crate::{
    sync_account::{
        client::Vault,
        download::{DownloadError, open_inventory, read_manifest_unit},
        portable::MAX_STAGED_BYTES,
        reconstruct::ReconstructionError,
        records::{RecordError, Records},
        recovery::{
            PinnedMemberLog, RecoveryError, RecoveryTarget, key_handoff::KEY_VAULT,
            load_exchange_member,
        },
        upload::{
            CaptureBasis, PrepareError, SealContext, WorkspaceCapture, capture_with_history,
            publication::{
                NewPublication, PublicationAttempt, PublicationError, coordinate_selected,
            },
        },
    },
    workspaces::{AuthorizationSession, Workspaces},
};

mod apply;
pub(super) use super::cursor;
use super::receive::{receive_steps, settings_step};
pub(in crate::sync_account) mod fingerprint;
pub(crate) mod runtime;
mod verified;
mod workspace;
pub(crate) use cursor::{ExactHead, Integrated};
use cursor::{LocalResolution, Offer, ResolutionKind, Store};

#[allow(
    dead_code,
    reason = "Native restart handoff has no workspace settings caller yet."
)]
pub(crate) mod restart_rebind;

pub(crate) struct OpenSession<'a> {
    pub(crate) workspaces: &'a Workspaces,
    pub(crate) window: &'a str,
    pub(crate) authorization: &'a AuthorizationSession,
    pub(crate) quit_pending: &'a (dyn Fn() -> bool + Sync),
}

impl OpenSession<'_> {
    fn resolve(&self, data: &Path, service: Id) -> Result<OpenLinkedBinding, ExchangeError> {
        self.workspaces
            .with_authorization_session(
                self.window,
                self.authorization,
                self.quit_pending,
                |location| {
                    self.authorization.check_sync_capture_open()?;
                    if !location.supports_sync() {
                        return Ok(Err(io::ErrorKind::NotFound.into()));
                    }
                    Ok(OpenLinkedBinding::load(
                        data,
                        &location.id,
                        &location
                            .sync_root()
                            .map_err(|_| "native.workspace.folder.accessFailed")?,
                        service,
                    ))
                },
            )
            .map_err(|_| ExchangeError::Closed)?
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => ExchangeError::NotLinked,
                _ => ExchangeError::Storage(error),
            })
    }

    fn admits(&self) -> bool {
        self.workspaces
            .with_authorized_control(self.window, self.authorization, self.quit_pending, || {
                self.authorization.check_sync_capture_open()
            })
            .is_ok()
    }

    fn capture(&self, basis: &mut CaptureBasis) -> Result<WorkspaceCapture, PrepareError> {
        // The selected history may be materialized for comparison outside the checkout.
        capture_with_history(
            self.workspaces,
            self.window,
            self.authorization,
            self.quit_pending,
            &std::env::temp_dir(),
            basis,
        )
    }
}

#[derive(Debug)]
pub(crate) enum ExchangeError {
    NotLinked,
    Closed,
    SigningKey,
    RemoteHeadMissing,
    WorkspaceMismatch,
    AccountChanged,
    AccessUnknown(RecordError),
    BlockedProbe(RecordError),
    Storage(io::Error),
    Capture(PrepareError),
    Apply(ApplyError),
    ApplyInterrupted,
    Records(RecordError),
    Recovery(RecoveryError),
    Download(DownloadError),
    Reconstruction(ReconstructionError),
    Publication(PublicationError),
}

impl ExchangeError {
    fn incoming(error: impl Into<ReconstructionError>) -> Self {
        Self::Reconstruction(error.into())
    }
}

impl From<io::Error> for ExchangeError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<RecordError> for ExchangeError {
    fn from(error: RecordError) -> Self {
        if error == RecordError::AdmissionClosed {
            Self::Closed
        } else {
            Self::Records(error)
        }
    }
}

pub(crate) enum Exchange {
    Unchanged,
    RemoteCurrent,
    LocalCurrent,
    BlockedUnchanged,
    /// Acknowledges exactly one capture, not edits made after that capture.
    Published,
    Integrated,
    ConversationIntegrated,
    ConversationForked {
        id: String,
        title: String,
    },
    PluginCopied {
        id: String,
        copies: Vec<PreservedChange>,
    },
    SettingsIntegrated,
    ReadsIntegrated,
    PluginIntegrated {
        id: String,
    },
    Resolved(Vec<PreservedChange>),
    PendingMutation,
    RemoteAdvanced,
    Reconcile(Box<Reconciliation>),
}

#[derive(Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum PreservedChange {
    File {
        primary: String,
        copy: String,
    },
    SavedEdit {
        copy: String,
    },
    Plugin {
        name: String,
        copy: String,
    },
    PluginDraft {
        name: String,
        plugin: String,
        copy: String,
    },
    Conversation {
        title: String,
        copy: String,
    },
}

fn preserved_files(
    saved_edits: &[String],
    proof: &situate_core::sync_git_snapshot::ResolvedAddition,
) -> Vec<PreservedChange> {
    proof
        .copies
        .iter()
        .map(|copy| PreservedChange::File {
            primary: copy.primary_path.clone(),
            copy: copy.copy_path.clone(),
        })
        .chain(
            saved_edits
                .iter()
                .cloned()
                .map(|copy| PreservedChange::SavedEdit { copy }),
        )
        .collect()
}

/// The baseline can be absent on a device with no recorded integration. These
/// inputs do not authorize any application to the open workspace.
pub(crate) struct Reconciliation {
    pub(crate) base: Option<Integrated>,
    pub(crate) incoming_head: Integrated,
    pub(in crate::sync_account) incoming: workspace::Stage,
    pub(crate) local_domains: situate_core::sync_reconciliation::OwnerStates,
    pub(crate) local_history: StagedPack,
    pub(in crate::sync_account) local_capture: WorkspaceCapture,
}

#[derive(Default)]
struct Caches {
    observed: Option<Idle>,
    idle: Option<Idle>,
    events: Option<crate::sync_account::client::events::Subscription>,
    log: Option<verified::Cache>,
    workspace: Option<workspace::Basis>,
    capture: CaptureBasis,
}

struct Idle {
    owner: verified::Owner,
    pin: Pin,
    session: Id,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(in crate::sync_account) enum Scan {
    #[default]
    Full,
    Local,
    Remote,
    Both,
    Blocked,
}

struct Poll<'a> {
    cache: &'a mut Caches,
    account_locator: Id,
    scan: Scan,
    manual: bool,
    pending_work: &'a (dyn Fn() + Sync),
}

/// Run on a blocking workspace worker that can await native Records I/O. The
/// copy is resolved from the open workspace; this never links a folder.
async fn run(
    records: Records<'_>,
    binding: &OpenLinkedBinding,
    session: OpenSession<'_>,
    recipient_app: &str,
    poll: Poll<'_>,
) -> Result<Exchange, ExchangeError> {
    Box::pin(exchange_bound(
        records,
        binding,
        session,
        recipient_app,
        Arc::new(KEY_VAULT),
        |pin| {
            binding
                .device_keys(pin)
                .map(|keys| keys.signing)
                .map_err(|_| ExchangeError::SigningKey)
        },
        poll,
    ))
    .await
}

fn recheck_binding(binding: &OpenLinkedBinding) -> Result<(), ExchangeError> {
    if !binding.sync_enabled()? {
        return Err(ExchangeError::Closed);
    }
    Ok(())
}

fn target(binding: &OpenLinkedBinding) -> RecoveryTarget {
    RecoveryTarget {
        binding: binding.id(),
        scope: binding.scope(),
        device: binding.actor(),
        returning: true,
    }
}

#[cfg(test)]
tokio::task_local! {
    pub(in crate::sync_account) static INTERRUPT_CHAT_COMMIT: ();
}

#[cfg(test)]
tokio::task_local! {
    pub(in crate::sync_account) static INTERRUPT_BEFORE_CHAT_INSTALL: ();
}

#[cfg(test)]
#[derive(Default)]
pub(in crate::sync_account) struct TestPoll {
    cache: Caches,
    pub account_locator: Id,
    pub scan: Scan,
    pub pending: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(test)]
pub(in crate::sync_account) async fn exchange(
    records: Records<'_>,
    data: &Path,
    service: Id,
    session: OpenSession<'_>,
    recipient_app: &str,
    vault: Arc<dyn Vault>,
    signing: impl FnOnce(Pin) -> Result<Ed25519KeyPair, ExchangeError>,
) -> Result<Exchange, ExchangeError> {
    exchange_with_poll(
        records,
        (data, service),
        session,
        recipient_app,
        vault,
        signing,
        &mut TestPoll::default(),
    )
    .await
}

#[cfg(test)]
pub(in crate::sync_account) async fn exchange_with_poll(
    records: Records<'_>,
    location: (&Path, Id),
    session: OpenSession<'_>,
    recipient_app: &str,
    vault: Arc<dyn Vault>,
    signing: impl FnOnce(Pin) -> Result<Ed25519KeyPair, ExchangeError>,
    tick: &mut TestPoll,
) -> Result<Exchange, ExchangeError> {
    let binding = session.resolve(location.0, location.1)?;
    Box::pin(exchange_bound(
        records,
        &binding,
        session,
        recipient_app,
        vault,
        signing,
        Poll {
            cache: &mut tick.cache,
            account_locator: tick.account_locator,
            scan: tick.scan,
            manual: false,
            pending_work: &|| {
                tick.pending
                    .store(true, std::sync::atomic::Ordering::Relaxed)
            },
        },
    ))
    .await
}

async fn exchange_bound(
    records: Records<'_>,
    binding: &OpenLinkedBinding,
    session: OpenSession<'_>,
    recipient_app: &str,
    vault: Arc<dyn Vault>,
    signing: impl FnOnce(Pin) -> Result<Ed25519KeyPair, ExchangeError>,
    poll: Poll<'_>,
) -> Result<Exchange, ExchangeError> {
    let data = binding.data();
    let target = target(binding);
    let check = || recheck_binding(binding).is_ok() && session.admits();
    recheck_binding(binding)?;
    let cursor = Arc::new(Store::acquire(data, target.pin_scope())?);
    let mut state = cursor.load()?;
    let pending = MutationJournal::open(data, target.binding)?.pending()?;
    if pending.is_some() {
        (poll.pending_work)();
    }
    if pending
        .as_ref()
        .is_some_and(|mutation| mutation.key().action != 4)
    {
        return Ok(Exchange::PendingMutation);
    }
    let owner = verified::Owner {
        binding: target.pin_scope(),
        authorization: session.authorization.identity(),
        account_locator: poll.account_locator,
        cursor: state.clone(),
    };
    let records = records.with_dispatch_check(&check)?;
    // A matching tip can only defer another failed import. It never proves
    // integration, even when the local workspace has not changed.
    if poll.scan == Scan::Blocked
        && pending.is_none()
        && let Some(observed) = &poll.cache.observed
        && observed.owner == owner
        && PinStore::open(data, target.pin_scope())?.load()? == observed.pin
        && remote_unchanged(&records, target, observed)
            .await
            .map_err(|error| match error {
                ExchangeError::Recovery(RecoveryError::Transport(cause)) => {
                    ExchangeError::BlockedProbe(cause)
                }
                other => other,
            })?
    {
        if !check() {
            return Err(ExchangeError::Closed);
        }
        return Ok(Exchange::BlockedUnchanged);
    }
    poll.cache.observed = None;
    let mut captured = None;
    if !matches!(poll.scan, Scan::Full | Scan::Blocked)
        && !poll.manual
        && pending.is_none()
        && let Some(idle) = &poll.cache.idle
        && idle.owner == owner
        && let Some(base) = state.integrated
        && base.head.matches_pin(idle.pin)
        && idle.pin.key_ref.is_some()
        && PinStore::open(data, target.pin_scope())?.load()? == idle.pin
    {
        if poll.scan != Scan::Remote {
            poll.cache.capture.recorded = true;
            captured = Some(
                session
                    .capture(&mut poll.cache.capture)
                    .map_err(apply::capture_error)?,
            );
        }
        let unchanged = captured
            .as_ref()
            .is_none_or(|capture| fingerprint::capture(&capture.snapshot) == base.domains);
        if unchanged
            && (poll.scan == Scan::Local || remote_unchanged(&records, target, idle).await?)
        {
            if !check() {
                return Err(ExchangeError::Closed);
            }
            if cursor.load()? != state
                || PinStore::open(data, target.pin_scope())?.load()? != idle.pin
            {
                return Err(ExchangeError::Recovery(RecoveryError::PinMismatch));
            }
            return Ok(match poll.scan {
                Scan::Local => Exchange::LocalCurrent,
                Scan::Remote => Exchange::RemoteCurrent,
                _ => Exchange::Unchanged,
            });
        }
    }
    poll.cache.idle = None;
    let (records, identity) = records.select_session(target.scope.service).await?;
    check_owner(target, identity)?;
    if pending.is_some() {
        poll.cache.log = None;
        return publish(
            &records,
            data,
            target,
            PublicationAttempt::Retry,
            cursor,
            &check,
            (owner, &mut poll.cache.log),
        )
        .await;
    }

    if !check() {
        return Err(ExchangeError::Closed);
    }
    poll.cache.capture.recorded = !poll.manual;
    let capture = if let Some(capture) = captured {
        capture
    } else {
        records
            .prepare_unlocked(|| {
                if poll.manual {
                    session.workspaces.observe_external(
                        session.authorization,
                        &mut Default::default(),
                        session.quit_pending,
                    )?;
                }
                session.capture(&mut poll.cache.capture)
            })
            .await?
            .map_err(apply::capture_error)?
    };
    let previous_cache = poll.cache.log.take();
    let seed = previous_cache.and_then(|cache| cache.take(&owner));
    let (member, key) = load_exchange_member(&records, vault, data, target, seed)
        .await
        .map_err(member_access_error)?;
    let pin = member.pin;
    let log = &member.log;
    let context = log
        .manifest_head()
        .ok_or(ExchangeError::RemoteHeadMissing)?;
    let head = log.head().ok_or(ExchangeError::RemoteHeadMissing)?;
    let remote = ExactHead::new(pin.epoch.get(), head);
    // A verified successor is pending even if the manifest or pack transfer fails.
    let remote_pending = state.integrated.is_some_and(|base| base.head != remote);
    if remote_pending {
        (poll.pending_work)();
    }
    let local = fingerprint::capture(&capture.snapshot);
    let exact = Integrated {
        head: remote,
        domains: local,
    };
    let finish = async |cache: &mut Caches, member: PinnedMemberLog, saved: cursor::Cursor| {
        // Acknowledging an incoming history can leave a local branch to publish.
        if saved.integrated != Some(exact) {
            return Ok(Exchange::Integrated);
        }
        if PinStore::open(data, pin.scope)?.load()? != pin || cursor.load()? != saved {
            return Err(ExchangeError::Recovery(RecoveryError::PinMismatch));
        }
        if !check() {
            return Err(ExchangeError::Closed);
        }
        let owner = verified::Owner {
            cursor: saved.clone(),
            ..owner
        };
        if saved.is_settled() {
            cache.idle = Some(Idle {
                owner: owner.clone(),
                pin,
                session: records.selected_binding().await?,
            });
        }
        cache.log = verified::Cache::retain(owner, member);
        Ok(Exchange::Unchanged)
    };
    if state.is_settled() && state.integrated == Some(exact) {
        return finish(poll.cache, member, state).await;
    }
    poll.cache.observed = Some(Idle {
        owner: owner.clone(),
        pin,
        session: records.selected_binding().await?,
    });
    let bytes = read_manifest_unit(&records, log)
        .await
        .map_err(download_error)?;
    let inventory = open_inventory(&context, &key.content_key, &bytes, MAX_STAGED_BYTES)
        .map_err(ExchangeError::Download)?;
    let (incoming, git) = if let Some(known) = state.integrated.filter(|i| {
        i.head == remote && i.domains == local && !state.can_publish_resolution(*i, local)
    }) {
        (known, None)
    } else {
        let stage = workspace::stage(
            &records,
            data,
            log,
            pin,
            &inventory,
            poll.cache.workspace.take(),
            &capture.snapshot.records.conversations,
        )
        .await?;
        (stage.git.integrated(remote), Some(stage))
    };
    let source = session
        .authorization
        .sync_capture_root()
        .map_err(apply::capture_error)?;
    if !check() {
        return Err(ExchangeError::Closed);
    }
    let receive_target_known =
        |target: Integrated| target == incoming || target.head.precedes(incoming.head, log);
    let mut received_chat = false;
    if let Some(intent) = state.resolution
        && let Some(digest) = intent.chat_receipt
        && !intent.received_postimage_matches(local)
        && receive_target_known(intent.predecessor)
    {
        received_chat = capture
            .snapshot
            .records
            .conversations
            .snapshot()
            .is_some_and(|chats| chats.received_identity(&digest))
            || situate_core::ai_storage::Storage::open(
                &source,
                session.authorization.workspace_id(),
            )
            .map_err(io::Error::other)?
            .observed_chat_install(&digest)
            .map_err(io::Error::other)?;
    }
    let plan_chat = |state: &cursor::Cursor,
                     history: &situate_core::sync_git_snapshot::workspace::WorkspaceHistory,
                     base,
                     pending: Option<Integrated>| {
        let Some(chats) = capture.snapshot.records.conversations.snapshot() else {
            return Ok(None);
        };
        let partial = pending
            .map(|target| {
                let publication = log
                    .git_target_for(&target.head.revision)
                    .ok_or(ExchangeError::ApplyInterrupted)?;
                Ok::<_, ExchangeError>((publication, target.domains.conversations))
            })
            .transpose()?;
        Ok::<_, ExchangeError>(chats.plan_independent_change(
            history,
            state.previous_targets(log, |s| s.conversations == base),
            situate_core::sync_portable_conversations::ChatBatch {
                publications: log.git_targets(),
                base,
                partial,
                completed: state.completed_chats.as_deref().unwrap_or_default(),
            },
            capture.staging.path(),
            MAX_STAGED_BYTES,
        )?)
    };
    // Installing the first chat creates its directory. Deleting the last
    // chat leaves that directory in place, so an uninitialized tree rules
    // out both a previous installation and a later offline deletion.
    let uninitialized = capture
        .snapshot
        .records
        .conversations
        .snapshot()
        .is_some_and(|chats| !chats.initialized());
    if uninitialized && state.unknown_chat_progress() {
        state.completed_chats = Some(Vec::new());
    }
    // Older clients used the same intent for additions and continuations.
    // Retry only if the signed target reproduces the recorded result.
    if let Some(intent) = state.resolution
        && intent.kind == ResolutionKind::ConversationAddition
        && local.conversations == intent.before.conversations
        && !intent.received_postimage_matches(local)
        && receive_target_known(intent.predecessor)
        && let (Some(stage), Some(integrated)) = (&git, state.integrated)
        && let Some(step) = plan_chat(
            &state,
            &stage.git.history,
            state
                .receiving
                .map_or(integrated.domains, |p| p.base)
                .conversations,
            (intent.predecessor != incoming).then_some(intent.predecessor),
        )?
        && (step.updates_existing_chat() || (uninitialized && step.adds_chat()))
        && step.after == intent.after.conversations
    {
        state.resolution = None;
        cursor.save(state.clone())?;
    }
    if !received_chat
        && let Some(intent) = state.resolution
        && (state.discard_unapplied_resolution(local)
            || (receive_target_known(intent.predecessor)
                && !intent.received_postimage_matches(local)
                && state.retry_chat(intent)))
    {
        cursor.save(state.clone())?;
    }
    if !remote_pending
        && (local != incoming.domains || state.integrated.is_some_and(|base| base != incoming))
    {
        (poll.pending_work)();
    }
    let checkpoint = || apply::Checkpoint {
        cursor: &cursor,
        old: state.clone(),
        pin,
        history: None,
    };
    if let Some(mut intent) = state.resolution.filter(|intent| {
        receive_target_known(intent.predecessor)
            && (received_chat || intent.received_postimage_matches(local))
    }) {
        if intent.predecessor != incoming {
            // Confirm the installed owner without acknowledging a superseded revision.
            intent.partial_base = Some(intent.partial_base.unwrap_or(intent.predecessor.domains));
        }
        let mut receive = checkpoint();
        if intent.predecessor == incoming {
            receive.history = git.as_ref().map(|stage| &stage.git.history);
        }
        let result = apply::resume_portable(&session, binding, receive, &capture, intent)?;
        return Ok(result);
    }
    if state
        .receiving
        .is_some_and(|progress| !receive_target_known(progress.target))
        || state.resolution.is_some_and(|intent| {
            intent.kind != ResolutionKind::Files
                && !(intent.kind == ResolutionKind::PluginChoice
                    && state.can_publish_resolution(incoming, local))
        })
    {
        return Err(ExchangeError::ApplyInterrupted);
    }
    let publish_resolution = state.can_publish_resolution(incoming, local);
    if state.integrated == Some(incoming) && local == incoming.domains && !publish_resolution {
        return finish(poll.cache, member, state).await;
    }

    let stage = git.ok_or(ExchangeError::ApplyInterrupted)?;
    if state.integrated != Some(incoming) && !publish_resolution {
        let (header, identity) = situate_core::sync_portable_inventory::decode_header(
            &stage.git.records.header,
            recipient_app,
        )
        .map_err(ExchangeError::incoming)?;
        if identity != binding.workspace_identity() {
            return Err(ExchangeError::WorkspaceMismatch);
        }
        let same_history = local.files == incoming.domains.files;
        if local.reads != incoming.domains.reads && incoming.domains.reads.is_some() {
            let header = &stage.git.records.header;
            if let Some(plan) = situate_core::sync_portable_inventory::ReadMerge::plan(
                &capture.snapshot.records.header,
                header,
            )? {
                apply::merge_reads(&session, binding, checkpoint(), &capture, plan)?;
                poll.cache.workspace = stage.retain();
                return Ok(Exchange::ReadsIntegrated);
            }
        }
        // Receipts are now a superset of the peer's. Never replace them with
        // the older set when merging unrelated workspace owners.
        let mut combined = incoming.domains;
        combined.reads = local.reads;
        if local == combined
            && state.is_settled()
            && let Some(base) = state.integrated
            && base.domains.reads != incoming.domains.reads
            && base.head.precedes(incoming.head, log)
        {
            let saved = apply::integrate(
                &session,
                binding,
                apply::Checkpoint {
                    history: Some(&stage.git.history),
                    ..checkpoint()
                },
                incoming,
                &capture,
                None,
            )?;
            poll.cache.workspace = stage.retain();
            return finish(poll.cache, member, saved).await;
        }
        if state.is_settled()
            && let Some(base) = state.integrated
            && (situate_core::sync_reconciliation::OwnerStates {
                reads: local.reads,
                ..base.domains
            }) == local
            && base.head.precedes(incoming.head, log)
            && local.conversations != incoming.domains.conversations
            && (situate_core::sync_reconciliation::OwnerStates {
                conversations: local.conversations,
                ..combined
            }) == local
            && let Some(chats) = capture.snapshot.records.conversations.snapshot()
            && let Some(plan) = chats.plan_change(
                &stage.git.history,
                incoming.domains.conversations,
                capture.staging.path(),
                MAX_STAGED_BYTES,
            )?
        {
            let mut intent = receive_steps(base.domains, local, incoming, combined)
                .next()
                .expect("only the conversation owner changed");
            intent.chat_receipt = plan.receipt()?;
            apply::install_portable(
                &session,
                binding,
                apply::Checkpoint {
                    history: Some(&stage.git.history),
                    ..checkpoint()
                },
                &capture,
                intent,
                |root, id| {
                    let storage = situate_core::ai_storage::Storage::open(root, id)
                        .map_err(io::Error::other)?;
                    plan.install(&storage, session.authorization.chat_trees())
                },
            )?;
            poll.cache.workspace = stage.retain();
            return Ok(Exchange::ConversationIntegrated);
        }
        if !same_history
            && state.is_settled()
            && let Some(base) = state.integrated
            && base.domains == local
            && base.head.precedes(incoming.head, log)
            && (situate_core::sync_reconciliation::OwnerStates {
                files: local.files,
                ..incoming.domains
            }) == local
        {
            if situate_core::sync_portable_inventory::validate_header_identity(
                &capture.snapshot.records.header,
                recipient_app,
            )? != binding.workspace_identity()
            {
                return Err(ExchangeError::WorkspaceMismatch);
            }
            match prepare_workspace_fast_forward(&capture.snapshot.git, &stage.git.history) {
                Ok(plan) => {
                    let intent = receive_steps(base.domains, local, incoming, incoming.domains)
                        .next()
                        .expect("only the file owner changed");
                    apply::install_fast_forward(
                        &session,
                        binding,
                        apply::Checkpoint {
                            history: Some(&stage.git.history),
                            ..checkpoint()
                        },
                        &capture,
                        intent,
                        plan,
                    )?;
                    poll.cache.workspace = stage.retain();
                    return Ok(Exchange::Integrated);
                }
                Err(ApplyError::Unsupported | ApplyError::Stale) => {}
                Err(error) => return Err(apply::apply_error(error)),
            }
        }
        let non_files = situate_core::sync_reconciliation::OwnerStates {
            files: local.files,
            ..combined
        };
        let same_non_file_state = non_files == local;
        let can_merge_files = !same_history
            && (same_non_file_state
                || state.integrated.is_some_and(|integrated| {
                    let base = state
                        .receiving
                        .map_or(integrated.domains, |progress| progress.base);
                    integrated.head.same_epoch(incoming.head)
                        && base.reconcile(local, non_files) == Some(local)
                }));
        let incoming_workspace = stage;
        if !check() {
            return Err(ExchangeError::Closed);
        }
        let checkpoint = || apply::Checkpoint {
            history: Some(&incoming_workspace.git.history),
            ..checkpoint()
        };
        if let Some(base) = state.integrated
            && state.resolution.is_none()
            && base.head.same_epoch(incoming.head)
        {
            let base = state
                .receiving
                .map_or(base.domains, |progress| progress.base);
            let conversations = &capture.snapshot.records.conversations;
            let streams = || {
                let before = conversations.stage(capture.staging.path())?;
                let remote = incoming_workspace
                    .git
                    .stage_conversations(incoming_workspace.path())
                    .map_err(ExchangeError::Reconstruction)?;
                let left = before.checked_stream_digest(local.conversations, MAX_STAGED_BYTES)?;
                let right = remote
                    .checked_stream_digest(incoming.domains.conversations, MAX_STAGED_BYTES)?;
                Ok::<_, ExchangeError>((before, remote, left, right))
            };
            // Finish a partially installed batch against its signed publication.
            // A successor may already have removed a chat added by that batch.
            let pending = state.receiving.map(|r| r.target).filter(|target| {
                target.domains.conversations != base.conversations
                    && target.domains.conversations != incoming.domains.conversations
                    && (local.conversations != base.conversations
                        || state.unknown_chat_progress()
                        || state
                            .completed_chats
                            .as_ref()
                            .is_some_and(|bits| !bits.is_empty()))
                    && local.conversations != incoming.domains.conversations
            });
            let chat_target = pending.unwrap_or(incoming);
            // Equal endpoint digests can hide a copy published and deleted
            // while this device held its own copy offline.
            if local.conversations != incoming.domains.conversations {
                let mut step = plan_chat(
                    &state,
                    &incoming_workspace.git.history,
                    base.conversations,
                    pending,
                )?;
                if state.unknown_chat_progress() && step.as_ref().is_none_or(|s| s.adds_chat()) {
                    return Err(ExchangeError::ApplyInterrupted);
                }
                if step.is_none() && pending.is_some() {
                    return Err(ExchangeError::ApplyInterrupted);
                }
                if step.is_none()
                    && chat_target.domains.conversations != base.conversations
                    && local.conversations != base.conversations
                {
                    let (before, remote, left, right) = streams()?;
                    if let Some(fork) = remote.plan_fork(before, left, right, MAX_STAGED_BYTES)? {
                        step = Some(
                            situate_core::sync_portable_conversations::ChatStep::from_fork(
                                fork, true,
                            )?,
                        );
                    }
                }
                if let Some(change) = step {
                    if let Some(chats) = conversations.snapshot()
                        && let Some(chat) = change.retained_on_deletion(chats)?
                    {
                        // Only an unchanged, durable draft belongs to this capture.
                        match chat.checkpoint_draft().await {
                            Ok(false) => {}
                            Ok(true) => return Ok(Exchange::PendingMutation),
                            Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
                                return Ok(Exchange::PendingMutation);
                            }
                            Err(error) => return Err(error.into()),
                        }
                    }
                    let mut progress = base;
                    if change.complete {
                        progress.conversations = chat_target.domains.conversations;
                    }
                    let after = situate_core::sync_reconciliation::OwnerStates {
                        conversations: change.after,
                        ..local
                    };
                    // A copy may need signed ancestry even when it is the only
                    // addition. Finish that exact receive like a fast-forward.
                    let exact = state.is_settled()
                        && change.complete
                        && local.conversations == base.conversations
                        && after == combined
                        && base.reconcile(local, combined) == Some(after);
                    let resolution = LocalResolution {
                        predecessor: chat_target,
                        before: local,
                        after,
                        kind: ResolutionKind::conversation(change.copy_details().map(|(id, _)| id)),
                        partial_base: (!exact).then_some(progress),
                        received_chat: change.received_chat,
                        chat_receipt: change.receipt()?,
                    };
                    let result = change.copy_details().map_or(
                        Exchange::ConversationIntegrated,
                        |(id, title)| Exchange::ConversationForked {
                            id: id.to_owned(),
                            title: title.to_owned(),
                        },
                    );
                    apply::install_portable(
                        &session,
                        binding,
                        checkpoint(),
                        &capture,
                        resolution,
                        |root, id| {
                            let storage = situate_core::ai_storage::Storage::open(root, id)
                                .map_err(io::Error::other)?;
                            change.install(&storage, session.authorization.chat_trees())
                        },
                    )?;
                    if exact {
                        poll.cache.workspace = incoming_workspace.retain();
                    }
                    return Ok(result);
                }
            }
            if base.reconcile(local, combined) == Some(local) {
                let mut receive = checkpoint();
                if !same_history {
                    receive.history = None;
                }
                let saved = apply::integrate(&session, binding, receive, incoming, &capture, None)?;
                return finish(poll.cache, member, saved).await;
            }
            for intent in receive_steps(base, local, incoming, combined) {
                let result = match intent.kind {
                    ResolutionKind::ConversationStep => {
                        let (before, remote, left, right) = streams()?;
                        let Some(plan) =
                            remote.plan_live_change(&before, left, right, MAX_STAGED_BYTES)?
                        else {
                            continue;
                        };
                        let mut intent = intent;
                        intent.chat_receipt = Some(plan.receipt()?);
                        apply::install_portable(
                            &session,
                            binding,
                            checkpoint(),
                            &capture,
                            intent,
                            |root, id| {
                                let storage = situate_core::ai_storage::Storage::open(root, id)
                                    .map_err(io::Error::other)?;
                                plan.install(&storage)
                            },
                        )?;
                        Exchange::ConversationIntegrated
                    }
                    ResolutionKind::Settings => {
                        let Some(plan) = header.plan_settings(&capture.snapshot.records.header)?
                        else {
                            continue;
                        };
                        let intent = settings_step(intent, plan.postimage());
                        apply::install_portable(
                            &session,
                            binding,
                            checkpoint(),
                            &capture,
                            intent,
                            |root, _| plan.install(root),
                        )?;
                        Exchange::SettingsIntegrated
                    }
                    ResolutionKind::PluginAddition => {
                        let Some(plan) = incoming_workspace
                            .git
                            .history
                            .plan_plugin_step(
                                &source,
                                &capture.snapshot.records.plugins,
                                &incoming_workspace.git.records.plugins,
                                state.previous_targets(log, |s| s.plugins == base.plugins),
                                base.plugins,
                                incoming_workspace.path(),
                            )
                            .map_err(ExchangeError::incoming)?
                        else {
                            continue;
                        };
                        let id = plan.change.id().to_owned();
                        let mut copies = Vec::new();
                        if let Some(name) = plan.change.copy_name() {
                            copies.push(PreservedChange::Plugin {
                                name,
                                copy: id.clone(),
                            });
                        }
                        for (copy, name) in plan.change.copied_drafts() {
                            copies.push(PreservedChange::PluginDraft {
                                copy,
                                name,
                                plugin: id.clone(),
                            });
                        }
                        let intent = super::receive::plugin_step(intent, base, &plan);
                        apply::install_portable(
                            &session,
                            binding,
                            checkpoint(),
                            &capture,
                            intent,
                            |root, _| plan.change.install(root),
                        )?;
                        if copies.is_empty() {
                            Exchange::PluginIntegrated { id }
                        } else {
                            Exchange::PluginCopied { id, copies }
                        }
                    }
                    ResolutionKind::DraftRecovery => {
                        let drafts = situate_core::content::portable_drafts::stage_recovery(
                            &incoming_workspace.git.records.file_drafts,
                            incoming_workspace.path(),
                        )
                        .map_err(ExchangeError::incoming)?;
                        let Some(plan) = drafts
                            .plan_change(&capture.snapshot.records.file_drafts)
                            .map_err(ApplyError::from)
                            .map_err(apply::apply_error)?
                        else {
                            continue;
                        };
                        apply::install_portable(
                            &session,
                            binding,
                            checkpoint(),
                            &capture,
                            intent,
                            |root, _| plan.install(root).map_err(io::Error::other),
                        )?;
                        Exchange::Integrated
                    }
                    ResolutionKind::FileFastForward => {
                        let plan = match prepare_fast_forward(
                            &capture.snapshot.git,
                            incoming_workspace.git.history.files(),
                        ) {
                            Ok(plan) => plan,
                            Err(ApplyError::Unsupported | ApplyError::Stale) => continue,
                            Err(error) => return Err(apply::apply_error(error)),
                        };
                        apply::install_fast_forward(
                            &session,
                            binding,
                            checkpoint(),
                            &capture,
                            intent,
                            plan,
                        )?;
                        Exchange::Integrated
                    }
                    ResolutionKind::Files
                    | ResolutionKind::PluginChoice
                    | ResolutionKind::ConversationAddition
                    | ResolutionKind::ConversationFork(_) => unreachable!(),
                };
                return Ok(result);
            }
        }
        if same_non_file_state {
            if same_history {
                let saved =
                    apply::integrate(&session, binding, checkpoint(), incoming, &capture, None)?;
                return finish(poll.cache, member, saved).await;
            }
            if state.integrated.is_some_and(|base| base.domains == local) {
                match prepare_fast_forward(
                    &capture.snapshot.git,
                    incoming_workspace.git.history.files(),
                ) {
                    Ok(plan) => {
                        apply::integrate(
                            &session,
                            binding,
                            checkpoint(),
                            incoming,
                            &capture,
                            Some(plan),
                        )?;
                        return Ok(Exchange::Integrated);
                    }
                    Err(ApplyError::Unsupported | ApplyError::Stale) => (),
                    Err(error) => return Err(apply::apply_error(error)),
                }
            }
            match prepare_resolved_addition(
                &capture.snapshot.git,
                incoming_workspace.git.history.files(),
            ) {
                Ok((plan, proof)) => {
                    let files = preserved_files(plan.saved_edits(), proof);
                    apply::integrate(
                        &session,
                        binding,
                        checkpoint(),
                        incoming,
                        &capture,
                        Some(plan),
                    )?;
                    return Ok(Exchange::Resolved(files));
                }
                Err(ApplyError::Unsupported | ApplyError::Stale) => (),
                Err(error) => return Err(apply::apply_error(error)),
            }
        }
        let inputs = records
            .prepare_selected(move || {
                let local_history = capture
                    .snapshot
                    .git
                    .stage_for_review()
                    .map_err(PrepareError::Content)?;
                Ok::<_, PrepareError>(Box::new(Reconciliation {
                    base: state.integrated,
                    incoming_head: incoming,
                    incoming: incoming_workspace,
                    local_domains: local,
                    local_history,
                    local_capture: capture,
                }))
            })
            .await?
            .map_err(apply::capture_error)?;
        if !check() {
            return Err(ExchangeError::Closed);
        }
        if can_merge_files && state.integrated.is_some() && state.resolution.is_none() {
            let label =
                situate_core::messages::text(header.language()?, "native.content.conflictCopyName");
            let capture = &inputs.local_capture.snapshot;
            let resolved = records
                .prepare_unlocked(|| {
                    prepare_workspace_merge(
                        &capture.git,
                        &inputs.local_history,
                        inputs.incoming.git.history.files(),
                        &label,
                        inputs.local_capture.staging.path(),
                    )
                })
                .await?;
            match resolved {
                Ok((plan, proof)) => {
                    let resolution = LocalResolution {
                        predecessor: incoming,
                        before: local,
                        after: fingerprint::with_roots(capture, plan.roots()),
                        kind: ResolutionKind::Files,
                        partial_base: None,
                        received_chat: None,
                        chat_receipt: None,
                    };
                    let checkpoint = apply::Checkpoint {
                        cursor: &cursor,
                        old: state,
                        pin,
                        history: None,
                    };
                    let files = preserved_files(plan.saved_edits(), &proof);
                    apply::resolve_locally(
                        &session,
                        binding,
                        checkpoint,
                        &inputs.local_capture,
                        plan,
                        resolution,
                    )?;
                    // Publication must recheck the same signed predecessor.
                    // Keep its verified packs instead of fetching the entire
                    // workspace again immediately after applying a merge.
                    poll.cache.workspace = inputs.incoming.retain();
                    return Ok(Exchange::Resolved(files));
                }
                Err(ApplyError::Unsupported | ApplyError::Stale) => {
                    return Ok(Exchange::Reconcile(inputs));
                }
                Err(error) => return Err(apply::apply_error(error)),
            }
        }
        return Ok(Exchange::Reconcile(inputs));
    }
    let signing = signing(pin)?;
    let operation = random_id()?;
    let revision = random_id()?;
    let prepared = {
        let data = data.to_owned();
        let previous = inventory.manifest().clone();
        let context = (pin.epoch, key.content_key, target.scope);
        let prepared = records
            .prepare_unlocked(|| {
                let ctx = SealContext {
                    scope: context.2,
                    epoch: context.0,
                    content_key: &context.1,
                    revision,
                    parent: Some(remote.revision),
                };
                capture.snapshot.seal_workspace(
                    ctx,
                    &data,
                    MAX_STAGED_BYTES,
                    Some((&previous, &stage.git)),
                )
            })
            .await;
        poll.cache.workspace = stage.retain();
        prepared?.map_err(ExchangeError::Capture)?
    };
    if !check() {
        return Err(ExchangeError::Closed);
    }
    let offered = Offer {
        operation,
        captured: Integrated {
            head: ExactHead::new(pin.epoch.get(), &prepared.head),
            domains: local,
        },
    };
    cursor.save(cursor::Cursor {
        offered: Some(offered),
        ..state
    })?;
    let attempt = PublicationAttempt::Begin(Box::new(NewPublication {
        operation,
        predecessor: member.log,
        prepared,
        signing: &signing,
    }));
    publish(
        &records,
        data,
        target,
        attempt,
        cursor,
        &check,
        (owner, &mut poll.cache.log),
    )
    .await
}

pub(in crate::sync_account) fn record_installed_baseline(
    admission: &situate_core::sync_portable_inventory::InstalledAdmission<'_>,
    installed: Integrated,
) -> io::Result<()> {
    admission.verify()?;
    let pin = admission.pin();
    Store::acquire_in(admission.app_data_root(), pin.scope)?.record_installed(pin, installed)
}

pub(in crate::sync_account) async fn publish_first(
    records: Records<'_>,
    data: &Path,
    target: super::creator::CreatorTarget,
    attempt: PublicationAttempt<'_>,
    check: impl Fn() -> bool,
    progress: impl Fn(u64, u64),
) -> Result<situate_sync_protocol::SignedEntry, PublicationError> {
    let scope = target.pin_scope();
    let cursor = Store::acquire(data, scope)?;
    let records = records.select_owner(target.scope, target.device).await?;
    if let PublicationAttempt::Begin(proposal) = &attempt {
        if MutationJournal::open(data, scope.binding)?
            .pending()?
            .is_some()
        {
            return Err(PublicationError::Pending);
        }
        let state = cursor.load()?;
        if state.integrated.is_some() || state.resolution.is_some() || state.receiving.is_some() {
            return Err(PublicationError::InvalidIntent);
        }
        cursor.save(cursor::Cursor {
            offered: Some(Offer {
                operation: proposal.operation,
                captured: Integrated {
                    head: ExactHead::new(
                        proposal.predecessor.record().epoch.get(),
                        &proposal.prepared.head,
                    ),
                    domains: proposal.prepared.owner_states,
                },
            }),
            ..state
        })?;
    }
    coordinate_selected(
        &records,
        data,
        scope,
        attempt,
        check,
        progress,
        move |epoch, entry| cursor.confirm(epoch.get(), entry),
    )
    .await
    .map(|(entry, _)| entry)
}

async fn publish(
    records: &Records<'_>,
    data: &Path,
    target: RecoveryTarget,
    attempt: PublicationAttempt<'_>,
    cursor: Arc<Store>,
    check: &impl Fn() -> bool,
    (mut owner, cache): (verified::Owner, &mut Option<verified::Cache>),
) -> Result<Exchange, ExchangeError> {
    let confirmation = cursor.clone();
    match coordinate_selected(
        records,
        data,
        target.pin_scope(),
        attempt,
        check,
        |_, _| {},
        move |epoch, entry| confirmation.confirm(epoch.get(), entry),
    )
    .await
    {
        Ok((_, member)) => {
            owner.cursor = cursor.load()?;
            *cache = verified::Cache::retain(owner, member);
            Ok(Exchange::Published)
        }
        Err(PublicationError::Rejected(ReservationRejection::StaleState)) => {
            Ok(Exchange::RemoteAdvanced)
        }
        Err(
            PublicationError::AdmissionClosed
            | PublicationError::Transport(RecordError::AdmissionClosed),
        ) => Err(ExchangeError::Closed),
        Err(error) => Err(ExchangeError::Publication(error)),
    }
}

fn check_owner(target: RecoveryTarget, identity: SessionIdentity) -> Result<(), ExchangeError> {
    if identity.account != target.scope.account {
        return Err(ExchangeError::AccountChanged);
    }
    if identity.device != target.device {
        return Err(ExchangeError::Records(RecordError::InvalidInput));
    }
    Ok(())
}

async fn remote_unchanged(
    records: &Records<'_>,
    target: RecoveryTarget,
    idle: &Idle,
) -> Result<bool, ExchangeError> {
    let tip = idle.pin.entry_hash;
    let request = RecoveryLogRequest::new(target.scope, Some(tip), 1, None)
        .map_err(|error| member_access_error(error.into()))?;
    let page = records
        .poll_member(idle.session, request)
        .await
        .map_err(|error| member_access_error(error.into()))?;
    Ok(page.is_some_and(|page| page.tip == tip && page.entries.is_empty()))
}

fn member_access_error(error: RecoveryError) -> ExchangeError {
    match error {
        RecoveryError::Transport(RecordError::AdmissionClosed) => ExchangeError::Closed,
        RecoveryError::Transport(
            reason @ RecordError::Rejected(
                reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::NOT_FOUND,
            ),
        ) => ExchangeError::AccessUnknown(reason),
        error => ExchangeError::Recovery(error),
    }
}

fn download_error(error: DownloadError) -> ExchangeError {
    match error {
        DownloadError::Transport(RecordError::AdmissionClosed) => ExchangeError::Closed,
        error => ExchangeError::Download(error),
    }
}

#[cfg(test)]
pub(in crate::sync_account) fn save_legacy_chat_progress(
    data: &Path,
    scope: situate_core::sync_pin::PinScope,
) {
    let store = Store::acquire(data, scope).unwrap();
    let mut cursor = store.load().unwrap();
    assert!(cursor.resolution.is_none() && cursor.receiving.is_some());
    assert!(
        cursor
            .completed_chats
            .take()
            .is_some_and(|bits| !bits.is_empty())
    );
    store.save(cursor).unwrap();
}

#[cfg(test)]
pub(in crate::sync_account) fn save_legacy_chat_intent(
    data: &Path,
    scope: situate_core::sync_pin::PinScope,
) {
    let store = Store::acquire(data, scope).unwrap();
    let mut cursor = store.load().unwrap();
    let intent = cursor.resolution.as_mut().unwrap();
    assert!(intent.chat_receipt.take().is_some());
    intent.kind = ResolutionKind::ConversationAddition;
    intent.received_chat = None;
    cursor.completed_chats = None;
    store.save(cursor).unwrap();
}

#[cfg(test)]
pub(in crate::sync_account) fn read_integrated(
    data: &Path,
    scope: situate_core::sync_pin::PinScope,
) -> io::Result<Option<Integrated>> {
    Ok(Store::acquire(data, scope)?.load()?.integrated)
}

#[cfg(test)]
pub(in crate::sync_account) fn create_fixture_binding(
    data: &Path,
    location: &situate_core::workspaces::Location,
    target: RecoveryTarget,
) -> io::Result<(uuid::Uuid, situate_core::sync_mutation_journal::MutationKey)> {
    use super::binding::{BindingStore, Source};
    use crate::sync_account::{portable::private_data_root, reservation::ReservationOwner};
    use situate_core::sync_mutation_journal::PendingMutation;
    use situate_sync_protocol::{ReservationReceipt, ReservationResponse, SessionIdentity};

    let source = Source::read(Path::new(&location.handle))?;
    let data = private_data_root(data)?;
    let store = BindingStore::new(&data, &location.id, source, target.scope.service)?;
    let owner = ReservationOwner {
        service: target.scope.service,
        identity: SessionIdentity {
            account: target.scope.account,
            device: target.device,
        },
    };
    let reservation = [0x64; 32];
    let binding = store.create(owner, reservation)?.id();
    let key = owner.key(reservation);
    let request = owner.request(reservation);
    let pending = PendingMutation::new(binding, key, request.encode())?;
    let journal = MutationJournal::open(&data, binding)?;
    journal.prepare_reservation(&pending)?;
    let receipt = ReservationResponse::Receipt(ReservationReceipt::Committed {
        copy: target.scope.copy,
    });
    journal.record_reservation_receipt(
        &pending,
        &receipt.encode(request).map_err(io::Error::other)?,
    )?;
    Ok((binding, key))
}

fn random_id() -> io::Result<Id> {
    let mut id = [0; 32];
    SystemRandom::new()
        .fill(&mut id)
        .map_err(|_| io::Error::other("Synchronization identifier unavailable"))?;
    Ok(id)
}
