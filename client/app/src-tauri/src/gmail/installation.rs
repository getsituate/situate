use super::{Connection, Owner, STORAGE, UNAVAILABLE, access};
use sha2::{Digest, Sha256};
use situate_core::{
    content::SaveOutcome,
    plugins::{publication, sources},
};
use std::path::Path;
use tauri::Emitter;

const PACKAGE: [(&str, &str); 4] = [
    (
        "plugin.json",
        include_str!("../../plugins/gmail/plugin.json"),
    ),
    ("service.js", include_str!("../../plugins/gmail/service.js")),
    ("ui.js", include_str!("../../plugins/gmail/ui.js")),
    ("README.md", include_str!("../../plugins/gmail/README.md")),
];

const GOOGLE_PACKAGE: [(&str, &str); 4] = [
    (
        "plugin.json",
        include_str!("../../plugins/google/plugin.json"),
    ),
    (
        "service.js",
        include_str!("../../plugins/google/service.js"),
    ),
    ("ui.js", include_str!("../../plugins/google/ui.js")),
    ("README.md", include_str!("../../plugins/google/README.md")),
];

fn bundle(connection: Connection) -> &'static [(&'static str, &'static str); 4] {
    match connection {
        Connection::Gmail => &PACKAGE,
        Connection::Google => &GOOGLE_PACKAGE,
    }
}

const PREVIOUS_UI_SHA256: &str = "8dc62e7b2d3d6fdfc27a939e9df433007e14932028bcb96979c6d541d64c069b";

fn matches_package(bundle: &[(&str, &str); 4], source: &serde_json::Value) -> bool {
    let Ok(mut manifest) =
        serde_json::from_str::<situate_core::plugins::PluginManifest>(bundle[0].1)
    else {
        return false;
    };
    if !manifest.missing_declarations().is_empty() {
        return false;
    }
    // Existing connections predate the explicit declaration for ordinary sign-in.
    if source["manifest"].get("deviceSetup").is_none() {
        manifest.device_setup = None;
    }
    serde_json::to_value(manifest).is_ok_and(|manifest| source["manifest"] == manifest)
        && source["serviceEntry"] == bundle[1].1
        && source["modules"]
            .as_object()
            .is_some_and(|modules| modules.is_empty())
}

fn previous_bundle(source: &serde_json::Value) -> bool {
    matches_package(&PACKAGE, source)
        && source["uiEntry"]
            .as_str()
            .is_some_and(|ui| format!("{:x}", Sha256::digest(ui.as_bytes())) == PREVIOUS_UI_SHA256)
}

fn matches_current_ui(connection: Connection, source: &serde_json::Value) -> bool {
    let package = bundle(connection);
    matches_package(package, source) && source["uiEntry"] == package[2].1
}

fn current_bundle_for(connection: Connection, source: &serde_json::Value) -> bool {
    source["manifest"]["deviceSetup"] == false && matches_current_ui(connection, source)
}

pub(crate) fn outdated_google_settings(source: &serde_json::Value) -> bool {
    matches_package(&GOOGLE_PACKAGE, source)
        && source["uiEntry"]
            .as_str()
            .is_some_and(|ui| ui != GOOGLE_PACKAGE[2].1)
}

fn can_update_settings(connection: Connection, source: &serde_json::Value) -> bool {
    match connection {
        Connection::Gmail => previous_bundle(source),
        Connection::Google => outdated_google_settings(source),
    }
}

#[cfg(test)]
fn bundled(source: &serde_json::Value) -> bool {
    bundled_for(Connection::Gmail, source)
}

pub(crate) fn bundled_for(connection: Connection, source: &serde_json::Value) -> bool {
    matches_current_ui(connection, source)
        || (connection == Connection::Gmail && previous_bundle(source))
}

fn active_package(
    listing: &situate_core::plugins::runtime::Listing,
    connection: Connection,
) -> Option<sources::PackageRevision> {
    let plugin = listing
        .plugins
        .iter()
        .find(|plugin| plugin.id == connection.id() && plugin.enabled && plugin.error.is_none())?;
    Some(sources::PackageRevision {
        plugin_id: plugin.id.clone(),
        revision: plugin.revision.clone()?,
        incarnation: Some(plugin.incarnation.clone()?),
    })
}

// Recognize the published package without changing its synchronized manifest.
#[cfg(test)]
fn active_bundle(
    root: &Path,
    listing: &situate_core::plugins::runtime::Listing,
) -> Option<sources::PackageRevision> {
    active_bundle_for(root, listing, Connection::Gmail)
}

fn active_bundle_for(
    root: &Path,
    listing: &situate_core::plugins::runtime::Listing,
    connection: Connection,
) -> Option<sources::PackageRevision> {
    let revision = active_package(listing, connection)?;
    verify_bundle(root, &revision, connection)?.then_some(revision)
}

fn verify_bundle(
    root: &Path,
    revision: &sources::PackageRevision,
    connection: Connection,
) -> Option<bool> {
    Some(bundled_for(connection, &package(root, revision).ok()?))
}

pub(crate) fn bundled_platform_override(
    connection: Connection,
    root: &Path,
    listing: &situate_core::plugins::runtime::Listing,
) -> Option<bool> {
    if (cfg!(target_os = "windows")
        || (connection == Connection::Google && super::oauth::ios_configured()))
        && let Some(revision) = active_package(listing, connection)
    {
        return verify_bundle(root, &revision, connection);
    }
    Some(false)
}

fn install_new_connection(
    root: &Path,
    connection: Connection,
    bind: impl FnOnce(String) -> Result<(), String>,
) -> Result<(), String> {
    if connection == Connection::Gmail {
        return Err("native.gmail.retired".into());
    }
    install_package_for(root, connection, bind)
}

#[cfg(test)]
fn install_package(
    root: &Path,
    bind: impl FnOnce(String) -> Result<(), String>,
) -> Result<(), String> {
    install_package_for(root, Connection::Gmail, bind)
}

fn install_package_for(
    root: &Path,
    connection: Connection,
    bind: impl FnOnce(String) -> Result<(), String>,
) -> Result<(), String> {
    let id = connection.id();
    sources::create(root, id).map_err(|error| {
        if error == "native.plugins.stateConflict" {
            "native.gmail.packageExists".into()
        } else {
            error
        }
    })?;
    for &(path, text) in bundle(connection) {
        if !matches!(
            sources::write(root, id, path, text, None)?,
            SaveOutcome::Saved { .. }
        ) {
            return Err("native.plugins.stateSaveFailed".into());
        }
    }
    let revision = sources::snapshot(root, id)?;
    if !current_bundle_for(connection, &package(root, &revision)?) {
        return Err("native.plugins.stateConflict".into());
    }
    let selected = std::slice::from_ref(&revision);
    let checked = publication::checked_closure(root, selected)?;
    bind(revision.incarnation.clone().ok_or(UNAVAILABLE)?)?;
    publication_result(publication::publish(root, selected, &checked, &[])?)
}

fn package(root: &Path, revision: &sources::PackageRevision) -> Result<serde_json::Value, String> {
    serde_json::to_value(sources::at_revision(root, revision)?).map_err(|_| UNAVAILABLE.into())
}

fn update_package(
    root: &Path,
    connection: Connection,
    active: &sources::PackageRevision,
) -> Result<(), String> {
    let id = connection.id();
    let conflict = "native.plugins.stateConflict";
    let summary = situate_core::plugins::runtime::list(root)?
        .plugins
        .into_iter()
        .find(|entry| entry.id == id)
        .ok_or(UNAVAILABLE)?;
    if !summary.enabled
        || summary.revision.as_ref() != Some(&active.revision)
        || summary.incarnation != active.incarnation
        || !can_update_settings(connection, &package(root, active)?)
    {
        return Err(conflict.into());
    }
    let manifest = sources::read(root, id, "plugin.json")?;
    let current_ui = sources::read(root, id, "ui.js")?;
    let mut revision = sources::snapshot(root, id)?;
    if &revision == active {
        if !matches!(
            sources::write(
                root,
                id,
                "ui.js",
                bundle(connection)[2].1,
                Some(&current_ui.revision)
            )?,
            SaveOutcome::Saved { .. }
        ) {
            return Err(conflict.into());
        }
        revision = sources::snapshot(root, id)?;
    }
    // A retry can resume after either write, but only with the bundled files.
    let staged = package(root, &revision)?;
    let mut changes = sources::changes_between(root, id, &active.revision, &revision.revision)?;
    if revision.incarnation != active.incarnation || !matches_current_ui(connection, &staged) {
        return Err(conflict.into());
    }
    if staged["manifest"].get("deviceSetup").is_none() {
        if !matches!(changes.as_slice(), [change] if change.path == "ui.js")
            || !matches!(
                sources::write(
                    root,
                    id,
                    "plugin.json",
                    bundle(connection)[0].1,
                    Some(&manifest.revision)
                )?,
                SaveOutcome::Saved { .. }
            )
        {
            return Err(conflict.into());
        }
        revision = sources::snapshot(root, id)?;
        changes = sources::changes_between(root, id, &active.revision, &revision.revision)?;
    }
    if revision.incarnation != active.incarnation
        || !current_bundle_for(connection, &package(root, &revision)?)
        || changes
            .iter()
            .any(|change| !matches!(change.path.as_str(), "ui.js" | "plugin.json"))
        || (changes.iter().any(|change| change.path == "plugin.json")
            && sources::revision(root, id, "plugin.json", &revision.revision)?
                != bundle(connection)[0].1.as_bytes())
    {
        return Err(conflict.into());
    }
    let checked = publication::checked_closure(root, std::slice::from_ref(&revision))?;
    publication_result(publication::replace_active(
        root, active, &revision, &checked,
    )?)
}

fn publication_result(publication: publication::Publication) -> Result<(), String> {
    match publication.status {
        publication::PublicationStatus::Published => Ok(()),
        publication::PublicationStatus::NeedsRecheck => Err("native.plugins.stateConflict".into()),
        publication::PublicationStatus::NotPublished => {
            Err("native.plugins.stateSaveFailed".into())
        }
        publication::PublicationStatus::OutcomeUnknown => {
            Err("native.plugins.stateOutcomeUnknown".into())
        }
    }
}

fn unavailable_update(install: bool) -> Result<bool, String> {
    if install {
        Err("native.plugins.stateConflict".into())
    } else {
        Ok(false)
    }
}

#[tauri::command]
pub(crate) async fn gmail_install(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    install: bool,
    update: Option<bool>,
) -> Result<bool, String> {
    install_connection(
        Connection::Gmail,
        app,
        window,
        scope,
        install,
        update == Some(true),
    )
    .await
}

#[tauri::command]
pub(crate) async fn google_install(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    install: bool,
    update: Option<bool>,
) -> Result<bool, String> {
    install_connection(
        Connection::Google,
        app,
        window,
        scope,
        install,
        update == Some(true),
    )
    .await
    .map_err(super::google_error)
}

async fn install_connection(
    connection: Connection,
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    install: bool,
    update: bool,
) -> Result<bool, String> {
    if !(cfg!(any(target_os = "macos", target_os = "windows"))
        || (connection == Connection::Google && super::oauth::ios_configured()))
    {
        return Err(UNAVAILABLE.into());
    }
    let owner = Owner::new(connection, app, &window, scope)?;
    let id = connection.id();
    tauri::async_runtime::spawn_blocking(move || {
        let installed = owner.authorized(|location| {
            let root = crate::files::local_root(&owner.app, location)?.ok_or(UNAVAILABLE)?;
            if update {
                let listing = situate_core::plugins::runtime::list(&root)?;
                let Some(active) = active_package(&listing, connection) else {
                    return unavailable_update(install);
                };
                let owned = access(connection, &owner.app, |state| {
                    Ok((
                        state.owns(
                            &owner.scope,
                            active.incarnation.as_deref().ok_or(UNAVAILABLE)?,
                        ),
                        false,
                    ))
                })?;
                if !owned || !can_update_settings(connection, &package(&root, &active)?) {
                    return unavailable_update(install);
                }
                if install {
                    owner.enabled()?;
                    update_package(&root, connection, &active)?;
                }
                return Ok(true);
            }
            if !install {
                let listing = situate_core::plugins::runtime::list(&root)?;
                let Some(incarnation) = listing
                    .plugins
                    .iter()
                    .find(|plugin| plugin.id == id && plugin.revision.is_some())
                    .and_then(|plugin| plugin.incarnation.as_deref())
                else {
                    return Ok(false);
                };
                return access(connection, &owner.app, |state| {
                    Ok((state.owns(&owner.scope, incarnation), false))
                });
            }
            owner.enabled()?;
            let listing = situate_core::plugins::runtime::list(&root)?;
            if let Some(active) = active_bundle_for(&root, &listing, connection) {
                let incarnation = active.incarnation.ok_or(UNAVAILABLE)?;
                access(connection, &owner.app, |state| {
                    bind_synced_bundle(state, &owner.scope, incarnation)
                })?;
                return Ok(true);
            }
            install_new_connection(&root, connection, |incarnation| {
                access(connection, &owner.app, |state| {
                    state.workspaces.insert(
                        owner.scope.clone(),
                        super::Workspace {
                            incarnation: Some(incarnation),
                            ..Default::default()
                        },
                    );
                    Ok(((), true))
                })
            })?;
            Ok(true)
        })?;
        if install {
            let _ = owner.app.emit(
                "plugin-executor-updated",
                serde_json::json!({"scope":owner.scope,"pluginIds":[id]}),
            );
        }
        Ok(installed)
    })
    .await
    .map_err(|_| STORAGE)?
}

fn bind_synced_bundle(
    state: &mut super::Device,
    scope: &str,
    incarnation: String,
) -> Result<((), bool), String> {
    if state.owns(scope, &incarnation) {
        return Ok(((), false));
    }
    if state.workspaces.contains_key(scope) {
        return Err("native.gmail.packageExists".into());
    }
    state.workspaces.insert(
        scope.to_owned(),
        super::Workspace {
            incarnation: Some(incarnation),
            ..Default::default()
        },
    );
    Ok(((), true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gmail::ID;
    use crate::plugins::{Reply, Request, inspect_cancellable};
    use situate_core::plugins;
    use tokio_util::sync::CancellationToken;

    fn previous_installation(root: &Path) -> sources::PackageRevision {
        create_previous_installation(
            root,
            Connection::Gmail,
            include_str!("../../tests/fixtures/gmail/previous-ui.js"),
        )
    }

    fn create_previous_installation(
        root: &Path,
        connection: Connection,
        ui: &str,
    ) -> sources::PackageRevision {
        seed_installation(root, connection, ui, bundle(connection)[0].1)
    }

    fn seed_installation(
        root: &Path,
        connection: Connection,
        ui: &str,
        manifest: &str,
    ) -> sources::PackageRevision {
        let id = connection.id();
        std::fs::create_dir(root.join(".situate")).unwrap();
        sources::create(root, id).unwrap();
        for &(path, text) in bundle(connection) {
            let text = match path {
                "ui.js" => ui,
                "plugin.json" => manifest,
                _ => text,
            };
            assert!(matches!(
                sources::write(root, id, path, text, None).unwrap(),
                SaveOutcome::Saved { .. }
            ));
        }
        let previous = sources::snapshot(root, id).unwrap();
        let selected = std::slice::from_ref(&previous);
        let checked = publication::checked_closure(root, selected).unwrap();
        publication_result(publication::publish(root, selected, &checked, &[]).unwrap()).unwrap();
        previous
    }

    #[test]
    fn gmail_is_no_longer_available_for_new_installations() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join(".situate")).unwrap();
        let result = install_new_connection(root, Connection::Gmail, |_| {
            panic!("unexpected account setup")
        });
        assert_eq!(result, Err("native.gmail.retired".into()));
        assert!(plugins::runtime::list(root).unwrap().plugins.is_empty());
    }

    #[test]
    fn unreadable_bundle_history_is_not_a_platform_rejection() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = temp.path();
        let revision = previous_installation(root);
        assert_eq!(
            verify_bundle(&root.join("missing"), &revision, Connection::Gmail),
            None
        );
        assert_eq!(
            verify_bundle(root, &revision, Connection::Gmail),
            Some(true)
        );
        assert_eq!(
            verify_bundle(root, &revision, Connection::Google),
            Some(false)
        );
    }

    #[test]
    fn google_installs_alongside_the_existing_gmail_package() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = temp.path();
        let gmail = previous_installation(root);
        install_package_for(root, Connection::Google, |_| Ok(())).unwrap();

        let listing = plugins::runtime::list(root).unwrap();
        let unchanged = active_bundle(root, &listing).unwrap();
        assert_eq!(unchanged, gmail);
        let google = active_bundle_for(root, &listing, Connection::Google).unwrap();
        assert_eq!(google.plugin_id, "situate-google");
        assert_ne!(google.incarnation, gmail.incarnation);
        assert!(!bundled(&package(root, &google).unwrap()));
        assert!(!bundled_for(
            Connection::Google,
            &package(root, &gmail).unwrap()
        ));
    }

    const OLDER_GOOGLE_UI: &str = "export default () => ({});\n";

    #[test]
    fn connections_without_setup_declarations_remain_recognized_until_an_explicit_update() {
        for connection in [Connection::Gmail, Connection::Google] {
            let bundle = bundle(connection);
            let legacy = bundle[0].1.replace("  \"deviceSetup\": false,\n", "");
            let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
            let root = temp.path();
            let existing = seed_installation(root, connection, bundle[2].1, &legacy);
            let source = package(root, &existing).unwrap();
            assert!(bundled_for(connection, &source));
            assert!(!current_bundle_for(connection, &source));
            assert!(!can_update_settings(connection, &source));
            assert_eq!(sources::snapshot(root, connection.id()).unwrap(), existing);

            let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
            let root = temp.path();
            let old_ui = match connection {
                Connection::Gmail => include_str!("../../tests/fixtures/gmail/previous-ui.js"),
                Connection::Google => OLDER_GOOGLE_UI,
            };
            let old = seed_installation(root, connection, old_ui, &legacy);
            update_package(root, connection, &old).unwrap();
            let current =
                active_bundle_for(root, &plugins::runtime::list(root).unwrap(), connection)
                    .unwrap();
            assert_eq!(current.incarnation, old.incarnation);
            assert_eq!(
                package(root, &current).unwrap()["manifest"]["deviceSetup"],
                false
            );
            assert_eq!(
                sources::revision(root, connection.id(), "plugin.json", &old.revision).unwrap(),
                legacy.as_bytes()
            );
        }
    }

    #[test]
    fn staged_legacy_settings_update_does_not_replace_a_manifest_draft() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = temp.path();
        let connection = Connection::Google;
        let id = connection.id();
        let legacy = GOOGLE_PACKAGE[0]
            .1
            .replace("  \"deviceSetup\": false,\n", "");
        let old = seed_installation(root, connection, OLDER_GOOGLE_UI, &legacy);
        let write = |path, text| {
            let current = sources::read(root, id, path).unwrap();
            assert!(matches!(
                sources::write(root, id, path, text, Some(&current.revision)).unwrap(),
                SaveOutcome::Saved { .. }
            ));
        };
        write("ui.js", GOOGLE_PACKAGE[2].1);
        let draft = format!("{legacy}\n");
        write("plugin.json", &draft);
        assert_eq!(
            update_package(root, connection, &old),
            Err("native.plugins.stateConflict".into())
        );
        assert_eq!(sources::read(root, id, "plugin.json").unwrap().text, draft);
        assert_eq!(
            active_package(&plugins::runtime::list(root).unwrap(), connection),
            Some(old.clone())
        );

        write("plugin.json", &legacy);
        update_package(root, connection, &old).unwrap();
        assert_eq!(
            sources::read(root, id, "plugin.json").unwrap().text,
            GOOGLE_PACKAGE[0].1
        );
    }

    #[test]
    fn google_settings_update_replaces_only_the_view_without_changing_the_installation() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = temp.path();
        let connection = Connection::Google;
        let previous = create_previous_installation(root, connection, OLDER_GOOGLE_UI);
        let source = package(root, &previous).unwrap();
        assert!(outdated_google_settings(&source));
        assert!(!bundled_for(connection, &source));
        let mut foreign = source;
        foreign["serviceEntry"] = serde_json::json!("export default () => ({});");
        assert!(!outdated_google_settings(&foreign));
        assert!(!bundled_for(connection, &foreign));

        update_package(root, connection, &previous).unwrap();
        let listing = plugins::runtime::list(root).unwrap();
        let current = active_bundle_for(root, &listing, connection).unwrap();
        assert_eq!(current.incarnation, previous.incarnation);
        assert_ne!(current.revision, previous.revision);
        assert!(!outdated_google_settings(&package(root, &current).unwrap()));
        let changed =
            sources::changes_between(root, connection.id(), &previous.revision, &current.revision)
                .unwrap();
        assert!(matches!(changed.as_slice(), [change] if change.path == "ui.js"));
        assert_eq!(
            sources::revision(root, connection.id(), "ui.js", &previous.revision).unwrap(),
            OLDER_GOOGLE_UI.as_bytes()
        );
    }

    #[test]
    fn google_settings_update_preserves_drafts_and_can_finish_a_staged_update() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = temp.path();
        let connection = Connection::Google;
        let previous = create_previous_installation(root, connection, OLDER_GOOGLE_UI);
        let id = connection.id();
        let write = |text: &str| {
            let ui = sources::read(root, id, "ui.js").unwrap();
            assert!(matches!(
                sources::write(root, id, "ui.js", text, Some(&ui.revision)).unwrap(),
                SaveOutcome::Saved { .. }
            ));
        };
        let draft = "// A local settings draft\nexport default () => ({});\n";
        write(draft);
        assert_eq!(
            update_package(root, connection, &previous),
            Err("native.plugins.stateConflict".into())
        );
        assert_eq!(sources::read(root, id, "ui.js").unwrap().text, draft);
        assert_eq!(
            active_package(&plugins::runtime::list(root).unwrap(), connection),
            Some(previous.clone())
        );

        write(GOOGLE_PACKAGE[2].1);
        let staged = sources::snapshot(root, id).unwrap();
        update_package(root, connection, &previous).unwrap();
        assert_eq!(
            active_bundle_for(root, &plugins::runtime::list(root).unwrap(), connection),
            Some(staged)
        );
    }

    #[test]
    fn settings_update_keeps_the_installation_and_trusts_both_bundle_revisions() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = temp.path();
        let previous = previous_installation(root);
        update_package(root, Connection::Gmail, &previous).unwrap();

        let installed = plugins::runtime::list(root).unwrap().plugins.remove(0);
        let current = sources::snapshot(root, ID).unwrap();
        assert_eq!(installed.incarnation, previous.incarnation);
        assert_ne!(installed.revision.as_ref(), Some(&previous.revision));
        assert_eq!(installed.revision.as_ref(), Some(&current.revision));
        assert!(installed.enabled);
        assert!(current_bundle_for(
            Connection::Gmail,
            &package(root, &current).unwrap()
        ));
        assert!(bundled(&package(root, &previous).unwrap()));
        assert_eq!(
            publication::replace_active(root, &previous, &current, std::slice::from_ref(&current))
                .unwrap_err(),
            "native.plugins.stateConflict"
        );
    }

    #[test]
    fn settings_update_can_finish_after_the_source_was_saved() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = temp.path();
        let previous = previous_installation(root);
        let ui = sources::read(root, ID, "ui.js").unwrap();
        assert!(matches!(
            sources::write(root, ID, "ui.js", PACKAGE[2].1, Some(&ui.revision)).unwrap(),
            SaveOutcome::Saved { .. }
        ));
        let staged = sources::snapshot(root, ID).unwrap();
        update_package(root, Connection::Gmail, &previous).unwrap();
        let installed = plugins::runtime::list(root).unwrap().plugins.remove(0);
        assert_eq!(installed.revision.as_ref(), Some(&staged.revision));
    }

    #[test]
    fn settings_update_does_not_overwrite_edited_source() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = temp.path();
        let previous = previous_installation(root);
        let ui = sources::read(root, ID, "ui.js").unwrap();
        let local = format!("{}\n// Local edit\n", ui.text);
        assert!(matches!(
            sources::write(root, ID, "ui.js", &local, Some(&ui.revision)).unwrap(),
            SaveOutcome::Saved { .. }
        ));
        assert_eq!(
            update_package(root, Connection::Gmail, &previous).unwrap_err(),
            "native.plugins.stateConflict"
        );
        assert_eq!(sources::read(root, ID, "ui.js").unwrap().text, local);
        let retained = plugins::runtime::list(root).unwrap();
        assert_eq!(
            retained.plugins[0].revision.as_ref(),
            Some(&previous.revision)
        );
    }

    #[test]
    fn installed_gmail_is_an_inspectable_active_connection_and_cannot_overwrite_a_package() {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let mut authorized = None;
        install_package(root.path(), |incarnation| {
            authorized = Some(incarnation);
            Ok(())
        })
        .unwrap();
        let token = CancellationToken::new();
        let Reply::List { plugins: inventory } =
            inspect_cancellable(root.path(), Request::List {}, &token).unwrap()
        else {
            panic!("expected workspace inventory");
        };
        let [connection] = inventory.as_slice() else {
            panic!("expected one installed package");
        };
        assert_eq!(connection.id, "situate-gmail");
        let manifest = connection.manifest.as_ref().unwrap();
        assert_eq!(manifest.kind, Some(plugins::PluginKind::Connection));
        assert!(
            manifest
                .exports
                .as_ref()
                .unwrap()
                .contains(&"listMetadata".into())
        );
        let Reply::Read { text: guide } = inspect_cancellable(
            root.path(),
            Request::Read {
                plugin_id: connection.id.clone(),
                path: "README.md".to_owned(),
            },
            &token,
        )
        .unwrap() else {
            panic!("expected package guide");
        };
        assert!(guide.contains("Checking a consumer"));
        assert!(
            plugins::read(root.path(), "situate-gmail", "service.js")
                .unwrap()
                .contains("listMetadata")
        );
        let runtime = plugins::runtime::list(root.path()).unwrap();
        assert!(runtime.plugins[0].enabled);
        assert_eq!(authorized, runtime.plugins[0].incarnation);
        let active = active_bundle(root.path(), &runtime).unwrap();
        assert_eq!(active.incarnation, authorized);
        assert_eq!(
            listed_as_windows_bundle(root.path()),
            cfg!(target_os = "windows")
        );
        let mut other_device = super::super::Device::default();
        let incarnation = active.incarnation.unwrap();
        assert_eq!(
            bind_synced_bundle(&mut other_device, "scope", incarnation.clone()),
            Ok(((), true))
        );
        assert!(other_device.owns("scope", &incarnation));
        assert_eq!(
            bind_synced_bundle(&mut other_device, "scope", "another".into()),
            Err("native.gmail.packageExists".into())
        );
        assert!(other_device.owns("scope", &incarnation));
        let mut source =
            serde_json::to_value(plugins::runtime::load(root.path(), ID).unwrap()).unwrap();
        assert!(bundled(&source));
        let revision = plugins::sources::snapshot(root.path(), ID).unwrap();
        let published =
            serde_json::to_value(plugins::sources::at_revision(root.path(), &revision).unwrap())
                .unwrap();
        assert!(bundled(&published));

        plugins::sources::create(root.path(), "mail-briefing").unwrap();
        let manifest = r#"{"schemaVersion":3,"id":"mail-briefing","name":"Mail briefing","description":"Show recent subjects.","dependencies":["situate-gmail"],"serviceEntry":"service.js"}"#;
        assert!(matches!(
            plugins::sources::write(root.path(), "mail-briefing", "plugin.json", manifest, None)
                .unwrap(),
            SaveOutcome::Saved { .. }
        ));
        assert!(matches!(
            plugins::sources::write(
                root.path(),
                "mail-briefing",
                "service.js",
                "export default () => ({})",
                None
            )
            .unwrap(),
            SaveOutcome::Saved { .. }
        ));
        let consumer = plugins::sources::snapshot(root.path(), "mail-briefing").unwrap();
        let checked =
            plugins::publication::checked_closure(root.path(), std::slice::from_ref(&consumer))
                .unwrap();
        assert!(checked.contains(&revision));
        assert!(checked.contains(&consumer));

        source["serviceEntry"] = serde_json::json!("export default () => ({})");
        assert!(!bundled(&source));
        assert_eq!(
            install_package(root.path(), |_| panic!(
                "existing package acquired authorization"
            ))
            .unwrap_err(),
            "native.gmail.packageExists"
        );

        let ui = sources::read(root.path(), ID, "ui.js").unwrap();
        assert!(matches!(
            sources::write(
                root.path(),
                ID,
                "ui.js",
                &format!("{}\n// Local edit\n", ui.text),
                Some(&ui.revision)
            )
            .unwrap(),
            SaveOutcome::Saved { .. }
        ));
        let modified = sources::snapshot(root.path(), ID).unwrap();
        let checked =
            publication::checked_closure(root.path(), std::slice::from_ref(&modified)).unwrap();
        publication_result(
            publication::replace_active(root.path(), &revision, &modified, &checked).unwrap(),
        )
        .unwrap();
        assert!(
            active_bundle(root.path(), &plugins::runtime::list(root.path()).unwrap()).is_none()
        );
        assert!(!listed_as_windows_bundle(root.path()));
    }

    fn listed_as_windows_bundle(root: &Path) -> bool {
        use crate::plugin_runtime::{Reply, Request, dispatch};
        let Reply::List {
            bundled_gmail_available,
            ..
        } = dispatch(
            root,
            false,
            Request::List {
                known_revision: None,
            },
        )
        .unwrap()
        else {
            panic!("expected plugin runtime inventory");
        };
        bundled_gmail_available.unwrap()
    }
}
