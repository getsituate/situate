use super::*;
use std::collections::BTreeMap;

const INVALID: &str = "native.plugins.stateInvalid";
const CONFLICT: &str = "native.plugins.stateConflict";
const UNAVAILABLE: &str = "native.plugins.unavailable";

type Settings = BTreeMap<String, String>;

// A portable selection is a suggestion, never a local execution receipt.
pub const SELECTION: &str = "situate-plugin-selection-v1.json";
const TRUST: &str = "plugin-trust-v1";
const WORKSPACE_SETUP: &str = "workspace-setup-v1";

pub fn begin_workspace_setup(root: &Path, known: bool) -> Result<bool, String> {
    let dir = device_activation::local_root(root)?.ok_or(UNAVAILABLE)?;
    match folder::read(&dir, WORKSPACE_SETUP)?.as_deref() {
        Some(b"pending") => Ok(true),
        Some(b"done") => Ok(false),
        Some(_) => Err(INVALID.into()),
        None if known => Ok(false),
        None => {
            // Registration happens before the first window can finish setup.
            if !folder::replace(&dir, WORKSPACE_SETUP, b"pending")? {
                return Err("native.plugins.stateOutcomeUnknown".into());
            }
            Ok(true)
        }
    }
}

pub fn finish_workspace_setup(root: &Path) -> Result<(), String> {
    let dir = device_activation::local_root(root)?.ok_or(UNAVAILABLE)?;
    match folder::read(&dir, WORKSPACE_SETUP)?.as_deref() {
        Some(b"done") => Ok(()),
        Some(b"pending") if folder::replace(&dir, WORKSPACE_SETUP, b"done")? => Ok(()),
        Some(b"pending") => Err("native.plugins.stateOutcomeUnknown".into()),
        _ => Err(CONFLICT.into()),
    }
}

pub fn share_selection(root: &Path, package: &sources::PackageRevision) -> Result<(), String> {
    let id = &package.plugin_id;
    if package.incarnation.is_none()
        || folder::existing_incarnation(root, id)? != package.incarnation
    {
        return Err(CONFLICT.into());
    }
    let text = serde_json::to_string(package).map_err(|_| INVALID)?;
    let previous = selection(root, id)?;
    if let Some((old, _)) = &previous {
        if old.incarnation != package.incarnation {
            return Err(CONFLICT.into());
        }
        if old == package {
            return Ok(());
        }
    }
    match storage::write(
        root,
        id,
        storage::Area::Config,
        SELECTION,
        &text,
        previous.as_ref().map(|(_, version)| version.as_str()),
    )? {
        crate::content::SaveOutcome::Saved { .. } => Ok(()),
        _ => Err("native.plugins.stateSaveFailed".into()),
    }
}

fn selection(root: &Path, id: &str) -> Result<Option<(sources::PackageRevision, String)>, String> {
    let plugin = folder::plugin(root, id)?;
    let Some(config) = optional_child(&plugin, "config").map_err(|_| INVALID)? else {
        return Ok(None);
    };
    let Some(bytes) = folder::read(&config, SELECTION)? else {
        return Ok(None);
    };
    let package: sources::PackageRevision = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if package.plugin_id != id || !sources::valid_revision(&package.revision) {
        return Err(INVALID.into());
    }
    let version =
        crate::content::revision_for_text(std::str::from_utf8(&bytes).map_err(|_| INVALID)?)
            .map_err(|_| INVALID)?;
    Ok(Some((package, version)))
}

pub fn trusted(root: &Path) -> Result<bool, String> {
    let Some(dir) = device_activation::local_root(root)? else {
        return Ok(false);
    };
    match folder::read(&dir, TRUST)?.as_deref() {
        Some(b"yes") => Ok(true),
        Some(b"no") | None => Ok(false),
        _ => Err(INVALID.into()),
    }
}

fn deferred_file(manifest: &PluginManifest) -> String {
    let version = manifest
        .setup_requirements()
        .map_or(0, |setup| setup.version.get());
    format!("deferred-{version}")
}

pub fn deferred(root: &Path, manifest: &PluginManifest) -> Result<bool, String> {
    let Some(dir) = directory(root, &manifest.id, false)? else {
        return Ok(false);
    };
    Ok(folder::read(&dir, &deferred_file(manifest))?.is_some())
}

pub fn defer(root: &Path, package: &sources::PackageRevision) -> Result<(), String> {
    let id = &package.plugin_id;
    if sources::head(root, id)? != *package {
        return Err(CONFLICT.into());
    }
    let manifest = sources::manifest_at_revision(root, id, &package.revision)?;
    let dir = directory(root, id, true)?.ok_or(UNAVAILABLE)?;
    if !folder::replace(&dir, &deferred_file(&manifest), b"later")? {
        return Err("native.plugins.stateOutcomeUnknown".into());
    }
    Ok(())
}

pub fn set_trusted(root: &Path, trusted: bool) -> Result<(), String> {
    let dir = device_activation::local_root(root)?.ok_or(UNAVAILABLE)?;
    if !folder::replace(&dir, TRUST, if trusted { b"yes" } else { b"no" })? {
        return Err("native.plugins.stateOutcomeUnknown".into());
    }
    Ok(())
}

// Inventory polling must not traverse an inactive package's entire history.
pub fn offer(root: &Path, plugin: &runtime::Summary) -> Option<sources::PackageRevision> {
    let id = &plugin.id;
    if plugin.enabled && plugin.error.is_none() {
        let active = plugin.revision.as_deref()?;
        let next = suggested_revision(root, id).ok()??;
        if next.incarnation != plugin.incarnation
            || next.revision == active
            || sources::workspace::package_tip(root, id).ok()? != next.revision
            || !sources::workspace::follows(root, id, &next.revision, active).ok()?
        {
            return None;
        }
        return Some(next);
    }
    if !plugin.activation_pending {
        return None;
    }
    let revision = sources::workspace::package_tip(root, id).ok()?;
    let manifest = sources::manifest_at_revision(root, id, &revision).ok()?;
    if plugin.manifest.as_ref() != Some(&manifest) {
        return None;
    }
    Some(sources::PackageRevision {
        plugin_id: id.clone(),
        revision,
        incarnation: Some(plugin.incarnation.clone()?),
    })
}

pub fn suggested_revision(
    root: &Path,
    id: &str,
) -> Result<Option<sources::PackageRevision>, String> {
    Ok(selection(root, id)?.map(|(package, _)| package))
}

pub fn suggested(root: &Path, package: &sources::PackageRevision) -> Result<bool, String> {
    Ok(suggested_revision(root, &package.plugin_id)?.as_ref() == Some(package))
}

fn directory(root: &Path, id: &str, create: bool) -> Result<Option<Dir>, String> {
    let incarnation = folder::existing_incarnation(root, id)?.ok_or(CONFLICT)?;
    let parent = device_activation::local_root(root)?.ok_or(UNAVAILABLE)?;
    device_activation::owner(&parent, id, &incarnation, create)
}

// A staged upgrade must not overwrite the configuration used by the running revision.
fn filename(setup: &DeviceSetup) -> String {
    format!("setup-{}.json", setup.version)
}

fn settings(root: &Path, id: &str, setup: &DeviceSetup) -> Result<Option<Settings>, String> {
    let Some(dir) = directory(root, id, false)? else {
        return Ok(None);
    };
    folder::read(&dir, &filename(setup))?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| INVALID.to_owned()))
        .transpose()
}

pub(super) fn required(root: &Path, manifest: &PluginManifest) -> Result<bool, String> {
    let Some(setup) = manifest.setup_requirements() else {
        return Ok(false);
    };
    Ok(settings(root, &manifest.id, setup)?.is_none())
}

pub(super) fn require_ready(root: &Path, manifest: &PluginManifest) -> Result<(), String> {
    manifest.require_compatible_app()?;
    if required(root, manifest)? {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

pub fn configure(
    root: &Path,
    package: &sources::PackageRevision,
    values: &Settings,
) -> Result<(), String> {
    let store = runtime::storage(root)?.ok_or(UNAVAILABLE)?;
    let _lock = store
        .lock_named("plugin-state.lock")
        .map_err(|_| "native.plugins.stateBusy")?;
    let id = &package.plugin_id;
    if &sources::head(root, id)? != package {
        return Err(CONFLICT.into());
    }
    let manifest = sources::manifest_at_revision(root, id, &package.revision)?;
    manifest.require_compatible_app()?;
    if !manifest.supports_platform(std::env::consts::OS) {
        return Err(UNAVAILABLE.into());
    }
    let setup = manifest.setup_requirements().ok_or(INVALID)?;
    let bytes = serde_json::to_vec(values).map_err(|_| INVALID)?;
    if bytes.len() > 32768
        || values.len() > 64
        || values
            .keys()
            .any(|key| key.trim().is_empty() || key.len() > 128)
    {
        return Err(INVALID.into());
    }
    let dir = directory(root, id, true)?.ok_or(UNAVAILABLE)?;
    let name = filename(setup);
    // Never replace an unreadable local configuration.
    settings(root, id, setup)?;
    if !folder::replace(&dir, &name, &bytes)? {
        return Err("native.plugins.stateOutcomeUnknown".into());
    }
    Ok(())
}

pub fn read(root: &Path, id: &str, revision: &str, key: &str) -> Result<Option<String>, String> {
    let manifest = sources::manifest_at_revision(root, id, revision)?;
    let setup = manifest.setup_requirements().ok_or(UNAVAILABLE)?;
    Ok(settings(root, id, setup)?.ok_or(UNAVAILABLE)?.remove(key))
}
