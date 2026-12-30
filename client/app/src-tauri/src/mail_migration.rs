use situate_core::{
    ai_storage::{KeyStore, Storage},
    plugins::mail_retirement,
};
use std::path::Path;
use tauri::Manager;

const FAILED: &str = "native.plugins.mailCleanupFailed";

pub(crate) fn forget_account(
    store: &Storage,
    keys: &impl KeyStore,
    scope: &str,
    root: &Path,
) -> Result<bool, String> {
    let _lock = store.lock_credentials()?;
    let Some(bytes) = store.load_and_upgrade(keys)? else {
        return Ok(false);
    };
    let mut device: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| FAILED)?;
    if device["version"] != 1 {
        return Err(FAILED.into());
    }
    let workspaces = device["workspaces"].as_object_mut().ok_or(FAILED)?;
    if workspaces.remove(scope).is_none() {
        return Ok(false);
    }
    mail_retirement::remember_missing(root)?;
    if workspaces.is_empty() && device.as_object().is_some_and(|fields| fields.len() == 2) {
        store.remove(keys)?;
    } else {
        store.save(keys, &serde_json::to_vec(&device).map_err(|_| FAILED)?)?;
    }
    Ok(true)
}

fn cleanup(app: &tauri::AppHandle, scope: &str, root: &Path) -> Result<(), String> {
    let data = app.path().app_local_data_dir().map_err(|_| FAILED)?;
    let credentials = crate::provider_platform::credential_dir(app)?;
    for name in ["google", "gmail"] {
        match std::fs::remove_file(data.join(format!("{name}-experiment"))) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(FAILED.into()),
        }
        let dir = credentials.join(format!("{name}-plugin"));
        if dir.join(".situate").try_exists().map_err(|_| FAILED)? {
            let store = Storage::open(&dir, &format!("{name}-plugin-device-v1"))?;
            forget_account(&store, &crate::ai::OsKeys(app.clone()), scope, root)?;
        }
    }
    Ok(())
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Notice {
    kind: &'static str,
    cleanup_error: Option<&'static str>,
}

fn report(
    notice: Option<&'static str>,
    cleanup: Result<(), String>,
) -> Result<Option<Notice>, String> {
    let Some(kind) = notice else {
        return cleanup.map(|()| None).map_err(|_| FAILED.into());
    };
    Ok(Some(Notice {
        kind,
        cleanup_error: cleanup.is_err().then_some(FAILED),
    }))
}

#[tauri::command]
pub(crate) async fn mail_migration(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    dismiss: bool,
) -> Result<Option<Notice>, String> {
    let label = window.label().to_owned();
    let session = crate::workspaces::authorization_session_async(&app, &label, &scope).await?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::workspaces::with_authorization_session(&app, &label, &session, |location| {
            let Some(root) = crate::files::local_root(&app, location)? else {
                return Ok(None);
            };
            let result = if dismiss {
                Ok(())
            } else {
                cleanup(&app, &scope, &root)
            };
            report(mail_retirement::notice(&root, dismiss)?, result)
        })
    })
    .await
    .map_err(|_| FAILED)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_mail_cleanup_failure_does_not_hide_removal_or_claim_it() {
        let failure = || Err("storage error".to_owned());
        let notice = report(Some("removed"), failure()).unwrap().unwrap();
        assert_eq!(notice.kind, "removed");
        assert_eq!(notice.cleanup_error, Some(FAILED));
        assert_eq!(report(None, failure()).unwrap_err(), FAILED);
        assert!(report(None, Ok(())).unwrap().is_none());
    }
}
