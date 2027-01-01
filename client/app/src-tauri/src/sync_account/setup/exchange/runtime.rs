use std::{
    collections::HashMap,
    fs::File,
    io::{self, ErrorKind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use rand::Rng;
use serde::{Deserialize, Serialize};
use situate_core::{
    content::{ContentError, sync_apply::ApplyError},
    sync_mutation_journal::MutationJournal,
};
use situate_sync_protocol::{AccountScope, ReservationRejection, assembly::AssemblyError};
use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewWindow};
use tokio::{sync::Notify, time::Instant};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    Caches, Exchange, ExchangeError, OpenLinkedBinding, OpenSession, Poll, PreservedChange, Scan,
    Store, run, target,
};
use crate::{
    sync_account::{
        Service,
        client::{VAULT, events::Subscription},
        deletion_ipc::proof,
        download::DownloadError,
        reconstruct::{ReconstructionError, invalid_plugin_manifest, required_update},
        records::{RecordError, Records},
        recovery::RecoveryError,
        setup_ipc::PreviousReason,
        upload::{PrepareError, publication::PublicationError},
    },
    workspaces::{self, AuthorizationSession, Workspaces},
};

mod account;
pub(crate) mod close;
pub(crate) mod conflict;
mod diagnostics;
#[cfg(test)]
mod stream_recovery;
pub(in crate::sync_account) use account::read as saved_account_locator;
pub(crate) use account::remember_account;
use conflict::Offer;
use diagnostics::{Failure, Problem};

const EVENT: &str = "workspace-sync-runtime-changed";
const QUIET_INTERVAL: Duration = Duration::from_secs(15);
const REMOTE_INTERVAL: Duration = Duration::from_secs(3);
const QUICK_RETRY_DELAY: Duration = Duration::from_millis(750);
const RETRY_INTERVAL: Duration = Duration::from_secs(30);
static NEXT_CHECK: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    Checking,
    Quiet,
    Paused,
    SignInRequired,
    ReconciliationRequired,
    PluginsBlocked,
    ConversationsBlocked,
    MixedChangesBlocked,
    MergeBlocked,
    ApplyInterrupted,
    Pending,
    ServiceStorageFull,
    LocalStorageFull,
    SnapshotTooLarge,
    PluginManifestUnreadable,
    UpdateRequired,
    ConnectionFailed,
    DownloadInvalid,
    UploadUnconfirmed,
    Unavailable,
}

impl Phase {
    fn needs_resolution(self) -> bool {
        matches!(
            self,
            Self::ReconciliationRequired
                | Self::PluginsBlocked
                | Self::ConversationsBlocked
                | Self::MixedChangesBlocked
                | Self::MergeBlocked
                | Self::ApplyInterrupted
        )
    }

    fn waits_for_new_revision(self) -> bool {
        matches!(self, Self::PluginManifestUnreadable | Self::UpdateRequired)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    pub(crate) binding_id: Uuid,
    pub(crate) phase: Phase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reason: Option<PreviousReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<Problem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    conflict_notice_id: Option<Uuid>,
    pub(crate) check_id: Option<u64>,
    pub(crate) last_integrated_at: Option<u64>,
    pub(crate) known_pending: bool,
}

impl Status {
    fn allows_retirement(self, reason: PreviousReason) -> bool {
        if reason == PreviousReason::SyncBlocked {
            return self.phase.needs_resolution() && self.reason.is_none();
        }
        self.phase == Phase::Unavailable
            && !matches!(
                reason,
                PreviousReason::ServiceChanged | PreviousReason::FolderChanged
            )
            && self.reason == Some(reason)
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct Reply {
    scope: String,
    status: Option<Status>,
    #[serde(rename = "preservedFiles", skip_serializing_if = "Vec::is_empty")]
    preserved_files: Vec<PreservedChange>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Request {
    Status,
    Pause,
    Resume { email: Option<String> },
    DismissConflictNotice { id: Uuid },
    SyncNow,
    SyncForClose,
}

#[derive(Clone, Copy)]
struct Check {
    trace: Uuid,
    previous: Option<Problem>,
    blocked_phase: Option<Phase>,
    generation: u64,
    ticket: Option<u64>,
    follow_up: bool,
}

struct State {
    status: Status,
    last_problem: Option<Problem>,
    // A failed tip check can hide the compatibility problem, but cannot resolve it.
    blocked_problem: Option<Problem>,
    checking: bool,
    generation: u64,
    requested: Option<u64>,
    follow_up: bool,
    paused: bool,
    interrupted: bool,
    offer: Option<Arc<Offer>>,
    preserved_files: Vec<PreservedChange>,
}

impl State {
    fn new(binding_id: Uuid, paused: bool) -> Self {
        Self {
            last_problem: None,
            blocked_problem: None,
            status: Status {
                problem: None,
                binding_id,
                phase: if paused {
                    Phase::Paused
                } else {
                    Phase::Checking
                },
                reason: None,
                conflict_notice_id: None,
                check_id: None,
                last_integrated_at: None,
                known_pending: false,
            },
            generation: 0,
            checking: false,
            requested: None,
            follow_up: false,
            paused,
            interrupted: false,
            offer: None,
            preserved_files: vec![],
        }
    }

    fn preserve(&mut self, changes: Vec<PreservedChange>) {
        if !changes.is_empty() {
            self.status.conflict_notice_id = Some(Uuid::new_v4());
            for change in changes {
                if !self.preserved_files.contains(&change) {
                    self.preserved_files.push(change);
                }
            }
        }
    }

    fn dismiss_conflict_notice(&mut self, id: Uuid) {
        if self.status.conflict_notice_id == Some(id) {
            self.preserved_files.clear();
            self.status.conflict_notice_id = None;
        }
    }

    fn update_offer(&mut self, check: &Check, outcome: &mut Outcome) -> (bool, Option<Arc<Offer>>) {
        if !outcome.interrupted && self.generation != check.generation {
            return (false, None);
        }
        let next = outcome.offer.take();
        let changed = match (&self.offer, &next) {
            (Some(current), Some(next)) => !Arc::ptr_eq(current, next),
            (None, None) => false,
            _ => true,
        };
        (changed, std::mem::replace(&mut self.offer, next))
    }

    fn request(&mut self, pause: bool, resume: bool) -> Option<Status> {
        if self.paused && !resume && !pause {
            return Some(self.status);
        }
        self.generation = NEXT_CHECK
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .ok()?;
        self.follow_up = false;
        self.paused = pause;
        self.requested = (!pause).then_some(self.generation);
        self.status.check_id = self.requested;
        self.blocked_problem = None;
        if pause {
            self.last_problem = None;
        }
        self.status.problem = None;
        self.status.reason = None;
        self.status.phase = if pause {
            Phase::Paused
        } else if self.interrupted {
            Phase::ApplyInterrupted
        } else {
            Phase::Checking
        };
        Some(self.status)
    }

    fn idle_for_update(&self) -> bool {
        !self.checking
            && !self.interrupted
            && !self.status.known_pending
            && self.requested.is_none()
            && self.offer.is_none()
            && matches!(self.status.phase, Phase::Quiet | Phase::Paused)
    }

    fn begin(&mut self) -> Option<Check> {
        if self.paused || self.interrupted {
            return None;
        }
        // Routine polling keeps the previous visible phase until a result arrives.
        self.checking = true;
        Some(Check {
            trace: Uuid::new_v4(),
            previous: self.last_problem,
            blocked_phase: self.blocked_problem.map(Problem::phase),
            generation: self.generation,
            ticket: self.requested.take(),
            follow_up: std::mem::take(&mut self.follow_up),
        })
    }

    fn accepts(&self, check: Check) -> bool {
        self.generation == check.generation && !self.paused && !self.interrupted
    }

    fn retrying(&mut self, check: Check) -> Option<Status> {
        if !self.accepts(check) {
            return None;
        }
        if self.status.problem.is_none() {
            self.status.phase = Phase::Checking;
            self.status.reason = None;
            self.status.check_id = check.ticket;
        }
        Some(self.status)
    }

    fn finish(&mut self, check: Check, outcome: Outcome) -> Option<Status> {
        self.checking = false;
        let old = self.status;
        if outcome.probe == Probe::Unchanged {
            if !self.accepts(check) {
                return None;
            }
            let problem = self.blocked_problem?;
            self.requested = check.ticket;
            self.last_problem = Some(problem);
            self.status.phase = problem.phase();
            self.status.problem = Some(problem);
            self.status.reason = None;
            return (old != self.status).then_some(self.status);
        }
        if outcome.local_only && outcome.phase == Phase::Quiet {
            return None;
        }
        if outcome.cursor_checked || outcome.at.is_some() {
            self.status.last_integrated_at = outcome.at;
        }
        if outcome.pending {
            self.status.known_pending = true;
        }
        if outcome.interrupted {
            self.interrupted = true;
            self.status.problem = outcome.failure.map(|failure| check.problem(failure));
            self.status.reason = None;
            if !self.paused {
                self.status.phase = Phase::ApplyInterrupted;
            }
            return (old != self.status).then_some(self.status);
        }
        if self.generation != check.generation {
            return None;
        }
        self.last_problem = outcome
            .failure
            .filter(|failure| failure.phase != Phase::Checking)
            .map(|failure| check.problem(failure));
        self.status.problem = self.last_problem;
        if outcome.probe != Probe::Failed {
            self.blocked_problem = self
                .last_problem
                .filter(|p| p.phase().waits_for_new_revision());
        }
        self.preserve(outcome.preserved_files);
        self.status.check_id = check.ticket.or_else(|| {
            (old.phase == Phase::Quiet && outcome.phase == Phase::Quiet)
                .then_some(old.check_id)
                .flatten()
        });
        if outcome.phase != Phase::Quiet {
            self.requested = check.ticket;
        }
        if outcome.interval.is_zero() && !check.follow_up {
            self.follow_up = true;
            self.status.phase = Phase::Checking;
            self.status.reason = None;
            return (old != self.status).then_some(self.status);
        }
        self.status.phase = outcome.phase;
        self.status.reason = outcome.reason;
        if outcome.phase == Phase::Quiet {
            self.status.known_pending = false;
        }
        // A ticket needs a terminal event even when its visible phase did not change.
        (old != self.status || check.ticket.is_some()).then_some(self.status)
    }
}

struct Task {
    binding: OpenLinkedBinding,
    authorization: AuthorizationSession,
    window: String,
    scope: String,
    cancel: CancellationToken,
    wake: Notify,
    state: Mutex<State>,
}

impl Task {
    fn status(&self) -> Option<Status> {
        Some(self.state.lock().ok()?.status)
    }

    fn reply(&self) -> Reply {
        let state = self.state.lock().ok();
        Reply {
            scope: self.scope.clone(),
            status: state.as_ref().map(|state| state.status),
            preserved_files: state.map_or_else(Vec::new, |state| state.preserved_files.clone()),
        }
    }

    fn paused(&self) -> bool {
        self.state.lock().map_or(true, |state| state.paused)
    }
}

#[derive(Default)]
pub(crate) struct Sessions {
    tasks: Mutex<HashMap<String, Arc<Task>>>,
    lifetime: Mutex<CancellationToken>,
}

impl Sessions {
    fn lifetime(&self) -> std::sync::MutexGuard<'_, CancellationToken> {
        self.lifetime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn exchange_token(&self) -> CancellationToken {
        self.lifetime().child_token()
    }

    fn disable(&self) {
        std::mem::take(&mut *self.lifetime()).cancel();
    }

    fn subscribe_if_active(&self, cancel: &CancellationToken, subscribe: impl FnOnce()) {
        // Serialize the last cancellation check and stream registration with opt-out.
        let _guard = self.lifetime();
        if !cancel.is_cancelled() {
            subscribe();
        }
    }

    pub(crate) fn close(&self, scope: &str) {
        if let Ok(mut tasks) = self.tasks.lock()
            && let Some(task) = tasks.remove(scope)
        {
            task.cancel.cancel();
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn observe_wake(app: &AppHandle) -> Option<impl Drop + use<>> {
    let app = app.clone();
    situate_host::observe_wake(move || {
        crate::updates::activity(&app);
        reset_streams(&app);
    })
    .ok()
}

pub(crate) fn preference_changed(app: &AppHandle, enabled: bool) {
    if !enabled {
        app.state::<Sessions>().disable();
        app.state::<crate::sync_account::setup::product::Sessions>()
            .stop_all();
    }
    reset_streams(app);
}

pub(crate) fn reset_streams(app: &AppHandle) {
    if let Some(service) = app.try_state::<Service>()
        && let Some(client) = &service.client
    {
        client.streams.reset();
    }
    if let Ok(tasks) = app.state::<Sessions>().tasks.lock() {
        for task in tasks.values() {
            task.wake.notify_one();
        }
    }
}

/// A close participant may read the cached observation without doing filesystem or network I/O.
pub(crate) fn status<R: Runtime>(app: &AppHandle<R>, scope: &str) -> Option<Status> {
    current_task(app, scope)?.status()
}

pub(crate) fn preserved_draft<R: Runtime>(
    app: &AppHandle<R>,
    scope: &str,
    authorization: &AuthorizationSession,
    copy: String,
) {
    let Some(task) = current_task(app, scope)
        .filter(|task| task.authorization.identity() == authorization.identity())
    else {
        return;
    };
    let status = {
        let Ok(mut state) = task.state.lock() else {
            return;
        };
        state.preserve(vec![PreservedChange::Conversation {
            copy,
            title: String::new(),
        }]);
        state.status
    };
    emit(app, &task, status);
}

pub(crate) fn ready_for_update<R: Runtime>(
    app: &AppHandle<R>,
    scope: &str,
    window: &str,
    authorization: &AuthorizationSession,
) -> bool {
    // Quit has detached the file stores. An active exchange can no longer
    // recapture workspace history through the ordinary close probe.
    match current_task(app, scope) {
        Some(task) => {
            task.window == window
                && task.authorization.identity() == authorization.identity()
                && !task.cancel.is_cancelled()
                && task
                    .state
                    .try_lock()
                    .is_ok_and(|state| state.idle_for_update())
        }
        None => close::check(app, scope, window, authorization).is_none(),
    }
}

fn current_task<R: Runtime>(app: &AppHandle<R>, scope: &str) -> Option<Arc<Task>> {
    app.try_state::<Sessions>()?
        .tasks
        .lock()
        .ok()?
        .get(scope)
        .filter(|task| !task.cancel.is_cancelled())
        .cloned()
}

pub(in crate::sync_account::setup) fn access_blocked<R: Runtime>(
    app: &AppHandle<R>,
    window: &str,
    scope: &str,
    authorization: &AuthorizationSession,
    binding: Uuid,
    reason: PreviousReason,
) -> bool {
    current_task(app, scope).is_some_and(|task| {
        task.window == window
            && task.authorization.identity() == authorization.identity()
            && task.binding.id() == binding
            && !task.cancel.is_cancelled()
            && task
                .status()
                .is_some_and(|status| status.allows_retirement(reason))
    })
}

pub(in crate::sync_account::setup) fn retired<R: Runtime>(
    app: &AppHandle<R>,
    scope: &str,
    binding: Uuid,
) {
    if let Some(sessions) = app.try_state::<Sessions>()
        && let Ok(mut tasks) = sessions.tasks.lock()
        && tasks
            .get(scope)
            .is_some_and(|task| task.binding.id() == binding)
        && let Some(task) = tasks.remove(scope)
    {
        task.cancel.cancel();
    }
}

pub(crate) fn start<R: Runtime>(app: &AppHandle<R>, window: &str, scope: &str) {
    let (app, window, scope) = (app.clone(), window.to_owned(), scope.to_owned());
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(Some(task)) = ensure(&app, &window, &scope, None) {
            task.wake.notify_one();
        }
    });
}

fn ensure<R: Runtime>(
    app: &AppHandle<R>,
    window: &str,
    scope: &str,
    request: Option<&Request>,
) -> Result<Option<Arc<Task>>, String> {
    let Some(sessions) = app.try_state::<Sessions>() else {
        return Ok(None);
    };
    let Some(service) = app.try_state::<Service>() else {
        return Ok(None);
    };
    let Some(http) = service.local_http().filter(|http| http.is_https()) else {
        return Ok(None);
    };
    let data = app
        .path()
        .app_local_data_dir()
        .map_err(|_| "native.unavailable")?;
    // Capture the lifetime before checking the preference so opt-out also revokes
    // starts that are still resolving their workspace binding.
    let cancel = sessions.exchange_token();
    if !crate::sync_pilot::preference(&data, None).map_err(|_| "native.unavailable")? {
        return Ok(None);
    }
    let authorization = if cfg!(target_os = "ios")
        && matches!(
            request,
            None | Some(Request::Status | Request::SyncForClose)
        ) {
        // The iOS chooser can close an open workspace without making it current.
        if crate::lifecycle::quit_pending(app) || crate::recovery::admission_held(app, Some(scope))
        {
            return Err("native.workspace.quitting".into());
        }
        workspaces::storage_authorization_session(app, window, scope)?
    } else {
        workspaces::authorization_session(app, window, scope)?
    };
    if request.is_some()
        && let Some(task) = sessions
            .tasks
            .lock()
            .map_err(|_| "native.unavailable")?
            .get(scope)
            .cloned()
        && task.authorization.identity() == authorization.identity()
        && !task.cancel.is_cancelled()
        && task.binding.recheck().is_ok()
    {
        return Ok(Some(task));
    }
    let state = app.state::<Workspaces>();
    let session = OpenSession {
        workspaces: &state,
        window,
        authorization: &authorization,
        quit_pending: &|| {
            crate::lifecycle::quit_pending(app) || crate::recovery::admission_held(app, Some(scope))
        },
    };
    let binding = match session.resolve(&data, http.service_namespace()) {
        Ok(binding) => binding,
        Err(_) => return Ok(None),
    };
    let binding_id = binding.id();
    let (task, created) = workspaces::with_authorized_control(app, window, &authorization, || {
        authorization.check_sync_capture_open()?;
        let mut tasks = sessions.tasks.lock().map_err(|_| "native.unavailable")?;
        if cancel.is_cancelled() {
            return Err("native.unavailable".into());
        }
        if let Some(current) = tasks.get(scope)
            && current.authorization.identity() == authorization.identity()
            && current.binding.id() == binding_id
            && !current.cancel.is_cancelled()
        {
            return Ok((Arc::clone(current), false));
        }
        let binding_enabled = binding.sync_enabled().map_err(|_| "native.unavailable")?;
        let task = Arc::new(Task {
            binding,
            authorization: authorization.clone(),
            window: window.into(),
            scope: scope.into(),
            cancel,
            wake: Notify::new(),
            state: Mutex::new(State::new(binding_id, !binding_enabled)),
        });
        if let Some(old) = tasks.insert(scope.into(), Arc::clone(&task)) {
            old.cancel.cancel();
        }
        Ok((task, true))
    })?;
    if created {
        // A paused task does not run an exchange that could announce its initial state.
        if let Some(status) = task.status().filter(|status| status.phase == Phase::Paused)
            && admits(app, &task, false)
        {
            emit(app, &task, status);
        }
        tauri::async_runtime::spawn(drive(app.clone(), Arc::clone(&task)));
    }
    Ok(Some(task))
}

#[tauri::command]
pub(crate) async fn workspace_sync_runtime(
    app: AppHandle,
    window: WebviewWindow,
    scope: String,
    request: Request,
) -> Result<Reply, String> {
    let window = window.label().to_owned();
    let handle = tauri::async_runtime::handle();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(task) = ensure(&app, &window, &scope, Some(&request))? else {
            return Ok(Reply {
                scope,
                status: None,
                preserved_files: vec![],
            });
        };
        if matches!(request, Request::Status) {
            return Ok(task.reply());
        }
        if let Request::DismissConflictNotice { id } = request {
            let status = {
                let mut state = task.state.lock().map_err(|_| "native.unavailable")?;
                state.dismiss_conflict_notice(id);
                state.status
            };
            emit(&app, &task, status);
            return Ok(task.reply());
        }
        let _lease = task
            .binding
            .dispatch_lease()
            .map_err(|_| "native.unavailable")?;
        if let Request::Resume { email: Some(email) } = &request {
            handle.block_on(select_sign_in(&app, &task, email))?;
        }
        let (status, retired_offer) =
            workspaces::with_authorized_control(&app, &window, &task.authorization, || {
                task.authorization.check_sync_capture_open()?;
                if task.cancel.is_cancelled() {
                    return Err("native.unavailable".into());
                }
                let mut state = task.state.lock().map_err(|_| "native.unavailable")?;
                let pause = matches!(request, Request::Pause);
                if pause {
                    task.binding
                        .set_sync_enabled(false)
                        .map_err(|_| "native.unavailable")?;
                } else if state.paused && matches!(request, Request::Resume { .. }) {
                    return Err("native.unavailable".into());
                }
                let status = state.request(pause, false).ok_or("native.unavailable")?;
                Ok((status, if pause { state.offer.take() } else { None }))
            })?;
        emit(&app, &task, status);
        if retired_offer.is_some() {
            conflict::emit(&app, &task);
        }
        drop(retired_offer);
        task.wake.notify_one();
        Ok(Reply {
            status: Some(status),
            ..task.reply()
        })
    })
    .await
    .map_err(|_| "native.unavailable")?
}

pub(crate) fn resume_confirmed<R: Runtime>(
    app: &AppHandle<R>,
    window: &str,
    scope: &str,
    authorization: &AuthorizationSession,
    binding_id: Uuid,
) -> Result<(), String> {
    let task = current_task(app, scope).ok_or("native.unavailable")?;
    if task.window != window
        || task.authorization.identity() != authorization.identity()
        || task.binding.id() != binding_id
    {
        return Err("native.unavailable".into());
    }
    let _lease = task
        .binding
        .dispatch_lease()
        .map_err(|_| "native.unavailable")?;
    let status = workspaces::with_authorized_control(app, window, authorization, || {
        authorization.check_sync_capture_open()?;
        if task.cancel.is_cancelled() {
            return Err("native.unavailable".into());
        }
        let mut state = task.state.lock().map_err(|_| "native.unavailable")?;
        task.binding
            .set_sync_enabled(true)
            .map_err(|_| "native.unavailable")?;
        state
            .request(false, true)
            .ok_or_else(|| "native.unavailable".into())
    })?;
    emit(app, &task, status);
    task.wake.notify_one();
    Ok(())
}

async fn select_sign_in<R: Runtime>(
    app: &AppHandle<R>,
    task: &Task,
    email: &str,
) -> Result<(), String> {
    let check =
        || task.binding.sync_enabled().is_ok_and(|enabled| enabled) && admits(app, task, false);
    let service = app.state::<Service>();
    let binding = &task.binding;
    let data = binding.data();
    let _records = service
        .records(data, email)
        .map_err(|_| "native.unavailable")?
        .with_dispatch_check(&check)
        .map_err(|_| "native.unavailable")?
        .select_owner(binding.scope(), binding.actor())
        .await
        .map_err(|_| "native.unavailable")?;
    if !check() {
        return Err("native.unavailable".into());
    }
    remember_account(app, data, email, binding.scope(), binding.actor())
        .map_err(|_| "native.unavailable".into())
}

fn admits<R: Runtime>(app: &AppHandle<R>, task: &Task, respect_pause: bool) -> bool {
    workspaces::with_authorized_control(app, &task.window, &task.authorization, || {
        task.authorization.check_sync_capture_open()?;
        if task.cancel.is_cancelled() || (respect_pause && task.paused()) {
            return Err("native.unavailable".into());
        }
        Ok(())
    })
    .is_ok()
}

fn emit<R: Runtime>(app: &AppHandle<R>, task: &Task, status: Status) {
    let reply = task.reply();
    if !task.cancel.is_cancelled() && reply.status == Some(status) {
        let _ = app.emit_to(task.window.as_str(), EVENT, reply);
    }
}

async fn run_exchange<T>(
    cancel: &CancellationToken,
    exchange: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! { biased;
        _ = cancel.cancelled() => None,
        result = exchange => Some(result),
    }
}

async fn drive<R: Runtime>(app: AppHandle<R>, task: Arc<Task>) {
    let mut cache = Caches::default();
    let mut local_checked = None;
    let mut remote = RemoteTimer::default();
    let mut wake = Wake::Local;
    loop {
        if task.cancel.is_cancelled()
            || app
                .state::<Workspaces>()
                .authorization_expired(&task.window, &task.authorization)
                .unwrap_or(true)
        {
            break;
        }
        let admitted = if admits(&app, &task, true) {
            let worker = task.clone();
            let handle = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let Ok(lease) = worker.binding.dispatch_lease() else {
                    if worker.binding.is_retired() {
                        worker.cancel.cancel();
                    }
                    return None;
                };
                let mut state = worker.state.lock().ok()?;
                if handle
                    .try_state::<crate::lifecycle::Quit>()
                    .is_some_and(|quit| quit.approved.load(Ordering::Acquire))
                {
                    return None;
                }
                if crate::updates::admission_held(&handle) {
                    return None;
                }
                let check = state.begin()?;
                if check.ticket.is_some() {
                    crate::updates::activity(&handle);
                }
                Some((lease, check))
            })
            .await
            .ok()
            .flatten()
        } else {
            None
        };
        let interval = if let Some((lease, check)) = admitted {
            let lease = Arc::new(lease);
            let worker_lease = lease.clone();
            let (worker_app, worker_task) = (app.clone(), Arc::clone(&task));
            let runtime = tauri::async_runtime::handle();
            let mut checked_out = std::mem::take(&mut cache);
            let scan = if check.blocked_phase.is_some() && checked_out.observed.is_some() {
                Scan::Blocked
            } else if check.ticket.is_some() || check.follow_up {
                Scan::Full
            } else {
                remote.scan(wake, local_checked)
            };
            let outcome = tauri::async_runtime::spawn_blocking(move || {
                runtime.block_on(async {
                    let result = run_exchange(
                        &worker_task.cancel,
                        check_cycle(
                            &worker_app,
                            &worker_task,
                            &mut checked_out,
                            check,
                            worker_lease,
                            scan,
                        ),
                    )
                    .await;
                    result.map(|value| (value, checked_out))
                })
            })
            .await;
            let (mut outcome, candidate) = match outcome {
                Ok(Some(outcome)) => outcome,
                Ok(None) => break,
                Err(error) => {
                    let failure = Failure::new(
                        "sync_worker",
                        if matches!(error, tauri::Error::JoinError(error) if error.is_panic()) {
                            "panic"
                        } else {
                            "interrupted"
                        },
                    );
                    diagnostics::record(&app, check, Some(failure), Duration::ZERO, 1, false);
                    (Outcome::failed(failure), Caches::default())
                }
            };
            if task.cancel.is_cancelled() {
                if let Some(offer) = outcome.offer.take() {
                    tauri::async_runtime::spawn_blocking(move || drop(offer));
                }
                break;
            }
            let interval = if outcome.interval.is_zero() && check.follow_up {
                RETRY_INTERVAL
            } else {
                outcome.interval
            };
            let next_local_check = outcome.local_checkpoint(local_checked);
            let local_only = outcome.local_only;
            let blocked = outcome.phase.waits_for_new_revision();
            let keep_observed = blocked || outcome.probe == Probe::Failed;
            let (snapshot, offer_changed, retired_offer, unused_offer, keep_cache) = {
                let Ok(mut state) = task.state.lock() else {
                    break;
                };
                // An unchanged periodic poll isn't user work. It still blocks
                // installation while in flight, as does any unconfirmed result.
                if outcome.phase != Phase::Quiet
                    || state.status.phase != Phase::Quiet
                    || check.ticket.is_some()
                {
                    crate::updates::activity(&app);
                }
                let (changed, retired) = state.update_offer(&check, &mut outcome);
                let unused = outcome.offer.take();
                let keep_cache = matches!(outcome.phase, Phase::Quiet | Phase::Pending)
                    && state.generation == check.generation
                    && !state.paused
                    && !state.interrupted;
                (
                    state.finish(check, outcome),
                    changed,
                    retired,
                    unused,
                    keep_cache,
                )
            };
            cache = candidate;
            if !keep_observed {
                cache.observed = None;
            }
            if !keep_cache {
                if !blocked {
                    cache.events = None;
                }
                cache.log = None;
                cache.idle = None;
            }
            local_checked = if keep_cache { next_local_check } else { None };
            if let Some(status) = snapshot {
                emit(&app, &task, status);
            }
            if offer_changed {
                conflict::emit(&app, &task);
            }
            if retired_offer.is_some() || unused_offer.is_some() {
                tauri::async_runtime::spawn_blocking(move || drop((retired_offer, unused_offer)));
            }
            if local_checked.is_some() {
                if !local_only {
                    let connected = cache.events.as_ref().is_some_and(Subscription::connected);
                    remote.schedule(connected, scan == Scan::Full, &mut rand::thread_rng());
                }
                remote.remaining().min(local_check_remaining(local_checked))
            } else {
                remote = RemoteTimer::default();
                interval
            }
        } else {
            remote = RemoteTimer::default();
            cache.idle = None;
            cache.log = None;
            cache.events = None;
            local_checked = None;
            RETRY_INTERVAL
        };
        wake = wait_for_cycle(
            &task.cancel,
            &task.wake,
            task.authorization.sync_change(),
            task.status().map(|status| status.phase),
            interval,
            cache.events.as_mut().map(|sub| &mut sub.live),
        )
        .await;
        if wake == Wake::Cancelled {
            break;
        }
    }
    tauri::async_runtime::spawn_blocking(move || drop(cache));
    if let Some(offer) = task
        .state
        .lock()
        .ok()
        .and_then(|mut state| state.offer.take())
    {
        tauri::async_runtime::spawn_blocking(move || drop(offer));
    }
    if let Some(sessions) = app.try_state::<Sessions>()
        && let Ok(mut tasks) = sessions.tasks.lock()
        && tasks
            .get(&task.scope)
            .is_some_and(|current| Arc::ptr_eq(&task, current))
    {
        tasks.remove(&task.scope);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Wake {
    Cancelled,
    Local,
    Hint,
    Timer,
}

async fn wait_for_cycle(
    cancel: &CancellationToken,
    request: &Notify,
    checkpoint: &Notify,
    phase: Option<Phase>,
    interval: Duration,
    events: Option<&mut tokio::sync::watch::Receiver<bool>>,
) -> Wake {
    tokio::select! { biased;
        _ = cancel.cancelled() => Wake::Cancelled,
        _ = request.notified() => Wake::Local,
        _ = checkpoint.notified(), if matches!(phase, Some(Phase::Quiet | Phase::Checking)) => Wake::Local,
        Some(()) = async {
            let listener = events?;
            // Refusals before readiness must respect the polling deadline.
            (listener.changed().await.is_ok() || *listener.borrow()).then_some(())
        }, if phase.is_some_and(|p| p == Phase::Quiet || p.waits_for_new_revision()) => {
            #[cfg(sync_smoke)]
            crate::native_smoke::sync::returning_trace("sync-returning-exchange-event");
            Wake::Hint
        },
        _ = tokio::time::sleep(interval) => Wake::Timer,
    }
}

#[derive(Default)]
struct RemoteTimer {
    due: Option<Instant>,
    backoff: u32,
}

impl RemoteTimer {
    fn schedule(&mut self, connected: bool, reset: bool, rng: &mut impl Rng) {
        if connected || reset {
            self.backoff = 0;
        }
        let delay = if connected {
            Duration::from_secs(120)
        } else {
            let base = REMOTE_INTERVAL * (1 << self.backoff);
            self.backoff = (self.backoff + 1).min(2);
            base + rng.gen_range(Duration::ZERO..base / 4)
        };
        self.due = Some(Instant::now() + delay);
    }

    fn remaining(&self) -> Duration {
        self.due.map_or(Duration::ZERO, |due| {
            due.saturating_duration_since(Instant::now())
        })
    }

    fn scan(&self, wake: Wake, last_local: Option<Instant>) -> Scan {
        if last_local.is_none() || wake == Wake::Local {
            return Scan::Full;
        }
        if wake != Wake::Hint && !self.remaining().is_zero() {
            Scan::Local
        } else if local_check_remaining(last_local).is_zero() {
            Scan::Both
        } else {
            Scan::Remote
        }
    }
}

fn local_check_remaining(last: Option<Instant>) -> Duration {
    last.map_or(Duration::ZERO, |last| {
        QUIET_INTERVAL.saturating_sub(last.elapsed())
    })
}

async fn check_cycle<R: Runtime>(
    app: &AppHandle<R>,
    task: &Task,
    cache: &mut Caches,
    check: Check,
    lease: Arc<File>,
    scan: Scan,
) -> Outcome {
    let started = Instant::now();
    let first = cycle(app, task, cache, check, lease.clone(), scan).await;
    let Some(failure) = first.failure else {
        return first;
    };
    let retrying = (matches!(
        first.phase,
        Phase::Unavailable | Phase::Checking | Phase::ConnectionFailed
    ) && failure.retryable)
        .then(|| task.state.lock().ok()?.retrying(check))
        .flatten();
    diagnostics::record(
        app,
        check,
        Some(failure),
        started.elapsed(),
        1,
        retrying.is_some(),
    );
    let Some(status) = retrying else { return first };
    emit(app, task, status);
    tokio::time::sleep(QUICK_RETRY_DELAY).await;
    if !task.state.lock().is_ok_and(|state| state.accepts(check)) {
        return first;
    }
    let started = Instant::now();
    let second = cycle(app, task, cache, check, lease, first.retry_scan()).await;
    if second.probe != Probe::Unchanged {
        diagnostics::record(app, check, second.failure, started.elapsed(), 2, false);
    }
    second
}

#[derive(PartialEq, Eq)]
enum Probe {
    None,
    Unchanged,
    Failed,
}

struct Outcome {
    phase: Phase,
    checked_local: bool,
    local_only: bool,
    probe: Probe,
    reason: Option<PreviousReason>,
    failure: Option<Failure>,
    at: Option<u64>,
    cursor_checked: bool,
    pending: bool,
    interrupted: bool,
    offer: Option<Arc<Offer>>,
    preserved_files: Vec<PreservedChange>,
    interval: Duration,
}

impl Outcome {
    fn new(phase: Phase) -> Self {
        Self {
            phase,
            checked_local: false,
            local_only: false,
            probe: Probe::None,
            reason: None,
            failure: None,
            at: None,
            cursor_checked: false,
            pending: phase == Phase::Pending || phase.needs_resolution(),
            interrupted: false,
            offer: None,
            preserved_files: vec![],
            interval: if matches!(phase, Phase::Quiet | Phase::Checking) {
                QUIET_INTERVAL
            } else {
                RETRY_INTERVAL
            },
        }
    }

    fn local_checkpoint(&self, previous: Option<Instant>) -> Option<Instant> {
        // Only a quiet exchange can authorize a remote-only poll. A successful
        // write may have left another local change waiting for publication.
        if self.phase != Phase::Quiet {
            None
        } else if self.checked_local {
            Some(Instant::now())
        } else {
            previous
        }
    }

    fn progress(check: Check) -> Self {
        // A merge, publication and final local check can take separate passes.
        // Yield between successful pairs without applying the failure backoff.
        Self {
            interval: if check.follow_up {
                REMOTE_INTERVAL
            } else {
                Duration::ZERO
            },
            ..Self::new(Phase::Pending)
        }
    }

    fn reconcile(
        offer: Option<Arc<Offer>>,
        local: situate_core::sync_reconciliation::OwnerStates,
        remote: situate_core::sync_reconciliation::OwnerStates,
    ) -> Self {
        let phase = if offer.is_some() {
            Phase::ReconciliationRequired
        } else {
            match (
                local.plugins != remote.plugins,
                local.conversations != remote.conversations,
            ) {
                (true, true) => Phase::MixedChangesBlocked,
                (true, false) => Phase::PluginsBlocked,
                (false, true) => Phase::ConversationsBlocked,
                (false, false) => Phase::MergeBlocked,
            }
        };
        Self {
            offer,
            ..Self::new(phase)
        }
    }

    fn retry_scan(&self) -> Scan {
        if self.probe == Probe::Failed {
            Scan::Blocked
        } else {
            Scan::Full
        }
    }

    fn exchange_error(error: &ExchangeError) -> Self {
        let mut outcome = Self::failed(Failure::exchange(error));
        outcome.interrupted = matches!(error, ExchangeError::ApplyInterrupted);
        if matches!(error, ExchangeError::BlockedProbe(_))
            && matches!(
                outcome.phase,
                Phase::ConnectionFailed | Phase::Unavailable | Phase::Checking
            )
        {
            outcome.probe = Probe::Failed;
        }
        outcome
    }

    fn failed(failure: Failure) -> Self {
        Self {
            reason: failure.reason,
            failure: Some(failure),
            ..Self::new(failure.phase)
        }
    }

    fn observe_durable_state(
        &mut self,
        pending: std::io::Result<bool>,
        cursor: std::io::Result<Option<u64>>,
    ) {
        if matches!(pending, Ok(true)) {
            self.pending = true;
            if self.phase == Phase::Quiet {
                self.phase = Phase::Pending;
                self.interval = RETRY_INTERVAL;
            }
        } else if self.phase == Phase::Quiet
            && let Some(error) = pending.as_ref().err().or_else(|| cursor.as_ref().err())
        {
            let kind = if pending.as_ref().is_err_and(is_storage_full)
                || cursor.as_ref().is_err_and(is_storage_full)
            {
                ErrorKind::StorageFull
            } else {
                error.kind()
            };
            let failure = Failure::io("sync_checkpoint", kind);
            self.phase = failure.phase;
            self.failure = Some(failure);
            self.interval = RETRY_INTERVAL;
        }
        self.cursor_checked = !cursor
            .as_ref()
            .is_err_and(|error| error.kind() == ErrorKind::WouldBlock);
        self.at = cursor.ok().flatten();
    }
}

async fn cycle<R: Runtime>(
    app: &AppHandle<R>,
    task: &Task,
    cache: &mut Caches,
    check: Check,
    lease: Arc<File>,
    scan: Scan,
) -> Outcome {
    let data = task.binding.data();
    if let Err(failure) = check_admission(app, task) {
        *cache = Caches::default();
        return Outcome::failed(failure);
    }
    let scope = task.binding.scope();
    if proof::confirmed(
        &VAULT,
        data,
        AccountScope {
            service: scope.service,
            account: scope.account,
        },
    ) {
        *cache = Caches::default();
        return Outcome {
            reason: Some(PreviousReason::AccountDeleted),
            ..Outcome::new(Phase::Unavailable)
        };
    }
    let contact = contact(app, task);
    let locator = contact.as_ref().ok().map(|(_, locator)| *locator);
    let result = match contact {
        Ok((records, account_locator)) => {
            let workspaces = app.state::<Workspaces>();
            let quit = || {
                task.cancel.is_cancelled()
                    || task.paused()
                    || crate::lifecycle::quit_pending(app)
                    || crate::recovery::admission_held(app, Some(&task.scope))
            };
            run(
                records.with_binding_lease(lease),
                &task.binding,
                OpenSession {
                    workspaces: &workspaces,
                    window: &task.window,
                    authorization: &task.authorization,
                    quit_pending: &quit,
                },
                situate_core::application_version(),
                Poll {
                    cache,
                    account_locator,
                    scan,
                    manual: check.ticket.is_some(),
                    pending_work: &|| {
                        crate::updates::activity(app);
                        let snapshot = task.state.lock().ok().and_then(|mut state| {
                            if state.status.known_pending {
                                return None;
                            }
                            state.status.known_pending = true;
                            Some(state.status)
                        });
                        if let Some(status) = snapshot {
                            emit(app, task, status);
                        }
                    },
                },
            )
            .await
            .map_err(|error| {
                #[cfg(sync_smoke)]
                trace_returning_exchange_error(&error);
                Outcome::exchange_error(&error)
            })
        }
        Err(failure) => Err(Outcome::failed(failure)),
    };
    let published = matches!(&result, Ok(Exchange::Published));
    let mut outcome = match result {
        Ok(Exchange::Unchanged) => Outcome {
            checked_local: true,
            ..Outcome::new(Phase::Quiet)
        },
        Ok(Exchange::RemoteCurrent) => Outcome::new(Phase::Quiet),
        Ok(Exchange::BlockedUnchanged) => Outcome {
            probe: Probe::Unchanged,
            ..Outcome::new(
                check
                    .blocked_phase
                    .expect("blocked probe requires an incompatible revision"),
            )
        },
        Ok(Exchange::LocalCurrent) => Outcome {
            checked_local: true,
            local_only: true,
            ..Outcome::new(Phase::Quiet)
        },
        Ok(Exchange::Reconcile(inputs)) => {
            let local = inputs.local_domains;
            let remote = inputs.incoming_head.domains;
            Outcome::reconcile(Offer::stage(task, inputs), local, remote)
        }
        Ok(Exchange::PendingMutation) => Outcome::new(Phase::Pending),
        Ok(Exchange::Resolved(preserved_files)) => Outcome {
            preserved_files,
            ..Outcome::progress(check)
        },
        Ok(change @ (Exchange::ConversationIntegrated | Exchange::ConversationForked { .. })) => {
            if admits(app, task, false) {
                app.state::<crate::ai_conversations::Conversations>()
                    .retained_histories_changed(&task.authorization);
                let _ = app.emit_to(
                    task.window.as_str(),
                    "ai-conversations-changed",
                    &task.scope,
                );
            }
            let mut outcome = Outcome::progress(check);
            if let Exchange::ConversationForked { id, title } = change {
                outcome
                    .preserved_files
                    .push(PreservedChange::Conversation { copy: id, title });
            }
            outcome
        }
        Ok(Exchange::ReadsIntegrated) => {
            if admits(app, task, false) {
                let _ = app.emit_to(
                    task.window.as_str(),
                    "ai-conversations-changed",
                    &task.scope,
                );
            }
            Outcome::progress(check)
        }
        Ok(Exchange::SettingsIntegrated) => {
            if admits(app, task, false) {
                let _ = app.emit_to(
                    task.window.as_str(),
                    "keyboard-shortcuts-changed",
                    &task.scope,
                );
            }
            Outcome::progress(check)
        }
        Ok(
            ref change @ (Exchange::PluginIntegrated { ref id }
            | Exchange::PluginCopied { ref id, .. }),
        ) => {
            if admits(app, task, false) {
                let _ = app.emit_to(
                    task.window.as_str(),
                    "plugin-executor-updated",
                    serde_json::json!({"scope": task.scope, "pluginIds": [id], "inventoryOnly": true}),
                );
                let _ = app.emit_to(
                    task.window.as_str(),
                    "plug-in-schedules-changed",
                    &task.scope,
                );
            }
            let mut outcome = Outcome::progress(check);
            if let Exchange::PluginCopied { copies, .. } = change {
                outcome.preserved_files.clone_from(copies);
            }
            outcome
        }
        Ok(Exchange::Integrated | Exchange::Published) => Outcome::progress(check),
        Ok(Exchange::RemoteAdvanced) => Outcome {
            interval: Duration::ZERO,
            ..Outcome::new(Phase::Pending)
        },
        Err(outcome) => outcome,
    };
    let target = target(&task.binding);
    let pending = MutationJournal::open(data, target.binding)
        .and_then(|journal| journal.pending())
        .map(|pending| pending.is_some());
    let cursor = Store::acquire(data, target.pin_scope()).and_then(|store| store.load());
    if cache.log.as_ref().is_some_and(|cache| {
        cursor
            .as_ref()
            .is_ok_and(|state| !cache.matches_cursor(state))
    }) {
        outcome = Outcome::failed(Failure::new("sync_checkpoint", "client_mismatch"));
    }
    outcome.observe_durable_state(pending, cursor.map(|state| state.integrated_at));
    if (outcome.phase == Phase::Quiet || outcome.phase.waits_for_new_revision())
        && let Some(locator) = locator
        && let Some(client) = &app.state::<Service>().client
    {
        app.state::<Sessions>()
            .subscribe_if_active(&task.cancel, || {
                client.subscribe(data, locator, Arc::new(VAULT), &mut cache.events);
            });
    }
    if outcome.phase != Phase::Quiet && !(published && outcome.phase == Phase::Pending) {
        cache.log = None;
    }
    outcome
}

fn check_admission<R: Runtime>(app: &AppHandle<R>, task: &Task) -> Result<(), Failure> {
    match crate::sync_pilot::preference(task.binding.data(), None) {
        Ok(true) if admits(app, task, true) => Ok(()),
        Ok(_) => Err(Failure::new("sync_admission", "cancelled")),
        Err(error) => Err(Failure::io("sync_admission", error.kind())),
    }
}

fn contact<'a, R: Runtime>(
    app: &'a AppHandle<R>,
    task: &Task,
) -> Result<(Records<'a>, [u8; 32]), Failure> {
    let client = app
        .state::<Service>()
        .inner()
        .client
        .as_deref()
        .ok_or(Failure::new("sync_session", "configuration"))?;
    let binding = &task.binding;
    let locator = account::read(binding.data(), binding.scope(), binding.actor())
        .map_err(|_| Failure::new("sync_account_locator", "io"))?
        .ok_or(
            Failure::new("sync_account_locator", "not_found").with_phase(Phase::SignInRequired),
        )?;
    client
        .records_by_locator(binding.data(), Arc::new(VAULT), locator)
        .map(|records| (records, locator))
        .map_err(|_| Failure::new("sync_session", "io"))
}

#[cfg(sync_smoke)]
fn trace_returning_exchange_error(error: &ExchangeError) {
    let stage = match error {
        _ if Failure::exchange(error).phase == Phase::LocalStorageFull => {
            "sync-returning-exchange-storage-full"
        }
        ExchangeError::Storage(_) => "sync-returning-exchange-storage",
        ExchangeError::Capture(PrepareError::SourceBusy) => "sync-returning-exchange-source-busy",
        ExchangeError::Capture(PrepareError::SourceChanged) => {
            "sync-returning-exchange-source-changed"
        }
        ExchangeError::Capture(_) => "sync-returning-exchange-capture",
        ExchangeError::Records(RecordError::Busy) => "sync-returning-exchange-busy",
        ExchangeError::Records(_) => "sync-returning-exchange-records",
        ExchangeError::Recovery(_) => "sync-returning-exchange-recovery",
        ExchangeError::Download(DownloadError::Transport(RecordError::ReadFailed)) => {
            "sync-returning-exchange-download-read"
        }
        ExchangeError::Download(DownloadError::Transport(RecordError::Busy)) => {
            "sync-returning-exchange-download-busy"
        }
        ExchangeError::Download(DownloadError::Transport(RecordError::Rejected(status)))
            if *status == reqwest::StatusCode::NOT_FOUND =>
        {
            "sync-returning-exchange-download-missing"
        }
        ExchangeError::Download(DownloadError::Transport(_)) => {
            "sync-returning-exchange-download-transport"
        }
        ExchangeError::Download(
            DownloadError::Staging(_) | DownloadError::Assembly(AssemblyError::Staging(_)),
        ) => "sync-returning-exchange-download-staging",
        ExchangeError::Download(DownloadError::Assembly(_)) => {
            "sync-returning-exchange-download-assembly"
        }
        ExchangeError::Download(_) => "sync-returning-exchange-download-inventory",
        ExchangeError::Reconstruction(_) => "sync-returning-exchange-reconstruction",
        ExchangeError::Closed => "sync-returning-exchange-closed",
        _ => "sync-returning-exchange-other",
    };
    crate::native_smoke::sync::returning_trace(stage);
}

fn is_storage_full(error: &io::Error) -> bool {
    error.kind() == ErrorKind::StorageFull
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classify(error: &ExchangeError) -> Phase {
        Failure::exchange(error).phase
    }

    fn access_reason(error: &ExchangeError) -> Option<PreviousReason> {
        Failure::exchange(error).reason
    }

    #[tokio::test(start_paused = true)]
    async fn disabling_sync_interrupts_exchanges_and_blocks_late_subscriptions() {
        let sessions = Sessions::default();
        let running = sessions.exchange_token();
        let starting = sessions.exchange_token();
        let exchange = run_exchange(&running, tokio::time::sleep(QUIET_INTERVAL));
        let disable = async {
            tokio::task::yield_now().await;
            sessions.disable();
        };
        let (result, ()) = tokio::join!(biased; exchange, disable);
        assert!(result.is_none());
        assert!(starting.is_cancelled());
        let next = sessions.exchange_token();
        sessions.subscribe_if_active(&running, || panic!("stale subscription"));
        let mut subscribed = false;
        sessions.subscribe_if_active(&next, || subscribed = true);
        assert!(subscribed);
    }

    #[tokio::test(start_paused = true)]
    async fn checkpoint_wakes_a_waiting_local_check_without_a_delay() {
        let cancel = CancellationToken::new();
        let request = Notify::new();
        let checkpoint = Notify::new();
        let wait = wait_for_cycle(
            &cancel,
            &request,
            &checkpoint,
            Some(Phase::Quiet),
            REMOTE_INTERVAL,
            None,
        );
        tokio::pin!(wait);
        assert!(futures_util::poll!(&mut wait).is_pending());
        let start = tokio::time::Instant::now();
        checkpoint.notify_one();
        assert_eq!(wait.await, Wake::Local);
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn checkpoints_during_a_check_coalesce_without_losing_a_concurrent_request() {
        let cancel = CancellationToken::new();
        let request = Notify::new();
        let checkpoint = Notify::new();
        let wait = |phase| {
            wait_for_cycle(
                &cancel,
                &request,
                &checkpoint,
                Some(phase),
                REMOTE_INTERVAL,
                None,
            )
        };
        checkpoint.notify_one();
        checkpoint.notify_one();
        request.notify_one();
        let start = tokio::time::Instant::now();
        assert_eq!(wait(Phase::Checking).await, Wake::Local);
        assert_eq!(wait(Phase::Checking).await, Wake::Local);
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert_eq!(wait(Phase::Quiet).await, Wake::Timer);
        assert_eq!(start.elapsed(), REMOTE_INTERVAL);
    }

    #[tokio::test(start_paused = true)]
    async fn checkpoints_do_not_bypass_retry_backoff_or_cancellation() {
        let cancel = CancellationToken::new();
        let request = Notify::new();
        let checkpoint = Notify::new();
        let wait = |phase| {
            wait_for_cycle(
                &cancel,
                &request,
                &checkpoint,
                Some(phase),
                RETRY_INTERVAL,
                None,
            )
        };
        checkpoint.notify_one();
        let start = tokio::time::Instant::now();
        assert_eq!(wait(Phase::Unavailable).await, Wake::Timer);
        assert_eq!(start.elapsed(), RETRY_INTERVAL);
        assert_eq!(wait(Phase::Quiet).await, Wake::Local);
        checkpoint.notify_one();
        request.notify_one();
        cancel.cancel();
        assert_eq!(wait(Phase::Quiet).await, Wake::Cancelled);
    }

    #[tokio::test(start_paused = true)]
    async fn a_remote_hint_wakes_a_quiet_exchange_without_consuming_a_save() {
        let cancel = CancellationToken::new();
        let request = Notify::new();
        let checkpoint = Notify::new();
        let (events, mut listener) = tokio::sync::watch::channel(true);
        let start = tokio::time::Instant::now();
        events.send_replace(true);
        checkpoint.notify_one();
        let mut next = async || {
            wait_for_cycle(
                &cancel,
                &request,
                &checkpoint,
                Some(Phase::Quiet),
                QUIET_INTERVAL,
                Some(&mut listener),
            )
            .await
        };
        assert_eq!(next().await, Wake::Local);
        assert_eq!(next().await, Wake::Hint);
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert_eq!(next().await, Wake::Timer);
        assert_eq!(start.elapsed(), QUIET_INTERVAL);
    }

    #[tokio::test(start_paused = true)]
    async fn local_scans_do_not_postpone_a_lost_hint_or_a_fallback_poll() {
        use rand::{SeedableRng, rngs::StdRng};
        let mut rng = StdRng::seed_from_u64(42);
        for connected in [true, false] {
            let start = Instant::now();
            let mut last = Some(start);
            let mut timer = RemoteTimer::default();
            let mut polls = vec![];
            let mut scans = 0;
            timer.schedule(connected, true, &mut rng);
            assert_eq!(timer.scan(Wake::Hint, last), Scan::Remote);
            assert_eq!(timer.scan(Wake::Local, last), Scan::Full);
            while start.elapsed() < Duration::from_secs(120) {
                let wait = timer.remaining().min(local_check_remaining(last));
                tokio::time::advance(wait).await;
                let scan = timer.scan(Wake::Timer, last);
                if scan != Scan::Remote {
                    scans += 1;
                    last = Some(Instant::now());
                }
                if scan != Scan::Local {
                    polls.push(start.elapsed());
                    timer.schedule(connected, false, &mut rng);
                }
            }
            assert_eq!(scans, 8);
            if connected {
                assert_eq!(polls, [Duration::from_secs(120)]);
            } else {
                assert_eq!(polls.len(), 9);
                let mut previous = Duration::ZERO;
                for (poll, min) in polls
                    .into_iter()
                    .zip([3, 6].into_iter().chain(std::iter::repeat(12)))
                {
                    let delay = poll - previous;
                    let base = Duration::from_secs(min);
                    assert!(delay > base && delay < base + base / 4);
                    assert!(delay < Duration::from_secs(15));
                    previous = poll;
                }
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_check_does_not_restart_the_other_deadline() {
        use rand::{SeedableRng, rngs::StdRng};
        let mut rng = StdRng::seed_from_u64(42);
        let mut timer = RemoteTimer::default();
        let last = Some(Instant::now());
        timer.schedule(false, true, &mut rng);
        tokio::time::advance(timer.remaining()).await;
        assert_eq!(timer.scan(Wake::Timer, last), Scan::Remote);

        tokio::time::advance(Duration::from_secs(16)).await;
        let last = Outcome::new(Phase::Quiet).local_checkpoint(last);
        timer.schedule(false, false, &mut rng);
        assert!(local_check_remaining(last).is_zero());
        assert_eq!(timer.scan(Wake::Timer, last), Scan::Local);

        tokio::time::advance(Duration::from_secs(8)).await;
        let local = Outcome {
            checked_local: true,
            local_only: true,
            ..Outcome::new(Phase::Quiet)
        };
        assert!(timer.remaining().is_zero());
        assert_eq!(
            timer.scan(Wake::Timer, local.local_checkpoint(last)),
            Scan::Remote
        );
    }

    #[tokio::test(start_paused = true)]
    async fn refusal_of_the_optional_stream_cannot_start_a_reconnect_loop() {
        let (events, mut listener) = tokio::sync::watch::channel(false);
        drop(events);
        let start = tokio::time::Instant::now();
        let wake = wait_for_cycle(
            &CancellationToken::new(),
            &Notify::new(),
            &Notify::new(),
            Some(Phase::Quiet),
            REMOTE_INTERVAL,
            Some(&mut listener),
        )
        .await;
        assert_eq!(wake, Wake::Timer);
        assert_eq!(start.elapsed(), REMOTE_INTERVAL);
    }

    #[test]
    fn typed_access_reasons_require_owner_or_copy_access_evidence() {
        use super::super::{check_owner, member_access_error};
        use crate::sync_account::recovery::RecoveryTarget;
        use reqwest::StatusCode;
        use situate_sync_protocol::{Scope, SessionIdentity, UuidV4};

        let id = || UuidV4::from_bytes(*Uuid::new_v4().as_bytes()).unwrap();
        let owner = SessionIdentity {
            account: id(),
            device: id(),
        };
        let target = RecoveryTarget {
            binding: Uuid::new_v4(),
            scope: Scope {
                service: [2; 32],
                account: owner.account,
                copy: id(),
            },
            device: owner.device,
            returning: true,
        };
        assert!(check_owner(target, owner).is_ok());
        let other_account = check_owner(
            target,
            SessionIdentity {
                account: id(),
                ..owner
            },
        )
        .unwrap_err();
        assert_eq!(
            access_reason(&other_account),
            Some(PreviousReason::AccountChanged)
        );
        let other_device = check_owner(
            target,
            SessionIdentity {
                device: id(),
                ..owner
            },
        )
        .unwrap_err();
        assert_eq!(access_reason(&other_device), None);

        for status in [StatusCode::FORBIDDEN, StatusCode::NOT_FOUND] {
            let rejected = RecordError::Rejected(status);
            let access = member_access_error(RecoveryError::Transport(rejected));
            assert_eq!(access_reason(&access), Some(PreviousReason::AccessUnknown));
            assert_eq!(access_reason(&ExchangeError::Records(rejected)), None);
        }
        for (error, phase) in [
            (RecordError::Busy, Phase::Checking),
            (RecordError::ReadFailed, Phase::Unavailable),
            (RecordError::ReadTimeout, Phase::ConnectionFailed),
            (
                RecordError::Rejected(StatusCode::UNAUTHORIZED),
                Phase::SignInRequired,
            ),
        ] {
            let access = member_access_error(RecoveryError::Transport(error));
            assert_eq!(access_reason(&access), None);
            assert!(classify(&access) == phase);
        }
    }

    #[test]
    fn retirement_requires_the_current_typed_reason_not_a_stale_or_generic_block() {
        use PreviousReason::{AccessUnknown, AccountChanged, AccountDeleted, ServiceChanged};

        let mut state = State::new(Uuid::new_v4(), false);
        assert!(!state.status.allows_retirement(AccessUnknown));
        let check = state.begin().unwrap();
        state
            .finish(
                check,
                Outcome {
                    reason: Some(AccessUnknown),
                    ..Outcome::new(Phase::Unavailable)
                },
            )
            .unwrap();
        assert!(state.status.allows_retirement(AccessUnknown));
        assert!(!state.status.allows_retirement(ServiceChanged));
        assert!(!state.status.allows_retirement(AccountChanged));
        for phase in [Phase::Unavailable, Phase::SignInRequired] {
            let check = state.begin().unwrap();
            state.finish(check, Outcome::new(phase)).unwrap();
            assert!(!state.status.allows_retirement(AccessUnknown));
        }
        let check = state.begin().unwrap();
        state
            .finish(
                check,
                Outcome {
                    reason: Some(AccountDeleted),
                    ..Outcome::new(Phase::Unavailable)
                },
            )
            .unwrap();
        assert!(!state.status.allows_retirement(AccessUnknown));
        assert!(state.status.allows_retirement(AccountDeleted));
    }

    #[test]
    fn an_explicit_check_can_clear_a_typed_access_block_without_rebinding() {
        let binding = Uuid::new_v4();
        let mut state = State::new(binding, false);
        let check = state.begin().unwrap();
        let blocked = state
            .finish(
                check,
                Outcome {
                    reason: Some(PreviousReason::AccessUnknown),
                    ..Outcome::new(Phase::Unavailable)
                },
            )
            .unwrap();
        let json = serde_json::to_value(blocked).unwrap();
        assert_eq!(json["bindingId"], serde_json::json!(binding));
        assert_eq!(json["phase"], "unavailable");
        assert_eq!(json["reason"], "accessUnknown");
        let requested = state.request(false, false).unwrap();
        assert!(requested.phase == Phase::Checking && requested.reason.is_none());
        let check = state.begin().unwrap();
        let linked = state.finish(check, Outcome::new(Phase::Quiet)).unwrap();
        let json = serde_json::to_value(linked).unwrap();
        assert_eq!(json["bindingId"], serde_json::json!(binding));
        assert_eq!(json["phase"], "quiet");
        assert!(json.get("reason").is_none());
    }

    #[test]
    fn sync_distinguishes_unreadable_plugins_from_required_updates_and_other_failures() {
        use situate_core::plugins::PluginError;

        let incoming = |error| {
            ExchangeError::Reconstruction(ReconstructionError::Content(ContentError::Io(error)))
        };
        let manifest = incoming(io::Error::other(PluginError::InvalidManifest));
        assert_eq!(
            serde_json::to_value(classify(&manifest)).unwrap(),
            "pluginManifestUnreadable"
        );
        let update = || {
            let error = situate_migrations::validate_portable_bootstrap(
                br#"{"minimumAppVersion":"2026.12.42","minimumReaderEpoch":4,"lastAppliedMigration":4}"#,
                Some("0.1.6"),
            )
            .unwrap_err();
            io::Error::new(ErrorKind::InvalidData, error)
        };
        for error in [
            ExchangeError::Storage(update()),
            ExchangeError::Reconstruction(update().into()),
        ] {
            assert_eq!(
                serde_json::to_value(classify(&error)).unwrap(),
                "updateRequired"
            );
        }
        for error in [
            incoming(io::Error::other(PluginError::ReadFailed)),
            incoming(ErrorKind::InvalidData.into()),
            ExchangeError::Storage(io::Error::other(PluginError::InvalidManifest)),
        ] {
            assert!(classify(&error) == Phase::Unavailable);
        }
    }

    #[test]
    fn only_proven_capacity_errors_mark_the_exchange_as_storage_blocked() {
        let disk_full = || io::Error::from(ErrorKind::StorageFull);
        let cases = [
            (
                ExchangeError::Publication(PublicationError::Rejected(
                    ReservationRejection::Capacity,
                )),
                Phase::ServiceStorageFull,
            ),
            (
                ExchangeError::Publication(PublicationError::Transport(RecordError::Rejected(
                    reqwest::StatusCode::INSUFFICIENT_STORAGE,
                ))),
                Phase::ServiceStorageFull,
            ),
            (
                ExchangeError::Publication(PublicationError::Storage(disk_full())),
                Phase::LocalStorageFull,
            ),
            (
                ExchangeError::Download(DownloadError::Assembly(AssemblyError::Staging(
                    disk_full(),
                ))),
                Phase::LocalStorageFull,
            ),
            (
                ExchangeError::Capture(PrepareError::Capacity),
                Phase::SnapshotTooLarge,
            ),
            (
                ExchangeError::Capture(PrepareError::ProcessingLimit),
                Phase::SnapshotTooLarge,
            ),
            (
                ExchangeError::Publication(PublicationError::Unconfirmed),
                Phase::UploadUnconfirmed,
            ),
            (
                ExchangeError::Capture(PrepareError::Storage(ErrorKind::FileTooLarge.into())),
                Phase::Unavailable,
            ),
        ];
        for (error, phase) in cases {
            assert!(classify(&error) == phase, "unexpected phase for {error:?}");
        }
    }

    #[test]
    fn a_quiet_phase_does_not_hide_an_active_poll_or_block_a_completed_manual_check() {
        let mut state = State::new(Uuid::new_v4(), false);
        state.request(false, false).unwrap();
        let manual = state.begin().unwrap();
        state.finish(manual, Outcome::new(Phase::Quiet));
        assert!(state.idle_for_update());
        let poll = state.begin().unwrap();
        assert!(state.status.phase == Phase::Quiet);
        assert!(!state.idle_for_update());
        state.finish(poll, Outcome::new(Phase::Pending));
        assert!(!state.idle_for_update());
        state.request(true, false).unwrap();
        assert!(!state.idle_for_update());
    }

    #[test]
    fn unchanged_block_keeps_the_failure_count_and_ticket_but_manual_checks_run_in_full() {
        let mut state = State::new(Uuid::new_v4(), false);
        state.status.last_integrated_at = Some(42);
        let ticket = state.request(false, false).unwrap().check_id;
        let check = state.begin().unwrap();
        let failure =
            Failure::new("sync_reconstruct", "update_required").with_phase(Phase::UpdateRequired);
        let before = state.finish(check, Outcome::failed(failure)).unwrap();
        let probe = state.begin().unwrap();
        assert!(probe.blocked_phase == Some(Phase::UpdateRequired));
        assert_eq!(probe.ticket, ticket);
        assert!(
            state
                .finish(
                    probe,
                    Outcome {
                        probe: Probe::Unchanged,
                        ..Outcome::new(Phase::UpdateRequired)
                    }
                )
                .is_none()
        );
        assert!(state.status == before);
        assert_eq!(state.requested, ticket);
        let manual = state.request(false, false).unwrap().check_id;
        let retry = state.begin().unwrap();
        assert!(retry.blocked_phase.is_none());
        assert_ne!(ticket, manual);
        let status = state.finish(retry, Outcome::new(Phase::Quiet)).unwrap();
        assert_eq!(status.check_id, manual);
        assert!(status.problem.is_none());
    }

    #[test]
    fn a_timed_out_tip_check_does_not_forget_the_incompatible_revision() {
        let mut state = State::new(Uuid::new_v4(), false);
        state.status.last_integrated_at = Some(42);
        state.request(false, false).unwrap();
        let check = state.begin().unwrap();
        let failure = Failure::new("sync_reconstruct", "invalid_plugin_manifest")
            .with_phase(Phase::PluginManifestUnreadable);
        let blocked = state.finish(check, Outcome::failed(failure)).unwrap();
        let timeout =
            || Outcome::exchange_error(&ExchangeError::BlockedProbe(RecordError::ReadTimeout));
        let unchanged = || Outcome {
            probe: Probe::Unchanged,
            ..Outcome::new(Phase::PluginManifestUnreadable)
        };

        let quick = state.begin().unwrap();
        assert_eq!(timeout().retry_scan(), Scan::Blocked);
        assert!(state.retrying(quick).unwrap() == blocked);
        assert!(state.finish(quick, unchanged()).is_none());
        assert!(state.status == blocked);

        let offline = state.begin().unwrap();
        state.retrying(offline).unwrap();
        let disconnected = state.finish(offline, timeout()).unwrap();
        assert!(disconnected.phase == Phase::ConnectionFailed);
        assert_eq!(disconnected.last_integrated_at, Some(42));
        let later = state.begin().unwrap();
        assert!(later.blocked_phase == Some(Phase::PluginManifestUnreadable));
        assert!(state.finish(later, unchanged()).unwrap() == blocked);

        let changed = state.begin().unwrap();
        let download = Outcome::exchange_error(&ExchangeError::Download(DownloadError::Transport(
            RecordError::ReadTimeout,
        )));
        assert_eq!(download.retry_scan(), Scan::Full);
        state.finish(changed, download).unwrap();
        assert!(state.begin().unwrap().blocked_phase.is_none());
    }

    #[test]
    fn automatic_retries_keep_the_visible_problem_until_the_next_result() {
        let mut state = State::new(Uuid::new_v4(), false);
        let check = state.begin().unwrap();
        let offline =
            || Outcome::exchange_error(&ExchangeError::Records(RecordError::ReadConnectionFailed));
        let before = state.finish(check, offline()).unwrap();
        let retry = state.begin().unwrap();
        assert!(state.retrying(retry).unwrap() == before);
        let after = state.finish(retry, offline()).unwrap();
        let details = |status: Status| serde_json::to_value(status.problem.unwrap()).unwrap();
        assert_eq!(details(before)["id"], details(after)["id"]);
        assert_eq!(details(after)["failedChecks"], 2);
        let manual = state.request(false, false).unwrap();
        assert!(manual.problem.is_none() && manual.phase == Phase::Checking);
    }

    #[test]
    fn storage_blockage_preserves_pending_work_and_the_last_integration() {
        let mut state = State::new(Uuid::new_v4(), false);
        let ticket = state.request(false, false).unwrap().check_id;
        let check = state.begin().unwrap();
        let mut outcome = Outcome::new(Phase::ServiceStorageFull);
        outcome.observe_durable_state(Ok(true), Ok(Some(111)));
        let status = state.finish(check, outcome).unwrap();
        assert!(status.phase == Phase::ServiceStorageFull);
        assert!(status.known_pending);
        assert_eq!(status.last_integrated_at, Some(111));
        assert_eq!(status.check_id, ticket);
        assert_eq!(state.begin().unwrap().ticket, ticket);
    }

    #[test]
    fn retry_keeps_the_check_and_last_sync_until_a_terminal_result() {
        let mut state = State::new(Uuid::new_v4(), false);
        state.status.last_integrated_at = Some(111);
        let ticket = state.request(false, false).unwrap().check_id;
        let check = state.begin().unwrap();
        let retry = state.retrying(check).unwrap();
        assert!(retry.phase == Phase::Checking);
        assert_eq!(retry.check_id, ticket);
        assert_eq!(retry.last_integrated_at, Some(111));

        let mut failed = Outcome::new(Phase::Quiet);
        failed.observe_durable_state(Ok(false), Err(ErrorKind::WouldBlock.into()));
        let final_status = state.finish(check, failed).unwrap();
        assert!(final_status.phase == Phase::Unavailable);
        assert_eq!(final_status.check_id, ticket);
        assert_eq!(final_status.last_integrated_at, Some(111));

        state.request(true, false).unwrap();
        assert!(state.retrying(check).is_none());
        assert!(state.status.phase == Phase::Paused);
    }

    #[test]
    fn continued_capture_contention_does_not_finish_a_requested_check() {
        let mut state = State::new(Uuid::new_v4(), false);
        state.status.last_integrated_at = Some(111);
        state.status.known_pending = true;
        let ticket = state.request(false, false).unwrap().check_id;
        let check = state.begin().unwrap();
        let phase = classify(&ExchangeError::Capture(PrepareError::SourceBusy));
        let status = state.finish(check, Outcome::new(phase)).unwrap();
        assert!(status.phase == Phase::Checking);
        assert!(status.known_pending);
        assert_eq!(status.last_integrated_at, Some(111));
        assert_eq!(state.begin().unwrap().ticket, ticket);
    }

    #[test]
    fn wait_ignores_checks_started_before_its_ticket_and_retries_with_the_same_ticket() {
        let mut state = State::new(Uuid::new_v4(), false);
        let before = state.begin().unwrap();
        let requested = state.request(false, false).unwrap();
        let ticket = requested.check_id.unwrap();
        assert!(state.finish(before, Outcome::new(Phase::Quiet)).is_none());
        assert!(state.status.phase == Phase::Checking);

        let failed = state.begin().unwrap();
        assert_eq!(failed.ticket, Some(ticket));
        let failure = state
            .finish(failed, Outcome::new(Phase::Unavailable))
            .unwrap();
        assert_eq!(failure.check_id, Some(ticket));
        assert!(!failure.known_pending);

        let published = state.begin().unwrap();
        let checking = state
            .finish(
                published,
                Outcome {
                    interval: Duration::ZERO,
                    at: Some(111),
                    ..Outcome::new(Phase::Pending)
                },
            )
            .unwrap();
        assert!(checking.phase == Phase::Checking);
        assert!(checking.known_pending);
        assert_eq!(checking.check_id, Some(ticket));

        let recapture = state.begin().unwrap();
        assert!(recapture.follow_up);
        let quiet = state.finish(recapture, Outcome::new(Phase::Quiet)).unwrap();
        assert!(quiet.phase == Phase::Quiet);
        assert!(!quiet.known_pending);
        assert_eq!(quiet.check_id, Some(ticket));
        assert_eq!(quiet.last_integrated_at, Some(111));
        assert!(state.begin().unwrap().ticket.is_none());
    }

    #[test]
    fn publication_after_a_merge_requires_another_local_check() {
        let last = Some(Instant::now());
        let probe = Outcome::new(Phase::Quiet);
        assert_eq!(probe.local_checkpoint(last), last);
        let mut state = State::new(Uuid::new_v4(), false);
        let merge = state.begin().unwrap();
        let resolved = Outcome::progress(merge);
        assert_eq!(resolved.local_checkpoint(last), None);
        state.finish(merge, resolved);
        let publish = state.begin().unwrap();
        assert!(publish.follow_up);
        let published = Outcome::progress(publish);
        assert_eq!(published.interval, REMOTE_INTERVAL);
        assert_eq!(published.local_checkpoint(last), None);
    }

    #[test]
    fn receiving_multiple_owners_keeps_the_ticket_without_failure_backoff() {
        let mut state = State::new(Uuid::new_v4(), false);
        let ticket = state.request(false, false).unwrap().check_id;
        let first = state.begin().unwrap();
        let progress = Outcome::progress(first);
        assert!(progress.interval.is_zero());
        let status = state.finish(first, progress).unwrap();
        assert!(status.phase == Phase::Checking && status.known_pending);

        let second = state.begin().unwrap();
        let progress = Outcome::progress(second);
        assert_eq!(progress.interval, REMOTE_INTERVAL);
        let status = state.finish(second, progress).unwrap();
        assert!(status.phase == Phase::Pending && status.known_pending);
        assert_eq!(status.check_id, ticket);
        let next = state.begin().unwrap();
        assert!(!next.follow_up);
        assert_eq!(next.ticket, ticket);
        assert_eq!(Outcome::new(Phase::Pending).interval, RETRY_INTERVAL);
        assert_eq!(Outcome::new(Phase::Unavailable).interval, RETRY_INTERVAL);
    }

    #[test]
    fn pause_revokes_the_wait_ticket_without_discarding_known_work() {
        let mut state = State::new(Uuid::new_v4(), false);
        let old_ticket = state.request(false, false).unwrap().check_id;
        let inflight = state.begin().unwrap();
        let paused = state.request(true, false).unwrap();
        assert!(paused.phase == Phase::Paused);
        assert!(paused.check_id.is_none());
        assert!(
            state
                .finish(inflight, Outcome::new(Phase::Pending))
                .is_none()
        );
        assert!(state.status.known_pending);
        assert!(state.begin().is_none());
        assert!(state.request(false, false).unwrap().phase == Phase::Paused);
        let resumed = state.request(false, true).unwrap();
        assert_ne!(resumed.check_id, old_ticket);
        assert!(resumed.known_pending);
    }

    #[test]
    fn a_new_pending_intent_or_unreadable_proof_prevents_a_quiet_close() {
        let mut state = State::new(Uuid::new_v4(), false);
        let ticket = state.request(false, false).unwrap().check_id;
        let check = state.begin().unwrap();
        let mut outcome = Outcome::new(Phase::Quiet);
        outcome.observe_durable_state(Ok(true), Ok(Some(111)));
        let status = state.finish(check, outcome).unwrap();
        assert!(status.phase == Phase::Pending);
        assert_eq!(status.check_id, ticket);
        assert!(status.known_pending);

        let mut outcome = Outcome::new(Phase::Quiet);
        outcome.observe_durable_state(Ok(false), Err(std::io::ErrorKind::InvalidData.into()));
        let check = state.begin().unwrap();
        let status = state.finish(check, outcome).unwrap();
        assert!(status.phase == Phase::Unavailable);
        assert_eq!(status.check_id, ticket);
        assert!(status.known_pending);
        assert!(status.last_integrated_at.is_none());
    }

    #[test]
    fn missing_comparisons_keep_changes_pending_and_allow_only_a_current_local_exit() {
        use situate_core::sync_reconciliation::OwnerStates;
        let local = OwnerStates::default();
        for (plugins, chats, expected) in [
            (0, 0, Phase::MergeBlocked),
            (1, 0, Phase::PluginsBlocked),
            (0, 1, Phase::ConversationsBlocked),
            (1, 1, Phase::MixedChangesBlocked),
        ] {
            let remote = OwnerStates {
                plugins: [plugins; 32],
                conversations: [chats; 32],
                ..local
            };
            let mut state = State::new(Uuid::new_v4(), false);
            let check = state.begin().unwrap();
            let status = state
                .finish(check, Outcome::reconcile(None, local, remote))
                .unwrap();
            assert!(status.phase == expected && status.known_pending);
            assert!(status.allows_retirement(PreviousReason::SyncBlocked));
            assert!(!status.allows_retirement(PreviousReason::AccessUnknown));
            let checking = state.request(false, false).unwrap();
            assert!(!checking.allows_retirement(PreviousReason::SyncBlocked));
        }
    }

    #[test]
    fn interrupted_apply_halts_the_worker_and_cannot_complete_a_wait() {
        let mut state = State::new(Uuid::new_v4(), false);
        let first = state.begin().unwrap();
        let ticket = state.request(false, false).unwrap().check_id;
        let interrupted = Outcome::exchange_error(&ExchangeError::ApplyInterrupted);
        let status = state.finish(first, interrupted).unwrap();
        assert_eq!(status.check_id, ticket);
        assert!(status.phase == Phase::ApplyInterrupted && status.known_pending);
        assert!(status.allows_retirement(PreviousReason::SyncBlocked));
        assert!(state.begin().is_none());
        assert!(state.request(false, true).unwrap().phase == Phase::ApplyInterrupted);
        assert!(state.begin().is_none());
    }

    #[test]
    fn draft_copies_remain_openable_and_dismissible_across_a_pending_check() {
        let mut state = State::new(Uuid::new_v4(), false);
        let check = state.begin().unwrap();
        let change = PreservedChange::Conversation {
            copy: "draft".into(),
            title: String::new(),
        };
        state.preserve(vec![change.clone()]);
        state.preserve(vec![change.clone()]);
        let id = state.status.conflict_notice_id.unwrap();
        state.finish(check, Outcome::new(Phase::Quiet));
        assert!(state.preserved_files == [change]);
        state.dismiss_conflict_notice(id);
        assert!(state.preserved_files.is_empty());
    }

    #[test]
    fn dismissal_targets_one_notice_even_when_the_same_paths_conflict_again() {
        let mut state = State::new(Uuid::new_v4(), false);
        let resolve = |state: &mut State| {
            let check = state.begin().unwrap();
            let mut outcome = Outcome::new(Phase::Quiet);
            outcome.preserved_files.push(PreservedChange::File {
                primary: "Garden.md".into(),
                copy: "Garden (Conflict copy).md".into(),
            });
            state
                .finish(check, outcome)
                .unwrap()
                .conflict_notice_id
                .unwrap()
        };
        let first = resolve(&mut state);
        let check = state.begin().unwrap();
        state.finish(check, Outcome::new(Phase::Quiet));
        assert_eq!(state.status.conflict_notice_id, Some(first));
        let next = resolve(&mut state);
        assert_ne!(first, next);
        state.dismiss_conflict_notice(first);
        assert_eq!(state.status.conflict_notice_id, Some(next));
        assert_eq!(state.preserved_files.len(), 1);
        let check = state.begin().unwrap();
        state.dismiss_conflict_notice(next);
        assert!(state.accepts(check));
        state.finish(check, Outcome::new(Phase::Quiet));
        assert!(state.preserved_files.is_empty());
        assert_eq!(state.status.conflict_notice_id, None);
        assert!(state.status.phase == Phase::Quiet);
        assert_ne!(resolve(&mut state), next);
    }

    #[test]
    fn event_status_keeps_the_workspace_and_cursor_observation_separate() {
        let id = Uuid::new_v4();
        let mut state = State::new(id, false);
        let ticket = state.request(false, false).unwrap().check_id;
        let check = state.begin().unwrap();
        let status = state
            .finish(check, Outcome::new(Phase::ReconciliationRequired))
            .unwrap();
        let reply = serde_json::to_value(Reply {
            scope: "synthetic-workspace".into(),
            status: Some(status),
            preserved_files: vec![],
        })
        .unwrap();
        assert_eq!(
            reply,
            serde_json::json!({"scope":"synthetic-workspace", "status": {
                "bindingId": id, "phase": "reconciliationRequired", "checkId": ticket,
                "lastIntegratedAt": null, "knownPending": true
            }})
        );
    }
}
