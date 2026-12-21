#[cfg(any(target_os = "macos", windows))]
mod automatic;
#[cfg(any(target_os = "macos", windows))]
mod on_return;
#[cfg(any(target_os = "macos", windows))]
pub(crate) use on_return::focus_changed;
#[cfg(any(target_os = "macos", windows))]
mod cache;
#[cfg(any(target_os = "macos", windows))]
pub(crate) use automatic::install_on_quit;
#[cfg(target_os = "macos")]
pub(crate) use automatic::observe_shutdown;
#[cfg(any(target_os = "macos", windows))]
mod install;
#[cfg(any(target_os = "macos", windows))]
mod lifecycle;
#[cfg(any(target_os = "macos", windows))]
mod native;
mod policy;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_snapshot_ipc_uses_the_shared_wire_contract() {
        let state = Updates::new("1.0.0".into());
        {
            let mut snapshot = state.snapshot.lock().unwrap();
            snapshot.last_successful_check = Some(1_700_000_000_123);
        }
        let app = tauri::test::mock_builder()
            .manage(state)
            .manage(crate::ai::Ai::default())
            .manage(crate::plugin_host::Hosts::default())
            .invoke_handler(tauri::generate_handler![updates_snapshot])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let response = tauri::test::get_ipc_response(
            &window,
            tauri::webview::InvokeRequest {
                cmd: "updates_snapshot".into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: window.url().unwrap(),
                body: tauri::ipc::InvokeBody::default(),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.into(),
            },
        )
        .unwrap()
        .deserialize::<serde_json::Value>()
        .unwrap();
        assert_eq!(response["installedVersion"], "1.0.0");
        assert_eq!(response["phase"], "current");
        assert_eq!(response["lastSuccessfulCheck"], 1_700_000_000_123u64);
        assert_eq!(response["downloadedBytes"], 0);
        assert_eq!(response["runningActions"], false);
        for name in ["availableVersion", "artifactId", "totalBytes", "error"] {
            assert!(response[name].is_null());
        }
        assert_eq!(response["automaticInstall"], true);
        assert_eq!(response["preferenceRevision"], 0);
        assert_eq!(response["preferenceConfirmed"], true);
        assert_eq!(response.as_object().unwrap().len(), 13);
    }
}

use policy::Phase;
use serde::Serialize;
use std::sync::Mutex;
use tauri::{Emitter, Manager};

#[cfg(any(target_os = "macos", windows))]
mod diagnostics;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    supported: bool,
    installed_version: String,
    phase: Phase,
    available_version: Option<String>,
    artifact_id: Option<String>,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    last_successful_check: Option<u64>,
    error: Option<String>,
    running_actions: bool,
    automatic_install: bool,
    preference_confirmed: bool,
    preference_revision: u64,
}
#[cfg(any(target_os = "macos", windows))]
impl Snapshot {
    fn read_preference(&mut self, cache: &cache::Cache) -> Result<(), String> {
        let saved = cache.automatic_install();
        self.preference_confirmed = saved.is_ok();
        self.automatic_install = saved?;
        Ok(())
    }
}
pub(crate) struct Updates {
    snapshot: Mutex<Snapshot>,
    #[cfg(any(target_os = "macos", windows))]
    native: Mutex<Option<std::sync::Arc<native::Native>>>,
    #[cfg(any(target_os = "macos", windows))]
    preparation: lifecycle::Preparation,
    #[cfg(any(target_os = "macos", windows))]
    returns: on_return::Monitor,
    #[cfg(target_os = "macos")]
    shutting_down: std::sync::atomic::AtomicBool,
}
impl Updates {
    fn new(version: String) -> Self {
        Self {
            snapshot: Mutex::new(Snapshot {
                supported: policy::direct(
                    option_env!("SITUATE_DISTRIBUTION"),
                    cfg!(any(target_os = "macos", windows)),
                ),
                installed_version: version,
                phase: Phase::Current,
                available_version: None,
                artifact_id: None,
                downloaded_bytes: 0,
                total_bytes: None,
                last_successful_check: None,
                error: None,
                running_actions: false,
                automatic_install: true,
                preference_confirmed: true,
                preference_revision: 0,
            }),
            #[cfg(any(target_os = "macos", windows))]
            native: Mutex::new(None),
            #[cfg(any(target_os = "macos", windows))]
            preparation: lifecycle::Preparation::default(),
            #[cfg(any(target_os = "macos", windows))]
            returns: on_return::Monitor::default(),
            #[cfg(target_os = "macos")]
            shutting_down: std::sync::atomic::AtomicBool::new(false),
        }
    }
    fn change<R: tauri::Runtime>(&self, app: &tauri::AppHandle<R>, f: impl FnOnce(&mut Snapshot)) {
        if let Ok(mut snapshot) = self.snapshot.lock() {
            f(&mut snapshot);
            snapshot.running_actions = crate::ai::has_running_actions(app).unwrap_or(true);
            let _ = app.emit("updates-changed", &*snapshot);
        }
    }
}
pub(crate) fn setup(app: &tauri::AppHandle) {
    let state = Updates::new(app.package_info().version.to_string());
    app.manage(state);
    #[cfg(any(target_os = "macos", windows))]
    native::setup(app);
}
pub(crate) fn window_changed(app: &tauri::AppHandle, window: &str) {
    #[cfg(any(target_os = "macos", windows))]
    if let Some(state) = app.try_state::<Updates>() {
        state.preparation.window_changed(app, window);
        automatic::window_changed(app);
        state.returns.forget(window);
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (app, window);
}
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn hold_test_admission<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    let state = Updates::new("1.0.0".into());
    state
        .preparation
        .held
        .store(true, std::sync::atomic::Ordering::Release);
    app.manage(state);
}

#[cfg(all(test, target_os = "macos"))]
pub(crate) fn seal_test_admission<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    hold_test_admission(app);
    app.state::<Updates>()
        .preparation
        .sealed
        .store(true, std::sync::atomic::Ordering::Release);
}

pub(crate) fn admission_held<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> bool {
    #[cfg(any(target_os = "macos", windows))]
    {
        app.try_state::<Updates>().is_some_and(|s| {
            s.preparation
                .held
                .load(std::sync::atomic::Ordering::Acquire)
        })
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = app;
        false
    }
}
pub(crate) fn ensure_mutation_admitted<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> Result<(), String> {
    #[cfg(any(target_os = "macos", windows))]
    if app.try_state::<Updates>().is_some_and(|state| {
        state
            .preparation
            .sealed
            .load(std::sync::atomic::Ordering::Acquire)
    }) {
        return Err("native.updates.busy".into());
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = app;
    Ok(())
}

#[tauri::command]
pub(crate) fn updates_snapshot<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
) -> Result<Snapshot, String> {
    let state = app.state::<Updates>();
    let mut snapshot = state
        .snapshot
        .lock()
        .map_err(|_| "native.updates.busy")?
        .clone();
    snapshot.running_actions = crate::ai::has_running_actions(&app).unwrap_or(true);
    Ok(snapshot)
}
#[cfg(any(target_os = "macos", windows))]
pub(crate) fn file_activity(app: &tauri::AppHandle) -> Option<impl Drop + '_> {
    app.try_state::<Updates>()
        .map(|state| state.inner().returns.file_activity())
}

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn blocks_quit(app: &tauri::AppHandle) -> bool {
    app.try_state::<Updates>()
        .is_some_and(|state| state.preparation.blocks_quit())
}

pub(crate) fn activity<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    #[cfg(any(target_os = "macos", windows))]
    if let Some(state) = app.try_state::<Updates>() {
        state.returns.interrupt();
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = app;
}

#[tauri::command]
pub(crate) fn updates_window_activity(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    idle: bool,
) {
    #[cfg(any(target_os = "macos", windows))]
    app.state::<Updates>().returns.report(window.label(), idle);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (app, window, idle);
}

#[tauri::command]
pub(crate) fn updates_restart_presented(window: tauri::WebviewWindow, token: String) {
    #[cfg(any(target_os = "macos", windows))]
    on_return::presented(window.app_handle(), window.label(), &token);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (window, token);
}

#[tauri::command]
pub(crate) fn updates_quit_ready(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    token: String,
    ready: bool,
) {
    #[cfg(any(target_os = "macos", windows))]
    automatic::acknowledge(&app, window.label(), &token, ready);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (app, window, token, ready);
}
#[tauri::command]
pub(crate) fn updates_set_automatic_install<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    enabled: bool,
) -> Result<Snapshot, String> {
    #[cfg(any(target_os = "macos", windows))]
    {
        let owner = native::service(&app)?;
        let state = app.state::<Updates>();
        let mut snapshot = state.snapshot.lock().map_err(|_| "native.updates.busy")?;
        if admission_held(&app) || crate::lifecycle::ordinary_quit_pending(&app) {
            return Err("native.updates.busy".into());
        }
        state.returns.interrupt();
        let saved = owner.cache.save_automatic_install(enabled);
        let confirmed = snapshot.read_preference(&owner.cache);
        snapshot.preference_revision += 1;
        let _ = app.emit("updates-changed", &*snapshot);
        saved?;
        confirmed?;
        Ok(snapshot.clone())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (app, enabled);
        Err("native.updates.unsupported".into())
    }
}
#[tauri::command]
pub(crate) fn updates_check(app: tauri::AppHandle) -> Result<Snapshot, String> {
    #[cfg(any(target_os = "macos", windows))]
    native::service(&app)?.check(app.clone(), true);
    #[cfg(not(any(target_os = "macos", windows)))]
    return Err("native.updates.unsupported".into());
    #[allow(unreachable_code)]
    updates_snapshot(app)
}
#[tauri::command]
pub(crate) fn updates_install(
    app: tauri::AppHandle,
    abort_running: bool,
    artifact_id: String,
    force: Option<bool>,
) -> Result<Snapshot, String> {
    #[cfg(any(target_os = "macos", windows))]
    native::service(&app)?.install(
        app.clone(),
        abort_running,
        artifact_id,
        force.unwrap_or(false),
    )?;
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (abort_running, artifact_id, force);
        return Err("native.updates.unsupported".into());
    }
    #[allow(unreachable_code)]
    updates_snapshot(app)
}
#[cfg(not(any(target_os = "macos", windows)))]
#[tauri::command]
pub(crate) fn updates_preparation_status(token: String) -> Result<serde_json::Value, String> {
    let _ = token;
    Err("native.updates.unsupported".into())
}
#[cfg(not(any(target_os = "macos", windows)))]
#[tauri::command]
pub(crate) fn updates_prepare_ack(
    token: String,
    approved: bool,
    reason: Option<String>,
) -> Result<(), String> {
    let _ = (token, approved, reason);
    Err("native.updates.unsupported".into())
}
#[cfg(any(target_os = "macos", windows))]
#[tauri::command]
pub(crate) fn updates_preparation_status(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    token: String,
) -> Result<lifecycle::Status, String> {
    app.state::<Updates>()
        .preparation
        .status(window.label(), &token)
}
#[cfg(any(target_os = "macos", windows))]
#[tauri::command]
pub(crate) fn updates_prepare_ack(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    token: String,
    approved: bool,
    reason: Option<String>,
) -> Result<(), String> {
    app.state::<Updates>().preparation.acknowledge(
        &app,
        window.label(),
        &token,
        approved,
        reason.as_deref(),
    )
}
