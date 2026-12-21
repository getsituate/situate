use crate::ai_executor::{self, CapturedSchedules, CapturedTools, Context, ScheduledAction};
use serde::{Deserialize, Serialize};
use situate_core::plugins::{
    folder, runtime,
    scheduling::{
        self, Action, Definition, Due, Rule, history,
        store::{self, ActivationOrigin, Device, Progress, Run, Schedule, Status, Stream},
    },
};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};
use tauri::{Emitter, Listener, Manager};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const UNAVAILABLE: &str = "native.scheduling.unavailable";
const STORAGE_UNAVAILABLE: &str = "native.scheduling.storageUnavailable";
const INVALID: &str = "native.scheduling.invalidSelection";
const ALREADY_RUNNING: &str = "native.scheduling.alreadyRunning";
const CHANGED: &str = "native.scheduling.changed";
const EVENT: &str = "plug-in-schedules-changed";
const RECONCILE_MS: i64 = 30_000;
pub(crate) const SUPPORTED: bool = cfg!(any(desktop, target_os = "ios"));
type Result<T> = std::result::Result<T, String>;

#[derive(Default)]
pub(crate) struct Scheduling {
    active: Mutex<ActiveJobs>,
    known: Mutex<HashMap<String, KnownSchedules>>,
    device: Mutex<Option<Device>>,
    changes: Arc<AtomicI64>,
}
#[cfg(any(target_os = "macos", windows))]
pub(crate) fn idle(app: &tauri::AppHandle) -> bool {
    app.state::<Scheduling>()
        .active
        .try_lock()
        .is_ok_and(|jobs| jobs.is_empty())
}

type ActiveJobs = HashMap<Key, ActiveJob>;
type KnownSchedules = HashMap<(String, String), String>;

struct ActiveJob {
    stream: Stream,
    cancel: CancellationToken,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct Key {
    scope: String,
    plugin: String,
    incarnation: String,
    schedule: String,
}

#[derive(Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Request {
    List,
    Pause {
        plugin: String,
        schedule: String,
        paused: bool,
    },
    Devices {
        plugin: String,
        schedule: String,
        devices: Vec<Uuid>,
    },
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    current_device: Uuid,
    devices: Vec<Device>,
    schedules: Vec<Row>,
    storage_unavailable: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    plugin: String,
    id: String,
    title: String,
    description: String,
    rule: Rule,
    paused: bool,
    unavailable: bool,
    allow_multiple_devices: bool,
    devices: Vec<Uuid>,
    next: Option<i64>,
    running_here: bool,
    run_version: Option<String>,
    history_unavailable: bool,
    #[serde(flatten)]
    history: RunPage,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunPage {
    runs: Vec<history::Entry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    latest_runs: Vec<history::Entry>,
    older_runs: Option<HistoryCursor>,
}
#[derive(Serialize, Deserialize)]
pub(crate) struct HistoryCursor {
    incarnation: String,
    #[serde(flatten)]
    positions: history::Positions,
}

fn run_page(mut page: history::Page, incarnation: Option<&str>, active: Option<Stream>) -> RunPage {
    for entry in page.runs.iter_mut().chain(&mut page.latest) {
        let stream = if entry.manual {
            Stream::manual(entry.device)
        } else {
            Stream::scheduled(entry.device)
        };
        if entry.run.status == Status::Running && active != Some(stream) {
            entry.run.status = Status::Unknown;
        }
    }
    RunPage {
        runs: page.runs,
        latest_runs: page.latest,
        older_runs: incarnation
            .filter(|_| !page.older.is_empty())
            .map(|incarnation| HistoryCursor {
                incarnation: incarnation.into(),
                positions: page.older,
            }),
    }
}

fn active_stream(
    active: &ActiveJobs,
    scope: &str,
    plugin: &str,
    schedule: &str,
    incarnation: Option<&str>,
) -> Option<Stream> {
    active.iter().find_map(|(key, job)| {
        (key.scope == scope
            && key.plugin == plugin
            && key.schedule == schedule
            && Some(key.incarnation.as_str()) == incarnation)
            .then_some(job.stream)
    })
}

pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            elapsed.as_millis().min(i64::MAX as u128) as i64
        })
}
fn local_device(app: &tauri::AppHandle) -> Result<Device> {
    let state = app.state::<Scheduling>();
    let mut retained = state.device.lock().map_err(|_| UNAVAILABLE)?;
    if let Some(device) = retained.as_ref() {
        return Ok(device.clone());
    }
    let data = app.path().app_local_data_dir().map_err(|_| UNAVAILABLE)?;
    let identity = situate_core::diagnostics::load_or_create_device_id(&data.join("scheduling"))
        .map_err(|_| UNAVAILABLE)?;
    let id = Uuid::parse_str(&identity).map_err(|_| UNAVAILABLE)?;
    let name = device_name()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| identity[..8].to_owned());
    let device = Device {
        id,
        name: name.chars().take(120).collect(),
        fields: BTreeMap::new(),
    };
    *retained = Some(device.clone());
    Ok(device)
}
pub(crate) fn remember_activation(
    app: &tauri::AppHandle,
    root: &Path,
    packages: &[situate_core::plugins::sources::PackageRevision],
) -> Result<()> {
    let device = local_device(app)?;
    store::register_device(root, &device)?;
    let origin = ActivationOrigin {
        device: device.id,
        time_zone: current_zone(),
    };
    for package in packages {
        store::remember_activation(root, &package.plugin_id, &package.revision, &origin)?;
    }
    // A native activation need not emit a view refresh. A one-shot schedule
    // can fall due before the next idle reconciliation.
    app.state::<Scheduling>()
        .changes
        .fetch_add(1, Ordering::Relaxed);
    Ok(())
}

#[cfg(target_os = "ios")]
fn current_zone() -> Option<String> {
    Some(
        objc2_foundation::NSTimeZone::systemTimeZone()
            .name()
            .to_string(),
    )
}

#[cfg(not(target_os = "ios"))]
fn current_zone() -> Option<String> {
    scheduling::current_zone()
}

fn device_name() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        // gethostname fills a caller-owned buffer; scan within it even when the name was truncated.
        let mut bytes = [0_u8; 256];
        let success = unsafe { libc::gethostname(bytes.as_mut_ptr().cast(), bytes.len()) } == 0;
        if success {
            let name = bytes.split(|byte| *byte == 0).next()?;
            return Some(
                String::from_utf8_lossy(name)
                    .trim_end_matches(".local")
                    .to_owned(),
            );
        }
    }
    std::env::var("COMPUTERNAME").ok()
}
fn location<T>(
    context: &Context,
    admit: bool,
    use_root: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    let operation = |location: &situate_core::workspaces::Location| {
        let _access = crate::files::CoordinatedAccess::begin(&context.app, location)?;
        let root = crate::files::local_root(&context.app, location)?.ok_or(UNAVAILABLE)?;
        use_root(&root)
    };
    if admit {
        crate::workspaces::with_authorization_session(
            &context.app,
            &context.window,
            &context.authorization,
            operation,
        )
    } else {
        crate::workspaces::with_retained_session(
            &context.app,
            &context.window,
            &context.authorization,
            operation,
        )
    }
}
fn scheduled_activity<T>(
    context: &Context,
    admit: bool,
    operation: impl FnOnce(&Path, &mut dyn FnMut()) -> Result<T>,
) -> Result<T> {
    crate::workspaces::with_workspace_activity(
        &context.app,
        &context.window,
        &context.authorization,
        admit,
        |location, record_write| {
            let _access = crate::files::CoordinatedAccess::begin(&context.app, location)?;
            let root = crate::files::local_root(&context.app, location)?.ok_or(UNAVAILABLE)?;
            operation(&root, record_write)
        },
    )
}

fn changed(context: &Context) {
    let _ = context.app.emit(EVENT, &context.scope);
}

fn reconcile(
    existing: &mut store::Schedules,
    definitions: &[Definition],
    origin: Option<&ActivationOrigin>,
    at: i64,
) -> Result<bool> {
    let previous = existing.clone();
    let initial_zone = || {
        origin
            .and_then(|origin| origin.time_zone.clone())
            .or_else(current_zone)
            .unwrap_or_default()
    };
    for (id, schedule) in existing.iter_mut() {
        if !definitions.iter().any(|definition| &definition.id == id) {
            schedule.withdrawn = true;
        }
    }
    for definition in definitions {
        let entry = existing.get_mut(&definition.id);
        if let Some(schedule) = entry {
            let changed_rule = schedule.definition.rule != definition.rule;
            let first_assignment = schedule.selected.is_empty() && origin.is_some();
            if changed_rule || first_assignment {
                let zone = match &schedule.rule {
                    Rule::Weekly {
                        time_zone: Some(zone),
                        ..
                    } if !first_assignment => zone.clone(),
                    _ => initial_zone(),
                };
                schedule.rule = definition.rule.bind_zone(&zone).ok_or(UNAVAILABLE)?;
            }
            if changed_rule || schedule.definition.action != definition.action {
                schedule.epoch = Uuid::new_v4();
            }
            if schedule.withdrawn || changed_rule || schedule.definition.action != definition.action
            {
                schedule.selected.values_mut().for_each(|since| *since = at);
            }
            if let Some(origin) = origin.filter(|_| first_assignment) {
                schedule.selected.insert(origin.device, at);
            }
            schedule.withdrawn = false;
            schedule.definition = definition.clone();
        } else {
            let rule = definition
                .rule
                .bind_zone(&initial_zone())
                .ok_or(UNAVAILABLE)?;
            existing.insert(
                definition.id.clone(),
                Schedule {
                    definition: definition.clone(),
                    rule,
                    paused: false,
                    withdrawn: false,
                    selected: origin
                        .map(|origin| BTreeMap::from([(origin.device, at)]))
                        .unwrap_or_default(),
                    epoch: Uuid::new_v4(),
                },
            );
        }
    }
    Ok(*existing != previous)
}

struct Job {
    key: Key,
    definition: Definition,
    run: Run,
    stream: Stream,
    cancel: CancellationToken,
    action: ScheduledAction,
}

fn running_run(at: i64, definition: &Definition) -> Run {
    Run {
        due: at,
        status: Status::Running,
        conversation: matches!(definition.action, Action::Agent { .. })
            .then(|| Uuid::new_v4().to_string()),
    }
}

fn launch(context: &Context, active: &mut ActiveJobs, job: Job) {
    crate::updates::activity(&context.app);
    active.insert(
        job.key.clone(),
        ActiveJob {
            stream: job.stream,
            cancel: job.cancel.clone(),
        },
    );
    tauri::async_runtime::spawn(execute(context.clone(), job));
}

fn recover_interrupted(progress: &mut Progress) -> bool {
    if let Some(last) = progress
        .runs
        .last_mut()
        .filter(|run| run.status == Status::Running)
    {
        last.status = Status::Unknown;
        true
    } else {
        false
    }
}

fn version_prefix(incarnation: &str, revision: Option<&str>, epoch: Uuid) -> String {
    format!("{incarnation}/{}/{epoch}/", revision.unwrap_or_default())
}

fn run_version(captured: &CapturedSchedules<'_>, epoch: Uuid) -> String {
    version_prefix(captured.incarnation, captured.revision, epoch) + &captured.admission_version
}

struct ScanDeadline {
    at: i64,
}

impl ScanDeadline {
    fn new(now: i64) -> Self {
        // Reconcile changes made outside this process even when no work is due.
        Self {
            at: now.saturating_add(RECONCILE_MS),
        }
    }

    fn observe<T>(&mut self, result: Result<T>) -> Result<T> {
        // An incomplete scan cannot rule out work due on the next tick.
        result.inspect_err(|_| self.at = 0)
    }

    fn consider(&mut self, next: i64) {
        self.at = self.at.min(next);
    }
}

fn claim(
    context: &Context,
    tools: &CapturedTools,
    device: &Device,
    opened: &AtomicI64,
    available_through: Option<i64>,
) -> Result<i64> {
    let state = context.app.state::<Scheduling>();
    let mut deadline = ScanDeadline::new(now());
    let mut known = KnownSchedules::new();
    let mut updated = false;
    let stream = Stream::scheduled(device.id);
    scheduled_activity(context, true, |root, record_write| {
        let mut active = state.active.lock().map_err(|_| UNAVAILABLE)?;
        let at = available_through.unwrap_or_else(now);
        for captured in tools.schedule_definitions() {
            let CapturedSchedules {
                plugin,
                incarnation,
                revision,
                definitions,
                ..
            } = captured;
            if deadline
                .observe(folder::incarnation(root, plugin))
                .as_deref()
                != Ok(incarnation)
            {
                continue;
            }
            let Ok(mut schedules) = deadline.observe(store::schedules(root, plugin)) else {
                continue;
            };
            let origin = revision.and_then(|revision| {
                deadline
                    .observe(store::activation_origin(root, plugin, revision))
                    .ok()
                    .flatten()
            });
            match deadline.observe(reconcile(&mut schedules, definitions, origin.as_ref(), at)) {
                Ok(true) => {
                    record_write();
                    if deadline
                        .observe(store::save_schedules(root, plugin, &schedules))
                        .is_err()
                    {
                        continue;
                    }
                    updated = true;
                }
                Ok(false) => {}
                Err(_) => continue,
            }
            for (id, schedule) in schedules {
                if schedule.withdrawn {
                    continue;
                }
                let key = Key {
                    scope: context.scope.clone(),
                    plugin: plugin.into(),
                    incarnation: incarnation.into(),
                    schedule: id,
                };
                let remember = |known: &mut KnownSchedules| {
                    known.insert(
                        (plugin.to_owned(), key.schedule.clone()),
                        run_version(&captured, schedule.epoch),
                    );
                };
                if active.contains_key(&key) {
                    remember(&mut known);
                    continue;
                }
                let Ok(mut progress) =
                    deadline.observe(store::progress(root, plugin, &key.schedule, stream))
                else {
                    continue;
                };
                remember(&mut known);
                let mut save_progress = |progress: &Progress| {
                    record_write();
                    store::save_progress(root, plugin, &key.schedule, stream, progress)
                };
                if recover_interrupted(&mut progress) {
                    if deadline.observe(save_progress(&progress)).is_err() {
                        continue;
                    }
                    updated = true;
                }
                let Some(since) = selected_since(&schedule, device.id) else {
                    continue;
                };
                let cursor = cursor(&schedule, &progress, since);
                if let Some(next) = schedule.rule.next(cursor) {
                    deadline.consider(next);
                }
                let Some(due) = scheduling::due(
                    &schedule.rule,
                    &schedule.definition.catch_up,
                    cursor,
                    opened.load(Ordering::Relaxed),
                    at,
                ) else {
                    continue;
                };
                let run = match due {
                    Due::Skip(due) => Run {
                        due,
                        status: Status::Skipped,
                        conversation: None,
                    },
                    Due::Run(due) => running_run(due, &schedule.definition),
                };
                let action = if run.status == Status::Running {
                    let Ok(action) = tools.admit_schedule(context, root, plugin, incarnation)
                    else {
                        continue;
                    };
                    Some(action)
                } else {
                    None
                };
                progress.advance(schedule.epoch, run.clone());
                if deadline.observe(save_progress(&progress)).is_err() {
                    continue;
                }
                updated = true;
                if let Some(action) = action {
                    launch(
                        context,
                        &mut active,
                        Job {
                            key,
                            run,
                            definition: schedule.definition,
                            stream,
                            cancel: CancellationToken::new(),
                            action,
                        },
                    );
                }
            }
        }
        Ok(())
    })?;
    let mut current = state.known.lock().map_err(|_| UNAVAILABLE)?;
    updated |= current.get(&context.scope) != Some(&known);
    current.insert(context.scope.clone(), known);
    if updated {
        changed(context);
    }
    Ok(deadline.at)
}

fn assigned_since(schedule: &Schedule, id: Uuid) -> Option<i64> {
    if schedule.withdrawn
        || (schedule.selected.len() > 1 && !schedule.definition.allow_multiple_devices)
    {
        return None;
    }
    schedule.selected.get(&id).copied()
}

fn selected_since(schedule: &Schedule, id: Uuid) -> Option<i64> {
    if schedule.paused {
        None
    } else {
        assigned_since(schedule, id)
    }
}

fn manually_runnable(schedule: &Schedule, device: Uuid) -> bool {
    !matches!(schedule.rule, Rule::Once { .. }) && assigned_since(schedule, device).is_some()
}
fn cursor(schedule: &Schedule, progress: &Progress, since: i64) -> i64 {
    if progress.epoch == Some(schedule.epoch) {
        progress.cursor.unwrap_or(since).max(since)
    } else {
        since
    }
}

async fn execute(context: Context, job: Job) {
    let result = job
        .action
        .execute(
            &context,
            &job.definition,
            job.run.conversation.as_deref(),
            job.cancel,
        )
        .await;
    let _ = location(&context, false, |root| {
        let plugin = &job.key.plugin;
        let id = &job.key.schedule;
        if folder::incarnation(root, plugin).as_deref() != Ok(job.key.incarnation.as_str()) {
            return Err(UNAVAILABLE.into());
        }
        let mut progress = store::progress(root, plugin, id, job.stream)?;
        let last = progress
            .runs
            .last_mut()
            .filter(|run| **run == job.run)
            .ok_or(UNAVAILABLE)?;
        last.status = result;
        store::save_progress(root, plugin, id, job.stream, &progress)
    });
    if let Ok(mut active) = context.app.state::<Scheduling>().active.lock() {
        active.remove(&job.key);
    }
    changed(&context);
}

pub(crate) fn stop_affected(
    app: &tauri::AppHandle,
    scope: &str,
    affected: &HashMap<String, String>,
) {
    if let Some(state) = app.try_state::<Scheduling>()
        && let Ok(active) = state.active.lock()
    {
        for (key, job) in active.iter() {
            if key.scope == scope && affected.get(&key.plugin) == Some(&key.incarnation) {
                job.cancel.cancel();
            }
        }
    }
}

async fn scan(context: Context, opened: Arc<AtomicI64>) -> Result<i64> {
    #[cfg(target_os = "ios")]
    let before = tauri_plugin_executor_platform::scheduling_window(&context.app)
        .await
        .ok_or(UNAVAILABLE)?;
    // A shell may hold coordinated access until the async runtime processes its stop.
    let registration = context.clone();
    let device = tauri::async_runtime::spawn_blocking(move || {
        let device = local_device(&registration.app)?;
        // Device registration is excluded from portable schedules.
        scheduled_activity(&registration, false, |root, _| {
            store::register_device(root, &device)
        })?;
        Ok::<_, String>(device)
    })
    .await
    .map_err(|_| UNAVAILABLE.to_owned())??;
    let tools = ai_executor::capture(&context, CancellationToken::new()).await?;
    #[cfg(target_os = "ios")]
    let through = {
        let window = tauri_plugin_executor_platform::scheduling_window(&context.app)
            .await
            .ok_or(UNAVAILABLE)?;
        if window.since != before.since {
            return Err(UNAVAILABLE.into());
        }
        opened.fetch_max(window.since, Ordering::Relaxed);
        Some(window.through)
    };
    #[cfg(not(target_os = "ios"))]
    let through = None;
    tauri::async_runtime::spawn_blocking(move || claim(&context, &tools, &device, &opened, through))
        .await
        .map_err(|_| UNAVAILABLE.to_owned())?
}

struct SessionScan {
    identity: usize,
    next: Arc<AtomicI64>,
    observed: i64,
    opened: Arc<AtomicI64>,
    task: Option<tauri::async_runtime::JoinHandle<()>>,
}

impl SessionScan {
    fn due(&mut self, now: i64, changes: i64) -> bool {
        if self
            .task
            .as_ref()
            .is_some_and(|task| !task.inner().is_finished())
            || (self.observed == changes && now < self.next.load(Ordering::Acquire))
        {
            return false;
        }
        self.observed = changes;
        true
    }
}

pub(crate) fn start(app: tauri::AppHandle) {
    if !SUPPORTED {
        return;
    }
    let changes = app.state::<Scheduling>().changes.clone();
    for event in [EVENT, "plugin-executor-updated", "plugin-recovery-changed"] {
        let changes = changes.clone();
        app.listen_any(event, move |_| {
            changes.fetch_add(1, Ordering::Relaxed);
        });
    }
    tauri::async_runtime::spawn(async move {
        let mut sessions = HashMap::new();
        let mut last_tick = now();
        loop {
            let open = crate::workspaces::scheduling_sessions(&app);
            sessions.retain(|scope, _: &mut SessionScan| {
                open.iter().any(|(current, _, _)| current == scope)
            });
            let resumed = {
                let at = now();
                let resumed = (at - last_tick > 5_000 || at < last_tick).then_some(at);
                last_tick = at;
                resumed
            };
            if resumed.is_some() {
                changes.fetch_add(1, Ordering::Relaxed);
            }
            for (scope, window, authorization) in open {
                let identity = authorization.identity();
                let new_scan = || SessionScan {
                    identity,
                    next: Arc::default(),
                    observed: 0,
                    opened: Arc::new(AtomicI64::new(authorization.opened_at())),
                    task: None,
                };
                let session = sessions.entry(scope.clone()).or_insert_with(new_scan);
                if session.identity != identity {
                    *session = new_scan();
                }
                #[cfg(not(target_os = "ios"))]
                if let Some(at) = resumed {
                    session.opened.store(at, Ordering::Relaxed);
                }
                if !session.due(last_tick, changes.load(Ordering::Relaxed)) {
                    continue;
                }
                let next = session.next.clone();
                let opened = session.opened.clone();
                let context = Context {
                    app: app.clone(),
                    window,
                    scope: scope.clone(),
                    authorization,
                };
                let task = tauri::async_runtime::spawn(async move {
                    if let Ok(deadline) = scan(context.clone(), opened).await {
                        next.store(deadline, Ordering::Release);
                        return;
                    }
                    next.store(0, Ordering::Release);
                    if let Ok(mut known) = context.app.state::<Scheduling>().known.lock()
                        && known.remove(&context.scope).is_some()
                    {
                        changed(&context);
                    }
                });
                session.task = Some(task);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

fn context(app: tauri::AppHandle, window: tauri::WebviewWindow, scope: String) -> Result<Context> {
    let window = window.label().to_owned();
    let authorization = crate::workspaces::storage_authorization_session(&app, &window, &scope)?;
    Ok(Context {
        app,
        window,
        scope,
        authorization,
    })
}

#[tauri::command]
pub(crate) async fn plugin_schedule_run_now(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    plugin: String,
    schedule: String,
    expected_version: String,
) -> Result<()> {
    if !SUPPORTED {
        return Err(UNAVAILABLE.into());
    }
    let context = context(app, window, scope)?;
    let tools = ai_executor::capture(&context, CancellationToken::new()).await?;
    tauri::async_runtime::spawn_blocking(move || {
        let device = local_device(&context.app)?;
        let stream = Stream::manual(device.id);
        location(&context, true, |root| {
            let captured = tools
                .schedule_definitions()
                .find(|captured| captured.plugin == plugin)
                .ok_or(UNAVAILABLE)?;
            let incarnation = captured.incarnation;
            let key = Key {
                scope: context.scope.clone(),
                plugin,
                incarnation: incarnation.into(),
                schedule,
            };
            let state = context.app.state::<Scheduling>();
            let mut active = state.active.lock().map_err(|_| UNAVAILABLE)?;
            let schedule = store::schedules(root, &key.plugin)?
                .remove(&key.schedule)
                .ok_or(CHANGED)?;
            if expected_version != run_version(&captured, schedule.epoch)
                || !captured.definitions.contains(&schedule.definition)
            {
                return Err(CHANGED.into());
            }
            if !manually_runnable(&schedule, device.id) {
                return Err(UNAVAILABLE.into());
            }
            if active.contains_key(&key) {
                return Err(ALREADY_RUNNING.into());
            }
            let mut progress = store::progress(root, &key.plugin, &key.schedule, stream)?;
            let action = tools
                .admit_schedule(&context, root, &key.plugin, incarnation)
                .map_err(|error| {
                    if error == "native.plugins.stateConflict" {
                        CHANGED.into()
                    } else {
                        error
                    }
                })?;
            let run = running_run(now(), &schedule.definition);
            recover_interrupted(&mut progress);
            progress.runs.push(run.clone());
            store::save_progress(root, &key.plugin, &key.schedule, stream, &progress)?;
            launch(
                &context,
                &mut active,
                Job {
                    key,
                    run,
                    definition: schedule.definition,
                    stream,
                    cancel: CancellationToken::new(),
                    action,
                },
            );
            Ok(())
        })?;
        changed(&context);
        Ok(())
    })
    .await
    .map_err(|_| UNAVAILABLE.to_owned())?
}

#[tauri::command]
pub(crate) async fn plugin_schedule_history(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    plugin: String,
    schedule: String,
    before: HistoryCursor,
) -> Result<RunPage> {
    let context = context(app, window, scope)?;
    tauri::async_runtime::spawn_blocking(move || {
        location(&context, false, |root| {
            let incarnation = before.incarnation.as_str();
            if folder::incarnation(root, &plugin).as_deref() != Ok(incarnation)
                || !store::schedules(root, &plugin)?.contains_key(&schedule)
            {
                return Err(UNAVAILABLE.into());
            }
            let state = context.app.state::<Scheduling>();
            let active = state.active.lock().map_err(|_| UNAVAILABLE)?;
            let progress = before
                .positions
                .streams()
                .map(|stream| Ok((stream, store::progress(root, &plugin, &schedule, stream)?)))
                .collect::<Result<BTreeMap<_, _>>>()?;
            let page = history::page(root, &plugin, &schedule, &progress, Some(&before.positions))?;
            Ok(run_page(
                page,
                Some(incarnation),
                active_stream(
                    &active,
                    &context.scope,
                    &plugin,
                    &schedule,
                    Some(incarnation),
                ),
            ))
        })
    })
    .await
    .map_err(|_| UNAVAILABLE.to_owned())?
}

#[tauri::command]
pub(crate) async fn plugin_schedules(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    request: Request,
) -> Result<Snapshot> {
    let context = context(app, window, scope)?;
    tauri::async_runtime::spawn_blocking(move || {
        let device = local_device(&context.app)?;
        let snapshot = location(&context, false, |root| {
            let devices = store::devices(root)?;
            let listing = runtime::list(root)?;
            let mut pending = None;
            if let Request::Pause {
                plugin, schedule, ..
            }
            | Request::Devices {
                plugin, schedule, ..
            } = &request
            {
                if !listing
                    .plugins
                    .iter()
                    .any(|installed| &installed.id == plugin)
                {
                    return Err(UNAVAILABLE.into());
                }
                let mut schedules = store::schedules(root, plugin)?;
                let selection = schedules.get_mut(schedule).ok_or(UNAVAILABLE)?;
                match &request {
                    Request::Pause { paused, .. } => selection.set_paused(*paused, now()),
                    Request::Devices { devices: ids, .. } => {
                        if ids.is_empty()
                            || (ids.len() > 1 && !selection.definition.allow_multiple_devices)
                            || ids.iter().any(|id| !devices.iter().any(|d| d.id == *id))
                        {
                            return Err(INVALID.into());
                        }
                        selection.set_devices(ids, now());
                    }
                    Request::List => unreachable!(),
                }
                pending = Some((plugin, schedules));
            }
            let state = context.app.state::<Scheduling>();
            let active = state.active.lock().map_err(|_| UNAVAILABLE)?;
            let known = state.known.lock().map_err(|_| UNAVAILABLE)?;
            let available = known.get(&context.scope);
            let mut rows = Vec::new();
            let mut storage_unavailable = false;
            for plugin in &listing.plugins {
                let schedules = match &pending {
                    Some((id, schedules)) if *id == &plugin.id => Ok(schedules.clone()),
                    _ => store::schedules(root, &plugin.id),
                };
                let Ok(schedules) = schedules else {
                    storage_unavailable = true;
                    continue;
                };
                for (id, schedule) in schedules {
                    let mut streams = BTreeMap::new();
                    let mut next = None;
                    let mut history_unavailable = false;
                    let incarnation = plugin.incarnation.as_deref();
                    let version = incarnation
                        .filter(|_| plugin.enabled && !schedule.withdrawn)
                        .and_then(|incarnation| {
                            let prefix = version_prefix(
                                incarnation,
                                plugin.revision.as_deref(),
                                schedule.epoch,
                            );
                            available?
                                .get(&(plugin.id.clone(), id.clone()))
                                .filter(|version| version.starts_with(&prefix))
                                .cloned()
                        });
                    let unavailable = version.is_none();
                    for d in &devices {
                        let scheduled = Stream::scheduled(d.id);
                        if let Ok(progress) = store::progress(root, &plugin.id, &id, scheduled) {
                            if !unavailable
                                && let Some(since) = selected_since(&schedule, d.id)
                                && let Some(due) = schedule
                                    .rule
                                    .next(cursor(&schedule, &progress, since).max(now()))
                            {
                                next = Some(next.map_or(due, |old: i64| old.min(due)));
                            }
                            streams.insert(scheduled, progress);
                        } else {
                            history_unavailable = true;
                        }
                        let manual = Stream::manual(d.id);
                        if let Ok(progress) = store::progress(root, &plugin.id, &id, manual) {
                            streams.insert(manual, progress);
                        } else {
                            history_unavailable = true;
                        }
                    }
                    let running =
                        active_stream(&active, &context.scope, &plugin.id, &id, incarnation);
                    let page =
                        history::page(root, &plugin.id, &id, &streams, None).unwrap_or_else(|_| {
                            history_unavailable = true;
                            history::Page {
                                runs: Vec::new(),
                                latest: Vec::new(),
                                older: history::Positions::default(),
                            }
                        });
                    let history = run_page(page, incarnation, running);
                    rows.push(Row {
                        plugin: plugin.id.clone(),
                        id,
                        title: schedule.definition.title,
                        description: schedule.definition.description,
                        rule: schedule.rule,
                        paused: schedule.paused,
                        unavailable,
                        allow_multiple_devices: schedule.definition.allow_multiple_devices,
                        devices: schedule.selected.into_keys().collect(),
                        next,
                        running_here: running.is_some(),
                        run_version: version,
                        history_unavailable,
                        history,
                    });
                }
            }
            if storage_unavailable && rows.is_empty() {
                return Err(STORAGE_UNAVAILABLE.into());
            }
            if let Some((plugin, schedules)) = pending {
                store::save_schedules(root, plugin, &schedules)?;
            }
            Ok(Snapshot {
                current_device: device.id,
                devices,
                schedules: rows,
                storage_unavailable,
            })
        })?;
        if !matches!(request, Request::List) {
            changed(&context);
        }
        Ok(snapshot)
    })
    .await
    .map_err(|_| UNAVAILABLE.to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_scans_retry_on_the_next_tick_even_if_other_schedules_are_idle() {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let mut deadline = ScanDeadline::new(1_000);
        assert!(
            deadline
                .observe(store::schedules(root.path(), "sample"))
                .is_err()
        );
        deadline.consider(20_000);
        assert!(deadline.at <= 2_000);

        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let mut retry = ScanDeadline::new(2_000);
        assert!(
            retry
                .observe(store::schedules(root.path(), "sample"))
                .is_ok()
        );
        retry.consider(20_000);
        assert_eq!(retry.at, 20_000);
    }

    #[test]
    fn idle_ticks_do_not_rescan_before_a_deadline_or_change() {
        let mut session = SessionScan {
            identity: 1,
            next: Arc::default(),
            observed: 0,
            opened: Arc::default(),
            task: None,
        };
        assert!(session.due(0, 0));
        session.next.store(RECONCILE_MS, Ordering::Release);
        for tick in (1_000..RECONCILE_MS).step_by(1_000) {
            assert!(!session.due(tick, 0));
        }
        assert!(session.due(RECONCILE_MS, 0));
        session.next.store(RECONCILE_MS + 8_000, Ordering::Release);
        assert!(session.due(RECONCILE_MS + 1_000, 1));
        assert!(!session.due(RECONCILE_MS + 2_000, 1));
        assert!(session.due(RECONCILE_MS + 8_000, 1));
    }

    fn definition() -> Definition {
        serde_json::from_value(serde_json::json!({
            "id":"brief", "title":"Brief", "description":"Collect notes.",
            "action":{"kind":"export","name":"run"},
            "rule":{"kind":"once","at":100}, "catchUp":"skip"
        }))
        .unwrap()
    }

    #[test]
    fn manual_start_allows_a_paused_recurring_schedule_only_on_an_assigned_device() {
        let at = 100;
        let mut schedules = store::Schedules::new();
        let mut definition = definition();
        let current = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        let origin = ActivationOrigin {
            device: current,
            time_zone: None,
        };
        reconcile(
            &mut schedules,
            std::slice::from_ref(&definition),
            Some(&origin),
            at,
        )
        .unwrap();
        assert!(!manually_runnable(&schedules["brief"], current));
        definition.rule =
            serde_json::from_value(serde_json::json!({"kind":"interval","start":0,"seconds":60}))
                .unwrap();
        reconcile(&mut schedules, &[definition], Some(&origin), at).unwrap();
        let schedule = schedules.get_mut("brief").unwrap();
        schedule.set_paused(true, at);
        assert_eq!(selected_since(schedule, current), None);
        assert!(manually_runnable(schedule, current));
        assert!(!manually_runnable(schedule, other));
        schedule.selected.insert(other, at);
        assert!(!manually_runnable(schedule, current));
        schedule.selected.remove(&other);
        schedule.withdrawn = true;
        assert!(!manually_runnable(schedule, current));
    }

    #[test]
    fn an_active_manual_run_does_not_confirm_an_interrupted_automatic_run() {
        let device = Uuid::from_u128(1);
        let mut interrupted = Progress::default();
        interrupted.runs.push(running_run(50, &definition()));
        let history = BTreeMap::from([
            (Stream::scheduled(device), interrupted.clone()),
            (Stream::manual(device), interrupted.clone()),
        ]);
        let page = history::page(Path::new(""), "sample", "brief", &history, None).unwrap();
        let runs = run_page(page, None, Some(Stream::manual(device))).runs;
        assert!(runs[0].manual);
        assert_eq!(runs[0].run.status, Status::Running);
        assert_eq!(runs[1].run.status, Status::Unknown);
        assert!(recover_interrupted(&mut interrupted));
        assert_eq!(interrupted.runs[0].status, Status::Unknown);
    }

    #[test]
    fn discovery_cannot_assign_a_device_without_the_activation_record() {
        let mut schedules = store::Schedules::new();
        let definition = definition();
        reconcile(&mut schedules, std::slice::from_ref(&definition), None, 10).unwrap();
        let primary = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        assert_eq!(selected_since(&schedules["brief"], other), None);
        let origin = ActivationOrigin {
            device: primary,
            time_zone: Some("Europe/Berlin".into()),
        };
        reconcile(&mut schedules, &[definition], Some(&origin), 20).unwrap();
        assert_eq!(selected_since(&schedules["brief"], primary), Some(20));
        assert_eq!(selected_since(&schedules["brief"], other), None);
    }

    #[test]
    fn withdrawing_and_restoring_a_definition_retains_pause_device_and_run_epoch() {
        let mut schedules = store::Schedules::new();
        let definition = definition();
        let assigned = Uuid::from_u128(1);
        let discoverer = Uuid::from_u128(2);
        let origin = ActivationOrigin {
            device: discoverer,
            time_zone: None,
        };
        reconcile(
            &mut schedules,
            std::slice::from_ref(&definition),
            Some(&origin),
            10,
        )
        .unwrap();
        let schedule = schedules.get_mut("brief").unwrap();
        schedule.set_devices(&[assigned], 12);
        schedule.set_paused(true, 15);
        let epoch = schedule.epoch;
        reconcile(&mut schedules, &[], Some(&origin), 20).unwrap();
        assert!(schedules["brief"].withdrawn);
        assert_eq!(
            schedules["brief"].selected,
            BTreeMap::from([(assigned, 12)])
        );
        reconcile(&mut schedules, &[definition], Some(&origin), 30).unwrap();
        let restored = &schedules["brief"];
        assert!(!restored.withdrawn);
        assert!(restored.paused);
        assert_eq!(restored.selected, BTreeMap::from([(assigned, 30)]));
        assert_eq!(restored.epoch, epoch);
        assert_eq!(selected_since(restored, discoverer), None);
    }
}
