use cap_std::{ambient_authority, fs::Dir};
use situate_migrations::{
    ManifestConversion, MigrationErrorKind, Result, initialize_fresh, prepare,
    prepare_opened_with_history, prepare_with_history, prepare_with_plugin_history,
    validate_portable_bootstrap,
};
use std::{fs, path::Path};

const BEFORE: &[u8] = include_bytes!("../fixtures/m0004/before/migrations.json");
const AFTER: &[u8] = include_bytes!("../fixtures/m0004/after/migrations.json");

fn legacy() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join(".situate");
    fs::create_dir_all(marker.join("history.git")).unwrap();
    fs::write(marker.join("migrations.json"), BEFORE).unwrap();
    fs::write(marker.join("history.git/HEAD"), "file tip").unwrap();
    root
}

fn plugin(_: &Path, _: &str, _: &str, _: ManifestConversion) -> Result<String> {
    panic!("No pinned revisions")
}

fn check_epoch(root: &Path) {
    let bytes = fs::read(root.join(".situate/migrations.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
        serde_json::from_slice::<serde_json::Value>(AFTER).unwrap()
    );
}

fn convert(root: &Path) -> Result<()> {
    check_epoch(root);
    assert_eq!(prepare(root).unwrap_err().kind(), MigrationErrorKind::Busy);
    let marker = root.join(".situate");
    assert!(marker.join(".migrations/backup.tar").is_file());
    let head = marker.join("history.git/HEAD");
    assert_eq!(fs::read(&head)?, b"file tip");
    fs::write(head, "workspace tip")?;
    Ok(())
}

#[test]
fn existing_history_needs_an_adapter_and_reopens_without_replaying_it() {
    let root = legacy();
    let marker = root.path().join(".situate");
    for result in [
        prepare(root.path()),
        prepare_with_plugin_history(root.path(), plugin),
    ] {
        assert_eq!(
            result.unwrap_err().kind(),
            MigrationErrorKind::MigrationFailed
        );
        assert_eq!(fs::read(marker.join("migrations.json")).unwrap(), BEFORE);
    }
    assert!(!marker.join(".migrations/backup.tar").exists());
    let opened = Dir::open_ambient_dir(root.path(), ambient_authority()).unwrap();
    let managed = opened.open_dir(".situate").unwrap();
    drop(prepare_opened_with_history(root.path(), &opened, &managed, plugin, convert).unwrap());
    drop(prepare_with_history(root.path(), plugin, convert).unwrap());
    assert_eq!(
        fs::read(marker.join("history.git/HEAD")).unwrap(),
        b"workspace tip"
    );
    assert!(!marker.join(".migrations/backup.tar").exists());
}

#[test]
fn an_existing_repository_cannot_be_initialized_as_fresh() {
    let root = legacy();
    let marker = root.path().join(".situate");
    fs::remove_file(marker.join("migrations.json")).unwrap();
    let managed = Dir::open_ambient_dir(&marker, ambient_authority()).unwrap();
    assert_eq!(
        initialize_fresh(&managed).unwrap_err().kind(),
        MigrationErrorKind::InvalidMetadata
    );
    assert!(!marker.join("migrations.json").exists());
}

#[test]
fn an_adapter_cannot_revert_the_reader_guard_and_retire_the_backup() {
    let root = legacy();
    let result = prepare_with_history(root.path(), plugin, |root| {
        convert(root)?;
        fs::write(root.join(".situate/migrations.json"), BEFORE)?;
        Ok(())
    });
    assert_eq!(
        result.unwrap_err().kind(),
        MigrationErrorKind::MigrationFailed
    );
    assert_eq!(
        fs::read(root.path().join(".situate/history.git/HEAD")).unwrap(),
        b"file tip"
    );
    drop(prepare_with_history(root.path(), plugin, convert).unwrap());
}

#[test]
fn rollback_retains_the_marker_identity_used_for_device_activation() {
    let root = legacy();
    let marker = root.path().join(".situate");
    let original = same_file::Handle::from_path(&marker).unwrap();
    let created = marker.metadata().unwrap().created().ok();
    let error = prepare_with_history(root.path(), plugin, |root| {
        convert(root)?;
        fs::write(root.join(".situate/history.git/partial"), "not committed")?;
        Err(std::io::Error::other("history write failed").into())
    })
    .unwrap_err();
    assert_eq!(error.kind(), MigrationErrorKind::MigrationFailed);
    assert_eq!(fs::read(marker.join("migrations.json")).unwrap(), BEFORE);
    assert_eq!(
        fs::read(marker.join("history.git/HEAD")).unwrap(),
        b"file tip"
    );
    assert!(!marker.join("history.git/partial").exists());
    drop(prepare_with_history(root.path(), plugin, convert).unwrap());
    assert_eq!(same_file::Handle::from_path(&marker).unwrap(), original);
    assert_eq!(marker.metadata().unwrap().created().ok(), created);
}

#[test]
fn interrupted_history_restarts_from_the_pre_epoch_backup() {
    const CHILD: &str = "SITUATE_TEST_EPOCH_FOUR_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let _lease = prepare_with_history(Path::new(&path), plugin, |root| {
            convert(root)?;
            std::process::exit(73)
        })
        .unwrap();
        panic!("Missing conversion");
    }
    let root = legacy();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("interrupted_history_restarts_from_the_pre_epoch_backup")
        .env(CHILD, root.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73));
    check_epoch(root.path());
    drop(prepare_with_history(root.path(), plugin, convert).unwrap());
    check_epoch(root.path());
    assert!(!root.path().join(".situate/.migrations/backup.tar").exists());
}

#[test]
fn skipped_conversions_finish_before_capturing_even_without_prior_git_history() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join(".situate");
    fs::create_dir_all(marker.join("plugins/archive/code")).unwrap();
    fs::write(
        marker.join("plugins/archive/code/plugin.json"),
        include_bytes!("../fixtures/m0003/before/plugin.json.fixture"),
    )
    .unwrap();
    fs::write(
        marker.join("native-conversation-one.json"),
        include_bytes!("../fixtures/m0002/before/native-conversation-one.json"),
    )
    .unwrap();
    drop(
        prepare_with_history(root.path(), plugin, |root| {
            check_epoch(root);
            let marker = root.join(".situate");
            assert!(marker.join("conversations/one/history.jsonl").is_file());
            let plugin: serde_json::Value =
                serde_json::from_slice(&fs::read(marker.join("plugins/archive/code/plugin.json"))?)
                    .unwrap();
            assert_eq!(plugin["schemaVersion"], 3);
            fs::create_dir(marker.join("history.git"))?;
            Ok(())
        })
        .unwrap(),
    );
    assert!(marker.join("history.git").is_dir());
}

#[test]
fn fresh_markers_and_portable_restores_use_the_same_reader_floor() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join(".situate");
    fs::create_dir(&marker).unwrap();
    initialize_fresh(&Dir::open_ambient_dir(marker, ambient_authority()).unwrap()).unwrap();
    drop(prepare_with_history(root.path(), plugin, |_| panic!("Already current")).unwrap());
    check_epoch(root.path());
    validate_portable_bootstrap(AFTER, Some("2026.12.39")).unwrap();
    for recipient in ["2026.11.1", "2026.12.36", "2026.12.38", "2026.12.39-rc.1"] {
        let error = validate_portable_bootstrap(AFTER, Some(recipient)).unwrap_err();
        assert_eq!(error.required_app_version(), Some("2026.12.39"));
    }
}
