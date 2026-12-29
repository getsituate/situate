use serde::{Deserialize, Serialize};
use situate_core::plugins::runtime::{Listing, Sources};
use std::time::Duration;

#[derive(Debug, Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    List {
        #[serde(rename = "knownRevision", default)]
        known_revision: Option<String>,
    },
    Load {
        #[serde(rename = "pluginId")]
        plugin_id: String,
        #[serde(default)]
        revision: Option<String>,
    },
    Check {
        #[serde(rename = "pluginId")]
        plugin_id: String,
    },
    Uninstall {
        #[serde(rename = "pluginId")]
        plugin_id: String,
        #[serde(rename = "expectedRevision", deserialize_with = "required_revision")]
        expected_revision: Option<String>,
    },
    Trust {
        trusted: Option<bool>,
        deferred: Vec<situate_core::plugins::sources::PackageRevision>,
    },
    Adopt {
        package: situate_core::plugins::sources::PackageRevision,
        automatic: bool,
        #[serde(rename = "expectedRevision")]
        expected_revision: String,
    },
    SetEnabled {
        #[serde(rename = "pluginId")]
        plugin_id: String,
        enabled: bool,
        #[serde(rename = "expectedRevision", deserialize_with = "required_revision")]
        expected_revision: Option<String>,
    },
}

fn required_revision<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer)
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "windows", test))]
impl Request {
    fn mutates(&self) -> bool {
        matches!(
            self,
            Self::Load { revision: None, .. }
                | Self::Trust { .. }
                | Self::Adopt { .. }
                | Self::SetEnabled { .. }
                | Self::Uninstall { .. }
        )
    }
    fn requires_plugins(&self) -> bool {
        matches!(
            self,
            Self::Load { .. }
                | Self::Check { .. }
                | Self::Adopt { .. }
                | Self::Trust { .. }
                | Self::SetEnabled { enabled: true, .. }
        )
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Reply {
    Unchanged {
        unchanged: bool,
    },
    Trust {
        trusted: bool,
    },
    List {
        trusted: bool,
        offers: std::collections::BTreeMap<String, Offer>,
        #[serde(flatten)]
        listing: Listing,
        platform: &'static str,
        #[serde(rename = "bundledGmailAvailable")]
        bundled_gmail_available: Option<bool>,
        #[serde(rename = "bundledGoogleAvailable")]
        bundled_google_available: Option<bool>,
    },
    Load(Box<Sources>),
    Check {
        enabled: bool,
    },
    SetEnabled {
        revision: String,
    },
    Uninstall {
        revision: Option<String>,
    },
}

#[derive(Debug, Serialize)]
pub struct Offer {
    revision: String,
    suggested: bool,
    draft: bool,
    deferred: bool,
}

fn retry_inventory_admission<T>(prepare: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    retry_inventory_admission_with_wait(prepare, std::thread::sleep)
}

fn retry_inventory_admission_with_wait<T>(
    prepare: impl FnMut() -> Result<T, String>,
    wait: impl FnMut(Duration),
) -> Result<T, String> {
    retry_lock_admission("native.plugins.stateBusy", prepare, wait)
}

pub(super) fn read_pinned_source(
    read: impl FnMut() -> Result<Sources, String>,
) -> Result<Sources, String> {
    retry_lock_admission("native.content.store.busy", read, std::thread::sleep)
}

fn retry_lock_admission<T>(
    busy: &str,
    mut prepare: impl FnMut() -> Result<T, String>,
    mut wait: impl FnMut(Duration),
) -> Result<T, String> {
    let mut result = prepare();
    for _ in 0..99 {
        if !matches!(&result, Err(error) if error == busy) {
            break;
        }
        // Retry only contention reported before a change to retained state.
        wait(Duration::from_millis(10));
        result = prepare();
    }
    result
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "windows", test))]
pub(super) fn dispatch(
    root: &std::path::Path,
    recovery: bool,
    request: Request,
) -> Result<Reply, String> {
    use situate_core::plugins::runtime;
    if recovery && request.requires_plugins() {
        return Err("native.plugins.recoveryBlocked".into());
    }
    match request {
        Request::List { .. } => listing_or_prepare(root, || {
            retry_inventory_admission(|| runtime::prepare(root))
        })
        .map(|listing| listing_reply(root, listing)),
        Request::Load {
            plugin_id,
            revision,
        } => {
            if let Some(revision) = revision {
                runtime::check_enabled(root, &plugin_id)?;
                let list = runtime::list(root)?;
                if list
                    .plugins
                    .iter()
                    .find(|p| p.id == plugin_id)
                    .and_then(|p| p.revision.as_deref())
                    != Some(revision.as_str())
                {
                    return Err("native.plugins.stateConflict".into());
                }
                let package = situate_core::plugins::sources::PackageRevision {
                    incarnation: None,
                    plugin_id,
                    revision,
                };
                let source = read_pinned_source(|| {
                    situate_core::plugins::sources::at_revision(root, &package)
                })?;
                source.manifest.require_compatible_app()?;
                Ok(Reply::Load(Box::new(source)))
            } else {
                runtime::check_enabled(root, &plugin_id)?;
                let listing = runtime::prepare(root)?;
                if let Some(error) = listing
                    .plugins
                    .iter()
                    .find(|p| p.id == plugin_id)
                    .and_then(|p| p.error.as_ref())
                {
                    return Err(error.clone());
                }
                runtime::load(root, &plugin_id)
                    .map(Box::new)
                    .map(Reply::Load)
            }
        }
        Request::Trust { trusted, deferred } => {
            use situate_core::plugins::device_setup;
            if deferred.len() > 128 {
                return Err("native.plugins.tooLarge".into());
            }
            for package in deferred {
                device_setup::defer(root, &package)?;
            }
            if let Some(value) = trusted {
                device_setup::set_trusted(root, value)?;
            }
            Ok(Reply::Trust {
                trusted: device_setup::trusted(root)?,
            })
        }
        Request::Adopt {
            package,
            automatic,
            expected_revision,
        } => runtime::adopt(root, &package, automatic, &expected_revision)
            .map(|revision| Reply::SetEnabled { revision }),
        Request::Check { plugin_id } => {
            runtime::check_enabled(root, &plugin_id).map(|_| Reply::Check { enabled: true })
        }
        Request::Uninstall {
            plugin_id,
            expected_revision,
        } => runtime::uninstall(root, &plugin_id, expected_revision.as_deref())
            .map(|revision| Reply::Uninstall { revision }),
        Request::SetEnabled {
            plugin_id,
            enabled,
            expected_revision,
        } => runtime::set_enabled(root, &plugin_id, enabled, expected_revision.as_deref())
            .map(|revision| Reply::SetEnabled { revision }),
    }
}

pub(super) fn listing_or_prepare(
    root: &std::path::Path,
    prepare: impl FnOnce() -> Result<Listing, String>,
) -> Result<Listing, String> {
    match retry_inventory_admission(|| situate_core::plugins::runtime::inspect(root))? {
        Some(listing) => Ok(listing),
        None => prepare(),
    }
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "windows", test))]
fn listing_reply(root: &std::path::Path, listing: Listing) -> Reply {
    use situate_core::plugins::device_setup;
    let offers = listing
        .plugins
        .iter()
        .filter_map(|plugin| {
            let package = device_setup::offer(root, plugin)?;
            let manifest = plugin.manifest.as_ref()?;
            let deferred = device_setup::deferred(root, manifest).unwrap_or(true);
            let selected = device_setup::suggested_revision(root, &package.plugin_id);
            let suggested = matches!(&selected, Ok(Some(p)) if p == &package);
            let draft = !suggested && !matches!(selected, Ok(None));
            Some((
                plugin.id.clone(),
                Offer {
                    revision: package.revision,
                    suggested,
                    draft,
                    deferred,
                },
            ))
        })
        .collect();
    Reply::List {
        offers,
        trusted: device_setup::trusted(root).unwrap_or(false),
        bundled_gmail_available: crate::gmail::installation::bundled_platform_override(
            crate::gmail::Connection::Gmail,
            root,
            &listing,
        ),
        bundled_google_available: crate::gmail::installation::bundled_platform_override(
            crate::gmail::Connection::Google,
            root,
            &listing,
        ),
        listing,
        platform: std::env::consts::OS,
    }
}

pub(super) fn workspace_listing(
    app: &tauri::AppHandle,
    window: &str,
    authorization: &crate::workspaces::AuthorizationSession,
    root: &std::path::Path,
    admit: bool,
) -> Result<Listing, String> {
    if let Some(listing) =
        retry_inventory_admission(|| authorization.plugin_catalog()?.inspect(root))?
    {
        return Ok(listing);
    }
    retry_inventory_admission(|| {
        crate::workspaces::with_workspace_activity(
            app,
            window,
            authorization,
            admit,
            |location, mark_write| {
                if crate::files::local_root(app, location)?.as_deref() != Some(root) {
                    return Err("native.plugins.stateConflict".into());
                }
                situate_core::plugins::runtime::prepare_with_write_marker(root, mark_write)
            },
        )
    })
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "windows"))]
fn root_for(
    app: &tauri::AppHandle,
    location: &situate_core::workspaces::Location,
) -> Result<std::path::PathBuf, String> {
    crate::files::local_root(app, location)?.ok_or_else(|| "native.plugins.unavailable".to_owned())
}

#[tauri::command]
pub async fn plugin_runtime(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    request: Request,
) -> Result<Reply, String> {
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "windows"))]
    {
        let label = window.label().to_owned();
        let authorization =
            crate::workspaces::authorization_session_async(&app, &label, &scope).await?;
        let failure = if request.mutates() {
            "native.plugins.stateOutcomeUnknown"
        } else {
            "native.plugins.readFailed"
        };
        let request_mutates = request.mutates();
        let publication = match &request {
            Request::Uninstall { plugin_id, .. } => Some(crate::plugin_actions::acquire_removal(
                &app, &scope, plugin_id,
            )?),
            Request::SetEnabled {
                plugin_id,
                enabled: false,
                ..
            } => Some(
                crate::plugin_actions::acquire_publication(
                    &app,
                    &scope,
                    std::slice::from_ref(plugin_id),
                    &tokio_util::sync::CancellationToken::new(),
                )
                .await?,
            ),
            _ => None,
        };
        let removed = if publication.is_some() {
            let (plugin_id, expected) = match &request {
                Request::Uninstall {
                    plugin_id,
                    expected_revision,
                }
                | Request::SetEnabled {
                    plugin_id,
                    enabled: false,
                    expected_revision,
                } => (plugin_id, expected_revision),
                _ => unreachable!(),
            };
            let captured = crate::workspaces::with_authorization_session(
                &app,
                &label,
                &authorization,
                |location| {
                    let root = crate::files::local_root(&app, location)?
                        .ok_or("native.plugins.unavailable")?;
                    let listing = situate_core::plugins::runtime::list(&root)?;
                    if &listing.revision != expected {
                        return Err("native.plugins.stateConflict".into());
                    }
                    let incarnation = listing
                        .plugins
                        .iter()
                        .find(|plugin| &plugin.id == plugin_id)
                        .and_then(|plugin| plugin.incarnation.clone())
                        .ok_or("native.plugins.unavailable")?;
                    Ok(std::collections::HashMap::from([(
                        plugin_id.clone(),
                        incarnation,
                    )]))
                },
            )?;
            crate::ai_executor::retire_affected(&app, &scope, &captured).await?;
            match &request {
                Request::Uninstall { .. } => captured.into_iter().next(),
                _ => None,
            }
        } else {
            None
        };
        tauri::async_runtime::spawn_blocking(move || {
            let _publication = publication;
            let root = |location: &situate_core::workspaces::Location| root_for(&app, location);
            if let Request::List { ref known_revision } = request {
                let reply = crate::workspaces::inspect_workspace_plugins(
                    &app,
                    &label,
                    &authorization,
                    true,
                    |root| {
                        let listing = match known_revision.as_deref() {
                            Some(known)
                                if authorization.plugin_catalog()?.unchanged(root, known)? =>
                            {
                                None
                            }
                            _ => Some(workspace_listing(&app, &label, &authorization, root, true)?),
                        };
                        if !situate_core::plugins::credentials::pending_migration(root)?.is_empty()
                        {
                            crate::workspaces::with_workspace_activity(
                                &app,
                                &label,
                                &authorization,
                                true,
                                |location, mark_write| {
                                    let current = root_for(&app, location)?;
                                    if current != root {
                                        return Err("native.plugins.stateConflict".into());
                                    }
                                    mark_write();
                                    crate::plugin_host::prepare_credentials(&app, root, &scope)
                                },
                            )?;
                        }
                        Ok(match listing {
                            Some(listing) => listing_reply(root, listing),
                            None => Reply::Unchanged { unchanged: true },
                        })
                    },
                )?;
                if let Reply::List { listing, .. } = &reply {
                    crate::document_thumbnails::retain_sources(&app, &scope, listing);
                }
                return Ok(reply);
            }
            let execute = |root: &std::path::Path| {
                let recovery = match &request {
                    Request::Adopt { .. } | Request::Trust { .. } => {
                        crate::plugin_recovery::plugin_recovery_mode(tauri::Manager::state(&app))
                    }
                    Request::Load { plugin_id, .. } | Request::Check { plugin_id } => {
                        crate::plugin_recovery::blocked(&app, &scope, plugin_id)
                    }
                    _ => false,
                };
                let changed = match &request {
                    Request::SetEnabled {
                        plugin_id, enabled, ..
                    } => Some((plugin_id.clone(), *enabled)),
                    Request::Uninstall { plugin_id, .. } => Some((plugin_id.clone(), false)),
                    _ => None,
                };
                let reply = dispatch(root, recovery, request)?;
                if let Some((id, incarnation)) = removed {
                    crate::plugin_host::forget_credentials(&app, &scope, &id, &incarnation)
                        .map_err(|_| "native.plugins.stateOutcomeUnknown".to_owned())?;
                }
                if let Some((id, enabled)) = changed {
                    if enabled {
                        crate::ai_executor::clear_unavailable(&app, &scope, Some(&id));
                        crate::plugin_recovery::resume(&app, &scope, Some(&id))?;
                    } else {
                        crate::document_thumbnails::forget_source(&app, &label, &scope, &id);
                        crate::plugin_recovery::reconcile(&app)?;
                    }
                }
                Ok(reply)
            };
            if request_mutates {
                crate::workspaces::with_authorization_session(
                    &app,
                    &label,
                    &authorization,
                    |location| execute(&root(location)?),
                )
            } else {
                crate::workspaces::with_authorized_read(
                    &app,
                    &label,
                    &authorization,
                    root,
                    |root| execute(root),
                )
            }
        })
        .await
        .map_err(|_| failure.to_owned())?
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "windows")))]
    {
        let _ = (app, window, scope, request);
        Err("native.plugins.unavailable".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspaces::TestSessionChange;
    use serde_json::json;

    #[test]
    fn metadata_preparation_requests_use_leased_admission() {
        assert!(
            !Request::List {
                known_revision: None
            }
            .mutates()
        );
        assert!(
            Request::Load {
                plugin_id: "sample".into(),
                revision: None
            }
            .mutates()
        );
        assert!(
            !Request::Check {
                plugin_id: "sample".into()
            }
            .mutates()
        );
        assert!(
            !Request::Load {
                plugin_id: "sample".into(),
                revision: Some("pinned".into())
            }
            .mutates()
        );
    }

    #[test]
    fn pinned_source_read_survives_a_writer_without_switching_revisions() {
        use situate_core::plugins::sources;

        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let package = root.path().join(".situate/plugins/sample");
        let code = package.join("code");
        std::fs::create_dir_all(&code).unwrap();
        std::fs::write(code.join("plugin.json"), json!({"schemaVersion":3,"id":"sample","name":"Sample","description":"Synthetic plugin","serviceEntry":"entry.js"}).to_string()).unwrap();
        std::fs::write(code.join("entry.js"), "export default {};").unwrap();
        let pinned = sources::snapshot(root.path(), "sample").unwrap();
        let mut writer = Some(
            situate_core::content::ContentStore::open_existing_history(
                &code,
                &package.join(".situate"),
            )
            .unwrap(),
        );
        let source = read_pinned_source(|| {
            let result = sources::at_revision(root.path(), &pinned);
            if let Some(writer) = writer.take() {
                assert_eq!(result.as_ref().err().unwrap(), "native.content.store.busy");
                drop(writer);
                std::fs::write(code.join("entry.js"), "export default { changed: true };").unwrap();
                sources::snapshot(root.path(), "sample").unwrap();
            }
            result
        })
        .unwrap();
        assert_eq!(source.service_entry.as_deref(), Some("export default {};"));
    }

    #[test]
    fn listing_preparation_retries_only_refused_lock_admission() {
        let mut attempts = 0;
        let listing = retry_inventory_admission(|| {
            attempts += 1;
            if attempts == 1 {
                Err("native.plugins.stateBusy".into())
            } else {
                Ok(Listing {
                    plugins: vec![],
                    revision: None,
                })
            }
        })
        .unwrap();
        assert!(listing.plugins.is_empty());
        assert_eq!(attempts, 2);
        for error in [
            "native.plugins.stateInvalid",
            "native.content.store.busy",
            "native.plugins.stateConflict",
            "native.plugins.stateOutcomeUnknown",
            "native.workspace.session.inactive",
        ] {
            let mut attempts = 0;
            assert_eq!(
                retry_inventory_admission::<Listing>(|| {
                    attempts += 1;
                    Err(error.into())
                })
                .unwrap_err(),
                error
            );
            assert_eq!(attempts, 1);
        }
    }

    #[test]
    fn listing_preparation_keeps_a_finite_contention_budget() {
        let mut attempts = 0;
        let mut waits = Vec::new();
        let result: Result<Listing, String> = retry_inventory_admission_with_wait(
            || {
                attempts += 1;
                Err("native.plugins.stateBusy".into())
            },
            |delay| waits.push(delay),
        );
        assert_eq!(result.unwrap_err(), "native.plugins.stateBusy");
        assert_eq!(waits, [Duration::from_millis(10); 99]);
        assert_eq!(attempts, 100);
    }

    #[test]
    fn strict_request_and_reply_contract() {
        for value in [
            json!({"operation":"setEnabled","pluginId":"sample","enabled":true}),
            json!({"operation":"setEnabled","pluginId":"sample","enabled":true,"expectedRevision":5}),
            json!({"operation":"load","pluginId":"sample","root":"/tmp"}),
            json!({"operation":"list","enabled":true}),
            json!({"operation":"activate","pluginId":"sample"}),
        ] {
            assert!(serde_json::from_value::<Request>(value).is_err());
        }
        assert_eq!(
            serde_json::to_value(Reply::Check { enabled: true }).unwrap(),
            json!({"enabled":true})
        );
        assert!(serde_json::from_value::<Request>(json!({"operation":"setEnabled","pluginId":"sample","enabled":false,"expectedRevision":null})).is_ok());
    }

    #[test]
    fn setup_admits_only_the_reviewed_revision_and_persists_local_consent() {
        use situate_core::plugins::{device_activation::DeviceActivation, device_setup, sources};
        let profile = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = workspace.path();
        std::fs::create_dir(root.join(".situate")).unwrap();
        let _owner = DeviceActivation::prepare(root, profile.path()).unwrap();
        sources::create(root, "sample").unwrap();
        sources::write(root,"sample","plugin.json",r#"{"schemaVersion":3,"id":"sample","name":"Sample","description":"Example","platforms":["ios","macos","windows"],"deviceSetup":false,"skills":["SKILL.md"]}"#,None).unwrap();
        sources::write(root, "sample", "SKILL.md", "Example", None).unwrap();
        let package = sources::capture(root, "sample").unwrap();
        device_setup::share_selection(root, &package).unwrap();
        let call = |value| -> Result<serde_json::Value, String> {
            let request = serde_json::from_value(value).unwrap();
            Ok(serde_json::to_value(dispatch(root, false, request)?).unwrap())
        };
        let list = || call(json!({"operation":"list"})).unwrap();
        let first = list();
        assert_eq!(first["offers"]["sample"]["revision"], package.revision);
        assert_eq!(first["offers"]["sample"]["suggested"], true);
        assert_eq!(first["trusted"], false);
        let adopt = json!({"operation":"adopt","package":package,"automatic":true,"expectedRevision":first["revision"]});
        assert!(call(adopt.clone()).is_err());
        call(json!({"operation":"trust","trusted":true,"deferred":[]})).unwrap();
        call(adopt).unwrap();
        let result = list();
        assert_eq!(result["plugins"][0]["enabled"], true);
        assert_eq!(result["plugins"][0]["revision"], package.revision);
        assert_eq!(result["offers"], json!({}));
    }

    #[test]
    fn recovery_denies_sources_and_enabling_before_filesystem_access() {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let missing = root.path().join("missing");
        for request in [
            Request::Trust {
                trusted: Some(true),
                deferred: vec![],
            },
            Request::Adopt {
                package: situate_core::plugins::sources::PackageRevision {
                    plugin_id: "sample".into(),
                    incarnation: None,
                    revision: "stale".into(),
                },
                automatic: true,
                expected_revision: "stale".into(),
            },
            Request::Load {
                plugin_id: "sample".into(),
                revision: None,
            },
            Request::Check {
                plugin_id: "sample".into(),
            },
            Request::SetEnabled {
                plugin_id: "sample".into(),
                enabled: true,
                expected_revision: None,
            },
        ] {
            assert_eq!(
                dispatch(&missing, true, request).unwrap_err(),
                "native.plugins.recoveryBlocked"
            );
        }
        let code = root.path().join(".situate/plugins/sample/code");
        std::fs::create_dir_all(&code).unwrap();
        std::fs::write(code.join("plugin.json"), "invalid manifest").unwrap();
        let disabled = dispatch(
            root.path(),
            true,
            Request::SetEnabled {
                plugin_id: "sample".into(),
                enabled: false,
                expected_revision: situate_core::plugins::runtime::list(root.path())
                    .unwrap()
                    .revision,
            },
        )
        .unwrap();
        assert!(serde_json::to_value(disabled).unwrap()["revision"].is_string());
        assert!(
            dispatch(
                root.path(),
                true,
                Request::List {
                    known_revision: None
                }
            )
            .is_ok()
        );
        assert_eq!(
            dispatch(
                root.path(),
                false,
                Request::Load {
                    plugin_id: "sample".into(),
                    revision: None,
                }
            )
            .unwrap_err(),
            "native.plugins.disabled"
        );
    }

    #[test]
    fn check_uses_retained_authorization_without_loading_changed_sources() {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let code = root.path().join(".situate/plugins/sample/code");
        std::fs::create_dir_all(&code).unwrap();
        std::fs::write(code.join("plugin.json"), json!({"schemaVersion":3,"id":"sample","name":"Sample","description":"Synthetic plugin","serviceEntry":"entry.js"}).to_string()).unwrap();
        std::fs::write(code.join("entry.js"), "export default {};").unwrap();
        let revision = situate_core::plugins::runtime::set_enabled(
            root.path(),
            "sample",
            true,
            situate_core::plugins::runtime::list(root.path())
                .unwrap()
                .revision
                .as_deref(),
        )
        .unwrap();
        std::fs::write(code.join("entry.js"), [0xff]).unwrap();
        let check = || Request::Check {
            plugin_id: "sample".into(),
        };
        assert_eq!(
            serde_json::to_value(dispatch(root.path(), false, check()).unwrap()).unwrap(),
            json!({"enabled":true})
        );
        assert!(
            dispatch(
                root.path(),
                false,
                Request::Load {
                    plugin_id: "sample".into(),
                    revision: None,
                }
            )
            .is_err()
        );
        assert_eq!(
            dispatch(root.path(), true, check()).unwrap_err(),
            "native.plugins.recoveryBlocked"
        );
        situate_core::plugins::runtime::set_enabled(root.path(), "sample", false, Some(&revision))
            .unwrap();
        assert_eq!(
            dispatch(root.path(), false, check()).unwrap_err(),
            "native.plugins.disabled"
        );
    }

    #[test]
    fn rejects_foreign_closed_and_reopened_sessions_before_access() {
        let root = tempfile::tempdir().unwrap();
        let location = situate_core::workspaces::Location {
            id: "one".into(),
            name: "One".into(),
            display: "One".into(),
            kind: "path".into(),
            handle: root.path().to_string_lossy().into_owned(),
        };
        for value in [
            json!({"operation":"list"}),
            json!({"operation":"load","pluginId":"sample"}),
            json!({"operation":"check","pluginId":"sample"}),
            json!({"operation":"setEnabled","pluginId":"sample","enabled":false,"expectedRevision":null}),
            json!({"operation":"uninstall","pluginId":"sample","expectedRevision":null}),
        ] {
            for (window, scope, change) in [
                ("other", "one", TestSessionChange::None),
                ("window", "other", TestSessionChange::None),
                ("window", "one", TestSessionChange::Close),
                ("window", "one", TestSessionChange::Reopen),
            ] {
                let request: Request = serde_json::from_value(value.clone()).unwrap();
                let mut started = false;
                let result = crate::workspaces::with_test_authorized_root(
                    &[("window", location.clone())],
                    window,
                    scope,
                    request.mutates(),
                    change,
                    |root| {
                        started = true;
                        dispatch(root, false, request)
                    },
                );
                assert!(result.is_err());
                assert!(!started);
            }
        }
        assert!(!root.path().join(".situate").exists());
    }
}
