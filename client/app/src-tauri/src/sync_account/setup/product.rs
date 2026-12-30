use std::{
    collections::HashMap,
    fs::File,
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
        records::{RecordError, labels::workspace_label},
        reservation::{ReservationAttempt, ReservationError, ReservationOwner, ReservationState},
        upload::{
            PrepareError, SealContext,
            publication::{NewPublication, PublicationAttempt, PublicationError},
        },
    },
    workspaces::{self, AuthorizationSession},
};

use crate::sync_account::setup_ipc::{Previous, Progress, Reply, Request, Status, Transfer};

use super::{
    ConfirmedSetup, ShownSetup,
    binding::{Binding, BindingStore, Phase, PreviousBinding, Source},
    creator::{CreatorTarget, GenesisAttempt, GenesisError, GenesisState},
};

const FAILED: &str = "syncSetup.prepareFailed";
const USE_LOCAL_FAILED: &str = "syncSetup.useLocalFailed";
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

    pub(crate) fn stop_all(&self) {
        let mut sessions = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (_, session) in sessions.drain() {
            session.stopped.cancel();
        }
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
                situate_core::sync_portable_inventory::capture_header(
                    &location
                        .sync_root()
                        .map_err(|_| "native.workspace.folder.accessFailed")?,
                )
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
            Source::read(
                &location
                    .sync_root()
                    .map_err(|_| "native.workspace.folder.accessFailed")?,
            )
            .map_err(|_| FAILED.into())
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
    let failure = if matches!(request, Request::UseLocal(_)) {
        USE_LOCAL_FAILED
    } else {
        FAILED
    };
    let service = app.state::<Service>();
    let Some(http) = service.local_http().filter(|http| http.is_https()) else {
        return if status {
            Ok(Reply::Status {
                status: None,
                transfer: None,
                previous: None,
            })
        } else {
            Err(failure.into())
        };
    };
    let data = app.path().app_local_data_dir().map_err(|_| failure)?;
    let dir = data.clone();
    if !matches!(request, Request::Cancel { .. })
        && !local_io(move || crate::sync_pilot::preference(&dir, None))
            .await
            .map_err(|_| failure)?
    {
        return if status {
            Ok(Reply::Status {
                status: None,
                transfer: None,
                previous: None,
            })
        } else {
            Err(failure.into())
        };
    }
    let authorization = Arc::new(if cfg!(target_os = "ios") && status {
        workspaces::storage_authorization_session(&app, window, scope)?
    } else {
        workspaces::authorization_session(&app, window, scope)?
    });
    let data = local_io(move || private_data_root(&data))
        .await
        .map_err(|_| failure)?;
    let source = read_source(&app, window, authorization.clone())
        .await
        .map_err(|error| {
            if error == FAILED {
                failure.into()
            } else {
                error
            }
        })?;
    let store = {
        let data = data.clone();
        let scope = scope.to_owned();
        let source = source.clone();
        let namespace = http.service_namespace();
        local_io(move || BindingStore::new(&data, &scope, source, namespace))
            .await
            .map_err(|_| failure)?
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
        let (status, binding, previous) =
            local_io(move || Ok(binding_status(&store, &data))).await?;
        if matches!(status, Status::Local) && native.check_portable_header().await.is_err() {
            return Ok(Reply::Status {
                status: None,
                transfer: None,
                previous: None,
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
            previous,
        });
    }
    let session = workspaces::with_authorized_control(&app, window, &native.session, || {
        app.state::<Sessions>().select(scope)
    })?;
    if let Request::UseLocal(previous) = request {
        return use_local(native, store, session, previous).await;
    }
    if !matches!(request, Request::Cancel { .. })
        && !crate::sync_pilot::preference(&native.data, None).map_err(|_| failure)?
    {
        return Err(failure.into());
    }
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

fn binding_status(
    store: &BindingStore,
    data: &Path,
) -> (Status, Option<(Uuid, bool)>, Option<Previous>) {
    match store.previous_binding() {
        Ok(PreviousBinding::None) => (Status::Local, None, None),
        Ok(PreviousBinding::Retired) => (Status::LocalAfterPrevious, None, None),
        Ok(PreviousBinding::Unavailable(previous)) => {
            (Status::PreviousUnavailable, None, Some(previous))
        }
        Ok(PreviousBinding::Current(binding)) => match binding.phase(data) {
            Ok(Phase::Published) => (Status::Published, None, None),
            Ok(Phase::Linked) => (Status::Linked, None, None),
            Ok(Phase::Genesis(..) | Phase::FirstUpload(_) | Phase::ResumeUpload(_)) => {
                (Status::Pending, Some((binding.id(), true)), None)
            }
            Ok(Phase::ShowKey(_)) => (Status::Pending, Some((binding.id(), false)), None),
            _ => (Status::Pending, None, None),
        },
        Err(_) => (Status::Pending, None, None),
    }
}

async fn use_local<R: tauri::Runtime>(
    native: Workspace<R>,
    store: BindingStore,
    session: Arc<SetupSession>,
    previous: Previous,
) -> Result<Reply, String> {
    use super::exchange::runtime;
    let binding_id = previous.binding_id;
    tauri::async_runtime::spawn_blocking(move || {
        let mut draft = session.draft.try_lock().map_err(|_| BUSY)?;
        let Workspace {
            app,
            window,
            scope,
            session: authorization,
            data,
            ..
        } = native;
        workspaces::with_authorization_session(&app, &window, &authorization, |location| {
            authorization.check_sync_capture_open()?;
            if session.stopped.is_cancelled() || !location.supports_sync() {
                return Err(USE_LOCAL_FAILED.into());
            }
            store
                .use_local(
                    &data,
                    &location
                        .sync_root()
                        .map_err(|_| "native.workspace.folder.accessFailed")?,
                    &previous,
                    || {
                        runtime::access_blocked(
                            &app,
                            &window,
                            &scope,
                            &authorization,
                            binding_id,
                            previous.reason,
                        )
                    },
                )
                .map_err(|error| retirement_error(&error))?;
            runtime::retired(&app, &scope, binding_id);
            draft.take();
            if let Ok(mut transfer) = session.transfer.lock() {
                *transfer = None;
            }
            let _ = app.emit_to(&window, "workspace-sync-connection-changed", &scope);
            Ok(Reply::Status {
                status: Some(Status::LocalAfterPrevious),
                transfer: None,
                previous: None,
            })
        })
    })
    .await
    .map_err(|_| USE_LOCAL_FAILED)?
}

#[cfg(test)]
#[tokio::test]
async fn foreign_binding_status_names_the_service_change_until_explicit_local_choice() {
    use crate::sync_account::setup_ipc::PreviousReason;
    use crate::workspaces::sync_capture_tests::{Source as Fixture, WINDOW};
    use situate_sync_protocol::{SessionIdentity, UuidV4};
    use tauri::Listener;

    let fixture = Fixture::new();
    let (location, _) = fixture.authorization.file_context();
    let data = fixture.data.path().canonicalize().unwrap();
    let workspace = Path::new(&location.handle);
    let source = Source::read(workspace).unwrap();
    let owner = ReservationOwner {
        service: [2; 32],
        identity: SessionIdentity {
            account: UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap(),
            device: UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap(),
        },
    };
    let old = BindingStore::new(&data, &location.id, source.clone(), owner.service).unwrap();
    let current = BindingStore::new(&data, &location.id, source, [3; 32]).unwrap();
    let binding = old.create(owner, [4; 32]).unwrap();
    let status_json = |store: &BindingStore| {
        let (status, transfer, previous) = binding_status(store, &data);
        assert!(transfer.is_none());
        serde_json::to_value(Reply::Status {
            status: Some(status),
            transfer: None,
            previous,
        })
        .unwrap()
    };
    assert_eq!(
        status_json(&current),
        serde_json::json!({
            "kind": "status", "status": "previousUnavailable",
            "previous": { "bindingId": binding.id(), "reason": "serviceChanged" }
        })
    );
    let app = tauri::test::mock_builder()
        .manage(fixture.state)
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    assert!(close_without_exchange(app.handle(), &data, &location, [3; 32]).is_err());
    let (emitted, received) = std::sync::mpsc::channel();
    app.listen_any("workspace-sync-connection-changed", move |event| {
        emitted
            .send(serde_json::from_str::<String>(event.payload()).unwrap())
            .unwrap();
    });
    let native = Workspace {
        app: app.handle().clone(),
        window: WINDOW.into(),
        scope: location.id.clone(),
        session: Arc::new(fixture.authorization),
        data: data.clone(),
        source: Source::read(workspace).unwrap(),
    };
    let reply = use_local(
        native,
        current,
        Arc::default(),
        Previous {
            binding_id: binding.id(),
            reason: PreviousReason::ServiceChanged,
            folder_check: None,
        },
    )
    .await
    .unwrap();
    let expected = serde_json::json!({ "kind": "status", "status": "localAfterPrevious" });
    assert_eq!(serde_json::to_value(reply).unwrap(), expected);
    assert_eq!(received.try_recv().unwrap(), location.id);
    for namespace in [[3; 32], owner.service] {
        let store = BindingStore::new(
            &data,
            &location.id,
            Source::read(workspace).unwrap(),
            namespace,
        )
        .unwrap();
        assert_eq!(status_json(&store), expected);
        assert!(
            close_without_exchange(app.handle(), &data, &location, namespace)
                .unwrap()
                .is_none()
        );
    }
}

fn retirement_error(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::WouldBlock => BUSY,
        _ => USE_LOCAL_FAILED,
    }
}

pub(super) fn close_without_exchange<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    data: &Path,
    location: &situate_core::workspaces::Location,
    service: Id,
) -> io::Result<Option<Transfer>> {
    let data = private_data_root(data)?;
    let source = Source::read(&location.sync_root()?)?;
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
    lease: &'a Arc<File>,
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
        #[cfg(sync_smoke)]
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
    let (store, existing, lease) = local_io(move || {
        let lease = store.dispatch_lease()?;
        let existing = store.load()?;
        Ok((store, existing, lease))
    })
    .await?;
    let data = &native.data;
    let identity = service
        .records(data, email)
        .map_err(|_| FAILED)?
        .identify()
        .await
        .map_err(setup_record_error)?;
    let owner = ReservationOwner {
        service: namespace,
        identity,
    };
    native.reauthorize()?;
    let preparing = matches!(request, Request::Prepare { .. });
    let (binding, lease) = match existing {
        Some(binding) if binding.owner().map_err(|_| FAILED)?.identity == identity => {
            (binding, lease)
        }
        Some(_) if !preparing || slot.is_some() => return Err(OTHER_ACCOUNT.into()),
        None if !preparing => return Err(FAILED.into()),
        previous => {
            native.check_portable_header().await?;
            native.recheck_source().await?;
            let data = data.clone();
            let location = native.session.file_context().0;
            local_io(move || {
                let Some(old) = previous else {
                    return Ok(Some((store.create(owner, random_id()?)?, lease)));
                };
                drop(lease);
                store.switch_unconfirmed_account(
                    &data,
                    &location.sync_root()?,
                    &old,
                    owner,
                    random_id()?,
                )
            })
            .await?
            .ok_or(OTHER_ACCOUNT)?
        }
    };
    let lease = Arc::new(lease);
    let (binding, mut phase) = inspect(data, binding, lease.clone()).await?;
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
                lease.clone(),
            )
            .await
            .map_err(reservation_error)?;
        if matches!(state, ReservationState::Pending(_)) {
            native.reauthorize()?;
            let lookup = service
                .reserve_copy(
                    data,
                    email,
                    binding.id(),
                    owner,
                    ReservationAttempt::Lookup,
                    lease.clone(),
                )
                .await
                .map_err(reservation_error)?;
            if matches!(lookup, ReservationState::Pending(_)) {
                native.reauthorize()?;
                service
                    .reserve_copy(
                        data,
                        email,
                        binding.id(),
                        owner,
                        ReservationAttempt::Resend,
                        lease.clone(),
                    )
                    .await
                    .map_err(reservation_error)?;
            }
        }
        phase = inspect(data, binding, lease.clone()).await?.1;
    }
    native.reauthorize()?;
    let reporter = Reporter {
        native,
        session,
        binding: binding_id,
        lease: &lease,
    };
    #[cfg(sync_smoke)]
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
                .prepare_creator_setup(
                    data,
                    email,
                    target,
                    random_id().map_err(|_| FAILED)?,
                    lease.clone(),
                )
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
                #[cfg(sync_smoke)]
                crate::native_smoke::sync::publication_trace("sync-start-upload-intent-mismatch");
                return Err(FAILED.into());
            }
            #[cfg(sync_smoke)]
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
        Some(Transfer::Working { .. } | Transfer::WaitingForReplies)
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
    #[cfg(sync_smoke)]
    crate::native_smoke::sync::publication_trace("sync-genesis-started");
    let mut state = service
        .creator_genesis(&native.data, email, target, attempt, reporter.lease.clone())
        .await
        .map_err(first_upload_genesis_error)?;
    if let GenesisState::Pending(operation) = state {
        if expected != Some(operation) {
            #[cfg(sync_smoke)]
            crate::native_smoke::sync::publication_trace("sync-genesis-unconfirmed-receipt");
            return Err(FAILED.into());
        }
        native.reauthorize()?;
        state = service
            .creator_genesis(
                &native.data,
                email,
                target,
                GenesisAttempt::Retry,
                reporter.lease.clone(),
            )
            .await
            .map_err(first_upload_genesis_error)?;
    }
    let GenesisState::Ready(creator) = state else {
        return Err(FAILED.into());
    };
    #[cfg(sync_smoke)]
    if crate::native_smoke::sync::active() {
        crate::native_smoke::progress(
            &native.window,
            "sync-genesis-ready",
            serde_json::Value::Null,
        );
    }
    let revision = random_id().map_err(|_| FAILED)?;
    let epoch = creator.pin.epoch;
    let content_key = Arc::new(creator.content_key);
    let prepared = native
        .app
        .state::<workspaces::Workspaces>()
        .prepare_after_replies(
            &native.scope,
            || native.reauthorize(),
            |waiting| {
                reporter.set(Some(if waiting {
                    Transfer::WaitingForReplies
                } else {
                    Transfer::Working { progress: None }
                }));
            },
            || async {
                let app = native.app.clone();
                let window = native.window.clone();
                let session = native.session.clone();
                let data = native.data.clone();
                let lease = reporter.lease.clone();
                let content_key = content_key.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let _lease = lease;
                    workspaces::prepare_sync_revision(
                        &app,
                        &window,
                        &session,
                        SealContext {
                            scope: target.scope,
                            epoch,
                            content_key: &content_key,
                            revision,
                            parent: None,
                        },
                        &data,
                        MAX_STAGED_BYTES,
                    )
                })
                .await
                .map_err(io::Error::other)?
            },
        )
        .await
        .map_err(|error| {
            #[cfg(sync_smoke)]
            if crate::native_smoke::sync::active() {
                let details = match &error {
                    PrepareError::Storage(error) => serde_json::json!({
                        "kind": format!("{:?}", error.kind()),
                        "invalidManagedEntry": error.to_string() == "Invalid managed workspace entry",
                    }),
                    other => serde_json::json!({"kind": match other {
                        PrepareError::Capacity => "capacity",
                        PrepareError::ProcessingLimit => "snapshot-limit",
                        PrepareError::SourceBusy => "source-busy",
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
                crate::native_smoke::progress(&native.window, "sync-capture-rejected", details);
            }
            match error {
                PrepareError::Capacity => CAPACITY,
                PrepareError::ProcessingLimit => "syncExchange.snapshotTooLarge",
                PrepareError::SourceBusy
                | PrepareError::SourceChanged
                | PrepareError::Session(_) => BUSY,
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
    native.recheck_source().await?;
    let authorize = || native.reauthorize().is_ok();
    let records = service
        .records(&native.data, email)
        .map_err(|_| FAILED)?
        .with_binding_lease(reporter.lease.clone())
        .with_dispatch_check(&authorize)
        .map_err(|_| FAILED)?
        .select_owner(target.scope, target.device)
        .await
        .map_err(|_| FAILED)?;
    records
        .update_labels(
            situate_sync_protocol::SessionIdentity {
                account: target.scope.account,
                device: target.device,
            },
            workspace_label(native.session.workspace_name()).map(|name| {
                (
                    Uuid::from_bytes(*target.scope.copy.as_bytes()),
                    name.to_owned(),
                )
            }),
        )
        .await
        .map_err(|_| FAILED)?;
    drop(records);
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
        service
            .records(&native.data, email)
            .map_err(|_| FAILED)?
            .with_binding_lease(reporter.lease.clone()),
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

async fn inspect(
    data: &Path,
    binding: Binding,
    lease: Arc<File>,
) -> Result<(Binding, Phase), String> {
    let data = data.to_owned();
    local_io(move || {
        let _lease = lease;
        let phase = binding.phase(&data);
        #[cfg(sync_smoke)]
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

fn setup_record_error(error: RecordError) -> &'static str {
    match error {
        RecordError::Busy => BUSY,
        RecordError::SessionExpired => "syncSetup.signInAgain",
        RecordError::ReadTimeout | RecordError::ReadConnectionFailed => {
            "syncSetup.connectionFailed"
        }
        _ => FAILED,
    }
}

fn reservation_error(error: ReservationError) -> &'static str {
    match error {
        ReservationError::Transport(error) => setup_record_error(error),
        _ => FAILED,
    }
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
    #[cfg(sync_smoke)]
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
        GenesisError::Transport(error) => setup_record_error(error).into(),
        _ => FAILED.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preparation_distinguishes_retryable_reads_from_unknown_outcomes() {
        assert_eq!(setup_record_error(RecordError::Busy), BUSY);
        assert_eq!(
            setup_record_error(RecordError::SessionExpired),
            "syncSetup.signInAgain"
        );
        for error in [RecordError::ReadTimeout, RecordError::ReadConnectionFailed] {
            assert_eq!(
                reservation_error(ReservationError::Transport(error)),
                "syncSetup.connectionFailed"
            );
        }
        for error in [
            RecordError::Indeterminate,
            RecordError::LocalStorage,
            RecordError::Rejected(reqwest::StatusCode::FORBIDDEN),
        ] {
            assert_eq!(setup_record_error(error), FAILED);
        }
    }

    #[test]
    fn disabling_sync_stops_setup_in_every_workspace() {
        let sessions = Sessions::default();
        let first = sessions.select("first").unwrap();
        let second = sessions.select("second").unwrap();
        sessions.stop_all();
        assert!(first.stopped.is_cancelled());
        assert!(second.stopped.is_cancelled());
        assert!(!sessions.select("first").unwrap().stopped.is_cancelled());
    }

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
