#[cfg(any(desktop, test))]
use std::{fs, io, io::Write, path::Path};

#[cfg(any(desktop, test))]
const RECORD: &str = "sync-pilot-v1.json";

#[cfg(any(desktop, test))]
pub(crate) fn preference(dir: &Path, update: Option<bool>) -> io::Result<bool> {
    let path = dir.join(RECORD);
    let saved = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<bool>(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let Some(enabled) = update else {
        return Ok(saved);
    };
    fs::create_dir_all(dir)?;
    let mut pending = tempfile::NamedTempFile::new_in(dir)?;
    pending.write_all(if enabled { b"true\n" } else { b"false\n" })?;
    pending.as_file().sync_all()?;
    #[cfg(windows)]
    situate_host_windows::fs::replace_file_write_through(&pending.into_temp_path(), &path)?;
    #[cfg(unix)]
    {
        pending.persist(&path)?;
        fs::File::open(dir)?.sync_all()?;
        if let Some(parent) = dir.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
    }
    Ok(enabled)
}

#[cfg(desktop)]
fn available(service: &crate::sync_account::Service) -> bool {
    cfg!(all(dev, debug_assertions)) || service.local_http().is_some()
}

#[tauri::command]
pub(crate) async fn sync_pilot_preference(
    app: tauri::AppHandle,
    enabled: Option<bool>,
) -> Result<Option<bool>, &'static str> {
    #[cfg(desktop)]
    {
        use tauri::{Emitter, Manager};
        if !available(&app.state::<crate::sync_account::Service>()) {
            return Ok(None);
        }
        let error = "syncPilot.saveFailed";
        let dir = app.path().app_local_data_dir().map_err(|_| error)?;
        let saved = tauri::async_runtime::spawn_blocking(move || preference(&dir, enabled))
            .await
            .map_err(|_| error)?
            .map_err(|_| error)?;
        if enabled.is_some() {
            #[cfg(target_os = "macos")]
            crate::sync_account::setup::exchange::runtime::reset_streams(&app);
            let _ = app.emit("sync-pilot-preference-changed", saved);
        }
        Ok(Some(saved))
    }
    #[cfg(not(desktop))]
    {
        let _ = (app, enabled);
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(desktop)]
    #[test]
    fn a_development_build_exposes_the_pilot_without_a_service() {
        let service = crate::sync_account::Service::from_local_http(None);
        assert_eq!(available(&service), cfg!(all(dev, debug_assertions)));
    }

    #[test]
    fn defaults_off_and_preserves_choices_on_reopen() {
        let temp = tempfile::tempdir().unwrap();
        let app_data = temp.path().join("app");
        assert!(!preference(&app_data, None).unwrap());
        assert!(!app_data.exists());
        assert!(preference(&app_data, Some(true)).unwrap());
        assert!(preference(&app_data, None).unwrap());
        assert!(!preference(&app_data, Some(false)).unwrap());
        assert!(!preference(&app_data, None).unwrap());
    }

    #[test]
    fn does_not_overwrite_an_unreadable_preference() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(RECORD);
        fs::write(&path, b"{\"unrecognized\":true}").unwrap();
        assert!(preference(temp.path(), None).is_err());
        assert!(preference(temp.path(), Some(false)).is_err());
        assert_eq!(fs::read(path).unwrap(), b"{\"unrecognized\":true}");
    }
}
