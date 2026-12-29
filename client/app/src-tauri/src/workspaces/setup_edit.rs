use super::*;
use situate_core::{
    ai_storage::Storage,
    appearance::{self, Accent},
    workspaces::{self, SetupMove},
};
use std::time::Duration;

const FAILED: &str = "native.workspace.move.failed";
const RECOVERY: &str = "native.workspace.move.recovery";
const BUSY: &str = "native.workspace.migration.busy";

#[derive(Serialize)]
pub struct Details {
    name: String,
    parent: Entry,
    accent: Accent,
    revision: Option<String>,
}

fn root(app: &tauri::AppHandle, location: &Location) -> Result<PathBuf, String> {
    #[cfg(target_os = "ios")]
    if location.kind == "ios-documents" {
        let documents = app
            .path()
            .document_dir()
            .map_err(|_| FAILED)?
            .canonicalize()
            .map_err(|_| FAILED)?;
        if location.handle == "." {
            return Ok(documents);
        }
        let relative = Path::new(&location.handle);
        if !relative
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(FAILED.into());
        }
        return Ok(documents.join(relative));
    }
    let _ = app;
    if cfg!(desktop) && location.kind == "path" && Path::new(&location.handle).is_absolute() {
        return Ok(location.handle.clone().into());
    }
    Err(FAILED.into())
}

fn describe(app: &tauri::AppHandle, path: &Path) -> Result<Location, String> {
    let _ = app;
    let handle = path.to_str().ok_or(FAILED)?.to_owned();
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&handle)
        .to_owned();
    #[cfg(target_os = "ios")]
    {
        let documents = app
            .path()
            .document_dir()
            .map_err(|_| FAILED)?
            .canonicalize()
            .map_err(|_| FAILED)?;
        let relative = path
            .strip_prefix(documents)
            .map_err(|_| FAILED)?
            .to_str()
            .ok_or(FAILED)?;
        let top = relative.is_empty();
        let label = "native.provider.documents.name".to_owned();
        Ok(Location {
            kind: "ios-documents".into(),
            id: format!("ios-documents:{relative}"),
            name: if top { label.clone() } else { name },
            display: if top {
                label
            } else {
                situate_core::messages::error(
                    "native.provider.documents.path",
                    serde_json::json!({"path":relative}),
                )
            },
            handle: if top { ".".into() } else { relative.into() },
        })
    }
    #[cfg(not(target_os = "ios"))]
    Ok(Location {
        kind: "path".into(),
        id: format!("path:{handle}"),
        name,
        display: handle.clone(),
        handle,
    })
}

fn setup_root(app: &tauri::AppHandle, location: &Location) -> Result<PathBuf, String> {
    let path = root(app, location)?;
    if describe(app, &path)?.id != location.id
        || stored_onboarding_flow(&path, &location.id)? != Some(OnboardingFlow::FirstDay)
    {
        return Err("native.workspace.session.inactive".into());
    }
    Ok(path)
}

#[tauri::command]
pub async fn workspace_setup_details(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
) -> Result<Details, String> {
    tauri::async_runtime::spawn_blocking(move || {
        with_current(&app, window.label(), &scope, |location| {
            let root = setup_root(&app, location)?;
            let parent = describe(&app, root.parent().ok_or(FAILED)?)?;
            let appearance = appearance::Storage::open(&root)?.snapshot()?;
            let result = Details {
                name: location.name.clone(),
                parent: Entry::from(&parent),
                accent: appearance.accent,
                revision: appearance.revision,
            };
            app.state::<Workspaces>()
                .inner
                .lock()
                .map_err(|_| FAILED)?
                .parents
                .insert(parent.id.clone(), parent);
            Ok(result)
        })
    })
    .await
    .map_err(|_| FAILED.to_owned())?
}

fn reconcile(app: &tauri::AppHandle, inner: &mut Inner, pending: &SetupMove) -> Result<(), String> {
    let (source, target) = pending.locations();
    let from = root(app, source)?;
    let to = root(app, target)?;
    if describe(app, &from)?.id != source.id || describe(app, &to)?.id != target.id {
        return Err(RECOVERY.into());
    }
    pending.reconcile(&from, &to, &mut inner.registry, &inner.path, || {
        crate::ai::attach_device_store(app, Storage::open(&to, &target.id)?)
    })
}

pub(super) fn recover(app: &tauri::AppHandle, inner: &mut Inner) -> Result<(), String> {
    if let Some(pending) = SetupMove::pending(&inner.path)? {
        reconcile(app, inner, &pending).map_err(|_| RECOVERY)?;
    }
    Ok(())
}

fn admit_setup_update<T>(acquire: impl FnMut() -> Result<Option<T>, String>) -> Result<T, String> {
    admit_setup_update_with_wait(acquire, std::thread::sleep)
}

fn admit_setup_update_with_wait<T>(
    mut acquire: impl FnMut() -> Result<Option<T>, String>,
    mut wait: impl FnMut(Duration),
) -> Result<T, String> {
    for attempt in 0..100 {
        if attempt != 0 {
            wait(Duration::from_millis(10));
        }
        if let Some(update) = acquire()? {
            return Ok(update);
        }
    }
    Err(BUSY.into())
}

#[cfg(test)]
#[test]
fn setup_update_waits_only_for_readers_before_admission() {
    let mut held = true;
    let admitted = admit_setup_update(|| {
        if std::mem::take(&mut held) {
            return Ok(None);
        }
        Ok(Some("ready"))
    });
    assert_eq!(admitted.unwrap(), "ready");

    let mut calls = 0;
    let rejected = admit_setup_update::<()>(|| {
        calls += 1;
        Err(BUSY.into())
    });
    assert_eq!(rejected.unwrap_err(), BUSY);
    assert_eq!(calls, 1);
}

#[cfg(test)]
#[test]
fn setup_update_rejects_a_persistently_held_workspace() {
    let mut attempts = 0;
    let mut waits = Vec::new();
    let result: Result<(), String> = admit_setup_update_with_wait(
        || {
            attempts += 1;
            Ok(None)
        },
        |delay| waits.push(delay),
    );
    assert_eq!(result.unwrap_err(), BUSY);
    assert_eq!(waits, [Duration::from_millis(10); 99]);
    assert_eq!(attempts, 100);
}

#[tauri::command]
pub async fn workspace_setup_update(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    parent: String,
    name: String,
    accent: Accent,
    revision: Option<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        workspaces::validate_name(&name)?;
        let state = app.state::<Workspaces>();
        let operations = state
            .current_session(window.label(), &scope, cfg!(mobile))?
            .operations;
        let (_lease, mut inner, location, from, folder, to) = admit_setup_update(|| {
            let lease = operations.lock().map_err(|_| BUSY)?;
            let inner = state.inner.lock().map_err(|_| FAILED)?;
            let current = scoped_session(&inner.sessions, window.label(), &scope, cfg!(mobile))?;
            if !Arc::ptr_eq(&operations, &current.operations)
                || inner.error.is_some()
                || !inner.ready
                || state.quitting.load(Ordering::SeqCst)
                || crate::lifecycle::quit_pending(&app)
                || crate::recovery::admission_held(&app, Some(&scope))
            {
                return Err(BUSY.into());
            }
            let preparation = current.preparation.as_ref().ok_or(BUSY)?;
            preparation.validate()?;
            let location = current.location.clone();
            let from = setup_root(&app, &location)?;
            let selected = inner
                .parents
                .get(&parent)
                .ok_or("native.workspace.parent.chooseAgain")?;
            let folder = root(&app, selected)?;
            if folder.canonicalize().map_err(|_| FAILED)? != folder {
                return Err(FAILED.into());
            }
            let to = folder.join(&name);
            // Background readers retain the old path. Release both locks so they can finish.
            if to != from && Arc::strong_count(preparation) != 1 {
                return Ok(None);
            }
            Ok(Some((lease, inner, location, from, folder, to)))
        })?;
        if to == from {
            appearance::Storage::open(&from)?.update(accent, revision.as_deref())?;
            return Ok(scope);
        }
        let target = describe(&app, &to)?;
        if inner
            .registry
            .known
            .iter()
            .chain(&inner.registry.restore)
            .any(|l| l.id == target.id)
            || inner.sessions.iter().any(|s| s.location.id == target.id)
        {
            return Err("native.workspace.move.assigned".into());
        }
        crate::ai::ensure_idle(&app, &scope)?;
        if crate::dictation::active(&app, &scope) {
            return Err(BUSY.into());
        }
        let mut pending = SetupMove::plan(&location, &target, &from, accent, revision)?;
        let index = inner
            .sessions
            .iter()
            .position(|s| s.location.id == scope)
            .ok_or(BUSY)?;
        let result = relocate(&app, &mut inner, index, &mut pending, &from, &folder);
        if inner.error.is_some() {
            drop(inner);
            emit(&app);
            return Err(RECOVERY.into());
        }
        result?;
        app.state::<crate::ai::Ai>()
            .relocate_setup(&scope, &target.id);
        let session = &mut inner.sessions[index];
        session.location = target.clone();
        session.restart_storage(&app);
        drop(inner);
        #[cfg(desktop)]
        {
            let _ = window.set_title(&format!("{} — {}", target.name, app.package_info().name));
            for other in app
                .webview_windows()
                .values()
                .filter(|w| w.label() != window.label())
            {
                let _ = other.emit_to(other.label(), "workspaces-changed", ());
            }
        }
        Ok(target.id)
    })
    .await
    .map_err(|_| FAILED.to_owned())?
}

fn relocate(
    app: &tauri::AppHandle,
    inner: &mut Inner,
    index: usize,
    pending: &mut SetupMove,
    from: &Path,
    folder: &Path,
) -> Result<(), String> {
    let (source, target) = pending.locations();
    let (source, target) = (source.clone(), target.clone());
    let mut access = crate::files::CoordinatedAccess::begin(app, &source)?;
    let storage = crate::ai::attach_device_store(app, Storage::open(from, &source.id)?)?;
    // No other authorization may retain the old path while replacing the session lease.
    drop(inner.sessions[index].preparation.take());
    let result = (|| {
        let exclusive = situate_migrations::lock_current_exclusively(from).map_err(|_| BUSY)?;
        #[cfg(windows)]
        drop(exclusive);
        pending.publish(from, folder, storage, &inner.path)?;
        #[cfg(not(windows))]
        drop(exclusive);
        Ok::<_, String>(())
    })();
    let finish = (|| {
        access.finish()?;
        let committed = pending.committed(from, &root(app, &target)?)?;
        if committed != result.is_ok() {
            return Err(RECOVERY.into());
        }
        if committed {
            reconcile(app, inner, pending)?;
        }
        let actual = if committed { &target } else { &source };
        crate::workspace_preparation::prepare(
            app,
            actual,
            true,
            Some(&inner.sessions[index].window),
        )
        .map(Arc::new)
    })();
    match finish {
        Ok(prepared) => inner.sessions[index].preparation = Some(prepared),
        Err(_) => {
            inner.sessions.remove(index);
            inner.error = Some(RECOVERY.into());
        }
    }
    result
}
