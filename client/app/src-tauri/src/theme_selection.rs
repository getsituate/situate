use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use situate_core::appearance::{self, Snapshot, Storage};
use std::{fs::File, io::Read, path::Path};

const INVALID: &str = "native.appearance.invalid";
const STORAGE: &str = "native.appearance.storage";
const LIMIT: u64 = 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyRecord {
    version: u8,
    selection: LegacySelection,
}

// A built-in choice was stored as explicit null, never as a missing field.
#[derive(Deserialize)]
#[serde(untagged)]
enum LegacySelection {
    BuiltIn,
    Plugin(String),
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct LoadedAppearance {
    #[serde(flatten)]
    snapshot: Snapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<&'static str>,
}

pub(crate) fn snapshot(
    store: Option<&Storage>,
    bytes: Option<&[u8]>,
    directory: &Path,
    scope: &str,
) -> Result<LoadedAppearance, String> {
    let (document, mut current) = appearance::decode(bytes)?;
    current.writable = store.is_some_and(Storage::writable);
    let mut loaded = LoadedAppearance {
        snapshot: current,
        warning: None,
    };
    if document.get("pluginTheme").is_some() {
        return Ok(loaded);
    }

    let selection = match read_legacy(directory, scope) {
        Ok(Some(LegacySelection::BuiltIn)) => None,
        Ok(Some(LegacySelection::Plugin(key))) => Some(key),
        Ok(None) => return Ok(loaded),
        Err(_) => {
            loaded.warning = Some("settings.appearance.themeImportFailed");
            return Ok(loaded);
        }
    };
    let current = &mut loaded.snapshot;
    if let Some(store) = store.filter(|_| current.writable) {
        *current = store.select(
            current.accent,
            selection.as_deref(),
            current.revision.as_deref(),
        )?;
    } else {
        // Keep the old choice until the workspace becomes writable.
        current.theme = selection;
    }
    Ok(loaded)
}

fn read_legacy(directory: &Path, scope: &str) -> Result<Option<LegacySelection>, String> {
    let name = format!("{:x}.json", Sha256::digest(scope.as_bytes()));
    let file = match File::open(directory.join(name)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(STORAGE.into()),
    };
    let mut buffer = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut buffer)
        .map_err(|_| STORAGE)?;
    if buffer.len() > LIMIT as usize {
        return Err(INVALID.into());
    }
    let record: LegacyRecord = serde_json::from_slice(&buffer).map_err(|_| INVALID)?;
    if record.version != 1 {
        return Err(INVALID.into());
    }
    if let LegacySelection::Plugin(key) = &record.selection {
        appearance::parse_theme(key)?;
    }
    Ok(Some(record.selection))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const KEY: &str = r#"["sample","installation-1","choice"]"#;
    const LEGACY: &[u8] =
        br#"{"version":1,"selection":"[\"sample\",\"installation-1\",\"choice\"]"}"#;

    #[test]
    fn imports_once_preserving_accent_and_unknown_fields_even_after_an_explicit_reset() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        fs::create_dir(root.join(".situate")).unwrap();
        let store = Storage::open(&root).unwrap();
        let file = root.join(format!("{:x}.json", Sha256::digest(b"one")));
        fs::write(&file, LEGACY).unwrap();
        let old = br#"{"version":1,"accent":"sky","retained":true}"#;
        fs::write(root.join(".situate/appearance.json"), old).unwrap();
        let load = || {
            snapshot(
                Some(&store),
                store.bytes().unwrap().as_deref(),
                &root,
                "one",
            )
            .map(|loaded| loaded.snapshot)
        };
        assert_eq!(
            snapshot(None, Some(old), &root, "one")
                .unwrap()
                .snapshot
                .theme
                .as_deref(),
            Some(KEY)
        );
        assert_eq!(
            snapshot(Some(&store), Some(old), &root, "two")
                .unwrap()
                .snapshot
                .theme,
            None
        );
        let migrated = load().unwrap();
        assert_eq!(migrated.accent, appearance::Accent::Sky);
        assert_eq!(migrated.theme.as_deref(), Some(KEY));
        assert_eq!(load().unwrap(), migrated);
        let updated = store
            .update(appearance::Accent::Peach, migrated.revision.as_deref())
            .unwrap();
        assert_eq!(updated.theme.as_deref(), Some(KEY));
        let reset = store
            .select(updated.accent, None, updated.revision.as_deref())
            .unwrap();
        assert_eq!(reset.theme, None);
        assert_eq!(load().unwrap(), reset);
        let (document, _) = appearance::decode(store.bytes().unwrap().as_deref()).unwrap();
        assert_eq!(document["retained"], true);
        assert_eq!(fs::read(file).unwrap(), LEGACY);
    }

    #[test]
    fn imports_an_explicit_null_as_a_builtin_choice() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        fs::create_dir(root.join(".situate")).unwrap();
        let store = Storage::open(&root).unwrap();
        let file = root.join(format!("{:x}.json", Sha256::digest(b"one")));
        fs::write(file, br#"{"version":1,"selection":null}"#).unwrap();

        let loaded = snapshot(Some(&store), None, &root, "one").unwrap();
        assert_eq!(loaded.warning, None);
        assert_eq!(loaded.snapshot.theme, None);
        let (document, _) = appearance::decode(store.bytes().unwrap().as_deref()).unwrap();
        assert_eq!(document.get("pluginTheme"), Some(&serde_json::Value::Null));
    }

    #[test]
    fn damaged_local_theme_leaves_workspace_appearance_editable_and_the_original_intact() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        fs::create_dir(root.join(".situate")).unwrap();
        let store = Storage::open(&root).unwrap();
        let file = root.join(format!("{:x}.json", Sha256::digest(b"one")));
        let old = br#"{"version":1,"accent":"sky","retained":true}"#;
        for damaged in [
            b"broken".as_slice(),
            br#"{"version":1}"#,
            br#"{"version":2,"selection":null}"#,
            br#"{"version":1,"selection":"invalid"}"#,
            &[b' '; 1025],
        ] {
            fs::write(root.join(".situate/appearance.json"), old).unwrap();
            fs::write(&file, damaged).unwrap();
            let loaded = snapshot(Some(&store), Some(old), &root, "one").unwrap();
            assert_eq!(
                loaded.warning,
                Some("settings.appearance.themeImportFailed")
            );
            assert_eq!(loaded.snapshot, store.snapshot().unwrap());
            assert!(loaded.snapshot.writable);
            assert_eq!(loaded.snapshot.accent, appearance::Accent::Sky);
            assert_eq!(store.bytes().unwrap().unwrap(), old);
            let chosen = store
                .select(
                    appearance::Accent::Peach,
                    None,
                    loaded.snapshot.revision.as_deref(),
                )
                .unwrap();
            let reopened = snapshot(
                Some(&store),
                store.bytes().unwrap().as_deref(),
                &root,
                "one",
            )
            .unwrap();
            assert_eq!(reopened.snapshot, chosen);
            assert_eq!(reopened.warning, None);
            assert_eq!(fs::read(&file).unwrap(), damaged);
        }
    }

    #[test]
    fn retries_failed_import_without_overwriting_either_record_or_a_newer_selection() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        fs::create_dir(root.join(".situate")).unwrap();
        let store = Storage::open(&root).unwrap();
        let file = root.join(format!("{:x}.json", Sha256::digest(b"one")));
        let migrate = || snapshot(Some(&store), None, &root, "one");
        fs::write(&file, LEGACY).unwrap();
        let lock = File::create(root.join(".situate/appearance.lock")).unwrap();
        lock.lock().unwrap();
        assert_eq!(migrate().unwrap_err(), "native.appearance.busy");
        drop(lock);
        let migrated = migrate().unwrap().snapshot;
        assert_eq!(migrated.theme.as_deref(), Some(KEY));
        assert_eq!(migrate().unwrap_err(), "native.appearance.changed");
        assert_eq!(store.snapshot().unwrap(), migrated);
    }
}
