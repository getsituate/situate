use super::{ContentError, Result};

pub(super) use crate::ignored_files::is_internal as technical;

pub const WORKING_METHOD_PATH: &str = ".situate/working-method.md";

pub(super) fn validate_history_path(path: &str) -> Result<Vec<&str>> {
    if path == WORKING_METHOD_PATH {
        return Ok(path.split('/').collect());
    }
    validate_portable_path(path)
}

pub(super) fn validate_tree_path(path: &str, directory: bool) -> Result<Vec<&str>> {
    if directory && path == ".situate" {
        return Ok(vec![path]);
    }
    validate_history_path(path)
}

/// Validates a nonempty relative path for reading existing provider content.
/// Preserves names verbatim, including controls other than NUL and trailing dots/spaces.
/// Colons remain excluded: native Windows paths can interpret them as alternate streams.
/// This is lexical validation only; callers must still prevent symlink traversal and
/// resolve provider names uniquely within the granted root. Empty listing roots must
/// be handled explicitly by the caller, not passed here.
pub fn validate_provider_path(path: &str) -> Result<Vec<&str>> {
    let parts: Vec<_> = path.split('/').collect();
    if parts.iter().any(|s| {
        s.trim_end_matches([' ', '.']).is_empty() || technical(s) || s.contains(['\\', ':', '\0'])
    }) {
        return Err(ContentError::InvalidPath);
    }
    Ok(parts)
}

/// The versioned writer additionally excludes controls and trailing dots/spaces
/// to avoid creating names that change meaning when copied between filesystems.
/// Filesystem-specific restrictions can still cause an otherwise valid write to fail.
pub fn validate_portable_path(path: &str) -> Result<Vec<&str>> {
    let parts = validate_provider_path(path)?;
    if parts
        .iter()
        .any(|s| s.chars().any(char::is_control) || s.ends_with([' ', '.']))
    {
        return Err(ContentError::InvalidPath);
    }
    Ok(parts)
}

pub(crate) fn validate_sync_name(name: &str) -> Result<()> {
    if name.len() > 255 || name.contains('/') || crate::ignored_files::is_ignored(name) {
        return Err(ContentError::InvalidPath);
    }
    validate_portable_path(name)?;
    if !name.is_ascii() {
        let alias = sync_name_key(name);
        if crate::ignored_files::is_ignored(&alias) {
            return Err(ContentError::InvalidPath);
        }
        validate_portable_path(&alias)?;
    }
    Ok(())
}

// A comparison key only: the spelling in Git and on disk remains unchanged.
pub(crate) fn sync_name_key(name: &str) -> String {
    if name.is_ascii() {
        return name.to_ascii_uppercase();
    }
    let nfc = icu_normalizer::ComposingNormalizer::new_nfc();
    let ignorable =
        icu_properties::CodePointSetData::new::<icu_properties::props::DefaultIgnorableCodePoint>();
    let visible: String = name.chars().filter(|&ch| !ignorable.contains(ch)).collect();
    let folded: String = nfc
        .normalize(&visible)
        .chars()
        .flat_map(char::to_lowercase)
        .flat_map(char::to_uppercase)
        .collect();
    nfc.normalize(&folded).into_owned()
}

pub(super) fn windows_checkout_name(name: &str) -> bool {
    if name.contains(['<', '>', '"', '|', '?', '*', '~']) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or_default().trim_end();
    !matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        && !["com", "lpt"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|tail| {
                matches!(tail, "¹" | "²" | "³")
                    || (tail.len() == 1 && tail.as_bytes()[0].is_ascii_digit())
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Case {
        path: String,
        provider: bool,
        portable: bool,
    }

    #[test]
    fn windows_disallows_native_device_names_without_restricting_git() {
        for name in [
            "Frage?.md",
            "\"quote\".md",
            "COM¹.txt",
            "aux.md",
            "old~1.md",
        ] {
            assert!(validate_sync_name(name).is_ok(), "{name}");
            assert!(!windows_checkout_name(name), "{name}");
        }
        assert!(windows_checkout_name("Überblick.md"));
    }

    #[test]
    fn shared_content_path_contract() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../../../../contracts/content-paths.json")).unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            for (result, accepted) in [
                (validate_provider_path(&case.path), case.provider),
                (validate_portable_path(&case.path), case.portable),
            ] {
                assert_eq!(result.is_ok(), accepted, "path {:?}", case.path);
                if let Ok(parts) = result {
                    assert_eq!(parts.join("/"), case.path);
                }
            }
        }
    }
}
