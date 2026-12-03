use std::{io, path::Path, sync::Arc};

use ring::{
    rand::{SecureRandom, SystemRandom},
    signature::Ed25519KeyPair,
};
use situate_core::{
    sync_git_snapshot::stage_local_history,
    sync_mutation_journal::MutationJournal,
    sync_pack::StagedPack,
    sync_pin::{Pin, PinStore},
    workspace_identity,
};
use situate_sync_protocol::{Id, ReservationRejection};

use super::{
    binding::{BindingStore, Source},
    creator::lookup_creator_device_keys,
};
use crate::{
    sync_account::{
        client::Vault,
        download::{DownloadError, open_inventory, read_manifest_unit, stage_inventory},
        portable::{MAX_STAGED_BYTES, PACK_LIMITS, private_data_root},
        recipient_keys,
        reconstruct::{DetachedWorkspace, ReconstructionError},
        records::{RecordError, Records},
        recovery::{RecoveryError, RecoveryTarget, key_handoff::KEY_VAULT, load_verified_member},
        upload::{
            PrepareError, SealContext, WorkspaceCapture, WorkspaceRecords, capture_open_workspace,
            publication::{
                NewPublication, PublicationAttempt, PublicationError, coordinate_selected,
            },
        },
    },
    workspaces::{AuthorizationSession, Workspaces},
};

mod cursor;
mod fingerprint;
pub(crate) use cursor::{ExactHead, Integrated};
use cursor::{Offer, Store};

pub(crate) struct OpenSession<'a> {
    pub(crate) workspaces: &'a Workspaces,
    pub(crate) window: &'a str,
    pub(crate) authorization: &'a AuthorizationSession,
    pub(crate) quit_pending: &'a (dyn Fn() -> bool + Sync),
}

impl OpenSession<'_> {
    fn admits(&self) -> bool {
        self.workspaces
            .with_authorized_control(self.window, self.authorization, self.quit_pending, || {
                self.authorization.check_sync_capture_open()
            })
            .is_ok()
    }

    fn capture(&self, data: &Path) -> Result<WorkspaceCapture, PrepareError> {
        capture_open_workspace(
            self.workspaces,
            self.window,
            self.authorization,
            self.quit_pending,
            data,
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
    PendingMutation,
    RemoteAdvanced,
    Reconcile(Box<Reconciliation>),
}

/// The baseline can be absent on a device with no recorded integration. These
/// inputs do not authorize any application to the open workspace.
pub(crate) struct Reconciliation {
    pub(crate) base: Option<Integrated>,
    pub(crate) incoming_head: Integrated,
    pub(crate) incoming: DetachedWorkspace,
    pub(crate) local_domains: situate_sync_protocol::Digest,
    pub(crate) local_history: StagedPack,
    pub(crate) local_records: WorkspaceRecords,
    _local_stage: tempfile::TempDir,
}

/// Run on a blocking workspace worker that can await native Records I/O. The
/// caller selects an existing binding and its saved account; this never links a folder.
pub(crate) async fn run(
    records: Records<'_>,
    data: &Path,
    target: RecoveryTarget,
    session: OpenSession<'_>,
    recipient_app: &str,
) -> Result<Exchange, ExchangeError> {
    exchange(
        records,
        data,
        target,
        session,
        recipient_app,
        Arc::new(KEY_VAULT),
        load_signing,
    )
    .await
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

pub(in crate::sync_account) async fn exchange(
    records: Records<'_>,
    data: &Path,
    target: RecoveryTarget,
    session: OpenSession<'_>,
    recipient_app: &str,
    vault: Arc<dyn Vault>,
    signing: impl FnOnce(Pin, RecoveryTarget, bool) -> Result<Ed25519KeyPair, ExchangeError>,
) -> Result<Exchange, ExchangeError> {
    if !session.admits() {
        return Err(ExchangeError::Closed);
    }
    let (location, _) = session.authorization.file_context();
    if location.kind != "path" || !target.returning {
        return Err(ExchangeError::NotLinked);
    }
    let data = private_data_root(data)?;
    let data = data.as_path();
    let path = Path::new(&location.handle);
    let source = Source::read(path)?;
    let identity = workspace_identity::read(path).ok_or(ExchangeError::NotLinked)?;
    let store = BindingStore::new(data, &location.id, source.clone(), target.scope.service)?;
    let binding = store.load()?.ok_or(ExchangeError::NotLinked)?;
    let owner = binding.owner()?;
    if binding.id() != target.binding
        || owner.identity.account != target.scope.account
        || owner.identity.device != target.device
        || owner.service != target.scope.service
    {
        return Err(ExchangeError::NotLinked);
    }
    let creator = binding.reservation().is_ok();
    let check = || {
        Source::read(path).is_ok_and(|current| current == source)
            && store
                .load()
                .is_ok_and(|current| current.as_ref() == Some(&binding))
            && session.admits()
    };
    let scope = target.pin_scope();
    let cursor = Arc::new(Store::acquire(data, scope)?);
    let state = cursor.load()?;
    let saved = PinStore::open(data, scope)?.load()?;
    if saved.head_revision.is_none() || saved.key_ref.is_none() {
        return Err(ExchangeError::NotLinked);
    }
    let pending = MutationJournal::open(data, target.binding)?.pending()?;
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

    let (log, key, pin) = load_verified_member(&records, vault, data, target)
        .await
        .map_err(|error| match error {
            RecoveryError::Transport(RecordError::AdmissionClosed) => ExchangeError::Closed,
            error => ExchangeError::Recovery(error),
        })?;
    let context = log
        .manifest_head()
        .ok_or(ExchangeError::RemoteHeadMissing)?;
    let head = log.head().ok_or(ExchangeError::RemoteHeadMissing)?;
    let remote = ExactHead::new(pin.epoch.get(), head);
    let bytes = read_manifest_unit(&records, &log)
        .await
        .map_err(download_error)?;
    let inventory = open_inventory(&context, &key.content_key, &bytes, MAX_STAGED_BYTES)
        .map_err(ExchangeError::Download)?;
    let incoming = Integrated {
        head: remote,
        domains: fingerprint::manifest(inventory.manifest()),
    };
    let capture = session.capture(data).map_err(ExchangeError::Capture)?;
    let local = fingerprint::capture(&capture.snapshot);
    if !check() {
        return Err(ExchangeError::Closed);
    }
    if state.integrated != Some(incoming) {
        let staged = stage_inventory(&records, data, &log, pin, &inventory, MAX_STAGED_BYTES)
            .await
            .map_err(download_error)?;
        let data = data.to_owned();
        let recipient_app = recipient_app.to_owned();
        let base = state.integrated;
        let inputs = records
            .prepare_selected(move || {
                let incoming_workspace = staged
                    .reconstruct(&data, &recipient_app)
                    .map_err(ExchangeError::Reconstruction)?;
                if incoming_workspace.header.workspace_identity()? != identity {
                    return Err(ExchangeError::WorkspaceMismatch);
                }
                // A pre-existing link can acquire a baseline only when all its
                // local domains already match the fully validated remote copy.
                if base.is_none() && local == incoming.domains {
                    return Ok(None);
                }
                let pack = capture
                    .snapshot
                    .git
                    .export(PACK_LIMITS.pack_bytes)
                    .map_err(PrepareError::Content)
                    .map_err(ExchangeError::Capture)?;
                let local_history =
                    stage_local_history(pack, capture.staging.path(), PACK_LIMITS.pack_bytes)
                        .map_err(PrepareError::Content)
                        .map_err(ExchangeError::Capture)?;
                Ok(Some(Box::new(Reconciliation {
                    base,
                    incoming_head: incoming,
                    incoming: incoming_workspace,
                    local_domains: local,
                    local_history,
                    local_records: capture.snapshot.records,
                    _local_stage: capture.staging,
                })))
            })
            .await??;
        if !check() {
            return Err(ExchangeError::Closed);
        }
        if let Some(inputs) = inputs {
            return Ok(Exchange::Reconcile(inputs));
        }
        cursor.save(cursor::Cursor {
            integrated: Some(incoming),
            offered: None,
        })?;
        return Ok(Exchange::Unchanged);
    }
    if local == incoming.domains {
        return Ok(Exchange::Unchanged);
    }

    let signing = signing(pin, target, creator)?;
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
        predecessor: log,
        prepared,
        signing: &signing,
    }));
    publish(&records, data, target, attempt, cursor, &check).await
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
pub(in crate::sync_account) fn create_fixture_binding(
    data: &Path,
    location: &situate_core::workspaces::Location,
    target: RecoveryTarget,
) -> io::Result<uuid::Uuid> {
    use crate::sync_account::reservation::ReservationOwner;
    use situate_sync_protocol::SessionIdentity;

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
    Ok(store.create(owner, [0x64; 32])?.id())
}

fn random_id() -> io::Result<Id> {
    let mut id = [0; 32];
    SystemRandom::new()
        .fill(&mut id)
        .map_err(|_| io::Error::other("Synchronization identifier unavailable"))?;
    Ok(id)
}
