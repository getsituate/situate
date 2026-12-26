#[cfg(any(desktop, target_os = "ios", test))]
use std::{fs, io, io::Write, path::Path};

#[cfg(any(desktop, target_os = "ios", test))]
const RECORD: &str = "sync-pilot-v1.json";

#[cfg(any(desktop, target_os = "ios", test))]
pub(crate) fn preference(dir: &Path, update: Option<bool>) -> io::Result<bool> {
    if !available() {
        return Ok(false);
    }
    stored_preference(dir, update)
}

#[cfg(windows)]
fn read_preference(path: &Path) -> io::Result<Vec<u8>> {
    use situate_host::{SyncStorage, SyncStorageHost};
    use std::io::Read;

    let file = SyncStorage::open_record(path)?;
    let mut bytes = Vec::new();
    const MAX_BYTES: u64 = 1024;
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

#[cfg(all(not(windows), any(desktop, target_os = "ios", test)))]
use fs::read as read_preference;

#[cfg(any(desktop, target_os = "ios", test))]
fn stored_preference(dir: &Path, update: Option<bool>) -> io::Result<bool> {
    let path = dir.join(RECORD);
    let saved = match read_preference(&path) {
        Ok(bytes) => serde_json::from_slice::<bool>(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error),
    };
    let Some(enabled) = update else {
        return Ok(saved);
    };
    fs::create_dir_all(dir)?;
    let mut pending = tempfile::NamedTempFile::new_in(dir)?;
    #[cfg(windows)]
    {
        use situate_host::{SyncStorage, SyncStorageHost};
        SyncStorage::check_record(pending.as_file())?;
    }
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

#[cfg(any(desktop, target_os = "ios", test))]
pub(crate) fn available() -> bool {
    #[cfg(sync_smoke)]
    return crate::native_smoke::sync::active();
    #[cfg(not(sync_smoke))]
    {
        cfg!(hosted_sync)
            || (cfg!(all(target_os = "macos", dev, debug_assertions))
                && crate::sync_account::local_http::LocalHttp::capture().is_some())
    }
}

#[tauri::command]
pub(crate) async fn sync_pilot_preference(
    app: tauri::AppHandle,
    enabled: Option<bool>,
) -> Result<Option<bool>, &'static str> {
    #[cfg(any(desktop, target_os = "ios"))]
    {
        use tauri::{Emitter, Manager};
        if !available() {
            return Ok(None);
        }
        let error = "syncPilot.saveFailed";
        let dir = app.path().app_local_data_dir().map_err(|_| error)?;
        static CHANGES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _change = CHANGES.lock().await;
        let saved = tauri::async_runtime::spawn_blocking(move || preference(&dir, enabled))
            .await
            .map_err(|_| error)?
            .map_err(|_| error)?;
        if enabled.is_some() {
            #[cfg(any(target_vendor = "apple", windows))]
            crate::sync_account::setup::exchange::runtime::preference_changed(&app, saved);
            let _ = app.emit("sync-pilot-preference-changed", saved);
        }
        Ok(Some(saved))
    }
    #[cfg(not(any(desktop, target_os = "ios")))]
    {
        let _ = (app, enabled);
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(hosted_sync)]
    #[test]
    fn pilot_requires_explicit_opt_in_and_remembers_disabling_it() {
        let temp = tempfile::tempdir().unwrap();
        assert!(available());
        let service = crate::sync_account::Service::capture();
        assert!(service.local_http().is_some());
        assert!(!preference(temp.path(), None).unwrap());
        assert!(preference(temp.path(), Some(true)).unwrap());
        assert!(preference(temp.path(), None).unwrap());
        assert!(!preference(temp.path(), Some(false)).unwrap());
        assert!(!preference(temp.path(), None).unwrap());
    }

    #[cfg(all(any(desktop, target_os = "ios"), not(hosted_sync)))]
    #[test]
    fn normal_startup_ignores_saved_opt_in_and_cannot_enable_sync() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(RECORD);
        fs::write(&path, b"true\n").unwrap();

        assert!(!available());
        assert!(
            crate::sync_account::Service::capture()
                .local_http()
                .is_none()
        );
        assert!(!preference(temp.path(), None).unwrap());
        assert!(!preference(temp.path(), Some(true)).unwrap());
        assert!(!preference(temp.path(), Some(false)).unwrap());
        assert_eq!(fs::read(path).unwrap(), b"true\n");
    }

    #[cfg(all(target_os = "macos", dev, debug_assertions, not(sync_smoke)))]
    #[test]
    fn desktop_pilot_requires_a_local_handoff_and_explicit_opt_in() {
        const CHILD: &str = "SITUATE_TEST_PILOT_HANDOFF";
        if let Ok(expected) = std::env::var(CHILD) {
            let enabled = expected == "local";
            let dir = tempfile::tempdir().unwrap();
            let service = crate::sync_account::Service::capture();
            assert_eq!(service.local_http().is_some(), enabled);
            assert_eq!(available(), enabled);
            assert!(!preference(dir.path(), None).unwrap());
            assert_eq!(preference(dir.path(), Some(true)).unwrap(), enabled);
            assert_eq!(preference(dir.path(), None).unwrap(), enabled);
            assert!(!preference(dir.path(), Some(false)).unwrap());
            if let Some(http) = service.local_http() {
                let request = http
                    .request(reqwest::Method::POST, "/v1/sync/records")
                    .build()
                    .unwrap();
                assert_eq!(
                    request.url().as_str(),
                    "https://127.0.0.1:41231/v1/sync/records"
                );
            }
            return;
        }

        for (case, url, profile) in [
            ("local", "https://127.0.0.1:41231", "primary"),
            ("external", "https://sync.example.invalid", "primary"),
            ("invalid-profile", "https://127.0.0.1:41231", "../primary"),
        ] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "sync_pilot::tests::desktop_pilot_requires_a_local_handoff_and_explicit_opt_in",
                ])
                .env(CHILD, case)
                .env("SITUATE_DEV_SYNC_API_URL", url)
                .env(
                    "SITUATE_DEV_SYNC_API_CA",
                    include_str!("../../../../tools/dev-tui/tests/fixtures/sync-first-ca.b64")
                        .trim_end(),
                )
                .env("SITUATE_DEV_SYNC_SERVICE_NAMESPACE", "ab".repeat(32))
                .env("SITUATE_DEV_SYNC_PROFILE", profile)
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{case}: {output:?}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn linked_preference_cannot_enable_sync_or_be_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let other = temp.path().join("other");
        fs::write(&other, b"true\n").unwrap();
        let record = temp.path().join(RECORD);
        fs::hard_link(&other, &record).unwrap();
        assert!(stored_preference(temp.path(), None).is_err());
        assert!(stored_preference(temp.path(), Some(false)).is_err());
        assert_eq!(fs::read(record).unwrap(), b"true\n");
    }

    #[test]
    fn defaults_off_and_preserves_choices_on_reopen() {
        let temp = tempfile::tempdir().unwrap();
        let app_data = temp.path().join("app");
        assert!(!stored_preference(&app_data, None).unwrap());
        assert!(!app_data.exists());
        assert!(stored_preference(&app_data, Some(true)).unwrap());
        assert!(stored_preference(&app_data, None).unwrap());
        assert!(!stored_preference(&app_data, Some(false)).unwrap());
        assert!(!stored_preference(&app_data, None).unwrap());
    }

    #[test]
    fn does_not_overwrite_an_unreadable_stored_preference() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(RECORD);
        fs::write(&path, b"{\"unrecognized\":true}").unwrap();
        assert!(stored_preference(temp.path(), None).is_err());
        assert!(stored_preference(temp.path(), Some(false)).is_err());
        assert_eq!(fs::read(path).unwrap(), b"{\"unrecognized\":true}");
    }
}
