use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ring::rand::{SecureRandom, SystemRandom};
use situate_sync_protocol::{Id, ReservationRejection};
use tauri::{Emitter, Manager, ipc::Channel};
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
            publication::{
                NewPublication, PublicationAttempt, PublicationError, coordinate_with_progress,
            },
        },
    },
    workspaces::{self, AuthorizationSession},
};

use crate::sync_account::setup_ipc::{Progress, Reply, Request, Status};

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
struct SetupSession {
    stopped: CancellationToken,
    draft: tokio::sync::Mutex<Option<Draft>>,
}

struct Draft {
    attempt: Uuid,
    confirmation: Uuid,
    target: CreatorTarget,
    shown: ShownSetup,
}

impl Sessions {
    fn select(&self, scope: &str) -> Result<Arc<SetupSession>, String> {
        let mut sessions = self.0.lock().map_err(|_| FAILED)?;
        Ok(sessions.entry(scope.to_owned()).or_default().clone())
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
    progress: Option<Channel<Progress>>,
) -> Result<Reply, String> {
    let status = matches!(request, Request::Status);
    let service = app.state::<Service>();
    let Some(http) = service.local_http().filter(|http| http.is_https()) else {
        return if status {
            Ok(Reply::Status { status: None })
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
            Ok(Reply::Status { status: None })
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
        session: authorization,
        data,
        source,
    };
    if status {
        let data = native.data.clone();
        let status = local_io(move || {
            match store.load() {
                Ok(None) => Ok(Status::Local),
                Ok(Some(binding)) => Ok(match binding.phase(&data) {
                    Ok(Phase::Published) => Status::Published,
                    Ok(Phase::Linked) => Status::Linked,
                    _ => Status::Pending,
                }),
                // An unreadable binding must not be presented as a fresh setup.
                Err(_) => Ok(Status::Pending),
            }
        })
        .await?;
        if matches!(status, Status::Local) && native.check_portable_header().await.is_err() {
            return Ok(Reply::Status { status: None });
        }
        native.recheck_source().await?;
        return Ok(Reply::Status {
            status: Some(status),
        });
    }
    let session = workspaces::with_authorized_control(&app, window, &native.session, || {
        app.state::<Sessions>().select(scope)
    })?;
    let result = tokio::select! {
        biased;
        _ = session.stopped.cancelled() => Err(FAILED.into()),
        outcome = change(&service, &native, store, http.service_namespace(), &session, request, progress) => outcome,
    };
    if matches!(result, Ok(Reply::Published)) {
        let _ = app.emit_to(window, "workspace-sync-published", scope);
    }
    result
}

async fn change<R: tauri::Runtime>(
    service: &Service,
    native: &Workspace<R>,
    store: BindingStore,
    namespace: Id,
    session: &SetupSession,
    request: Request,
    progress: Option<Channel<Progress>>,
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
    match (&request, phase) {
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
                return Err(FAILED.into());
            }
            let draft = slot.take().ok_or(FAILED)?;
            first_upload(
                service,
                native,
                email,
                target,
                GenesisIntent::Confirmed(Arc::new(draft.shown.confirm_saved())),
                progress,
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
                progress,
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
                progress,
            )
            .await
        }
        (Request::ResumeUpload { .. }, Phase::ResumeUpload(target)) => {
            publish(
                service,
                native,
                email,
                target,
                PublicationAttempt::Retry,
                progress,
            )
            .await
        }
        _ => Err(FAILED.into()),
    }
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
    progress: Option<Channel<Progress>>,
) -> Result<Reply, String> {
    native.recheck_source().await?;
    let (attempt, expected) = match intent {
        GenesisIntent::Confirmed(confirmed) => (GenesisAttempt::Start(confirmed), None),
        GenesisIntent::Resume(operation) => (GenesisAttempt::Lookup, operation),
    };
    let mut state = service
        .creator_genesis(&native.data, email, target, attempt)
        .await
        .map_err(genesis_error)?;
    if let GenesisState::Pending(operation) = state {
        if expected != Some(operation) {
            return Err(FAILED.into());
        }
        native.reauthorize()?;
        state = service
            .creator_genesis(&native.data, email, target, GenesisAttempt::Retry)
            .await
            .map_err(genesis_error)?;
    }
    let GenesisState::Ready(creator) = state else {
        return Err(FAILED.into());
    };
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
        .map_err(|error| match error {
            PrepareError::Capacity => CAPACITY,
            PrepareError::SourceChanged | PrepareError::Session(_) => BUSY,
            PrepareError::Storage(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::Unsupported
                ) =>
            {
                "syncSetup.unsupportedWorkspace"
            }
            _ => FAILED,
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
        progress,
    )
    .await
}

async fn publish<R: tauri::Runtime>(
    service: &Service,
    native: &Workspace<R>,
    email: &str,
    target: CreatorTarget,
    attempt: PublicationAttempt<'_>,
    progress: Option<Channel<Progress>>,
) -> Result<Reply, String> {
    native.recheck_source().await?;
    coordinate_with_progress(
        service.records(&native.data, email).map_err(|_| FAILED)?,
        &native.data,
        target.pin_scope(),
        attempt,
        || native.reauthorize().is_ok(),
        |uploaded, total| {
            if let Some(channel) = &progress {
                let _ = channel.send(Progress { uploaded, total });
            }
        },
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
        let phase = binding.phase(&data)?;
        Ok((binding, phase))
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

fn genesis_error(error: GenesisError) -> String {
    match error {
        GenesisError::Rejected(reason) => rejected(reason),
        _ => FAILED.into(),
    }
}
