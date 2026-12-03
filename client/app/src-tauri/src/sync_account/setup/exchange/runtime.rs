use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use situate_core::sync_mutation_journal::MutationJournal;
use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewWindow};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    Exchange, ExchangeError, OpenLinkedBinding, OpenSession, Poll, PreservedFiles, Store, run,
    target, verified::Cache,
};
use crate::{
    sync_account::{
        Service,
        client::VAULT,
        download::DownloadError,
        records::{RecordError, Records},
        recovery::RecoveryError,
        upload::publication::PublicationError,
    },
    workspaces::{self, AuthorizationSession, Workspaces},
};

mod account;
pub(crate) mod close;
pub(crate) mod conflict;
pub(crate) use account::remember_account;
use conflict::Offer;

const EVENT: &str = "workspace-sync-runtime-changed";
const QUIET_INTERVAL: Duration = Duration::from_secs(15);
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
    Pending,
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    pub(crate) binding_id: Uuid,
    pub(crate) phase: Phase,
    pub(crate) check_id: Option<u64>,
    pub(crate) last_integrated_at: Option<u64>,
    pub(crate) known_pending: bool,
}

#[derive(Clone, Serialize)]
pub(crate) struct Reply {
    scope: String,
    status: Option<Status>,
    #[serde(rename = "preservedFiles", skip_serializing_if = "Vec::is_empty")]
    preserved_files: Vec<PreservedFiles>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Request {
    Status,
    Pause,
    Resume { email: Option<String> },
    SyncNow,
}

struct Check {
    generation: u64,
    ticket: Option<u64>,
    follow_up: bool,
}

struct State {
    status: Status,
    generation: u64,
    requested: Option<u64>,
    follow_up: bool,
    paused: bool,
    interrupted: bool,
    offer: Option<Arc<Offer>>,
    preserved_files: Vec<PreservedFiles>,
}

impl State {
    fn new(binding_id: Uuid, paused: bool) -> Self {
        Self {
            status: Status {
                binding_id,
                phase: if paused {
                    Phase::Paused
                } else {
                    Phase::Checking
                },
                check_id: None,
                last_integrated_at: None,
                known_pending: false,
            },
            generation: 0,
            requested: None,
            follow_up: false,
            paused,
            interrupted: false,
            offer: None,
            preserved_files: vec![],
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
        self.status.phase = if pause {
            Phase::Paused
        } else if self.interrupted {
            Phase::ReconciliationRequired
        } else {
            Phase::Checking
        };
        Some(self.status)
    }

    fn begin(&mut self) -> Option<Check> {
        (!self.paused && !self.interrupted).then(|| Check {
            generation: self.generation,
            ticket: self.requested.take(),
            follow_up: std::mem::take(&mut self.follow_up),
        })
    }

    fn finish(&mut self, check: Check, outcome: Outcome) -> Option<Status> {
        let old = self.status;
        if outcome.cursor_checked || outcome.at.is_some() {
            self.status.last_integrated_at = outcome.at;
        }
        if outcome.pending {
            self.status.known_pending = true;
        }
        if outcome.interrupted {
            self.interrupted = true;
            if !self.paused {
                self.status.phase = Phase::ReconciliationRequired;
            }
            return (old != self.status).then_some(self.status);
        }
        if self.generation != check.generation {
            return None;
        }
        let resolved = !outcome.preserved_files.is_empty();
        if resolved {
            self.preserved_files = outcome.preserved_files;
        }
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
            return (old != self.status || resolved).then_some(self.status);
        }
        self.status.phase = outcome.phase;
        if outcome.phase == Phase::Quiet {
            self.status.known_pending = false;
        }
        // A ticket needs a terminal event even when its visible phase did not change.
        (old != self.status || check.ticket.is_some() || resolved).then_some(self.status)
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
pub(crate) struct Sessions(Mutex<HashMap<String, Arc<Task>>>);

impl Sessions {
    pub(crate) fn close(&self, scope: &str) {
        if let Ok(mut tasks) = self.0.lock()
            && let Some(task) = tasks.remove(scope)
        {
            task.cancel.cancel();
        }
    }
}

/// A close participant may read the cached observation without doing filesystem or network I/O.
pub(crate) fn status<R: Runtime>(app: &AppHandle<R>, scope: &str) -> Option<Status> {
    current_task(app, scope)?.status()
}

fn current_task<R: Runtime>(app: &AppHandle<R>, scope: &str) -> Option<Arc<Task>> {
    app.try_state::<Sessions>()?
        .0
        .lock()
        .ok()?
        .get(scope)
        .cloned()
}

pub(crate) fn start<R: Runtime>(app: &AppHandle<R>, window: &str, scope: &str) {
    let (app, window, scope) = (app.clone(), window.to_owned(), scope.to_owned());
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(Some(task)) = ensure(&app, &window, &scope, true) {
            task.wake.notify_one();
        }
    });
}

fn ensure<R: Runtime>(
    app: &AppHandle<R>,
    window: &str,
    scope: &str,
    refresh: bool,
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
    if !crate::sync_pilot::preference(&data, None).map_err(|_| "native.unavailable")? {
        return Ok(None);
    }
    let authorization = workspaces::authorization_session(app, window, scope)?;
    if !refresh
        && let Some(task) = sessions
            .0
            .lock()
            .map_err(|_| "native.unavailable")?
            .get(scope)
            .cloned()
        && task.authorization.identity() == authorization.identity()
        && !task.cancel.is_cancelled()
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
        let mut tasks = sessions.0.lock().map_err(|_| "native.unavailable")?;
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
            cancel: CancellationToken::new(),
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
        let Some(task) = ensure(&app, &window, &scope, false)? else {
            return Ok(Reply {
                scope,
                status: None,
                preserved_files: vec![],
            });
        };
        if let Request::Resume { email: Some(email) } = &request {
            handle.block_on(select_sign_in(&app, &task, email))?;
        }
        if matches!(request, Request::Status) {
            return Ok(task.reply());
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

async fn drive<R: Runtime>(app: AppHandle<R>, task: Arc<Task>) {
    let mut cache = None;
    loop {
        if task.cancel.is_cancelled()
            || app
                .state::<Workspaces>()
                .authorization_expired(&task.window, &task.authorization)
                .unwrap_or(true)
        {
            break;
        }
        let check = if admits(&app, &task, true) {
            task.state.lock().ok().and_then(|mut state| state.begin())
        } else {
            None
        };
        let interval = if let Some(check) = check {
            let (worker_app, worker_task) = (app.clone(), Arc::clone(&task));
            let runtime = tauri::async_runtime::handle();
            let mut checked_out = cache.take();
            let outcome = tauri::async_runtime::spawn_blocking(move || {
                runtime.block_on(async {
                    let result = tokio::select! { biased;
                        _ = worker_task.cancel.cancelled() => None,
                        value = cycle(&worker_app, &worker_task, &mut checked_out) => Some(value),
                    };
                    result.map(|value| (value, checked_out))
                })
            })
            .await;
            let (mut outcome, candidate) = match outcome {
                Ok(Some(outcome)) => outcome,
                Ok(None) => break,
                Err(_) => (Outcome::new(Phase::Unavailable), None),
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
            let (snapshot, offer_changed, retired_offer, unused_offer, keep_cache) = {
                let Ok(mut state) = task.state.lock() else {
                    break;
                };
                let (changed, retired) = state.update_offer(&check, &mut outcome);
                let unused = outcome.offer.take();
                let keep_cache = outcome.phase == Phase::Quiet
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
            cache = candidate.filter(|_| keep_cache);
            if let Some(status) = snapshot {
                emit(&app, &task, status);
            }
            if offer_changed {
                conflict::emit(&app, &task);
            }
            if retired_offer.is_some() || unused_offer.is_some() {
                tauri::async_runtime::spawn_blocking(move || drop((retired_offer, unused_offer)));
            }
            interval
        } else {
            cache = None;
            RETRY_INTERVAL
        };
        tokio::select! { biased;
            _ = task.cancel.cancelled() => break,
            _ = task.wake.notified() => (),
            _ = tokio::time::sleep(interval) => (),
        }
    }
    if let Some(offer) = task
        .state
        .lock()
        .ok()
        .and_then(|mut state| state.offer.take())
    {
        tauri::async_runtime::spawn_blocking(move || drop(offer));
    }
    if let Some(sessions) = app.try_state::<Sessions>()
        && let Ok(mut tasks) = sessions.0.lock()
        && tasks
            .get(&task.scope)
            .is_some_and(|current| Arc::ptr_eq(&task, current))
    {
        tasks.remove(&task.scope);
    }
}

struct Outcome {
    phase: Phase,
    at: Option<u64>,
    cursor_checked: bool,
    pending: bool,
    interrupted: bool,
    offer: Option<Arc<Offer>>,
    preserved_files: Vec<PreservedFiles>,
    interval: Duration,
}

impl Outcome {
    fn new(phase: Phase) -> Self {
        Self {
            phase,
            at: None,
            cursor_checked: false,
            pending: matches!(phase, Phase::Pending | Phase::ReconciliationRequired),
            interrupted: false,
            offer: None,
            preserved_files: vec![],
            interval: if phase == Phase::Quiet {
                QUIET_INTERVAL
            } else {
                RETRY_INTERVAL
            },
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
        } else if self.phase == Phase::Quiet && (pending.is_err() || cursor.is_err()) {
            self.phase = Phase::Unavailable;
            self.interval = RETRY_INTERVAL;
        }
        self.cursor_checked = true;
        self.at = cursor.ok().flatten();
    }
}

async fn cycle<R: Runtime>(app: &AppHandle<R>, task: &Task, cache: &mut Option<Cache>) -> Outcome {
    let data = task.binding.data();
    if !crate::sync_pilot::preference(data, None).unwrap_or(false) || !admits(app, task, true) {
        *cache = None;
        return Outcome::new(Phase::Unavailable);
    }
    let contact = contact(app, task);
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
                records,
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
                    pending_work: &|| {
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
                (
                    classify(&error),
                    matches!(error, ExchangeError::ApplyInterrupted),
                )
            })
        }
        Err(phase) => Err((phase, false)),
    };
    let mut outcome = match result {
        Ok(Exchange::Unchanged) => Outcome::new(Phase::Quiet),
        Ok(Exchange::Reconcile(inputs)) => Outcome {
            offer: Offer::stage(task, inputs),
            ..Outcome::new(Phase::ReconciliationRequired)
        },
        Ok(Exchange::PendingMutation) => Outcome::new(Phase::Pending),
        Ok(Exchange::Resolved(preserved_files)) => Outcome {
            preserved_files,
            interval: Duration::ZERO,
            ..Outcome::new(Phase::Pending)
        },
        Ok(Exchange::Published | Exchange::Integrated | Exchange::RemoteAdvanced) => Outcome {
            interval: Duration::ZERO,
            ..Outcome::new(Phase::Pending)
        },
        Err((phase, interrupted)) => Outcome {
            interrupted,
            ..Outcome::new(phase)
        },
    };
    let target = target(&task.binding);
    let pending = MutationJournal::open(data, target.binding)
        .and_then(|journal| journal.pending())
        .map(|pending| pending.is_some());
    let cursor = Store::acquire(data, target.pin_scope()).and_then(|store| store.load());
    if cache.as_ref().is_some_and(|cache| {
        cursor
            .as_ref()
            .is_ok_and(|state| !cache.matches_cursor(*state))
    }) {
        outcome = Outcome::new(Phase::Unavailable);
    }
    outcome.observe_durable_state(pending, cursor.map(|state| state.integrated_at));
    if outcome.phase != Phase::Quiet {
        *cache = None;
    }
    outcome
}

fn contact<'a, R: Runtime>(
    app: &'a AppHandle<R>,
    task: &Task,
) -> Result<(Records<'a>, [u8; 32]), Phase> {
    let client = app
        .state::<Service>()
        .inner()
        .client
        .as_deref()
        .ok_or(Phase::Unavailable)?;
    let binding = &task.binding;
    let locator = account::read(binding.data(), binding.scope(), binding.actor())
        .map_err(|_| Phase::Unavailable)?
        .ok_or(Phase::SignInRequired)?;
    client
        .records_by_locator(binding.data(), Arc::new(VAULT), locator)
        .map(|records| (records, locator))
        .map_err(|_| Phase::Unavailable)
}

fn classify(error: &ExchangeError) -> Phase {
    match error {
        ExchangeError::Records(error)
        | ExchangeError::Recovery(RecoveryError::Transport(error))
        | ExchangeError::Download(DownloadError::Transport(error))
        | ExchangeError::Publication(PublicationError::Transport(error)) => match error {
            RecordError::SessionExpired
            | RecordError::Rejected(reqwest::StatusCode::UNAUTHORIZED) => Phase::SignInRequired,
            _ => Phase::Unavailable,
        },
        ExchangeError::Recovery(RecoveryError::Pending) => Phase::Pending,
        ExchangeError::ApplyInterrupted => Phase::ReconciliationRequired,
        _ => Phase::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn interrupted_apply_halts_the_worker_and_cannot_complete_a_wait() {
        let mut state = State::new(Uuid::new_v4(), false);
        let first = state.begin().unwrap();
        let ticket = state.request(false, false).unwrap().check_id;
        let interrupted = Outcome {
            interrupted: true,
            ..Outcome::new(Phase::ReconciliationRequired)
        };
        let status = state.finish(first, interrupted).unwrap();
        assert_eq!(status.check_id, ticket);
        assert!(status.phase == Phase::ReconciliationRequired && status.known_pending);
        assert!(state.begin().is_none());
        assert!(state.request(false, true).unwrap().phase == Phase::ReconciliationRequired);
        assert!(state.begin().is_none());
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
