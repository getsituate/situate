pub(crate) mod reports;

use serde::Serialize;
use situate_core::diagnostics::{Incident, IncidentReader};
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tauri::Manager;

const UNAVAILABLE: &str = "settings.diagnostics.error";
const PREFERENCE: &str = "diagnostic-incident-indicator";

pub(crate) struct DiagnosticIncidents {
    admission: Arc<tokio::sync::Semaphore>,
    state: Mutex<State>,
}

impl Default for DiagnosticIncidents {
    fn default() -> Self {
        Self {
            admission: Arc::new(tokio::sync::Semaphore::new(8)),
            state: Mutex::default(),
        }
    }
}

#[derive(Default)]
struct State {
    reader: IncidentReader,
    reports: reports::Previews,
    // Store only the latest occurrence of each incident in the current snapshot.
    seen: HashMap<String, bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    indicator_enabled: bool,
    truncated: bool,
    incidents: Vec<Occurrence>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Occurrence {
    #[serde(flatten)]
    incident: Incident,
    latest_occurrence_seen: bool,
}

impl State {
    fn snapshot(&mut self, log_dir: &Path, preference: &Path) -> io::Result<Snapshot> {
        let indicator_enabled = indicator_enabled(preference)?;
        let history = self.reader.snapshot(log_dir)?;
        let incidents = history
            .incidents
            .iter()
            .map(|incident| Occurrence {
                latest_occurrence_seen: self
                    .seen
                    .get(&incident.latest_occurrence_id)
                    .copied()
                    .unwrap_or(false),
                incident: incident.clone(),
            })
            .collect::<Vec<_>>();
        self.seen = incidents
            .iter()
            .map(|item| {
                (
                    item.incident.latest_occurrence_id.clone(),
                    item.latest_occurrence_seen,
                )
            })
            .collect();
        Ok(Snapshot {
            indicator_enabled,
            truncated: history.truncated,
            incidents,
        })
    }

    fn mark_seen(&mut self, occurrence_id: &str) {
        if let Some(seen) = self.seen.get_mut(occurrence_id) {
            *seen = true;
        }
    }
}

fn indicator_enabled(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() == 0 => Ok(true),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn set_indicator(path: &Path, enabled: bool) -> io::Result<bool> {
    if enabled {
        let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(dir)?;
        let file = tempfile::NamedTempFile::new_in(dir)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
    } else {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(enabled)
}

fn preference_path(app: &tauri::AppHandle) -> io::Result<PathBuf> {
    app.path()
        .app_local_data_dir()
        .map(|dir| dir.join(PREFERENCE))
        .map_err(io::Error::other)
}

fn log_dir(app: &tauri::AppHandle) -> io::Result<PathBuf> {
    #[cfg(desktop)]
    {
        crate::diagnostics::desktop_log_dir(app)
    }
    #[cfg(target_os = "ios")]
    {
        crate::diagnostics::directories(app).map(|(logs, _, _)| logs)
    }
    #[cfg(not(any(desktop, target_os = "ios")))]
    {
        let _ = app;
        Err(io::ErrorKind::Unsupported.into())
    }
}

async fn run<T: Send + 'static>(
    window: tauri::WebviewWindow,
    operation: impl FnOnce(&tauri::AppHandle, &mut State) -> io::Result<T> + Send + 'static,
) -> Result<T, &'static str> {
    crate::recovery::local_window(&window).map_err(|_| UNAVAILABLE)?;
    let app = window.app_handle().clone();
    let permit = app
        .state::<DiagnosticIncidents>()
        .admission
        .clone()
        .try_acquire_owned()
        .map_err(|_| UNAVAILABLE)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let store = app.state::<DiagnosticIncidents>();
        let mut state = store.state.lock().map_err(|_| UNAVAILABLE)?;
        operation(&app, &mut state).map_err(|_| UNAVAILABLE)
    })
    .await
    .map_err(|_| UNAVAILABLE)?
}

#[tauri::command]
pub(crate) async fn diagnostic_incidents_snapshot(
    window: tauri::WebviewWindow,
) -> Result<Snapshot, &'static str> {
    run(window, |app, state| {
        state.snapshot(&log_dir(app)?, &preference_path(app)?)
    })
    .await
}

#[tauri::command]
pub(crate) async fn diagnostic_incidents_set_indicator(
    window: tauri::WebviewWindow,
    enabled: bool,
) -> Result<bool, &'static str> {
    run(window, move |app, _| {
        set_indicator(&preference_path(app)?, enabled)
    })
    .await
}

#[tauri::command]
pub(crate) async fn diagnostic_incidents_mark_seen(
    window: tauri::WebviewWindow,
    occurrence_id: String,
) -> Result<(), &'static str> {
    if occurrence_id.len() != 40 || !occurrence_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(UNAVAILABLE);
    }
    run(window, move |_, state| {
        state.mark_seen(&occurrence_id);
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests;
