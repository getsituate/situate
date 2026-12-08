use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ring::rand::{SecureRandom, SystemRandom};
use situate_sync_protocol::{Id, ReservationRejection};
use tauri::{Emitter, Manager};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    sync_account::{
        Service,
        portable::{MAX_STAGED_BYTES, private_data_root},
        records::RecordError,
        reservation::{ReservationAttempt, ReservationOwner, ReservationState},
        upload::{
            PrepareError, SealContext,
            publication::{NewPublication, PublicationAttempt, PublicationError},
        },
    },
    workspaces::{self, AuthorizationSession},
};

use crate::sync_account::setup_ipc::{Progress, Reply, Request, Status, Transfer};

use super::{
    ConfirmedSetup, ShownSetup,
    binding::{Binding, BindingStore, Phase, Source},
    creator::{CreatorTarget, GenesisAttempt, GenesisError, GenesisState},
};

const FAILED: &str = "syncSetup.prepareFailed";
const BUSY: &str = "syncSetup.workspaceBusy";
const CAPACITY: &str = "syncSetup.capacity";
const OTHER_ACCOUNT: &str = "syncSetup.otherAccount";

#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<String, Arc<SetupSession>>>);

#[derive(Default)]
pub(in crate::sync_account) struct SetupSession {
    pub(in crate::sync_account) stopped: CancellationToken,
    pub(in crate::sync_account) restart:
        tokio::sync::Mutex<super::exchange::restart_rebind::product::Session>,
    draft: tokio::sync::Mutex<Option<Draft>>,
    transfer: Mutex<Option<(Uuid, Transfer)>>,
}

struct Draft {
    attempt: Uuid,
    confirmation: Uuid,
    target: CreatorTarget,
    shown: ShownSetup,
}

impl Sessions {
    pub(in crate::sync_account) fn select(&self, scope: &str) -> Result<Arc<SetupSession>, String> {
        let mut sessions = self.0.lock().map_err(|_| FAILED)?;
        Ok(sessions.entry(scope.to_owned()).or_default().clone())
    }

    fn transfer(&self, scope: &str, binding: Uuid) -> Option<Transfer> {
        let session = self.0.lock().ok()?.get(scope)?.clone();
        session
            .transfer
            .lock()
            .ok()?
            .as_ref()
            .filter(|(selected, _)| *selected == binding)
            .map(|(_, transfer)| *transfer)
    }

    pub(crate) fn close(&self, scope: &str) {
        if let Ok(mut sessions) = self.0.lock()
            && let Some(session) = sessions.remove(scope)
        {
            session.stopped.cancel();
        }
    }
}

struct Workspace<R: tauri::Runtime> {
    app: tauri::AppHandle<R>,
    window: String,
    scope: String,
    session: Arc<AuthorizationSession>,
    data: PathBuf,
    source: Source,
}

impl<R: tauri::Runtime> Workspace<R> {
    fn reauthorize(&self) -> Result<(), String> {
        workspaces::authorize_sync_setup(&self.app, &self.window, &self.session)
    }

    async fn recheck_source(&self) -> Result<(), String> {
        let current = read_source(&self.app, &self.window, self.session.clone()).await?;
        if current != self.source {
            return Err(FAILED.into());
        }
        self.reauthorize()
    }

    async fn check_portable_header(&self) -> Result<(), String> {
        let app = self.app.clone();
        let window = self.window.clone();
        let session = self.session.clone();
        tauri::async_runtime::spawn_blocking(move || {
            workspaces::with_authorization_session(&app, &window, &session, |location| {
                situate_core::sync_portable_inventory::capture_header(Path::new(&location.handle))
                    .map(|_| ())
                    .map_err(|_| "syncSetup.unsupportedWorkspace".into())
            })
        })
        .await
        .map_err(|_| FAILED)?
    }
}

async fn read_source<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    window: &str,
    session: Arc<AuthorizationSession>,
) -> Result<Source, String> {
    let app = app.clone();
    let window = window.to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        workspaces::with_authorization_session(&app, &window, &session, |location| {
            Source::read(Path::new(&location.handle)).map_err(|_| FAILED.into())
        })
    })
    .await
    .map_err(|_| FAILED)?
}

pub(in crate::sync_account) async fn dispatch<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    window: &str,
    scope: &str,
    request: Request,
) -> Result<Reply, String> {
    let status = matches!(request, Request::Status);
    let service = app.state::<Service>();
    let Some(http) = service.local_http().filter(|http| http.is_https()) else {
        return if status {
            Ok(Reply::Status {
                status: None,
                transfer: None,
            })
        } else {
            Err(FAILED.into())
        };
    };
    let data = app.path().app_local_data_dir().map_err(|_| FAILED)?;
    let dir = data.clone();
    if !matches!(request, Request::Cancel { .. })
        && !local_io(move || crate::sync_pilot::preference(&dir, None)).await?
    {
        return if status {
            Ok(Reply::Status {
                status: None,
                transfer: None,
            })
        } else {
            Err(FAILED.into())
        };
    }
    let authorization = Arc::new(workspaces::authorization_session(&app, window, scope)?);
    let data = local_io(move || private_data_root(&data)).await?;
    let source = read_source(&app, window, authorization.clone()).await?;
    let store = {
        let data = data.clone();
        let scope = scope.to_owned();
        let source = source.clone();
        let namespace = http.service_namespace();
        local_io(move || BindingStore::new(&data, &scope, source, namespace)).await?
    };
    let native = Workspace {
        app: app.clone(),
        window: window.to_owned(),
        scope: scope.to_owned(),
        session: authorization,
        data,
        source,
    };
    if status {
        let data = native.data.clone();
        let (status, binding) = local_io(move || Ok(binding_status(&store, &data))).await?;
        if matches!(status, Status::Local) && native.check_portable_header().await.is_err() {
            return Ok(Reply::Status {
                status: None,
                transfer: None,
            });
        }
        native.recheck_source().await?;
        let transfer = binding.and_then(|(id, pending)| {
            app.state::<Sessions>()
                .transfer(scope, id)
                .or_else(|| pending.then(interrupted))
        });
        return Ok(Reply::Status {
            status: Some(status),
            transfer,
        });
    }
    let session = workspaces::with_authorized_control(&app, window, &native.session, || {
        app.state::<Sessions>().select(scope)
    })?;
    let result = tokio::select! {
        biased;
        _ = session.stopped.cancelled() => Err(FAILED.into()),
        outcome = change(&service, &native, store, http.service_namespace(), &session, request) => outcome,
    };
    if matches!(result, Ok(Reply::Published)) {
        super::exchange::runtime::start(&app, window, scope);
        let _ = app.emit_to(window, "workspace-sync-published", scope);
    }
    result
}

fn interrupted() -> Transfer {
    Transfer::Attention {
        progress: None,
        capacity: false,
    }
}

fn binding_status(store: &BindingStore, data: &Path) -> (Status, Option<(Uuid, bool)>) {
    match store.load() {
        Ok(None) => (Status::Local, None),
        Ok(Some(binding)) => match binding.phase(data) {
            Ok(Phase::Published) => (Status::Published, None),
            Ok(Phase::Linked) => (Status::Linked, None),
            Ok(Phase::Genesis(..) | Phase::FirstUpload(_) | Phase::ResumeUpload(_)) => {
                (Status::Pending, Some((binding.id(), true)))
            }
            Ok(Phase::ShowKey(_)) => (Status::Pending, Some((binding.id(), false))),
            _ => (Status::Pending, None),
        },
        Err(_) => (Status::Pending, None),
    }
}

pub(super) fn close_without_exchange<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    data: &Path,
    location: &situate_core::workspaces::Location,
    service: Id,
) -> io::Result<Option<Transfer>> {
    let data = private_data_root(data)?;
    let source = Source::read(Path::new(&location.handle))?;
    let store = BindingStore::new(&data, &location.id, source, service)?;
    let Some(binding) = store.load()? else {
        return Ok(None);
    };
    if !store.sync_enabled(binding.id())? {
        return Ok(None);
    }
    let pending = match binding.close_setup_phase(&data)? {
        Phase::Published | Phase::Linked => return Err(io::ErrorKind::WouldBlock.into()),
        Phase::Genesis(..) | Phase::FirstUpload(_) | Phase::ResumeUpload(_) => true,
        Phase::ShowKey(_) => false,
        Phase::Reserve | Phase::ReservationRejected(_) => return Ok(None),
    };
    Ok(app
        .try_state::<Sessions>()
        .and_then(|sessions| sessions.transfer(&location.id, binding.id()))
        .or_else(|| pending.then(interrupted)))
}

struct Reporter<'a, R: tauri::Runtime> {
    native: &'a Workspace<R>,
    session: &'a SetupSession,
    binding: Uuid,
}

impl<R: tauri::Runtime> Reporter<'_, R> {
    fn set(&self, value: Option<Transfer>) {
        if self.session.stopped.is_cancelled() {
            return;
        }
        if let Ok(mut transfer) = self.session.transfer.lock() {
            *transfer = value.map(|status| (self.binding, status));
        }
        let _ = self.native.app.emit_to(
            &self.native.window,
            "workspace-sync-transfer",
            serde_json::json!({"scope": self.native.scope, "transfer": value}),
        );
    }

    fn progress(&self, uploaded: u64, total: u64) {
        let progress = Progress { uploaded, total };
        self.set(Some(Transfer::Working {
            progress: Some(progress),
        }));
        #[cfg(feature = "native-smoke")]
        crate::native_smoke::sync::after_first_staged_unit(uploaded, total);
    }

    fn finish(&self, result: &Result<Reply, String>) {
        let attention = result.as_ref().err().map(|error| {
            let progress = match self
                .session
                .transfer
                .lock()
                .ok()
                .and_then(|state| state.as_ref().map(|(_, transfer)| *transfer))
            {
                Some(Transfer::Working { progress }) => progress,
                _ => None,
            };
            Transfer::Attention {
                progress,
                capacity: error == CAPACITY,
            }
        });
        self.set(attention);
    }
}

async fn change<R: tauri::Runtime>(
    service: &Service,
    native: &Workspace<R>,
    store: BindingStore,
    namespace: Id,
    session: &SetupSession,
    request: Request,
) -> Result<Reply, String> {
    if let Request::Cancel { attempt_id } = request {
        let mut draft = session.draft.lock().await;
        if draft
            .as_ref()
            .is_some_and(|draft| draft.attempt == attempt_id)
        {
            draft.take();
        }
        return Ok(Reply::Cancelled);
    }
    let mut slot = session.draft.try_lock().map_err(|_| BUSY)?;
    let (email, attempt) = match &request {
        Request::Prepare { email, attempt_id }
        | Request::StartUpload {
            email, attempt_id, ..
        }
        | Request::ResumeUpload { email, attempt_id } => (email, *attempt_id),
        _ => return Err(FAILED.into()),
    };
    if attempt.is_nil() || slot.as_ref().is_some_and(|draft| draft.attempt != attempt) {
        return Err(BUSY.into());
    }
    native.reauthorize()?;
    let data = &native.data;
    let identity = service
        .records(data, email)
        .map_err(|_| FAILED)?
        .identify()
        .await
        .map_err(|_| FAILED)?;
    let owner = ReservationOwner {
        service: namespace,
        identity,
    };
    native.reauthorize()?;
    let preparing = matches!(request, Request::Prepare { .. });
    let (store, existing) = local_io(move || {
        let existing = store.load()?;
        Ok((store, existing))
    })
    .await?;
    let binding = match existing {
        Some(binding) => binding,
        None if preparing => {
            native.check_portable_header().await?;
            native.recheck_source().await?;
            local_io(move || store.create(owner, random_id()?)).await?
        }
        None => return Err(FAILED.into()),
    };
    if binding.owner().map_err(|_| FAILED)?.identity != identity {
        return Err(OTHER_ACCOUNT.into());
    }
    let (binding, mut phase) = inspect(data, binding).await?;
    let binding_id = binding.id();
    if preparing && matches!(phase, Phase::Reserve) {
        native.recheck_source().await?;
        let state = service
            .reserve_copy(
                data,
                email,
                binding.id(),
                owner,
                ReservationAttempt::Start(binding.reservation().map_err(|_| FAILED)?),
            )
            .await
            .map_err(|_| FAILED)?;
        if matches!(state, ReservationState::Pending(_)) {
            native.reauthorize()?;
            let lookup = service
                .reserve_copy(data, email, binding.id(), owner, ReservationAttempt::Lookup)
                .await
                .map_err(|_| FAILED)?;
            if matches!(lookup, ReservationState::Pending(_)) {
                native.reauthorize()?;
                service
                    .reserve_copy(data, email, binding.id(), owner, ReservationAttempt::Resend)
                    .await
                    .map_err(|_| FAILED)?;
            }
        }
        phase = inspect(data, binding).await?.1;
    }
    native.reauthorize()?;
    let reporter = Reporter {
        native,
        session,
        binding: binding_id,
    };
    #[cfg(feature = "native-smoke")]
    if matches!(request, Request::StartUpload { .. }) {
        crate::native_smoke::sync::publication_trace(match &phase {
            Phase::ShowKey(_) => "sync-start-upload-phase-show-key",
            Phase::Published => "sync-start-upload-phase-published",
            _ => "sync-start-upload-phase-mismatch",
        });
    }
    let result = match (&request, phase) {
        (_, Phase::Published) => Ok(Reply::Published),
        (_, Phase::ReservationRejected(reason)) => Err(rejected(reason)),
        (Request::Prepare { .. }, Phase::ShowKey(target)) if slot.is_none() => {
            let draft = service
                .prepare_creator_setup(data, email, target, random_id().map_err(|_| FAILED)?)
                .await
                .map_err(genesis_error)?;
            native.reauthorize()?;
            let (shown, key) = draft.show();
            let confirmation = Uuid::new_v4();
            *slot = Some(Draft {
                attempt,
                confirmation,
                target,
                shown,
            });
            Ok(Reply::Key {
                key,
                confirmation_id: confirmation,
            })
        }
        (
            Request::Prepare { .. },
            Phase::Genesis(..) | Phase::FirstUpload(_) | Phase::ResumeUpload(_),
        ) => Ok(Reply::Resume),
        (
            Request::StartUpload {
                confirmation_id, ..
            },
            Phase::ShowKey(target),
        ) => {
            if !slot.as_ref().is_some_and(|draft| {
                draft.confirmation == *confirmation_id
                    && draft.target.binding == target.binding
                    && draft.target.scope == target.scope
                    && draft.target.device == target.device
            }) {
                #[cfg(feature = "native-smoke")]
                crate::native_smoke::sync::publication_trace("sync-start-upload-intent-mismatch");
                return Err(FAILED.into());
            }
            #[cfg(feature = "native-smoke")]
            crate::native_smoke::sync::publication_trace("sync-start-upload-intent-matched");
            let draft = slot.take().ok_or(FAILED)?;
            first_upload(
                service,
                native,
                email,
                target,
                GenesisIntent::Confirmed(Arc::new(draft.shown.confirm_saved())),
                &reporter,
            )
            .await
        }
        (Request::ResumeUpload { .. }, Phase::Genesis(target, operation)) => {
            first_upload(
                service,
                native,
                email,
                target,
                GenesisIntent::Resume(Some(operation)),
                &reporter,
            )
            .await
        }
        (Request::ResumeUpload { .. }, Phase::FirstUpload(target)) => {
            first_upload(
                service,
                native,
                email,
                target,
                GenesisIntent::Resume(None),
                &reporter,
            )
            .await
        }
        (Request::ResumeUpload { .. }, Phase::ResumeUpload(target)) => {
            reporter.set(Some(Transfer::Working { progress: None }));
            publish(
                service,
                native,
                email,
                target,
                PublicationAttempt::Retry,
                &reporter,
            )
            .await
        }
        _ => Err(FAILED.into()),
    };
    if matches!(
        session
            .transfer
            .lock()
            .ok()
            .and_then(|state| state.as_ref().map(|(_, transfer)| *transfer)),
        Some(Transfer::Working { .. })
    ) {
        reporter.finish(&result);
    }
    result
}

enum GenesisIntent {
    Confirmed(Arc<ConfirmedSetup>),
    Resume(Option<Id>),
}

async fn first_upload<R: tauri::Runtime>(
    service: &Service,
    native: &Workspace<R>,
    email: &str,
    target: CreatorTarget,
    intent: GenesisIntent,
    reporter: &Reporter<'_, R>,
) -> Result<Reply, String> {
    native.recheck_source().await?;
    reporter.set(Some(Transfer::Working { progress: None }));
    let (attempt, expected) = match intent {
        GenesisIntent::Confirmed(confirmed) => (GenesisAttempt::Start(confirmed), None),
        GenesisIntent::Resume(operation) => (GenesisAttempt::Lookup, operation),
    };
    #[cfg(feature = "native-smoke")]
    crate::native_smoke::sync::publication_trace("sync-genesis-started");
    let mut state = service
        .creator_genesis(&native.data, email, target, attempt)
        .await
        .map_err(first_upload_genesis_error)?;
    if let GenesisState::Pending(operation) = state {
        if expected != Some(operation) {
            #[cfg(feature = "native-smoke")]
            crate::native_smoke::sync::publication_trace("sync-genesis-unconfirmed-receipt");
            return Err(FAILED.into());
        }
        native.reauthorize()?;
        state = service
            .creator_genesis(&native.data, email, target, GenesisAttempt::Retry)
            .await
            .map_err(first_upload_genesis_error)?;
    }
    let GenesisState::Ready(creator) = state else {
        return Err(FAILED.into());
    };
    #[cfg(feature = "native-smoke")]
    if crate::native_smoke::sync::active() {
        crate::native_smoke::progress(
            &native.window,
            "sync-genesis-ready",
            serde_json::Value::Null,
        );
    }
    let revision = random_id().map_err(|_| FAILED)?;
    let app = native.app.clone();
    let window = native.window.clone();
    let session = native.session.clone();
    let data = native.data.clone();
    let (creator, prepared) = tauri::async_runtime::spawn_blocking(move || {
        let prepared = workspaces::prepare_sync_revision(
            &app,
            &window,
            &session,
            SealContext {
                scope: target.scope,
                epoch: creator.pin.epoch,
                content_key: &creator.content_key,
                revision,
                parent: None,
            },
            &data,
            MAX_STAGED_BYTES,
        )
        .map_err(|error| {
            #[cfg(feature = "native-smoke")]
            if crate::native_smoke::sync::active() {
                let details = match &error {
                    PrepareError::Storage(error) => serde_json::json!({
                        "kind": format!("{:?}", error.kind()),
                        "invalidManagedEntry": error.to_string() == "Invalid managed workspace entry",
                    }),
                    other => serde_json::json!({"kind": match other {
                        PrepareError::Capacity => "capacity",
                        PrepareError::SourceChanged => "source-changed",
                        PrepareError::Session(_) => "session",
                        PrepareError::Protocol(_) => "protocol",
                        PrepareError::Manifest(_) => "manifest",
                        PrepareError::Content(_) => "content",
                        PrepareError::Migration(_) => "migration",
                        PrepareError::EmptyPayload => "empty-payload",
                        PrepareError::Storage(_) => unreachable!(),
                    }}),
                };
                crate::native_smoke::progress(&window, "sync-capture-rejected", details);
            }
            match error {
                PrepareError::Capacity => CAPACITY,
                PrepareError::SourceChanged | PrepareError::Session(_) => BUSY,
                PrepareError::Content(_) => "syncSetup.fileHistoryUnavailable",
                PrepareError::Migration(_) => "syncSetup.workspacePreparationFailed",
                PrepareError::Storage(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::InvalidData | io::ErrorKind::Unsupported
                    ) =>
                {
                    "syncSetup.unsupportedWorkspace"
                }
                _ => FAILED,
            }
        })?;
        Ok::<_, &str>((creator, prepared))
    })
    .await
    .map_err(|_| FAILED)??;
    publish(
        service,
        native,
        email,
        target,
        PublicationAttempt::Begin(Box::new(NewPublication {
            operation: random_id().map_err(|_| FAILED)?,
            predecessor: creator.log,
            prepared,
            signing: &creator.signing,
        })),
        reporter,
    )
    .await
}

async fn publish<R: tauri::Runtime>(
    service: &Service,
    native: &Workspace<R>,
    email: &str,
    target: CreatorTarget,
    attempt: PublicationAttempt<'_>,
    reporter: &Reporter<'_, R>,
) -> Result<Reply, String> {
    native.recheck_source().await?;
    let app = native.app.clone();
    let data = native.data.clone();
    let address = email.to_owned();
    local_io(move || {
        super::exchange::runtime::remember_account(
            &app,
            &data,
            &address,
            target.scope,
            target.device,
        )
        .map_err(|_| io::Error::other("Synchronization sign-in could not be saved"))
    })
    .await?;
    native.recheck_source().await?;
    super::exchange::publish_first(
        service.records(&native.data, email).map_err(|_| FAILED)?,
        &native.data,
        target,
        attempt,
        || native.reauthorize().is_ok(),
        |uploaded, total| reporter.progress(uploaded, total),
    )
    .await
    .map_err(|error| match error {
        PublicationError::Rejected(reason) => rejected(reason),
        PublicationError::AdmissionClosed => BUSY.into(),
        PublicationError::Transport(RecordError::Rejected(status))
            if status == reqwest::StatusCode::INSUFFICIENT_STORAGE =>
        {
            CAPACITY.into()
        }
        _ => FAILED.into(),
    })?;
    native.reauthorize()?;
    Ok(Reply::Published)
}

async fn local_io<T: Send + 'static>(
    worker: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(worker)
        .await
        .map_err(|_| FAILED)?
        .map_err(|_| FAILED.into())
}

async fn inspect(data: &Path, binding: Binding) -> Result<(Binding, Phase), String> {
    let data = data.to_owned();
    local_io(move || {
        let phase = binding.phase(&data);
        #[cfg(feature = "native-smoke")]
        if let Err(error) = &phase {
            crate::native_smoke::sync::publication_trace(
                if error.kind() == io::ErrorKind::WouldBlock {
                    "sync-setup-phase-read-would-block"
                } else {
                    "sync-setup-phase-read-failed"
                },
            );
        }
        Ok((binding, phase?))
    })
    .await
}

fn random_id() -> io::Result<Id> {
    let mut id = [0; 32];
    SystemRandom::new()
        .fill(&mut id)
        .map_err(|_| io::Error::other("Randomness unavailable"))?;
    Ok(id)
}

fn rejected(reason: ReservationRejection) -> String {
    if reason == ReservationRejection::Capacity {
        CAPACITY
    } else {
        FAILED
    }
    .into()
}

fn first_upload_genesis_error(error: GenesisError) -> String {
    #[cfg(feature = "native-smoke")]
    crate::native_smoke::sync::publication_trace(match &error {
        GenesisError::Unavailable => "sync-genesis-unavailable",
        GenesisError::ScopeMismatch => "sync-genesis-scope-mismatch",
        GenesisError::Conflict => "sync-genesis-conflict",
        GenesisError::Unconfirmed => "sync-genesis-unconfirmed",
        GenesisError::Rejected(_) => "sync-genesis-receipt-rejected",
        GenesisError::KeyStorage => "sync-genesis-key-storage-failed",
        GenesisError::KeyStorageTimeout => "sync-genesis-key-storage-timeout",
        GenesisError::Storage(error) if error.kind() == io::ErrorKind::WouldBlock => {
            "sync-genesis-storage-would-block"
        }
        GenesisError::Storage(_) => "sync-genesis-storage-failed",
        GenesisError::Transport(RecordError::Rejected(status))
            if *status == reqwest::StatusCode::UNAUTHORIZED
                || *status == reqwest::StatusCode::FORBIDDEN =>
        {
            "sync-genesis-http-denied"
        }
        GenesisError::Transport(RecordError::Rejected(_)) => "sync-genesis-http-rejected",
        GenesisError::Transport(RecordError::SessionExpired) => "sync-genesis-session-expired",
        GenesisError::Transport(RecordError::Busy) => "sync-genesis-transport-busy",
        GenesisError::Transport(RecordError::Indeterminate) => {
            "sync-genesis-transport-indeterminate"
        }
        GenesisError::Transport(_) => "sync-genesis-transport-failed",
    });
    genesis_error(error)
}

fn genesis_error(error: GenesisError) -> String {
    match error {
        GenesisError::Rejected(reason) => rejected(reason),
        _ => FAILED.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_transfer_is_read_only_for_the_selected_binding_and_discarded_on_close() {
        let sessions = Sessions::default();
        let session = sessions.select("first").unwrap();
        let binding = Uuid::new_v4();
        *session.transfer.lock().unwrap() = Some((binding, Transfer::Working { progress: None }));
        assert!(sessions.transfer("other", binding).is_none());
        assert!(sessions.transfer("first", Uuid::new_v4()).is_none());
        assert!(matches!(
            sessions.transfer("first", binding),
            Some(Transfer::Working { .. })
        ));
        sessions.close("first");
        assert!(session.stopped.is_cancelled());
        assert!(sessions.transfer("first", binding).is_none());
        assert!(!sessions.select("first").unwrap().stopped.is_cancelled());
    }
}
