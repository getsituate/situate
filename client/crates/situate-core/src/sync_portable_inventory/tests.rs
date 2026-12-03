use super::*;
use crate::workspaces;
use serde_json::{Value, json};
use situate_migrations::{MigrationErrorKind, prepare};
use std::fs;
use tempfile::TempDir;

// Synthetic subset of the v2026.11.22 and v2026.11.27 fresh-marker writer formats.
const V2: &str = include_str!("fixtures/migrations-2026.11.22.fixture");
const V3: &str = include_str!("fixtures/migrations-2026.11.27.fixture");
const V3_EPOCH: &str =
    r#"{"minimumAppVersion":"2026.11.27","minimumReaderEpoch":3,"lastAppliedMigration":3}"#;
const IDENTITY: &str = include_str!("fixtures/identity.fixture");
const NOTE: &str = include_str!("fixtures/note.fixture");
const METHOD: &str = include_str!("fixtures/working-method.fixture");
const OLDER: &str = "2026.11.22";
const NEWER: &str = "2026.12.4";

fn fixture(compatibility: &str) -> TempDir {
    let source = tempfile::tempdir().unwrap();
    let marker = source.path().join(".situate");
    fs::create_dir(&marker).unwrap();
    fs::write(marker.join("workspace.json"), IDENTITY).unwrap();
    fs::write(marker.join("migrations.json"), compatibility).unwrap();
    fs::write(marker.join("working-method.md"), METHOD).unwrap();
    fs::write(source.path().join("Garden.md"), NOTE).unwrap();
    source
}

fn assert_files(root: &Path, compatibility: &str) {
    for (name, expected) in [
        (".situate/workspace.json", IDENTITY),
        (".situate/migrations.json", compatibility),
        (".situate/working-method.md", METHOD),
        ("Garden.md", NOTE),
    ] {
        assert_eq!(fs::read(root.join(name)).unwrap(), expected.as_bytes());
    }
}

#[test]
fn header_of_a_versioned_workspace_stages_without_publishing_a_marker() {
    let source = fixture(V3);
    let store = content::ContentStore::open(source.path()).unwrap();
    assert_eq!(store.read_text("Garden.md").unwrap().text, NOTE);
    drop(store);
    let marker = source.path().join(MARKER);
    assert!(marker.join("history.git").exists());
    fs::write(marker.join("layout.json"), "only on this device").unwrap();
    fs::write(marker.join("layout.lock"), []).unwrap();
    validate_workspace_inventory(source.path()).unwrap();
    let bytes = capture_header(source.path()).unwrap();
    let staging = tempfile::tempdir().unwrap();
    let staged = stage_header(&bytes, staging.path(), NEWER).unwrap();
    let unpublished = staged.path().join(STAGED_MARKER);
    assert_eq!(
        fs::read(unpublished.join("workspace.json")).unwrap(),
        IDENTITY.as_bytes()
    );
    assert_eq!(
        fs::read(unpublished.join("migrations.json")).unwrap(),
        V3.as_bytes()
    );
    assert_eq!(fs::read_dir(unpublished).unwrap().count(), 2);
    assert!(!staged.path().join(MARKER).exists());
    assert!(!staged.path().join("Garden.md").exists());
    assert_eq!(
        fs::read_to_string(marker.join("layout.json")).unwrap(),
        "only on this device"
    );
    drop(staged);
    assert_eq!(fs::read_dir(staging.path()).unwrap().count(), 0);
}

#[test]
fn header_preserves_onboarding_progress_and_refuses_unknown_records() {
    let source = fixture(V2);
    let root = source.path().canonicalize().unwrap();
    let store = onboarding::OnboardingStorage::open(&root, "sender").unwrap();
    let initial = store.initialize().unwrap();
    let mut record = initial.record.unwrap();
    record.description = "Plan the garden".into();
    store.save(initial.revision.as_deref(), record).unwrap();
    let marker = source.path().join(MARKER);
    let original = fs::read(marker.join(onboarding::FILE)).unwrap();
    let bytes = capture_header(source.path()).unwrap();
    let staging = tempfile::tempdir().unwrap();
    let staged = stage_header(&bytes, staging.path(), NEWER).unwrap();
    assert_eq!(
        fs::read(staged.path().join(STAGED_MARKER).join(onboarding::FILE)).unwrap(),
        original
    );
    assert!(!staged.path().join(MARKER).exists());

    let mut unknown: Value = serde_json::from_slice(&original).unwrap();
    unknown["record"]["unclassified"] = json!("retain on source");
    let altered = serde_json::to_vec(&unknown).unwrap();
    fs::write(marker.join(onboarding::FILE), &altered).unwrap();
    assert!(capture_header(source.path()).is_err());
    assert_eq!(fs::read(marker.join(onboarding::FILE)).unwrap(), altered);
}

#[test]
fn header_carries_workspace_localization_without_its_writer_lock() {
    let source = fixture(V3);
    let marker = source.path().join(MARKER);
    let original = br#"{"version":1,"language":"en","formats":{"time":"24","date":"ymd","number":"comma-dot"},"retained":true}"#;
    fs::write(marker.join(localization::FILE), original).unwrap();
    fs::write(marker.join(localization::LOCK), []).unwrap();
    validate_workspace_inventory(source.path()).unwrap();
    let bytes = capture_header(source.path()).unwrap();
    let staging = tempfile::tempdir().unwrap();
    let staged = stage_header(&bytes, staging.path(), NEWER).unwrap();
    let installed = staged.path().join(STAGED_MARKER);
    assert_eq!(
        fs::read(installed.join(localization::FILE)).unwrap(),
        original
    );
    assert!(!installed.join(localization::LOCK).exists());

    let invalid = br#"{"version":1,"language":"xx"}"#;
    fs::write(marker.join(localization::FILE), invalid).unwrap();
    assert!(capture_header(source.path()).is_err());
    assert_eq!(fs::read(marker.join(localization::FILE)).unwrap(), invalid);
    let mut altered: Value = serde_json::from_slice(&bytes).unwrap();
    altered["localization"] = json!(std::str::from_utf8(invalid).unwrap());
    assert!(
        stage_header(
            &serde_json::to_vec(&altered).unwrap(),
            staging.path(),
            NEWER
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(staging.path()).unwrap().count(), 1);
}

#[test]
fn incompatible_or_unclassified_header_leaves_no_staging_tree() {
    let source = fixture(V3);
    let mut bytes = capture_header(source.path()).unwrap();
    let staging = tempfile::tempdir().unwrap();
    let refusal = stage_header(&bytes, staging.path(), OLDER).unwrap_err();
    assert_eq!(
        refusal
            .get_ref()
            .unwrap()
            .downcast_ref::<situate_migrations::MigrationError>()
            .unwrap()
            .kind(),
        MigrationErrorKind::UpdateRequired
    );
    let mut header: Value = serde_json::from_slice(&bytes).unwrap();
    header["compatibility"] =
        json!(V3_EPOCH.replace("\"minimumReaderEpoch\":3", "\"minimumReaderEpoch\":2"));
    assert!(stage_header(&serde_json::to_vec(&header).unwrap(), staging.path(), NEWER).is_err());
    header["compatibility"] = json!(V3);
    header["unclassified"] = json!(true);
    bytes = serde_json::to_vec(&header).unwrap();
    assert!(stage_header(&bytes, staging.path(), NEWER).is_err());
    assert_eq!(fs::read_dir(staging.path()).unwrap().count(), 0);
    assert_files(source.path(), V3);
}

#[test]
fn older_and_newer_markers_round_trip_with_original_notes_and_no_new_history() {
    for (compatibility, recipient) in [(V2, OLDER), (V2, NEWER), (V3, NEWER), (V3_EPOCH, NEWER)] {
        let source = fixture(compatibility);
        let staging = tempfile::tempdir().unwrap();
        let bytes = capture(source.path()).unwrap();
        let record: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            record,
            json!({
                "version": 1,
                "identity": IDENTITY,
                "compatibility": compatibility,
                "notes": [
                    {"path": ".situate/working-method.md", "text": METHOD},
                    {"path": "Garden.md", "text": NOTE}
                ]
            })
        );
        let reconstructed = reconstruct(&bytes, staging.path(), recipient).unwrap();
        let root = reconstructed.path();
        assert!(root.starts_with(staging.path().canonicalize().unwrap()));
        assert_ne!(root, source.path());
        assert_files(source.path(), compatibility);
        assert_files(root, compatibility);
        assert_eq!(capture(root).unwrap(), bytes);
        assert!(!root.join(".situate/history.git").exists());
        assert!(!root.join(".situate/.migrations").exists());
        assert!(workspaces::inspect(root).is_ok());
        assert_eq!(
            workspace_identity::read(root).as_deref(),
            Some("1d44dd21-3194-42cc-bb00-a2a8e77456ca")
        );
        assert_eq!(
            content::read_working_method(root).unwrap().unwrap().text,
            METHOD
        );
        reconstructed.0.close().unwrap();
        assert_eq!(fs::read_dir(staging.path()).unwrap().count(), 0);
    }
}

#[test]
fn reopened_copy_upgrades_and_older_recipient_refuses_new_marker() {
    let source = fixture(V2);
    let staging = tempfile::tempdir().unwrap();
    let original = capture(source.path()).unwrap();
    let stage = reconstruct(&original, staging.path(), NEWER).unwrap();
    drop(prepare(stage.path()).unwrap());
    let lease = prepare(stage.path()).unwrap();
    lease.validate().unwrap();
    let upgraded = fs::read_to_string(stage.path().join(".situate/migrations.json")).unwrap();
    let compatibility: Value = serde_json::from_str(&upgraded).unwrap();
    assert_eq!(compatibility["lastAppliedMigration"], 3);
    assert_eq!(compatibility["minimumReaderEpoch"], 3);
    assert_files(stage.path(), &upgraded);
    let store = content::ContentStore::open(stage.path()).unwrap();
    assert_eq!(store.read_text("Garden.md").unwrap().text, NOTE);
    drop(store);
    drop(lease);
    assert_files(source.path(), V2);
    assert_eq!(capture(source.path()).unwrap(), original);
    assert!(capture(stage.path()).is_err());

    let newer = fixture(V3);
    let current = capture(newer.path()).unwrap();
    let other_staging = tempfile::tempdir().unwrap();
    let refusal = reconstruct(&current, other_staging.path(), OLDER).unwrap_err();
    assert_eq!(
        refusal
            .get_ref()
            .unwrap()
            .downcast_ref::<situate_migrations::MigrationError>()
            .unwrap()
            .kind(),
        MigrationErrorKind::UpdateRequired
    );
    assert_eq!(fs::read_dir(other_staging.path()).unwrap().count(), 0);
    assert_files(newer.path(), V3);
    assert!(reconstruct(&original, other_staging.path(), "0.1.5").is_err());
    assert_eq!(fs::read_dir(other_staging.path()).unwrap().count(), 0);

    let staged_newer = reconstruct(&current, staging.path(), NEWER).unwrap();
    assert_files(staged_newer.path(), V3);
    assert_eq!(capture(staged_newer.path()).unwrap(), current);
}

#[test]
fn unsupported_source_entries_block_capture_without_being_read_or_removed() {
    let source = fixture(V3);
    for name in [
        ".situate/history.git",
        ".situate/drafts",
        ".situate/plugins",
        ".situate/.migrations",
        "Nested",
    ] {
        let extra = source.path().join(name);
        fs::create_dir(&extra).unwrap();
        assert!(capture(source.path()).is_err(), "{name}");
        assert!(extra.is_dir());
        fs::remove_dir(&extra).unwrap();
    }
    for name in [
        ".situate/layout.json",
        ".situate/native-onboarding.json",
        ".situate/future.json",
        ".portable-marker",
        ".env",
        "image.png",
    ] {
        let extra = source.path().join(name);
        fs::write(&extra, b"untouched").unwrap();
        assert!(capture(source.path()).is_err(), "{name}");
        assert_eq!(fs::read(&extra).unwrap(), b"untouched");
        fs::remove_file(extra).unwrap();
    }
    let note = source.path().join("Garden.md");
    for bytes in [vec![0xff], vec![b'a'; 65_537]] {
        fs::write(&note, &bytes).unwrap();
        assert!(capture(source.path()).is_err());
        assert_eq!(fs::read(&note).unwrap(), bytes);
    }
    fs::remove_file(source.path().join(".situate/migrations.json")).unwrap();
    fs::write(note, NOTE).unwrap();
    assert!(capture(source.path()).is_err());
}

#[test]
fn unknown_or_incomplete_inventory_never_creates_a_staged_tree() {
    let staging = tempfile::tempdir().unwrap();
    let source = fixture(V3);
    let good: Value = serde_json::from_slice(&capture(source.path()).unwrap()).unwrap();
    for (key, value) in [
        ("version", json!(2)),
        ("layout", json!({})),
        (
            "identity",
            json!(IDENTITY.trim_end().strip_suffix('}').unwrap().to_owned() + r#", "future": {}}"#),
        ),
        (
            "compatibility",
            json!(r#"{"lastAppliedMigration":3,"minimumAppVersion":"2026.11.27","future":true}"#),
        ),
        (
            "compatibility",
            json!(r#"{"lastAppliedMigration":4,"minimumAppVersion":"2026.11.27"}"#),
        ),
        (
            "compatibility",
            json!(r#"{"lastAppliedMigration":3,"minimumAppVersion":"0.1.6"}"#),
        ),
        ("notes", json!([{"path":"../escape.md", "text":"outside"}])),
        (
            "notes",
            json!([{"path":".situate/layout.json", "text":"{}"}]),
        ),
        ("notes", json!([{"path":"CoM1.md", "text":"reserved"}])),
        (
            "notes",
            json!([{"path":"Garden.md", "text":"a"}, {"path":"garden.MD", "text":"b"}]),
        ),
        (
            "notes",
            json!([{"path":"Garden.md", "text":"a", "extra":true}]),
        ),
    ] {
        let mut bad = good.clone();
        bad[key] = value;
        let bytes = serde_json::to_vec(&bad).unwrap();
        assert!(reconstruct(&bytes, staging.path(), NEWER).is_err(), "{key}");
    }
    for key in ["identity", "compatibility", "notes"] {
        let mut bad = good.clone();
        bad.as_object_mut().unwrap().remove(key);
        assert!(reconstruct(&serde_json::to_vec(&bad).unwrap(), staging.path(), NEWER).is_err());
    }
    assert!(reconstruct(b"{\"version\":1,", staging.path(), NEWER).is_err());
    assert_eq!(fs::read_dir(staging.path()).unwrap().count(), 0);
}

#[test]
fn failed_writer_leaves_no_publishable_tree_and_cannot_target_source() {
    let source = fixture(V3);
    let bytes = capture(source.path()).unwrap();
    assert!(reconstruct(&bytes, source.path(), NEWER).is_err());
    assert_eq!(capture(source.path()).unwrap(), bytes);

    let staging = tempfile::tempdir().unwrap();
    let partial = tempfile::tempdir_in(staging.path()).unwrap();
    fs::write(partial.path().join("Garden.md"), NOTE).unwrap();
    let inventory = serde_json::from_slice(&bytes).unwrap();
    assert!(write_stage(partial, &inventory, NEWER).is_err());
    assert_eq!(fs::read_dir(staging.path()).unwrap().count(), 0);
    assert_files(source.path(), V3);
}

#[cfg(unix)]
#[test]
fn capture_refuses_symlinks_and_executable_notes() {
    use situate_host::unix_test_support::{PermissionsExt, symlink};
    let source = fixture(V2);
    let outside = tempfile::tempdir().unwrap();
    let outside_note = outside.path().join("Never.md");
    fs::write(&outside_note, b"outside data").unwrap();
    symlink(&outside_note, source.path().join("Linked.md")).unwrap();
    assert!(capture(source.path()).is_err());
    fs::remove_file(source.path().join("Linked.md")).unwrap();
    let alias = outside.path().join("Alias");
    symlink(source.path(), &alias).unwrap();
    assert!(capture(&alias).is_err());
    assert_eq!(fs::read(outside_note).unwrap(), b"outside data");
    assert_files(source.path(), V2);
    fs::set_permissions(
        source.path().join("Garden.md"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    assert!(capture(source.path()).is_err());
}
