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

use super::{binding::OpenLinkedBinding, creator::lookup_creator_device_keys};
use crate::{
    sync_account::{
        client::Vault,
        download::{
            DownloadError, DownloadPurpose, open_inventory, read_manifest_unit, release,
            stage_inventory,
        },
        portable::MAX_STAGED_BYTES,
        recipient_keys,
        reconstruct::{DetachedWorkspace, ReconstructionError},
        records::{RecordError, Records},
        recovery::{RecoveryError, RecoveryTarget, key_handoff::KEY_VAULT, load_exchange_member},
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
pub(super) mod cursor;
mod file_history;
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
                    if location.kind != "path" {
                        return Ok(Err(io::ErrorKind::NotFound.into()));
                    }
                    Ok(OpenLinkedBinding::load(
                        data,
                        &location.id,
                        Path::new(&location.handle),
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
    /// Acknowledges exactly one capture, not edits made after that capture.
    Published,
    Integrated,
    ConversationIntegrated,
    SettingsIntegrated,
    ReadsIntegrated,
    PluginIntegrated {
        id: String,
    },
    Resolved(Vec<PreservedFiles>),
    PendingMutation,
    RemoteAdvanced,
    Reconcile(Box<Reconciliation>),
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PreservedFiles {
    primary: String,
    copy: String,
}

fn preserved_files(
    proof: &situate_core::sync_git_snapshot::ResolvedAddition,
) -> Vec<PreservedFiles> {
    proof
        .copies
        .iter()
        .map(|copy| PreservedFiles {
            primary: copy.primary_path.clone(),
            copy: copy.copy_path.clone(),
        })
        .collect()
}

/// The baseline can be absent on a device with no recorded integration. These
/// inputs do not authorize any application to the open workspace.
pub(crate) struct Reconciliation {
    pub(crate) base: Option<Integrated>,
    pub(crate) incoming_head: Integrated,
    pub(crate) incoming: DetachedWorkspace,
    pub(crate) local_domains: situate_core::sync_reconciliation::OwnerStates,
    pub(crate) local_history: StagedPack,
    pub(in crate::sync_account) local_capture: WorkspaceCapture,
    pub(in crate::sync_account) identical_owner_exports: bool,
    source_conflict: Option<situate_core::sync_portable_plugins::SourceConflict>,
}

#[derive(Default)]
struct Caches {
    events: Option<crate::sync_account::client::events::Subscription>,
    log: Option<verified::Cache>,
    files: Option<file_history::Basis>,
    workspace: Option<workspace::Basis>,
    capture: CaptureBasis,
}

struct SourceSelection {
    base: Integrated,
    local: situate_core::sync_reconciliation::OwnerStates,
    incoming: Integrated,
    selected: situate_core::plugins::sources::PackageRevision,
}

struct Poll<'a> {
    choice: Option<&'a SourceSelection>,
    cache: &'a mut Caches,
    account_locator: Id,
    remote_only: bool,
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
        load_signing,
        poll,
    ))
    .await
}

fn only_plugins_differ(
    local: situate_core::sync_reconciliation::OwnerStates,
    incoming: Integrated,
) -> bool {
    local.plugins != incoming.domains.plugins
        && situate_core::sync_reconciliation::OwnerStates {
            plugins: local.plugins,
            reads: local.reads,
            ..incoming.domains
        } == local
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

fn load_signing(
    pin: Pin,
    target: RecoveryTarget,
    creator: bool,
) -> Result<Ed25519KeyPair, ExchangeError> {
    if creator {
        Ok(lookup_creator_device_keys(&pin)
            .map_err(|_| ExchangeError::SigningKey)?
            .signing)
    } else {
        Ok(recipient_keys::RecipientKeys::load(
            &recipient_keys::VAULT,
            target.scope,
            target.device,
            false,
        )
        .map_err(|_| ExchangeError::SigningKey)?
        .signing)
    }
}

#[cfg(test)]
#[derive(Default)]
pub(in crate::sync_account) struct TestPoll {
    cache: Caches,
    choice: Option<SourceSelection>,
    pub account_locator: Id,
    pub remote_only: bool,
    pub pending: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(test)]
impl TestPoll {
    pub(in crate::sync_account) fn choose_source(
        &mut self,
        review: &Reconciliation,
        keep_local: bool,
    ) {
        let conflict = review.source_conflict.as_ref().unwrap();
        assert_eq!(conflict.changed_paths, ["SKILL.md"]);
        self.choice = Some(SourceSelection {
            base: review.base.unwrap(),
            local: review.local_domains,
            incoming: review.incoming_head,
            selected: if keep_local {
                &conflict.local
            } else {
                &conflict.incoming
            }
            .clone(),
        });
    }
}

#[cfg(test)]
pub(in crate::sync_account) async fn exchange(
    records: Records<'_>,
    data: &Path,
    service: Id,
    session: OpenSession<'_>,
    recipient_app: &str,
    vault: Arc<dyn Vault>,
    signing: impl FnOnce(Pin, RecoveryTarget, bool) -> Result<Ed25519KeyPair, ExchangeError>,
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
    signing: impl FnOnce(Pin, RecoveryTarget, bool) -> Result<Ed25519KeyPair, ExchangeError>,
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
            choice: tick.choice.as_ref(),
            cache: &mut tick.cache,
            account_locator: tick.account_locator,
            remote_only: tick.remote_only,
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
    signing: impl FnOnce(Pin, RecoveryTarget, bool) -> Result<Ed25519KeyPair, ExchangeError>,
    poll: Poll<'_>,
) -> Result<Exchange, ExchangeError> {
    let data = binding.data();
    let target = target(binding);
    let check = || recheck_binding(binding).is_ok() && session.admits();
    recheck_binding(binding)?;
    let cursor = Arc::new(Store::acquire(data, target.pin_scope())?);
    let mut state = cursor.load()?;
    let pending = MutationJournal::open(data, target.binding)?.pending()?;
    if poll.choice.is_some()
        && (pending.is_some()
            || state.receiving.is_some()
            || state.resolution.is_some()
            || state.has_unconfirmed_offer())
    {
        return Err(ExchangeError::Apply(ApplyError::Stale));
    }
    if pending.is_some() {
        (poll.pending_work)();
    }
    if pending
        .as_ref()
        .is_some_and(|mutation| mutation.key().action != 4)
    {
        return Ok(Exchange::PendingMutation);
    }
    let (records, identity) = records
        .with_dispatch_check(&check)?
        .select_session(target.scope.service)
        .await?;
    check_owner(target, identity)?;
    let owner = verified::Owner {
        binding: target.pin_scope(),
        authorization: session.authorization.identity(),
        account_locator: poll.account_locator,
        cursor: state,
    };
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

    if poll.remote_only && remote_unchanged(&records, data, target, state).await? {
        if !check() {
            return Err(ExchangeError::Closed);
        }
        return Ok(Exchange::RemoteCurrent);
    }
    if !check() {
        return Err(ExchangeError::Closed);
    }
    poll.cache.capture.git_chats = state.git_chats;
    poll.cache.capture.recorded = !poll.manual;
    let capture = records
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
        .map_err(apply::capture_error)?;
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
    let bytes = read_manifest_unit(&records, log)
        .await
        .map_err(download_error)?;
    let inventory = open_inventory(&context, &key.content_key, &bytes, MAX_STAGED_BYTES)
        .map_err(ExchangeError::Download)?;
    let local = fingerprint::capture(&capture.snapshot);
    if state.git_chats && head.git_target().is_none() {
        return Err(ExchangeError::ApplyInterrupted);
    }
    let mut git = None;
    let incoming = if head.git_target().is_some() {
        if let Some(known) = state
            .integrated
            .filter(|i| i.head == remote && i.domains == local)
        {
            known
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
            let incoming = stage.git.integrated(remote);
            git = Some(stage);
            incoming
        }
    } else {
        Integrated {
            head: remote,
            domains: fingerprint::manifest(inventory.manifest())?,
        }
    };
    let source = session
        .authorization
        .sync_capture_root()
        .map_err(apply::capture_error)?;
    if !check() {
        return Err(ExchangeError::Closed);
    }
    // Capture rejects a partially applied workspace before this exact preimage check.
    if state.discard_unapplied_resolution(local) {
        cursor.save(state)?;
    }
    if !remote_pending
        && (local != incoming.domains || state.integrated.is_some_and(|base| base != incoming))
    {
        (poll.pending_work)();
    }
    let checkpoint = || apply::Checkpoint {
        cursor: &cursor,
        old: state,
        pin,
        history: None,
    };
    if let Some(choice) = poll.choice {
        if choice.local != local
            || choice.incoming != incoming
            || state.integrated != Some(choice.base)
            || !choice.base.head.precedes(remote, log)
            || !only_plugins_differ(local, incoming)
        {
            return Err(ExchangeError::Apply(ApplyError::Stale));
        }
        let stage = git.ok_or(ExchangeError::Apply(ApplyError::Stale))?;
        let installed = apply::choose_source(
            &session,
            binding,
            checkpoint(),
            &capture,
            choice,
            &stage.git.records.plugins,
        )?;
        poll.cache.workspace = stage.retain();
        return Ok(Exchange::PluginIntegrated { id: installed });
    }
    let receive_target_known =
        |target: Integrated| target == incoming || target.head.precedes(incoming.head, log);
    if let Some(mut intent) = state.resolution.filter(|intent| {
        receive_target_known(intent.predecessor) && intent.received_postimage_matches(local)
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
    if state.integrated != Some(incoming) && !state.can_publish_resolution(incoming, local) {
        let same_history = local.files == incoming.domains.files;
        if local.reads != incoming.domains.reads
            && incoming.domains.reads.is_some()
            && let Some(stage) = &git
        {
            let header = &stage.git.records.header;
            if situate_core::sync_portable_inventory::validate_header_identity(
                header,
                recipient_app,
            )? != binding.workspace_identity()
            {
                return Err(ExchangeError::WorkspaceMismatch);
            }
            if let Some(plan) = situate_core::sync_portable_inventory::ReadMerge::plan(
                &capture.snapshot.records.header,
                header,
            )? {
                apply::merge_reads(&session, binding, checkpoint(), &capture, plan)?;
                poll.cache.workspace = git.and_then(workspace::Stage::retain);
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
            && let Some(stage) = &git
        {
            if situate_core::sync_portable_inventory::validate_header_identity(
                &stage.git.records.header,
                recipient_app,
            )? != binding.workspace_identity()
            {
                return Err(ExchangeError::WorkspaceMismatch);
            }
            apply::integrate(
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
            poll.cache.workspace = git.and_then(workspace::Stage::retain);
            return Ok(if local == incoming.domains {
                Exchange::Unchanged
            } else {
                Exchange::Integrated
            });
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
            && let Some(stage) = &git
            && let Some(chats) = capture.snapshot.records.conversations.snapshot()
            && let Some(plan) = chats.plan_change(
                &stage.git.history,
                incoming.domains.conversations,
                capture.staging.path(),
                MAX_STAGED_BYTES,
            )?
        {
            if situate_core::sync_portable_inventory::validate_header_identity(
                &stage.git.records.header,
                recipient_app,
            )? != binding.workspace_identity()
            {
                return Err(ExchangeError::WorkspaceMismatch);
            }
            let intent = fingerprint::receive_steps(base.domains, local, incoming, combined)
                .next()
                .expect("only the conversation owner changed");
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
            poll.cache.workspace = git.and_then(workspace::Stage::retain);
            return Ok(Exchange::ConversationIntegrated);
        }
        if !same_history
            && incoming.domains.plugins == local.plugins
            && state.receiving.is_none()
            && state.resolution.is_none()
            && !state.has_unconfirmed_offer()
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
            if let Some(stage) = &git {
                match prepare_workspace_fast_forward(&capture.snapshot.git, &stage.git.history) {
                    Ok(plan) => {
                        let intent = fingerprint::receive_steps(
                            base.domains,
                            local,
                            incoming,
                            incoming.domains,
                        )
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
                        poll.cache.workspace = git.and_then(workspace::Stage::retain);
                        return Ok(Exchange::Integrated);
                    }
                    Err(ApplyError::Unsupported | ApplyError::Stale) => {}
                    Err(error) => return Err(apply::apply_error(error)),
                }
            } else {
                let (stage, lease) = file_history::stage(
                    &records,
                    data,
                    log,
                    &inventory,
                    base.head,
                    poll.cache.files.take(),
                )
                .await?;
                match prepare_fast_forward(&capture.snapshot.git, &stage.history) {
                    Ok(plan) => {
                        let intent = fingerprint::receive_steps(
                            base.domains,
                            local,
                            incoming,
                            incoming.domains,
                        )
                        .next()
                        .expect("only the file owner changed");
                        apply::install_fast_forward(
                            &session,
                            binding,
                            checkpoint(),
                            &capture,
                            intent,
                            plan,
                        )?;
                        poll.cache.files = file_history::Basis::retain(
                            incoming.head,
                            &inventory.manifest().packs,
                            stage,
                        );
                        release(&records, Some(lease)).await;
                        return Ok(Exchange::Integrated);
                    }
                    Err(ApplyError::Unsupported | ApplyError::Stale) => {
                        release(&records, Some(lease)).await
                    }
                    Err(error) => return Err(apply::apply_error(error)),
                }
            }
        }
        let staged = if git.is_none() {
            Some(
                stage_inventory(
                    &records,
                    data,
                    log,
                    pin,
                    &inventory,
                    DownloadPurpose::Exchange,
                )
                .await
                .map_err(download_error)?,
            )
        } else {
            None
        };
        let lease = staged.as_ref().and_then(|s| s.lease);
        let completed = async |result| {
            if cursor
                .load()
                .is_ok_and(|state| state.integrated == Some(incoming))
            {
                release(&records, lease).await;
            }
            Ok(result)
        };
        let recipient_app = recipient_app.to_owned();
        let identical_owner_exports = (situate_core::sync_reconciliation::OwnerStates {
            files: local.files,
            ..combined
        }) == local;
        let (incoming_workspace, capture) = records
            .prepare_selected(move || {
                let incoming_workspace = match (git, staged) {
                    (Some(git), None) => git.detach(&recipient_app),
                    (None, Some(staged)) => staged
                        .reconstruct_for_comparison(
                            &recipient_app,
                            capture.snapshot.records.digests(),
                        )
                        .map(|pair| pair.0),
                    _ => Err(ReconstructionError::Inventory),
                }
                .map_err(ExchangeError::Reconstruction)?;
                Ok::<_, ExchangeError>((incoming_workspace, capture))
            })
            .await??;
        if incoming_workspace.header.workspace_identity()? != binding.workspace_identity() {
            return Err(ExchangeError::WorkspaceMismatch);
        }
        if !check() {
            return Err(ExchangeError::Closed);
        }
        let checkpoint = || apply::Checkpoint {
            history: incoming_workspace.history.workspace(),
            ..checkpoint()
        };
        if let Some(base) = state.integrated
            && state.resolution.is_none()
            && base.head.same_epoch(incoming.head)
        {
            let base = state
                .receiving
                .map_or(base.domains, |progress| progress.base);
            if local.conversations != incoming.domains.conversations
                && local.conversations != base.conversations
                && incoming.domains.conversations != base.conversations
            {
                let conversations = &capture.snapshot.records.conversations;
                let before = conversations.stage(capture.staging.path())?;
                let (left, right) = stream_pair(
                    &before,
                    &incoming_workspace.conversations,
                    local.conversations,
                    incoming.domains.conversations,
                    state.git_chats,
                )?;
                if let Some(fork) = incoming_workspace.conversations.plan_fork(
                    before,
                    left,
                    right,
                    MAX_STAGED_BYTES,
                )? {
                    let intent = LocalResolution {
                        predecessor: incoming,
                        before: local,
                        after: situate_core::sync_reconciliation::OwnerStates {
                            conversations: if state.git_chats {
                                fork.git_fingerprint()?
                            } else {
                                fork.digest()
                            },
                            ..local
                        },
                        kind: ResolutionKind::ConversationAddition,
                        partial_base: Some(situate_core::sync_reconciliation::OwnerStates {
                            conversations: incoming.domains.conversations,
                            ..base
                        }),
                    };
                    apply::install_portable(
                        &session,
                        binding,
                        checkpoint(),
                        &capture,
                        intent,
                        |root, id| {
                            let storage = situate_core::ai_storage::Storage::open(root, id)
                                .map_err(io::Error::other)?;
                            fork.install(&storage)
                        },
                    )?;
                    return completed(Exchange::ConversationIntegrated).await;
                }
            }
            if let Some(merged) = base.reconcile(local, combined) {
                if merged == local {
                    let mut receive = checkpoint();
                    if !same_history {
                        receive.history = None;
                    }
                    apply::integrate(&session, binding, receive, incoming, &capture, None)?;
                    // A local branch can still need publication after we have
                    // acknowledged the incoming history.
                    return completed(if local == incoming.domains {
                        Exchange::Unchanged
                    } else {
                        Exchange::Integrated
                    })
                    .await;
                }
                for intent in fingerprint::receive_steps(base, local, incoming, merged) {
                    let result = match intent.kind {
                        ResolutionKind::ConversationAddition => {
                            let conversations = &capture.snapshot.records.conversations;
                            let before = conversations.stage(capture.staging.path())?;
                            let (left, right) = stream_pair(
                                &before,
                                &incoming_workspace.conversations,
                                conversations.digest,
                                incoming.domains.conversations,
                                state.git_chats,
                            )?;
                            let Some(plan) = incoming_workspace.conversations.plan_live_change(
                                &before,
                                left,
                                right,
                                MAX_STAGED_BYTES,
                            )?
                            else {
                                continue;
                            };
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
                            let Some(plan) = incoming_workspace
                                .header
                                .plan_settings(&capture.snapshot.records.header)?
                            else {
                                continue;
                            };
                            let intent = fingerprint::settings_step(intent, plan.postimage());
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
                                .plugins
                                .plan_portable_change(&source, &capture.snapshot.records.plugins)?
                            else {
                                continue;
                            };
                            let id = plan.id().to_owned();
                            apply::install_portable(
                                &session,
                                binding,
                                checkpoint(),
                                &capture,
                                intent,
                                |root, _| plan.install(root),
                            )?;
                            Exchange::PluginIntegrated { id }
                        }
                        ResolutionKind::DraftRecovery => {
                            let Some(plan) = incoming_workspace
                                .drafts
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
                                &incoming_workspace.history,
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
                        ResolutionKind::Files | ResolutionKind::PluginChoice => unreachable!(),
                    };
                    return completed(result).await;
                }
            }
        }
        if identical_owner_exports && state.receiving.is_none() {
            if same_history {
                apply::integrate(&session, binding, checkpoint(), incoming, &capture, None)?;
                return completed(if local == incoming.domains {
                    Exchange::Unchanged
                } else {
                    Exchange::Integrated
                })
                .await;
            }
            if state.integrated.is_some_and(|base| base.domains == local) {
                match prepare_fast_forward(&capture.snapshot.git, &incoming_workspace.history) {
                    Ok(plan) => {
                        apply::integrate(
                            &session,
                            binding,
                            checkpoint(),
                            incoming,
                            &capture,
                            Some(plan),
                        )?;
                        return completed(Exchange::Integrated).await;
                    }
                    Err(ApplyError::Unsupported | ApplyError::Stale) => (),
                    Err(error) => return Err(apply::apply_error(error)),
                }
            }
            match prepare_resolved_addition(&capture.snapshot.git, &incoming_workspace.history) {
                Ok((plan, proof)) => {
                    let files = preserved_files(proof);
                    apply::integrate(
                        &session,
                        binding,
                        checkpoint(),
                        incoming,
                        &capture,
                        Some(plan),
                    )?;
                    return completed(Exchange::Resolved(files)).await;
                }
                Err(ApplyError::Unsupported | ApplyError::Stale) => (),
                Err(error) => return Err(apply::apply_error(error)),
            }
        }
        let offer_source = head.git_target().is_some()
            && state.receiving.is_none()
            && state.resolution.is_none()
            && !state.has_unconfirmed_offer()
            && state
                .integrated
                .is_some_and(|base| base.head.precedes(remote, log))
            && only_plugins_differ(local, incoming);
        let inputs = records
            .prepare_selected(move || {
                let source_conflict = if offer_source {
                    incoming_workspace
                        .plugins
                        .source_conflict(&source, &capture.snapshot.records.plugins)
                        .map_err(PrepareError::Storage)?
                } else {
                    None
                };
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
                    identical_owner_exports,
                    source_conflict,
                }))
            })
            .await?
            .map_err(apply::capture_error)?;
        if !check() {
            return Err(ExchangeError::Closed);
        }
        if identical_owner_exports
            && state.receiving.is_none()
            && state.integrated.is_some()
            && state.resolution.is_none()
        {
            let label = situate_core::messages::text(
                inputs.incoming.header.language()?,
                "native.content.conflictCopyName",
            );
            let capture = &inputs.local_capture.snapshot;
            let resolved = records
                .prepare_unlocked(|| {
                    prepare_workspace_merge(
                        &capture.git,
                        &inputs.local_history,
                        &inputs.incoming.history,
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
                    };
                    let checkpoint = apply::Checkpoint {
                        cursor: &cursor,
                        old: state,
                        pin,
                        history: None,
                    };
                    let files = preserved_files(&proof);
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
                    poll.cache.workspace = workspace::Stage::retain_comparison(
                        inputs.incoming,
                        pin,
                        remote,
                        &inventory.manifest().packs,
                    );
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
    if local == incoming.domains && !state.can_publish_resolution(incoming, local) {
        if head.git_target().is_some()
            && !state.git_chats
            && let Some(chats) = capture.snapshot.records.conversations.snapshot()
            && state.upgrade_chats(incoming, chats.git_fingerprint()?)
        {
            cursor.save(state)?;
        }
        if let Some(stage) = git {
            poll.cache.workspace = stage.retain();
        }
        if let Some(cache) = verified::Cache::retain(
            verified::Owner {
                cursor: state,
                ..owner
            },
            member,
        ) {
            if PinStore::open(data, pin.scope)?.load()? != pin || cursor.load()? != state {
                return Err(ExchangeError::Recovery(RecoveryError::PinMismatch));
            }
            if !check() {
                return Err(ExchangeError::Closed);
            }
            poll.cache.log = Some(cache);
        }
        return Ok(Exchange::Unchanged);
    }

    let signing = signing(pin, target, binding.is_creator())?;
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
                match &git {
                    Some(stage) => capture.seal_workspace(
                        ctx,
                        &data,
                        MAX_STAGED_BYTES,
                        Some((&previous, &stage.git)),
                    ),
                    None => capture.seal_after(ctx, &data, &previous),
                }
            })
            .await;
        poll.cache.workspace = git.and_then(workspace::Stage::retain);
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

// Divergence and mixed-owner reconciliation use the stream-based planners.
// Bind both complete stages to the reviewed Git images before converting.
fn stream_pair(
    local: &situate_core::sync_portable_conversations::StagedConversations,
    incoming: &situate_core::sync_portable_conversations::StagedConversations,
    before: [u8; 32],
    after: [u8; 32],
    git_chats: bool,
) -> io::Result<([u8; 32], [u8; 32])> {
    if !git_chats {
        return Ok((before, after));
    }
    Ok((
        local.checked_stream_digest(before, MAX_STAGED_BYTES)?,
        incoming.checked_stream_digest(after, MAX_STAGED_BYTES)?,
    ))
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
    data: &Path,
    target: RecoveryTarget,
    cursor: cursor::Cursor,
) -> Result<bool, ExchangeError> {
    let Some(integrated) = cursor.integrated else {
        return Ok(false);
    };
    if !cursor.is_settled() {
        return Ok(false);
    }
    let pins = PinStore::open(data, target.pin_scope())?;
    let saved = pins.load()?;
    if !integrated.head.matches_pin(saved) || saved.key_ref.is_none() {
        return Ok(false);
    }
    // This probe cannot advance a pin or confirm local work. New or inconsistent
    // log evidence goes through normal signed replay and exact comparison.
    let request = RecoveryLogRequest::new(target.scope, Some(saved.entry_hash), 1, None)
        .map_err(|error| member_access_error(error.into()))?;
    let page = records
        .read_recovery_log(request, None)
        .await
        .map_err(|error| member_access_error(error.into()))?;
    Ok(page.tip == saved.entry_hash && page.entries.is_empty() && pins.load()? == saved)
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
