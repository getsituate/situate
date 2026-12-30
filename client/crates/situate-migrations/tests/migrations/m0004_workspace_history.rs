use cap_std::{ambient_authority, fs::Dir};
use situate_migrations::{
    ManifestConversion, MigrationErrorKind, Result, initialize_fresh, prepare,
    prepare_opened_with_history, prepare_with_history, prepare_with_plugin_history,
    validate_portable_bootstrap,
};
use std::{fs, path::Path};

const BEFORE: &[u8] = include_bytes!("../fixtures/m0004/before/migrations.json");
const DEVELOPMENT: &[u8] = include_bytes!("../fixtures/m0004/development/migrations.json");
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

fn check_current(root: &Path) {
    let bytes = fs::read(root.join(".situate/migrations.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
        serde_json::from_slice::<serde_json::Value>(include_bytes!(
            "../fixtures/m0005/after/migrations.json"
        ))
        .unwrap()
    );
}

fn convert(root: &Path) -> Result<()> {
    if fs::read(root.join(".situate/history.git/HEAD"))? == b"workspace tip" {
        check_current(root);
        return Ok(());
    }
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
fn migration_notification_precedes_backup_and_skips_current_workspaces() {
    let root = legacy();
    let marker = root.path().join(".situate");
    let notified = std::cell::Cell::new(false);
    let hooks = situate_migrations::MigrationHooks {
        plugin_history: Some(plugin),
        workspace_history: Some(&|path| {
            assert!(notified.get());
            convert(path)
        }),
        on_start: Some(&|| {
            assert!(!notified.replace(true));
            assert!(!marker.join(".migrations/backup.tar").exists());
            assert_eq!(fs::read(marker.join("migrations.json")).unwrap(), BEFORE);
        }),
    };
    drop(hooks.prepare(root.path()).unwrap());
    assert!(notified.get());
    drop(hooks.prepare(root.path()).unwrap());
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
    for header in [BEFORE, DEVELOPMENT] {
        let root = legacy();
        let marker = root.path().join(".situate");
        fs::write(marker.join("migrations.json"), header).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("interrupted_history_restarts_from_the_pre_epoch_backup")
            .env(CHILD, root.path())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(73));
        check_epoch(root.path());
        let recovering = std::cell::Cell::new(false);
        let hooks = situate_migrations::MigrationHooks {
            plugin_history: Some(plugin),
            workspace_history: Some(&convert),
            on_start: Some(&|| {
                assert!(!recovering.replace(true));
                check_epoch(root.path());
                assert!(marker.join(".migrations/backup.tar").is_file());
            }),
        };
        drop(hooks.prepare(root.path()).unwrap());
        assert!(recovering.get());
        check_current(root.path());
        assert!(!marker.join(".migrations/backup.tar").exists());
        drop(prepare_with_history(root.path(), plugin, |_| panic!("Already converted")).unwrap());
        assert_eq!(
            fs::read(marker.join("history.git/HEAD")).unwrap(),
            b"workspace tip"
        );
    }
}

#[test]
fn development_four_requires_conversion_even_without_git() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join(".situate");
    fs::create_dir(&marker).unwrap();
    let path = marker.join("migrations.json");
    fs::write(&path, DEVELOPMENT).unwrap();
    assert_eq!(
        prepare(root.path()).unwrap_err().kind(),
        MigrationErrorKind::MigrationFailed
    );
    assert_eq!(fs::read(path).unwrap(), DEVELOPMENT);
    drop(
        prepare_with_history(root.path(), plugin, |root| {
            check_epoch(root);
            fs::write(root.join(".situate/converted"), b"done")?;
            Ok(())
        })
        .unwrap(),
    );
    assert_eq!(fs::read(marker.join("converted")).unwrap(), b"done");
}

#[test]
fn legacy_conversations_cannot_skip_the_history_adapter() {
    for (name, bytes, header) in [
        (
            "native-conversation-one.json",
            include_bytes!("../fixtures/m0002/before/native-conversation-one.json").as_slice(),
            None,
        ),
        (
            "conversations/one/history.jsonl",
            include_bytes!("../fixtures/m0002/after/conversations/one/history.jsonl").as_slice(),
            Some(BEFORE),
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join(".situate");
        let path = marker.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        let managed = Dir::open_ambient_dir(&marker, ambient_authority()).unwrap();
        assert_eq!(
            initialize_fresh(&managed).unwrap_err().kind(),
            MigrationErrorKind::InvalidMetadata
        );
        let metadata = marker.join("migrations.json");
        if let Some(header) = header {
            fs::write(&metadata, header).unwrap();
        }
        assert_eq!(
            prepare_with_plugin_history(root.path(), plugin)
                .unwrap_err()
                .kind(),
            MigrationErrorKind::MigrationFailed
        );
        assert_eq!(fs::read(path).unwrap(), bytes);
        assert!(!marker.join(".migrations/backup.tar").exists());
        match header {
            Some(header) => assert_eq!(fs::read(metadata).unwrap(), header),
            None => assert!(!metadata.exists()),
        }
    }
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
            if root.join(".situate/history.git").exists() {
                check_current(root);
                return Ok(());
            }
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
    check_current(root.path());
    validate_portable_bootstrap(DEVELOPMENT, None).unwrap();
    validate_portable_bootstrap(DEVELOPMENT, Some("2026.12.42")).unwrap();
    validate_portable_bootstrap(AFTER, Some("2026.12.42")).unwrap();
    for invalid in [
        r#"{"minimumAppVersion":"2026.12.40","minimumReaderEpoch":4,"lastAppliedMigration":4}"#,
        r#"{"minimumAppVersion":"2026.12.39","minimumReaderEpoch":4,"lastAppliedMigration":4,"extra":true}"#,
        r#"{"minimumAppVersion":"2026.12.42","minimumReaderEpoch":4,"lastAppliedMigration":5}"#,
    ] {
        assert!(validate_portable_bootstrap(invalid.as_bytes(), None).is_err());
    }
    for recipient in [
        "2026.11.1",
        "2026.12.36",
        "2026.12.39",
        "2026.12.41",
        "2026.12.42-rc.1",
    ] {
        let error = validate_portable_bootstrap(AFTER, Some(recipient)).unwrap_err();
        assert_eq!(error.required_app_version(), Some("2026.12.42"));
    }
}
