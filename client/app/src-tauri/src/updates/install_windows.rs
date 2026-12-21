use super::{ERROR, InstallMode, Native, Phase, Updates};
use crate::updates::diagnostics;
use sha2::{Digest, Sha256};
use situate_host_windows::updater::{PreparedInstaller, installed_version};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::{Arc, Mutex},
};
use tauri::Manager;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
};

pub(in crate::updates) fn windows_installed_version(
    app: &tauri::AppHandle,
) -> Result<String, String> {
    let executable = std::env::current_exe().map_err(|_| ERROR)?;
    installed_version(&app.package_info().name, &executable).map_err(|_| ERROR.into())
}

pub(super) struct StagedInstaller {
    process: Mutex<Option<PreparedInstaller>>,
    _file: File,
}

impl StagedInstaller {
    pub(super) fn stage(
        cache: &crate::updates::cache::Cache,
        bytes: &[u8],
    ) -> Result<Self, String> {
        if !bytes.starts_with(b"MZ") {
            return Err(ERROR.into());
        }
        let path = cache.stage_return_installer(bytes)?;
        let file = lock_verified(&path, bytes.len() as u64, Sha256::digest(bytes).into())?;
        let process = PreparedInstaller::silent_restart(&path).map_err(|_| ERROR)?;
        Ok(Self {
            process: Mutex::new(Some(process)),
            _file: file,
        })
    }
}

// Deny writes and replacement from the content check through CreateProcessW.
fn lock_verified(path: &Path, size: u64, digest: [u8; 32]) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| ERROR)?;
    let info = file.metadata().map_err(|_| ERROR)?;
    if !info.is_file()
        || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || info.len() != size
    {
        return Err(ERROR.into());
    }
    let mut hash = Sha256::new();
    io::copy(&mut (&file).take(size), &mut hash).map_err(|_| ERROR)?;
    if <[u8; 32]>::from(hash.finalize()) != digest {
        return Err(ERROR.into());
    }
    Ok(file)
}

impl Native {
    pub(super) async fn handoff(
        self: &Arc<Self>,
        app: &tauri::AppHandle,
        token: String,
        artifact_id: String,
        forced: bool,
    ) {
        let owner = self.clone();
        let handle = app.clone();
        let prepared = tauri::async_runtime::spawn_blocking(move || {
            owner.prepare_installer(&handle, &artifact_id, InstallMode::Manual { forced })
        })
        .await;
        let state = app.state::<Updates>();
        let installer = match prepared {
            Ok(Ok(installer)) => installer,
            Ok(Err(error)) if error == "native.updates.recoveryRequired" => {
                self.recovery(app, forced);
                return;
            }
            Ok(Err(error)) => {
                state.preparation.unchanged(app, &token);
                self.failed(app, error, forced);
                return;
            }
            Err(_) => {
                self.recovery(app, forced);
                return;
            }
        };
        state.change(app, |snapshot| {
            snapshot.phase = Phase::Installing;
            snapshot.error = None;
        });
        if state.preparation.finalize(app, &token).is_err() {
            self.recovery(app, forced);
            return;
        }
        diagnostics::record(app, "install_replace", None, forced);
        if installer.start().is_err() {
            self.recovery(app, forced);
            return;
        }
        diagnostics::record(app, "install_restart", None, forced);
        app.exit(0);
    }

    pub(in crate::updates) fn return_target(
        &self,
        app: &tauri::AppHandle,
        staged: &super::Staged,
    ) -> Option<PreparedInstaller> {
        if windows_installed_version(app).ok()? != app.package_info().version.to_string() {
            return None;
        }
        staged.installer.process.lock().ok()?.take()
    }

    pub(super) fn commit_return(
        &self,
        app: &tauri::AppHandle,
        token: &str,
        _staged: &super::Staged,
        installer: PreparedInstaller,
    ) -> bool {
        let state = app.state::<Updates>();
        if state.preparation.finalize(app, token).is_err() || installer.start().is_err() {
            self.recovery(app, false);
            return false;
        }
        true
    }

    pub(in crate::updates) fn replace_on_quit(&self, app: &tauri::AppHandle, id: &str) -> bool {
        let Ok(installer) = self.prepare_installer(app, id, InstallMode::OnQuit) else {
            return false;
        };
        if !crate::updates::automatic::can_replace(app) {
            drop(installer);
            let _ = self.cache.clear_installing();
            return false;
        }
        diagnostics::record(app, "install_replace", None, false);
        installer.start().is_ok()
    }

    fn prepare_installer(
        &self,
        app: &tauri::AppHandle,
        id: &str,
        mode: InstallMode,
    ) -> Result<PreparedInstaller, String> {
        let forced = matches!(mode, InstallMode::Manual { forced: true });
        diagnostics::record(app, "install_validate", None, forced);
        let update = self.data.lock().map_err(|_| ERROR)?.confirmed(id)?;
        let record = self
            .cache
            .record()?
            .filter(|r| r.version == update.version)
            .ok_or(ERROR)?;
        let bytes = self.cache.read(&record)?;
        if !bytes.starts_with(b"MZ") || update.verify(&bytes).is_err() {
            diagnostics::record(app, "install_validate", Some("signature"), forced);
            return Err(ERROR.into());
        }
        let path = self.cache.stage_installer(&bytes)?;
        let result = (|| {
            let _file = lock_verified(&path, bytes.len() as u64, Sha256::digest(&bytes).into())?;
            if windows_installed_version(app).as_deref()
                != Ok(app.package_info().version.to_string().as_str())
            {
                self.cache.mark_installing(&update.version)?;
                return Err("native.updates.recoveryRequired".into());
            }
            self.cache.record_attempt(id)?;
            let installer = match mode {
                InstallMode::OnQuit => PreparedInstaller::silent(&path),
                InstallMode::Manual { .. } => PreparedInstaller::create(&path),
            }
            .map_err(|_| ERROR)?;
            self.cache.mark_installing(&update.version)?;
            Ok(installer)
        })();
        if result.is_err() && !self.cache.interrupted() {
            let _ = self.cache.remove_installer();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::cache::Cache;

    #[test]
    fn background_installer_is_independent_and_locked_until_handoff() {
        let directory = tempfile::tempdir().unwrap();
        let cache = Cache::open(directory.path().to_owned()).unwrap();
        let path = cache.stage_return_installer(b"MZ-original").unwrap();
        let manual = cache.stage_installer(b"MZ-manual").unwrap();
        let verify = || lock_verified(&path, 11, Sha256::digest(b"MZ-original").into());
        let lock = verify().unwrap();
        assert!(std::fs::write(&path, b"MZ-replaced").is_err());
        assert!(std::fs::remove_file(&path).is_err());
        drop(lock);
        std::fs::write(&path, b"MZ-replaced").unwrap();
        assert!(verify().is_err());
        assert_eq!(std::fs::read(&manual).unwrap(), b"MZ-manual");
        cache.remove_installer().unwrap();
        assert!(!path.exists());
        assert!(!manual.exists());
    }
}
