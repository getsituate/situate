use super::*;
use crate::durable_storage::{rename_noreplace, sync_directory};
use ring::digest::{SHA256, digest};

const NOTICE: &str = "mail-retirement";
const INVALID: &str = "native.plugins.stateInvalid";
const UNCERTAIN: &str = "native.plugins.stateOutcomeUnknown";

// Both published generations kept the same service through settings and manifest updates.
const SERVICES: [(&str, &str); 2] = [
    (
        "situate-google",
        "c130e4ec093447f5dded2c1b288a632122197f81f84f77866286c471f391a13c",
    ),
    (
        "situate-gmail",
        "1dca22e2cc012cf527bab356935a35400c08c21300ee984f02c15d273fac25a5",
    ),
];

fn record(local: &Dir, state: &[u8]) -> Result<(), String> {
    if !folder::replace(local, NOTICE, state)? {
        return Err(UNCERTAIN.into());
    }
    Ok(())
}

fn connection_source(
    root: &Path,
    inventory: &Dir,
    local: &Dir,
    id: &str,
) -> Option<(PluginManifest, Vec<u8>)> {
    if let Some(revision) = runtime::profile_revision(root, local, id).ok()? {
        return Some((
            sources::manifest_at_revision(root, id, &revision).ok()?,
            sources::revision(root, id, "service.js", &revision).ok()?,
        ));
    }
    // Installation could stop after the service was written, before the UI or first publication.
    let code = code_from(inventory, id).ok()?;
    let manifest = read_source_bytes(&code, "plugin.json", MAX_MANIFEST).ok()?;
    Some((
        parse_manifest(id, &manifest).ok()?,
        read_source_bytes(&code, "service.js", MAX_TEXT).ok()?,
    ))
}

// The activation owner holds plugin-state.lock and no plugin can be running yet.
// Move the whole installation atomically so history and unpublished edits remain recoverable.
pub(super) fn retire(root: &Path, marker: &Dir, local: &Dir) -> Result<(), String> {
    let Some(inventory) = optional_child(marker, "plugins").map_err(|e| e.to_string())? else {
        return Ok(());
    };
    let mut retired = HashSet::new();
    let mut installed = Vec::new();
    for (id, expected) in SERVICES {
        if let Err(error) = inventory.symlink_metadata(id) {
            if error.kind() == io::ErrorKind::NotFound {
                retired.insert(id.to_owned());
            }
            continue;
        }
        let Some((manifest, service)) = connection_source(root, &inventory, local, id) else {
            continue;
        };
        if manifest.kind != Some(PluginKind::Connection)
            || manifest.service_entry.as_deref() != Some("service.js")
        {
            continue;
        }
        let hash: String = digest(&SHA256, &service)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if hash == expected {
            installed.push(id);
            retired.insert(id.to_owned());
        }
    }
    if retired.is_empty() {
        return Ok(());
    }
    let affected = runtime::disable_retired_dependents(root, &inventory, local, &retired)?;
    if !installed.is_empty() {
        record(local, b"removed")?;
    } else if affected {
        pending(local)?;
    }
    for id in installed {
        #[cfg(test)]
        publication::fail_at("mail-before-retire").map_err(|_| UNCERTAIN)?;
        let backup = format!("retired-{id}-{}", uuid::Uuid::new_v4());
        rename_noreplace(&inventory, id, marker, &backup).map_err(|_| UNCERTAIN)?;
        sync_directory(marker)
            .and_then(|_| sync_directory(&inventory))
            .map_err(|_| UNCERTAIN)?;
    }
    Ok(())
}

fn pending(local: &Dir) -> Result<(), String> {
    match folder::read(local, NOTICE)?.as_deref() {
        None => record(local, b"missing"),
        Some(b"removed" | b"missing" | b"dismissed") => Ok(()),
        Some(_) => Err(INVALID.into()),
    }
}

pub fn remember_missing(root: &Path) -> Result<(), String> {
    let local = device_activation::local_root(root)?.ok_or(INVALID)?;
    pending(&local)
}

pub fn notice(root: &Path, dismiss: bool) -> Result<Option<&'static str>, String> {
    let Some(local) = device_activation::local_root(root)? else {
        return Ok(None);
    };
    if dismiss {
        record(&local, b"dismissed")?;
        return Ok(None);
    }
    match folder::read(&local, NOTICE)?.as_deref() {
        Some(b"removed") => Ok(Some("removed")),
        Some(b"missing") => Ok(Some("missing")),
        Some(b"dismissed") | None => Ok(None),
        Some(_) => Err(INVALID.into()),
    }
}
