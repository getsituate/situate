use situate_core::ai_storage::ConversationDevice;
use situate_core::workspaces::Location;
use situate_migrations::{MigrationError, MigrationErrorKind, WorkspaceLease};
use tauri::{Emitter, Manager};

// Startup restoration holds the workspace registry until all sessions are ready.
// A webview that subscribes mid-migration must be able to read progress independently.
#[derive(Default)]
pub(crate) struct Migrations(std::sync::Mutex<Vec<String>>);

#[tauri::command]
pub(crate) fn workspace_migrating(
    window: tauri::WebviewWindow,
    active: tauri::State<'_, Migrations>,
) -> bool {
    active
        .0
        .lock()
        .unwrap()
        .iter()
        .any(|label| label == window.label())
}

struct Progress<'a> {
    app: &'a tauri::AppHandle,
    window: &'a str,
}

impl<'a> Progress<'a> {
    fn start(app: &'a tauri::AppHandle, window: Option<&'a str>) -> Self {
        let label = window.unwrap_or("main");
        app.state::<Migrations>()
            .0
            .lock()
            .unwrap()
            .push(label.to_owned());
        let _ = app.emit_to(label, "workspace-migration", true);
        if window.is_none()
            && let Some(main) = app.get_webview_window(label)
        {
            let _ = main.show();
        }
        Self { app, window: label }
    }
}

impl Drop for Progress<'_> {
    fn drop(&mut self) {
        let state = self.app.state::<Migrations>();
        let mut active = state.0.lock().unwrap();
        if let Some(index) = active.iter().position(|label| label == self.window) {
            active.swap_remove(index);
        }
        if !active.iter().any(|label| label == self.window) {
            drop(active);
            let _ = self.app.emit_to(self.window, "workspace-migration", false);
        }
    }
}

pub(crate) struct PreparedWorkspace {
    _conversations: Option<ConversationDevice>,
    #[cfg(desktop)]
    _activation: Option<situate_core::plugins::device_activation::DeviceActivation>,
    // Drop the OS lock before releasing the native access grant.
    #[cfg(not(target_os = "ios"))]
    _lease: WorkspaceLease,
    #[cfg(target_os = "ios")]
    lease: std::sync::OnceLock<WorkspaceLease>,
    #[cfg(target_os = "ios")]
    provider: bool,
    #[cfg(target_os = "ios")]
    upgrade: LocalUpgrade,
    #[cfg(target_os = "ios")]
    activation: std::sync::OnceLock<situate_core::plugins::device_activation::DeviceActivation>,
    #[cfg(target_os = "ios")]
    access: tauri_plugin_workspace_access::SessionAccess,
    #[cfg(target_os = "ios")]
    pub(crate) provider_identity: std::sync::OnceLock<String>,
}

impl PreparedWorkspace {
    pub(crate) fn validate(&self) -> Result<(), String> {
        #[cfg(target_os = "ios")]
        if self.provider {
            return self.with_provider(false, &[], |_, _| Ok(()));
        }
        #[cfg(target_os = "ios")]
        let lease = self
            .lease
            .get()
            .ok_or("native.workspace.migration.unavailable")?;
        #[cfg(not(target_os = "ios"))]
        let lease = &self._lease;
        lease.validate().map_err(localized_error)
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn with_provider<T>(
        &self,
        writing: bool,
        paths: &[&str],
        operation: impl FnOnce(&std::path::Path, Option<&str>) -> Result<T, String>,
    ) -> Result<T, String> {
        self.access.coordinate(writing, paths, |root, reason| {
            if situate_core::workspace_identity::read(root).as_ref() != self.provider_identity.get()
            {
                return Err("native.provider.access.grantAgain".into());
            }
            if let Some(current) = self.lease.get() {
                current.validate().map_err(localized_error)?;
            } else if writing {
                self.lease
                    .set(prepare_root(root, Some(&self.upgrade))?)
                    .map_err(|_| "native.workspace.migration.busy")?;
            } else {
                situate_migrations::inspect_provider(root).map_err(localized_error)?;
            }
            if writing && self.activation.get().is_none() {
                let owner = situate_core::plugins::device_activation::DeviceActivation::prepare(
                    root,
                    &self.upgrade.profile,
                )?;
                self.activation
                    .set(owner)
                    .map_err(|_| "native.workspace.migration.busy")?;
            }
            operation(root, reason)
        })
    }

    #[cfg(desktop)]
    pub(crate) fn with_device_activation(
        mut self,
        app: &tauri::AppHandle,
        root: &std::path::Path,
    ) -> Result<Self, String> {
        self.validate()?;
        let data = device_profile(app)?;
        self._activation =
            Some(situate_core::plugins::device_activation::DeviceActivation::prepare(root, &data)?);
        self.validate()?;
        Ok(self)
    }

    #[cfg(any(desktop, target_os = "ios"))]
    fn capture_lease(&self) -> Result<&WorkspaceLease, MigrationError> {
        #[cfg(target_os = "ios")]
        return self
            .lease
            .get()
            .filter(|_| !self.provider)
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::PermissionDenied).into());
        #[cfg(not(target_os = "ios"))]
        Ok(&self._lease)
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn matches_installation(
        &self,
        installed: &situate_core::sync_portable_inventory::InstalledAdmission<'_>,
    ) -> Result<(), String> {
        self.capture_lease()
            .map_err(localized_error)?
            .matches_opened(installed.root(), installed.marker())
            .map_err(localized_error)
    }

    #[cfg(any(desktop, target_os = "ios"))]
    pub(crate) fn validate_for_capture(&self) -> Result<(), MigrationError> {
        self.capture_lease()?.validate()
    }
}

pub(crate) fn device_profile(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    let path = app
        .path()
        .app_local_data_dir()
        .map_err(|_| "native.workspace.migration.unavailable")?;
    std::fs::create_dir_all(&path).map_err(|_| "native.workspace.migration.unavailable")?;
    path.canonicalize()
        .map_err(|_| "native.workspace.migration.unavailable".into())
}

pub(crate) fn prepare(
    app: &tauri::AppHandle,
    location: &Location,
    known_local: bool,
    window: Option<&str>,
) -> Result<PreparedWorkspace, String> {
    let upgrade = local_upgrade(app, known_local, window)?;
    #[cfg(target_os = "ios")]
    return prepare_ios(app, location, upgrade, None);
    #[cfg(not(target_os = "ios"))]
    {
        let root = crate::files::local_root(app, location)?
            .ok_or("native.workspace.migration.unavailable")?;
        let preparation = prepare_profile(&root, Some(&upgrade))?;
        #[cfg(desktop)]
        return preparation.with_device_activation(app, &root);
        #[cfg(not(desktop))]
        Ok(preparation)
    }
}

fn local_upgrade(
    app: &tauri::AppHandle,
    known_local: bool,
    window: Option<&str>,
) -> Result<LocalUpgrade, String> {
    let layout = app
        .path()
        .app_data_dir()
        .map_err(|_| "native.layout.storage.failed")?;
    std::fs::create_dir_all(&layout).map_err(|_| "native.layout.storage.failed")?;
    Ok(LocalUpgrade {
        app: app.clone(),
        window: window.map(str::to_owned),
        profile: device_profile(app)?,
        layout: layout
            .canonicalize()
            .map_err(|_| "native.layout.storage.failed")?,
        known_local,
    })
}

#[cfg(target_os = "ios")]
pub(crate) fn prepare_ios_installation(
    app: &tauri::AppHandle,
    location: &Location,
    installed: &situate_core::sync_portable_inventory::InstalledAdmission<'_>,
    window: Option<&str>,
) -> Result<PreparedWorkspace, String> {
    if !location.supports_sync() || location.id != installed.location()?.id {
        return Err("syncRestore.destinationChanged".into());
    }
    prepare_ios(
        app,
        location,
        local_upgrade(app, false, window)?,
        Some(installed),
    )
}

#[cfg(target_os = "ios")]
fn prepare_ios(
    app: &tauri::AppHandle,
    location: &Location,
    upgrade: LocalUpgrade,
    installed: Option<&situate_core::sync_portable_inventory::InstalledAdmission<'_>>,
) -> Result<PreparedWorkspace, String> {
    let access = tauri_plugin_workspace_access::SessionAccess::begin(
        app,
        serde_json::to_value(location).map_err(|_| "native.workspace.provider.invalidResponse")?,
    )?;
    let provider = location.kind == "ios-bookmark";
    let (lease, provider_identity, conversations, activation) =
        access.coordinate(!provider, &[], |root, _| {
            if let Some(installed) = installed {
                installed
                    .verify()
                    .map_err(|_| "syncRestore.destinationChanged")?;
                if root
                    .canonicalize()
                    .map_err(|_| "syncRestore.destinationChanged")?
                    != installed.path()
                {
                    return Err("syncRestore.destinationChanged".into());
                }
            }
            let conversations = ConversationDevice::prepare(root, &upgrade.profile)?;
            if provider {
                situate_migrations::inspect_provider(root).map_err(localized_error)?;
                Ok((
                    None,
                    situate_core::workspace_identity::read(root),
                    conversations,
                    None,
                ))
            } else {
                let lease = match installed {
                    Some(installed) => installed_lease(
                        installed,
                        upgrade.window.as_deref().map(|label| (app, label)),
                    )?,
                    None => prepare_root(root, Some(&upgrade))?,
                };
                let activation =
                    situate_core::plugins::device_activation::DeviceActivation::prepare(
                        root,
                        &upgrade.profile,
                    )?;
                Ok((Some(lease), None, conversations, Some(activation)))
            }
        })?;
    Ok(PreparedWorkspace {
        _conversations: Some(conversations),
        lease: lease.map(std::sync::OnceLock::from).unwrap_or_default(),
        provider,
        upgrade,
        activation: activation
            .map(std::sync::OnceLock::from)
            .unwrap_or_default(),
        access,
        provider_identity: provider_identity
            .map(std::sync::OnceLock::from)
            .unwrap_or_default(),
    })
}

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn prepare_installation(
    profile: &std::path::Path,
    installed: &situate_core::sync_portable_inventory::InstalledAdmission<'_>,
    origin: Option<(&tauri::AppHandle, &str)>,
) -> Result<PreparedWorkspace, String> {
    Ok(PreparedWorkspace {
        _conversations: Some(ConversationDevice::prepare(installed.path(), profile)?),
        _activation: None,
        _lease: installed_lease(installed, origin)?,
    })
}

#[cfg(any(target_vendor = "apple", windows))]
fn installed_lease(
    installed: &situate_core::sync_portable_inventory::InstalledAdmission<'_>,
    origin: Option<(&tauri::AppHandle, &str)>,
) -> Result<WorkspaceLease, String> {
    let progress = std::cell::OnceCell::new();
    situate_migrations::MigrationHooks {
        plugin_history: Some(situate_core::plugins::sources::migrate_manifest_revision),
        workspace_history: Some(&situate_core::workspace_history::migrate),
        on_start: Some(&|| {
            if let Some((app, label)) = origin {
                progress.get_or_init(|| Progress::start(app, Some(label)));
            }
        }),
    }
    .prepare_opened(installed.path(), installed.root(), installed.marker())
    .map_err(localized_error)
}

#[cfg(all(test, desktop))]
pub(crate) fn prepare_capture_fixture(root: &std::path::Path) -> PreparedWorkspace {
    PreparedWorkspace {
        _conversations: None,
        _activation: None,
        _lease: situate_migrations::prepare(root).unwrap(),
    }
}

#[cfg(all(test, desktop))]
pub(crate) fn prepare_device_fixture(
    root: &std::path::Path,
    profile: &std::path::Path,
) -> Result<PreparedWorkspace, String> {
    Ok(PreparedWorkspace {
        _conversations: Some(ConversationDevice::prepare(root, profile)?),
        ..prepare_local(root)?
    })
}

#[cfg(all(test, not(target_os = "ios")))]
pub(crate) fn prepare_local(root: &std::path::Path) -> Result<PreparedWorkspace, String> {
    prepare_profile(root, None)
}

#[cfg(not(target_os = "ios"))]
fn prepare_profile(
    root: &std::path::Path,
    upgrade: Option<&LocalUpgrade>,
) -> Result<PreparedWorkspace, String> {
    let conversations = upgrade
        .map(|u| ConversationDevice::prepare(root, &u.profile))
        .transpose()?;
    Ok(PreparedWorkspace {
        _conversations: conversations,
        #[cfg(desktop)]
        _activation: None,
        _lease: prepare_root(root, upgrade)?,
    })
}

struct LocalUpgrade {
    app: tauri::AppHandle,
    window: Option<String>,
    profile: std::path::PathBuf,
    layout: std::path::PathBuf,
    known_local: bool,
}

fn prepare_root(
    root: &std::path::Path,
    upgrade: Option<&LocalUpgrade>,
) -> Result<WorkspaceLease, String> {
    let progress = std::cell::OnceCell::new();
    situate_migrations::MigrationHooks {
        on_start: Some(&|| {
            if let Some(upgrade) = upgrade {
                progress.get_or_init(|| Progress::start(&upgrade.app, upgrade.window.as_deref()));
            }
        }),
        plugin_history: Some(situate_core::plugins::sources::migrate_manifest_revision),
        workspace_history: Some(&|path| {
            if let Some(upgrade) = upgrade {
                situate_core::workspace_history::migrate_local(
                    path,
                    &upgrade.profile,
                    &upgrade.layout,
                    upgrade.known_local,
                )
            } else {
                situate_core::workspace_history::migrate(path)
            }
        }),
    }
    .prepare(root)
    .map_err(localized_error)
}

fn error_key(kind: MigrationErrorKind) -> &'static str {
    match kind {
        MigrationErrorKind::UpdateRequired => "native.workspace.migration.updateRequired",
        MigrationErrorKind::ReaderUpdateRequired => {
            "native.workspace.migration.readerUpdateRequired"
        }
        MigrationErrorKind::Busy => "native.workspace.migration.busy",
        MigrationErrorKind::MigrationFailed => "native.workspace.migration.failed",
        MigrationErrorKind::RestorationFailed => "native.workspace.migration.restorationFailed",
        MigrationErrorKind::CleanupFailed => "native.workspace.migration.cleanupFailed",
        _ => "native.workspace.migration.preparationFailed",
    }
}

pub(crate) fn migration_message(error: &MigrationError) -> String {
    situate_core::messages::error(
        error_key(error.kind()),
        match error.required_app_version() {
            Some(version) => serde_json::json!({"version": version}),
            None => serde_json::json!({}),
        },
    )
}

fn localized_error(error: MigrationError) -> String {
    let message = migration_message(&error);
    match std::error::Error::source(&error)
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .and_then(std::io::Error::raw_os_error)
    {
        Some(code) => situate_core::messages::error(
            "native.workspace.migration.fileSystemError",
            serde_json::json!({ "error": message, "code": code }),
        ),
        None => message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filesystem_error_codes_are_retained_without_raw_error_text() {
        let error = localized_error(std::io::Error::from_raw_os_error(13).into());
        let message: serde_json::Value = serde_json::from_str(&error).unwrap();
        assert_eq!(message["key"], "native.workspace.migration.fileSystemError");
        assert_eq!(message["params"]["code"], 13);
        let nested: serde_json::Value =
            serde_json::from_str(message["params"]["error"].as_str().unwrap()).unwrap();
        assert_eq!(
            nested["key"],
            "native.workspace.migration.preparationFailed"
        );
    }

    #[test]
    fn migration_failures_have_distinct_localized_outcomes() {
        for (kind, expected) in [
            (
                MigrationErrorKind::UpdateRequired,
                "native.workspace.migration.updateRequired",
            ),
            (MigrationErrorKind::Busy, "native.workspace.migration.busy"),
            (
                MigrationErrorKind::MigrationFailed,
                "native.workspace.migration.failed",
            ),
            (
                MigrationErrorKind::RestorationFailed,
                "native.workspace.migration.restorationFailed",
            ),
            (
                MigrationErrorKind::CleanupFailed,
                "native.workspace.migration.cleanupFailed",
            ),
            (
                MigrationErrorKind::InvalidMetadata,
                "native.workspace.migration.preparationFailed",
            ),
            (
                MigrationErrorKind::InvalidRegistry,
                "native.workspace.migration.preparationFailed",
            ),
            (
                MigrationErrorKind::Io,
                "native.workspace.migration.preparationFailed",
            ),
            (
                MigrationErrorKind::UnsafePath,
                "native.workspace.migration.preparationFailed",
            ),
            (
                MigrationErrorKind::ReaderUpdateRequired,
                "native.workspace.migration.readerUpdateRequired",
            ),
        ] {
            assert_eq!(error_key(kind), expected);
        }
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn existing_metadata_free_workspace_is_bootstrapped_without_replacing_legacy_state() {
        let root = tempfile::tempdir().unwrap();
        let managed = root.path().join(".situate");
        std::fs::create_dir(&managed).unwrap();
        let legacy = b"opaque retained state\0\xff";
        std::fs::write(managed.join("retained-state"), legacy).unwrap();
        let _prepared = prepare_local(root.path()).unwrap();
        assert_eq!(
            std::fs::read(managed.join("retained-state")).unwrap(),
            legacy
        );
        assert!(managed.join("migrations.json").is_file());
        assert!(!managed.join("localization.json").exists());
        assert!(!managed.join("native-onboarding.json").exists());
        assert!(managed.join("workspace.json").is_file());
        assert!(managed.join("history.git/refs/situate/files").is_file());
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn fresh_staged_metadata_is_preserved_at_session_preparation() {
        let root = tempfile::tempdir().unwrap();
        let managed = root.path().join(".situate");
        std::fs::create_dir(&managed).unwrap();
        let directory =
            cap_std::fs::Dir::open_ambient_dir(&managed, cap_std::ambient_authority()).unwrap();
        situate_migrations::initialize_fresh(&directory).unwrap();
        let initialized = std::fs::read(managed.join("migrations.json")).unwrap();
        let _prepared = prepare_local(root.path()).unwrap();
        assert_eq!(
            std::fs::read(managed.join("migrations.json")).unwrap(),
            initialized
        );
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn upgrades_published_workspace_offline_and_preserves_unknown_metadata() {
        let root = tempfile::tempdir().unwrap();
        let managed = root.path().join(".situate");
        std::fs::create_dir(&managed).unwrap();
        let bytes =
            br#"{"minimumAppVersion":"2026.11.27","lastAppliedMigration":3,"unknown":"retained"}"#;
        let path = managed.join("migrations.json");
        std::fs::write(&path, bytes).unwrap();
        for _ in 0..2 {
            let _prepared = prepare_local(root.path()).unwrap();
            let updated: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(updated["minimumReaderEpoch"], 5);
            assert_eq!(updated["unknown"], "retained");
        }
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn incompatible_workspace_returns_localized_update_required_without_initializing_stores() {
        let root = tempfile::tempdir().unwrap();
        let managed = root.path().join(".situate");
        std::fs::create_dir(&managed).unwrap();
        let metadata =
            br#"{"minimumAppVersion":"9999.0.0","lastAppliedMigration":1,"unknown":"retained"}"#;
        std::fs::write(managed.join("migrations.json"), metadata).unwrap();
        let error = match prepare_local(root.path()) {
            Ok(_) => panic!("an incompatible workspace must remain closed"),
            Err(error) => error,
        };
        let message: serde_json::Value = serde_json::from_str(&error).unwrap();
        assert_eq!(message["key"], "native.workspace.migration.updateRequired");
        assert_eq!(message["params"]["version"], "9999.0.0");
        assert_eq!(
            std::fs::read(managed.join("migrations.json")).unwrap(),
            metadata
        );
        assert_eq!(std::fs::read_dir(managed).unwrap().count(), 1);
    }

    #[test]
    fn browsing_provider_metadata_neither_bootstraps_nor_bypasses_compatibility() {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join(".situate");
        std::fs::create_dir(&marker).unwrap();
        situate_migrations::inspect_provider(root.path()).unwrap();
        assert_eq!(std::fs::read_dir(&marker).unwrap().count(), 0);
        std::fs::write(
            marker.join("migrations.json"),
            br#"{"minimumAppVersion":"9999.0.0","lastAppliedMigration":1}"#,
        )
        .unwrap();
        assert_eq!(
            situate_migrations::inspect_provider(root.path())
                .unwrap_err()
                .kind(),
            MigrationErrorKind::UpdateRequired
        );
        assert_eq!(std::fs::read_dir(&marker).unwrap().count(), 1);
    }

    #[test]
    fn lease_can_be_retained_by_shared_session_state() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<PreparedWorkspace>();
    }
}
