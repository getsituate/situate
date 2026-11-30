use crate::ai_executor::{self, CapturedTools, Context, ScheduledAction};
use serde::{Deserialize, Serialize};
use situate_core::plugins::{
    folder, runtime,
    scheduling::{
        self, Action, Definition, Due, Rule, history,
        store::{self, ActivationOrigin, Device, Progress, Run, Schedule, Status},
    },
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};
use tauri::{Emitter, Manager};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const UNAVAILABLE: &str = "native.scheduling.unavailable";
const STORAGE_UNAVAILABLE: &str = "native.scheduling.storageUnavailable";
const INVALID: &str = "native.scheduling.invalidSelection";
const EVENT: &str = "plug-in-schedules-changed";
type Result<T> = std::result::Result<T, String>;

#[derive(Default)]
pub(crate) struct Scheduling {
    active: Mutex<HashMap<Key, CancellationToken>>,
    known: Mutex<HashMap<String, HashSet<(String, String)>>>,
    device: Mutex<Option<Device>>,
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
    history_unavailable: bool,
    #[serde(flatten)]
    history: RunPage,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunPage {
    runs: Vec<history::Entry>,
    older_runs: Option<HistoryCursor>,
}
#[derive(Serialize, Deserialize)]
pub(crate) struct HistoryCursor {
    incarnation: String,
    positions: history::Positions,
}

fn run_page(
    mut page: history::Page,
    incarnation: Option<&str>,
    active_device: Option<Uuid>,
) -> RunPage {
    for entry in &mut page.runs {
        if entry.run.status == Status::Running && active_device != Some(entry.device) {
            entry.run.status = Status::Unknown;
        }
    }
    RunPage {
        runs: page.runs,
        older_runs: incarnation
            .filter(|_| !page.older.is_empty())
            .map(|incarnation| HistoryCursor {
                incarnation: incarnation.into(),
                positions: page.older,
            }),
    }
}

fn active_device(
    active: &HashMap<Key, CancellationToken>,
    scope: &str,
    plugin: &str,
    schedule: &str,
    incarnation: Option<&str>,
    device: Uuid,
) -> Option<Uuid> {
    active
        .keys()
        .any(|job| {
            job.scope == scope
                && job.plugin == plugin
                && job.schedule == schedule
                && Some(job.incarnation.as_str()) == incarnation
        })
        .then_some(device)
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
        time_zone: scheduling::current_zone(),
    };
    for package in packages {
        store::remember_activation(root, &package.plugin_id, &package.revision, &origin)?;
    }
    Ok(())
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
            .or_else(scheduling::current_zone)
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
    device: Uuid,
    cancel: CancellationToken,
    action: ScheduledAction,
}
fn claim(
    context: &Context,
    tools: &CapturedTools,
    device: &Device,
    opened: &AtomicI64,
) -> Result<()> {
    let state = context.app.state::<Scheduling>();
    let mut known = HashSet::new();
    let mut updated = false;
    location(context, true, |root| {
        let mut active = state.active.lock().map_err(|_| UNAVAILABLE)?;
        let at = now();
        for (plugin, incarnation, revision, definitions) in tools.schedule_definitions() {
            if folder::incarnation(root, plugin).as_deref() != Ok(incarnation) {
                continue;
            }
            let Ok(mut schedules) = store::schedules(root, plugin) else {
                continue;
            };
            let origin = revision.and_then(|revision| {
                store::activation_origin(root, plugin, revision)
                    .ok()
                    .flatten()
            });
            match reconcile(&mut schedules, definitions, origin.as_ref(), at) {
                Ok(true) => {
                    if store::save_schedules(root, plugin, &schedules).is_err() {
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
                if active.contains_key(&key) {
                    known.insert((plugin.to_owned(), key.schedule.clone()));
                    continue;
                }
                let Ok(mut progress) = store::progress(root, plugin, &key.schedule, device.id)
                else {
                    continue;
                };
                known.insert((plugin.to_owned(), key.schedule.clone()));
                if let Some(last) = progress
                    .runs
                    .last_mut()
                    .filter(|r| r.status == Status::Running)
                {
                    last.status = Status::Unknown;
                    if store::save_progress(root, plugin, &key.schedule, device.id, &progress)
                        .is_err()
                    {
                        continue;
                    }
                    updated = true;
                }
                let Some(since) = selected_since(&schedule, device.id) else {
                    continue;
                };
                let cursor = cursor(&schedule, &progress, since);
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
                    Due::Run(due) => Run {
                        due,
                        status: Status::Running,
                        conversation: matches!(schedule.definition.action, Action::Agent { .. })
                            .then(|| Uuid::new_v4().to_string()),
                    },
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
                if store::save_progress(root, plugin, &key.schedule, device.id, &progress).is_err()
                {
                    continue;
                }
                updated = true;
                if let Some(action) = action {
                    let cancel = CancellationToken::new();
                    active.insert(key.clone(), cancel.clone());
                    let job = Job {
                        key,
                        run,
                        definition: schedule.definition,
                        device: device.id,
                        cancel,
                        action,
                    };
                    tauri::async_runtime::spawn(execute(context.clone(), job));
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
    Ok(())
}

fn selected_since(schedule: &Schedule, id: Uuid) -> Option<i64> {
    if schedule.withdrawn
        || schedule.paused
        || (schedule.selected.len() > 1 && !schedule.definition.allow_multiple_devices)
    {
        return None;
    }
    schedule.selected.get(&id).copied()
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
        let mut progress = store::progress(root, plugin, id, job.device)?;
        let last = progress
            .runs
            .last_mut()
            .filter(|run| **run == job.run)
            .ok_or(UNAVAILABLE)?;
        last.status = result;
        store::save_progress(root, plugin, id, job.device, &progress)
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
        for (key, cancel) in active.iter() {
            if key.scope == scope && affected.get(&key.plugin) == Some(&key.incarnation) {
                cancel.cancel();
            }
        }
    }
}

async fn scan(context: Context, opened: Arc<AtomicI64>) -> Result<()> {
    let device = local_device(&context.app)?;
    location(&context, false, |root| {
        store::register_device(root, &device)
    })?;
    let tools = ai_executor::capture(&context, CancellationToken::new()).await?;
    tauri::async_runtime::spawn_blocking(move || claim(&context, &tools, &device, &opened))
        .await
        .map_err(|_| UNAVAILABLE.to_owned())?
}

struct SessionScan {
    identity: usize,
    opened: Arc<AtomicI64>,
    task: Option<tauri::async_runtime::JoinHandle<()>>,
}

pub(crate) fn start(app: tauri::AppHandle) {
    if !cfg!(desktop) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let mut sessions = HashMap::new();
        let mut last_tick = now();
        loop {
            let at = now();
            let open = crate::workspaces::scheduling_sessions(&app);
            sessions.retain(|scope, _: &mut SessionScan| {
                open.iter().any(|(current, _, _)| current == scope)
            });
            let slept = at - last_tick > 5_000;
            last_tick = at;
            for (scope, window, authorization) in open {
                let identity = authorization.identity();
                let new_scan = || SessionScan {
                    identity,
                    opened: Arc::new(AtomicI64::new(authorization.opened_at())),
                    task: None,
                };
                let session = sessions.entry(scope.clone()).or_insert_with(new_scan);
                if session.identity != identity {
                    *session = new_scan();
                }
                if slept {
                    session.opened.store(at, Ordering::Relaxed);
                }
                if session
                    .task
                    .as_ref()
                    .is_some_and(|task| !task.inner().is_finished())
                {
                    continue;
                }
                let opened = session.opened.clone();
                let context = Context {
                    app: app.clone(),
                    window,
                    scope: scope.clone(),
                    authorization,
                };
                let task = tauri::async_runtime::spawn(async move {
                    if scan(context.clone(), opened).await.is_err()
                        && let Ok(mut known) = context.app.state::<Scheduling>().known.lock()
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
        let device = local_device(&context.app)?;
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
                .keys()
                .map(|&device| Ok((device, store::progress(root, &plugin, &schedule, device)?)))
                .collect::<Result<BTreeMap<_, _>>>()?;
            let page = history::page(root, &plugin, &schedule, &progress, Some(&before.positions))?;
            Ok(run_page(
                page,
                Some(incarnation),
                active_device(
                    &active,
                    &context.scope,
                    &plugin,
                    &schedule,
                    Some(incarnation),
                    device.id,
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
                    let mut by_device = BTreeMap::new();
                    let mut next = None;
                    let mut history_unavailable = false;
                    let unavailable = schedule.withdrawn
                        || !plugin.enabled
                        || !available.is_some_and(|k| k.contains(&(plugin.id.clone(), id.clone())));
                    for d in &devices {
                        let Ok(progress) = store::progress(root, &plugin.id, &id, d.id) else {
                            history_unavailable = true;
                            continue;
                        };
                        if !unavailable
                            && let Some(since) = selected_since(&schedule, d.id)
                            && let Some(due) = schedule
                                .rule
                                .next(cursor(&schedule, &progress, since).max(now()))
                        {
                            next = Some(next.map_or(due, |old: i64| old.min(due)));
                        }
                        by_device.insert(d.id, progress);
                    }
                    let incarnation = plugin.incarnation.as_deref();
                    let page = history::page(root, &plugin.id, &id, &by_device, None)
                        .unwrap_or_else(|_| {
                            history_unavailable = true;
                            history::Page {
                                runs: Vec::new(),
                                older: BTreeMap::new(),
                            }
                        });
                    let history = run_page(
                        page,
                        incarnation,
                        active_device(
                            &active,
                            &context.scope,
                            &plugin.id,
                            &id,
                            incarnation,
                            device.id,
                        ),
                    );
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

    fn definition() -> Definition {
        serde_json::from_value(serde_json::json!({
            "id":"brief", "title":"Brief", "description":"Collect notes.",
            "action":{"kind":"export","name":"run"},
            "rule":{"kind":"once","at":100}, "catchUp":"skip"
        }))
        .unwrap()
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
