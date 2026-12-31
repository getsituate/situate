use situate_migrations::{MigrationErrorKind, prepare_with_history, validate_portable_bootstrap};
use std::fs;

const BEFORE: &[u8] = include_bytes!("../fixtures/m0005/before/migrations.json");
const AFTER: &[u8] = include_bytes!("../fixtures/m0005/after/migrations.json");

#[test]
fn epoch_five_requires_a_current_receiver_and_preserves_old_checkpoints() {
    validate_portable_bootstrap(BEFORE, Some("2026.12.73")).unwrap();
    validate_portable_bootstrap(AFTER, Some("2026.12.73")).unwrap();
    let error = validate_portable_bootstrap(AFTER, Some("2026.12.72")).unwrap_err();
    assert_eq!(error.kind(), MigrationErrorKind::UpdateRequired);
    assert_eq!(error.required_app_version(), Some("2026.12.73"));
}

#[test]
fn interrupted_reference_import_restarts_from_the_epoch_four_folder() {
    const CHILD: &str = "SITUATE_TEST_EPOCH_FIVE_CHILD";
    let plugin =
        |_: &std::path::Path, _: &str, _: &str, _: situate_migrations::ManifestConversion| {
            panic!("Unexpected code migration")
        };
    let old = ".situate/plugins/calendar/.situate/history.git";
    if let Some(path) = std::env::var_os(CHILD) {
        let _lease = prepare_with_history(std::path::Path::new(&path), plugin, |root| {
            fs::remove_dir_all(root.join(old))?;
            std::process::exit(73)
        })
        .unwrap();
        panic!("Skipped conversion");
    }
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join(".situate");
    let metadata = marker.join("migrations.json");
    fs::create_dir_all(root.path().join(old)).unwrap();
    fs::create_dir(marker.join("history.git")).unwrap();
    fs::write(&metadata, BEFORE).unwrap();
    fs::write(root.path().join(old).join("HEAD"), "original").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("interrupted_reference_import_restarts_from_the_epoch_four_folder")
        .env(CHILD, root.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73));
    assert!(!root.path().join(old).exists());
    drop(
        prepare_with_history(root.path(), plugin, |path| {
            assert_eq!(fs::read(path.join(old).join("HEAD"))?, b"original");
            fs::remove_dir_all(path.join(old))?;
            Ok(())
        })
        .unwrap(),
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(metadata).unwrap()).unwrap(),
        serde_json::from_slice::<serde_json::Value>(AFTER).unwrap()
    );
    drop(prepare_with_history(root.path(), plugin, |_| panic!("Duplicate conversion")).unwrap());
    assert!(!root.path().join(old).exists());
    assert!(!marker.join(".migrations/backup.tar").exists());
}
