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

// The activation owner holds plugin-state.lock and no plugin can be running yet.
// Move the whole installation atomically so history and unpublished edits remain recoverable.
pub(super) fn retire(root: &Path, marker: &Dir, local: &Dir) -> Result<(), String> {
    let Some(inventory) = optional_child(marker, "plugins").map_err(|e| e.to_string())? else {
        return Ok(());
    };
    for (id, expected) in SERVICES {
        let Ok(code) = code_from(&inventory, id) else {
            continue;
        };
        let Ok(manifest) = read_source_bytes(&code, "plugin.json", MAX_MANIFEST) else {
            continue;
        };
        let Ok(manifest) = parse_manifest(id, &manifest) else {
            continue;
        };
        if manifest.kind != Some(PluginKind::Connection)
            || manifest.service_entry.as_deref() != Some("service.js")
        {
            continue;
        }
        let Ok(service) = read_source_bytes(&code, "service.js", MAX_TEXT) else {
            continue;
        };
        let hash: String = digest(&SHA256, &service)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if hash != expected {
            continue;
        }
        drop(code);
        runtime::disable_retired_dependents(root, &inventory, local, id)?;
        record(local, b"removed")?;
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

pub fn notice(root: &Path, dismiss: bool) -> Result<Option<&'static str>, String> {
    let Some(local) = device_activation::local_root(root)? else {
        return Ok(None);
    };
    if dismiss {
        record(&local, b"dismissed")?;
        return Ok(None);
    }
    match folder::read(&local, NOTICE)?.as_deref() {
        Some(b"removed") => return Ok(Some("removed")),
        Some(b"dismissed") => return Ok(None),
        Some(_) => return Err(INVALID.into()),
        None => (),
    }
    let listing = runtime::list(root)?;
    let affected = listing
        .plugins
        .iter()
        .filter_map(|plugin| plugin.manifest.as_ref())
        .any(|manifest| {
            manifest.dependencies.iter().flatten().any(|id| {
                SERVICES.iter().any(|(name, _)| id == name)
                    && !listing.plugins.iter().any(|plugin| &plugin.id == id)
            })
        });
    Ok(affected.then_some("missing"))
}
