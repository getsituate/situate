use std::{io, path::Path, sync::Arc};

use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::Ed25519KeyPair,
};
use situate_core::{
    content::sync_apply::{
        ApplyError, prepare_fast_forward, prepare_resolved_addition, stage_file_resolution,
    },
    sync_git_snapshot::stage_local_history,
    sync_mutation_journal::MutationJournal,
    sync_pack::StagedPack,
    sync_pin::{Pin, PinStore},
};
use situate_sync_protocol::{Id, ReservationRejection};

use super::{binding::OpenLinkedBinding, creator::lookup_creator_device_keys};
use crate::{
    sync_account::{
        client::Vault,
        download::{DownloadError, open_inventory, read_manifest_unit, stage_inventory},
        portable::{MAX_STAGED_BYTES, PACK_LIMITS},
        recipient_keys,
        reconstruct::{DetachedWorkspace, ReconstructionError},
        records::{RecordError, Records},
        recovery::{RecoveryError, RecoveryTarget, key_handoff::KEY_VAULT, load_exchange_member},
        upload::{
            PrepareError, SealContext, WorkspaceCapture, capture_open_workspace,
            publication::{
                NewPublication, PublicationAttempt, PublicationError, coordinate_selected,
            },
        },
    },
    workspaces::{AuthorizationSession, Workspaces},
};

mod apply;
mod cursor;
pub(in crate::sync_account) mod fingerprint;
pub(crate) mod runtime;
mod verified;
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

    fn capture(&self) -> Result<WorkspaceCapture, PrepareError> {
        // The selected history may be materialized for comparison outside the checkout.
        capture_open_workspace(
            self.workspaces,
            self.window,
            self.authorization,
            self.quit_pending,
            &std::env::temp_dir(),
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
    /// Acknowledges exactly one capture, not edits made after that capture.
    Published,
    Integrated,
    ConversationIntegrated,
    SettingsIntegrated,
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
}

struct Poll<'a> {
    cache: &'a mut Option<verified::Cache>,
    account_locator: Id,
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
    exchange_bound(
        records,
        binding,
        session,
        recipient_app,
        Arc::new(KEY_VAULT),
        load_signing,
        poll,
    )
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
    cache: Option<verified::Cache>,
    pub account_locator: Id,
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
    exchange_bound(
        records,
        &binding,
        session,
        recipient_app,
        vault,
        signing,
        Poll {
            cache: &mut tick.cache,
            account_locator: tick.account_locator,
            pending_work: &|| {},
        },
    )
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
    let previous_cache = poll.cache.take();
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
    let records = records
        .with_dispatch_check(&check)?
        .select_owner(target.scope, target.device)
        .await?;
    if pending.is_some() {
        return publish(
            &records,
            data,
            target,
            PublicationAttempt::Retry,
            cursor,
            &check,
        )
        .await;
    }

    let owner = verified::Owner {
        binding: target.pin_scope(),
        authorization: session.authorization.identity(),
        account_locator: poll.account_locator,
        cursor: state,
    };
    let seed = previous_cache.and_then(|cache| cache.take(&owner));
    let (member, key) = load_exchange_member(&records, vault, data, target, seed)
        .await
        .map_err(|error| match error {
            RecoveryError::Transport(RecordError::AdmissionClosed) => ExchangeError::Closed,
            error => ExchangeError::Recovery(error),
        })?;
    let pin = member.pin;
    let log = &member.log;
    let context = log
        .manifest_head()
        .ok_or(ExchangeError::RemoteHeadMissing)?;
    let head = log.head().ok_or(ExchangeError::RemoteHeadMissing)?;
    let remote = ExactHead::new(pin.epoch.get(), head);
    let bytes = read_manifest_unit(&records, log)
        .await
        .map_err(download_error)?;
    let inventory = open_inventory(&context, &key.content_key, &bytes, MAX_STAGED_BYTES)
        .map_err(ExchangeError::Download)?;
    let incoming = Integrated {
        head: remote,
        domains: fingerprint::manifest(inventory.manifest())?,
    };
    let capture = session.capture().map_err(apply::capture_error)?;
    let local = fingerprint::capture(&capture.snapshot);
    if !check() {
        return Err(ExchangeError::Closed);
    }
    // Capture rejects a partially applied workspace before this exact preimage check.
    if state.discard_unapplied_resolution(local) {
        cursor.save(state)?;
    }
    if local != incoming.domains || state.integrated.is_some_and(|base| base != incoming) {
        (poll.pending_work)();
    }
    let checkpoint = || apply::Checkpoint {
        cursor: &cursor,
        old: state,
        pin,
    };
    let receive_target_known =
        |target: Integrated| target == incoming || target.head.precedes(incoming.head, log);
    if let Some(mut intent) = state.resolution.filter(|intent| {
        receive_target_known(intent.predecessor) && intent.received_postimage_matches(local)
    }) {
        if intent.predecessor != incoming {
            // Confirm the installed owner without acknowledging a superseded revision.
            intent.partial_base = Some(intent.partial_base.unwrap_or(intent.predecessor.domains));
        }
        return apply::resume_portable(&session, binding, checkpoint(), &capture.snapshot, intent);
    }
    if state
        .receiving
        .is_some_and(|progress| !receive_target_known(progress.target))
        || state
            .resolution
            .is_some_and(|intent| intent.kind != ResolutionKind::Files)
    {
        return Err(ExchangeError::ApplyInterrupted);
    }
    if state.integrated != Some(incoming) && !state.can_publish_resolution(incoming, local) {
        let same_history = local.files == incoming.domains.files;
        let staged = stage_inventory(&records, data, log, pin, &inventory, MAX_STAGED_BYTES)
            .await
            .map_err(download_error)?;
        let recipient_app = recipient_app.to_owned();
        let (incoming_workspace, identical_owner_exports, capture) = records
            .prepare_selected(move || {
                let (incoming_workspace, identical) = staged
                    .reconstruct_for_comparison(&recipient_app, capture.snapshot.records.digests())
                    .map_err(ExchangeError::Reconstruction)?;
                Ok::<_, ExchangeError>((incoming_workspace, identical, capture))
            })
            .await??;
        if incoming_workspace.header.workspace_identity()? != binding.workspace_identity() {
            return Err(ExchangeError::WorkspaceMismatch);
        }
        if !check() {
            return Err(ExchangeError::Closed);
        }
        if let Some(base) = state.integrated
            && state.resolution.is_none()
            && base.head.same_epoch(incoming.head)
        {
            let base = state
                .receiving
                .map_or(base.domains, |progress| progress.base);
            if let Some(merged) = base.reconcile(local, incoming.domains) {
                if merged == local {
                    apply::integrate(
                        &session,
                        binding,
                        checkpoint(),
                        incoming,
                        &capture.snapshot,
                        None,
                    )?;
                    return Ok(Exchange::Unchanged);
                }
                for intent in fingerprint::receive_steps(base, local, incoming, merged) {
                    let result = match intent.kind {
                        ResolutionKind::ConversationAddition => {
                            let conversations = &capture.snapshot.records.conversations;
                            let before = conversations.stage(capture.staging.path())?;
                            let Some(plan) = incoming_workspace.conversations.plan_live_change(
                                &before,
                                conversations.digest,
                                incoming.domains.conversations,
                                MAX_STAGED_BYTES,
                            )?
                            else {
                                continue;
                            };
                            apply::install_portable(
                                &session,
                                binding,
                                checkpoint(),
                                &capture.snapshot,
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
                                &capture.snapshot,
                                intent,
                                |root, _| plan.install(root),
                            )?;
                            Exchange::SettingsIntegrated
                        }
                        ResolutionKind::PluginAddition => {
                            let Some(plan) = incoming_workspace
                                .plugins
                                .plan_change(&capture.snapshot.records.plugins)?
                            else {
                                continue;
                            };
                            let id = plan.id().to_owned();
                            apply::install_portable(
                                &session,
                                binding,
                                checkpoint(),
                                &capture.snapshot,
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
                                &capture.snapshot,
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
                                &capture.snapshot,
                                intent,
                                plan,
                            )?;
                            Exchange::Integrated
                        }
                        ResolutionKind::Files => unreachable!(),
                    };
                    return Ok(result);
                }
            }
        }
        if identical_owner_exports && state.receiving.is_none() {
            if same_history {
                apply::integrate(
                    &session,
                    binding,
                    checkpoint(),
                    incoming,
                    &capture.snapshot,
                    None,
                )?;
                return Ok(Exchange::Unchanged);
            }
            if state.integrated.is_some_and(|base| base.domains == local) {
                match prepare_fast_forward(&capture.snapshot.git, &incoming_workspace.history) {
                    Ok(plan) => {
                        apply::integrate(
                            &session,
                            binding,
                            checkpoint(),
                            incoming,
                            &capture.snapshot,
                            Some(plan),
                        )?;
                        return Ok(Exchange::Integrated);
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
                        &capture.snapshot,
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
                let pack = capture
                    .snapshot
                    .git
                    .export(PACK_LIMITS.pack_bytes)
                    .map_err(PrepareError::Content)?;
                let local_history =
                    stage_local_history(pack, capture.staging.path(), PACK_LIMITS.pack_bytes)
                        .map_err(PrepareError::Content)?;
                Ok::<_, PrepareError>(Box::new(Reconciliation {
                    base: state.integrated,
                    incoming_head: incoming,
                    incoming: incoming_workspace,
                    local_domains: local,
                    local_history,
                    local_capture: capture,
                    identical_owner_exports,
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
            let (inputs, resolved) = records
                .prepare_selected(move || {
                    let label = situate_core::messages::text(
                        inputs.incoming.header.language()?,
                        "native.content.conflictCopyName",
                    );
                    let resolved = stage_file_resolution(
                        &inputs.local_history,
                        &inputs.incoming.history,
                        &label,
                        inputs.local_capture.staging.path(),
                    );
                    Ok::<_, io::Error>((inputs, resolved))
                })
                .await??;
            match resolved {
                Ok(resolved) => {
                    let capture = &inputs.local_capture.snapshot;
                    let plan = prepare_fast_forward(&capture.git, &resolved)
                        .map_err(apply::apply_error)?;
                    let resolution = LocalResolution {
                        predecessor: incoming,
                        before: local,
                        after: fingerprint::with_roots(capture, resolved.roots()),
                        kind: ResolutionKind::Files,
                        partial_base: None,
                    };
                    let checkpoint = apply::Checkpoint {
                        cursor: &cursor,
                        old: state,
                        pin,
                    };
                    let proof = resolved
                        .resolved_addition(resolved.roots().active)
                        .ok_or(ExchangeError::Apply(ApplyError::Stale))?;
                    let files = preserved_files(proof);
                    apply::resolve_locally(
                        &session, binding, checkpoint, capture, plan, resolution,
                    )?;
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
    if local == incoming.domains {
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
            *poll.cache = Some(cache);
        }
        return Ok(Exchange::Unchanged);
    }

    let signing = signing(pin, target, binding.is_creator())?;
    let operation = random_id()?;
    let revision = random_id()?;
    let prepared = {
        let data = data.to_owned();
        let context = (pin.epoch, key.content_key, target.scope);
        records
            .prepare_selected(move || {
                capture.seal(
                    SealContext {
                        scope: context.2,
                        epoch: context.0,
                        content_key: &context.1,
                        revision,
                        parent: Some(remote.revision),
                    },
                    &data,
                    MAX_STAGED_BYTES,
                )
            })
            .await?
            .map_err(ExchangeError::Capture)?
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
    publish(&records, data, target, attempt, cursor, &check).await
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
}

async fn publish(
    records: &Records<'_>,
    data: &Path,
    target: RecoveryTarget,
    attempt: PublicationAttempt<'_>,
    cursor: Arc<Store>,
    check: &impl Fn() -> bool,
) -> Result<Exchange, ExchangeError> {
    match coordinate_selected(
        records,
        data,
        target.pin_scope(),
        attempt,
        check,
        |_, _| {},
        move |epoch, entry| cursor.confirm(epoch.get(), entry),
    )
    .await
    {
        Ok(_) => Ok(Exchange::Published),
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
