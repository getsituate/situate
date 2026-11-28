use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path, sync::Mutex};
use tauri::{AppHandle, LogicalSize, Manager, WebviewWindow, Window, WindowEvent};

const FILE_NAME: &str = "window-placement-v1.json";

#[derive(Default)]
pub(crate) struct LastFocused(Mutex<Option<String>>);

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "mode")]
enum Placement {
    Windowed { width: f64, height: f64 },
    Maximized,
    Fullscreen,
}

impl Placement {
    fn capture(window: &WebviewWindow) -> tauri::Result<Self> {
        if window.is_fullscreen()? {
            return Ok(Self::Fullscreen);
        }
        if window.is_maximized()? {
            return Ok(Self::Maximized);
        }
        let size = window.inner_size()?.to_logical(window.scale_factor()?);
        Ok(Self::Windowed {
            width: size.width,
            height: size.height,
        })
    }

    fn load(path: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }

    fn save(self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let parent = path.parent().expect("placement file lives in app data");
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&serde_json::to_vec(&self)?)?;
        file.persist(path)?;
        Ok(())
    }
}

fn fit_size(width: f64, height: f64, available: LogicalSize<f64>) -> Option<LogicalSize<f64>> {
    if width <= 0.0 || height <= 0.0 || !width.is_finite() || !height.is_finite() {
        return None;
    }
    Some(LogicalSize::new(
        width.min(available.width),
        height.min(available.height),
    ))
}

pub(crate) fn restore(window: &WebviewWindow) {
    let Some(placement) = window
        .app_handle()
        .path()
        .app_data_dir()
        .ok()
        .and_then(|dir| Placement::load(&dir.join(FILE_NAME)))
    else {
        return;
    };
    let result = match placement {
        Placement::Fullscreen => window.set_fullscreen(true),
        Placement::Maximized => window.maximize(),
        Placement::Windowed { width, height } => (|| {
            let Some(monitor) = window.current_monitor()?.or(window.primary_monitor()?) else {
                return Ok(());
            };
            let outer = window.outer_size()?;
            let inner = window.inner_size()?;
            let available = monitor.work_area().size;
            let available = tauri::PhysicalSize::new(
                available
                    .width
                    .saturating_sub(outer.width.saturating_sub(inner.width)),
                available
                    .height
                    .saturating_sub(outer.height.saturating_sub(inner.height)),
            )
            .to_logical(monitor.scale_factor());
            if let Some(size) = fit_size(width, height, available) {
                window.set_size(size)?;
            }
            Ok(())
        })(),
    };
    if result.is_err() {
        crate::diagnostics::runtime_failure(window.app_handle(), "window", "restore");
    }
}

fn remember(window: &WebviewWindow) {
    if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(true) {
        return;
    }
    let app = window.app_handle();
    let save = || -> Result<(), Box<dyn std::error::Error>> {
        let path = app.path().app_data_dir()?.join(FILE_NAME);
        let placement = Placement::capture(window)?;
        if Placement::load(&path) != Some(placement) {
            placement.save(&path)?;
        }
        Ok(())
    };
    if save().is_err() {
        crate::diagnostics::runtime_failure(app, "window", "save");
    }
}

pub(crate) fn window_event(window: &Window, event: &WindowEvent) {
    let label = window.label();
    if label != "main" && !label.starts_with("workspace-") {
        return;
    }
    match event {
        WindowEvent::Focused(true) => {
            let state = window.app_handle().state::<LastFocused>();
            *state.0.lock().unwrap() = Some(label.to_owned());
        }
        WindowEvent::CloseRequested { .. } => {
            if let Some(window) = window.app_handle().get_webview_window(label) {
                remember(&window);
            }
        }
        _ => {}
    }
}

pub(crate) fn remember_on_exit(app: &AppHandle) {
    let label = app.state::<LastFocused>().0.lock().unwrap().clone();
    if let Some(window) = label.and_then(|label| app.get_webview_window(&label)) {
        remember(&window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopens_with_last_window_mode_and_size() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(FILE_NAME);
        assert_eq!(Placement::load(&path), None);
        for placement in [
            Placement::Fullscreen,
            Placement::Maximized,
            Placement::Windowed {
                width: 960.0,
                height: 640.0,
            },
        ] {
            placement.save(&path).unwrap();
            assert_eq!(Placement::load(&path), Some(placement));
        }
        fs::write(&path, b"{").unwrap();
        assert_eq!(Placement::load(&path), None);
    }

    #[test]
    fn fits_saved_size_on_smaller_displays() {
        let available = LogicalSize::new(1100.0, 700.0);
        assert_eq!(
            fit_size(1400.0, 640.0, available),
            Some(LogicalSize::new(1100.0, 640.0))
        );
        assert_eq!(fit_size(0.0, 640.0, available), None);
    }
}
