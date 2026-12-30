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
fn git_settings_preserve_released_records_and_reject_device_files() {
    let dir = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init_bare(dir.path()).unwrap();
    for compatibility in [V2, V3, V3_EPOCH] {
        let root = fixture(compatibility);
        let marker = root.path().join(MARKER);
        fs::write(marker.join("layout.json"), "private layout").unwrap();
        let bytes = capture_header(root.path()).unwrap();
        let id = write_git_tree(&repo, &bytes).unwrap();
        let tree = repo.find_tree(id).unwrap();
        assert_eq!(tree.len(), 2);
        for (name, text) in [
            ("workspace.json", IDENTITY),
            ("migrations.json", compatibility),
        ] {
            let entry = tree.get_name(name).unwrap();
            assert_eq!(
                repo.find_blob(entry.id()).unwrap().content(),
                text.as_bytes()
            );
        }
        let restored = read_git_tree(&repo, id).unwrap();
        assert_eq!(restored, bytes);
        stage_header(&restored, dir.path(), NEWER).unwrap();
        let mut builder = repo.treebuilder(Some(&tree)).unwrap();
        let blob = repo.blob(b"private layout").unwrap();
        builder.insert("layout.json", blob, 0o100644).unwrap();
        assert!(read_git_tree(&repo, builder.write().unwrap()).is_err());
        builder.remove("layout.json").unwrap();
        builder
            .insert(
                "workspace.json",
                tree.get_name("workspace.json").unwrap().id(),
                0o100755,
            )
            .unwrap();
        assert!(read_git_tree(&repo, builder.write().unwrap()).is_err());
    }
}

#[test]
fn read_receipts_merge_without_replacing_settings_or_losing_later_reads() {
    use crate::ai_storage::Storage;
    let left = fixture(V3);
    let right = fixture(V3);
    let path = |dir: &TempDir| dir.path().canonicalize().unwrap();
    let open = |dir: &TempDir| Storage::open(&path(dir), "test").unwrap();
    let header = |dir: &TempDir| capture_header(&path(dir)).unwrap();
    let entries = ["entry-a-1-2", "entry-a-2-2", "entry-a-1-3"];
    let mark = |dir: &TempDir, num: usize| {
        let storage = open(dir);
        let id = format!("chat{num}");
        storage.create_conversation(&id, "Garden").unwrap();
        let mut metadata = storage.read_conversation_metadata(&id).unwrap().unwrap();
        metadata
            .extra
            .insert("replyEntryId".into(), json!(entries[num]));
        let revision = metadata.revision;
        storage
            .update_conversation_metadata(&metadata, revision)
            .unwrap();
        storage.mark_reply_read(&id, entries[num]).unwrap();
    };
    let initial = header(&left);
    mark(&left, 0);
    mark(&right, 1);
    let earlier = header(&left);
    assert_eq!(header_digests(&earlier).0, header_digests(&initial).0);
    let other = header(&right);
    let stale = ReadMerge::plan(&earlier, &other).unwrap().unwrap();
    mark(&left, 2);
    assert_eq!(
        stale.install(&open(&left)).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    ReadMerge::plan(&header(&left), &other)
        .unwrap()
        .unwrap()
        .install(&open(&left))
        .unwrap();
    let merged = header(&left);
    for old in [initial, earlier, other] {
        assert!(ReadMerge::plan(&merged, &old).unwrap().is_none());
    }
    let ids = entries.map(String::from).to_vec();
    assert_eq!(open(&left).read_replies(ids.clone()).unwrap(), ids);
    let git = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init_bare(git.path()).unwrap();
    let tree = write_git_tree(&repo, &merged).unwrap();
    assert_eq!(read_git_tree(&repo, tree).unwrap(), merged);
    let staged = stage_header(&merged, git.path(), NEWER).unwrap();
    assert_eq!(
        staged.workspace_identity().unwrap(),
        validate_header_identity(&merged, NEWER).unwrap()
    );
    fs::write(
        path(&right).join(MARKER).join(appearance::FILE),
        br#"{"version":1,"accent":"sky"}"#,
    )
    .unwrap();
    let staged = stage_header(&header(&right), git.path(), NEWER).unwrap();
    staged
        .plan_settings(&merged)
        .unwrap()
        .unwrap()
        .install(&path(&left))
        .unwrap();
    assert_eq!(header_digests(&header(&left)).1, header_digests(&merged).1);
    assert_eq!(
        header_digests(&header(&left)).0,
        header_digests(&header(&right)).0
    );
    let file = path(&left).join(MARKER).join(read_replies::FILE);
    fs::write(&file, b"truncated").unwrap();
    assert!(capture_header(&path(&left)).is_err());
    assert!(open(&left).mark_reply_read("chat0", entries[0]).is_err());
    assert_eq!(fs::read(file).unwrap(), b"truncated");
}

#[test]
fn a_pre_upgrade_cursor_can_receive_settings_without_downgrading_the_workspace() {
    let old = serde_json::json!({"minimumAppVersion":"2026.12.42","lastAppliedMigration":4,"minimumReaderEpoch":4}).to_string();
    let local = fixture(&old);
    let peer = fixture(&old);
    let base = capture_header(local.path()).unwrap();
    drop(prepare(local.path()).unwrap());
    let upgraded = capture_header(local.path()).unwrap();
    assert_ne!(base, upgraded);
    assert_eq!(header_digests(&upgraded), header_digests(&base));
    assert!(validate_header_identity(&upgraded, "2026.12.72").is_err());
    assert!(ReadMerge::plan(&upgraded, &base).unwrap().is_none());
    fs::write(
        peer.path().join(".situate/appearance.json"),
        br#"{"version":1,"accent":"sky"}"#,
    )
    .unwrap();
    let changed = capture_header(peer.path()).unwrap();
    let staging = tempfile::tempdir().unwrap();
    let remote = stage_header(&changed, staging.path(), "2026.12.73").unwrap();
    let plan = remote.plan_settings(&upgraded).unwrap().unwrap();
    assert_eq!(header_digests(plan.postimage()), header_digests(&changed));
    plan.install(&local.path().canonicalize().unwrap()).unwrap();
    let installed = capture_header(local.path()).unwrap();
    assert!(validate_header_identity(&installed, "2026.12.72").is_err());
    assert_eq!(header_digests(&installed), header_digests(&changed));
    assert!(ReadMerge::plan(&upgraded, &capture_header(fixture(V3).path()).unwrap()).is_err());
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
fn installs_a_verified_setting_without_replacing_local_state() {
    let source = fixture(V3);
    let receiver = fixture(V3);
    let root = receiver.path().canonicalize().unwrap();
    fs::write(root.join(".situate/layout.json"), b"local layout").unwrap();
    let base = capture_header(&root).unwrap();
    let incoming = br#"{"version":1,"accent":"cobalt","pluginTheme":["paper","first","mist"],"preserved":{"contrast":true}}"#;
    fs::write(source.path().join(".situate/appearance.json"), incoming).unwrap();
    let expected = capture_header(source.path()).unwrap();
    let staging = tempfile::tempdir().unwrap();
    let stage = stage_header(&expected, staging.path(), NEWER).unwrap();

    let other = br#"{"version":1,"accent":"peach"}"#;
    let file = root.join(".situate/appearance.json");
    fs::write(&file, other).unwrap();
    let error = stage
        .plan_settings(&base)
        .unwrap()
        .unwrap()
        .install(&root)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(fs::read(&file).unwrap(), other);
    fs::remove_file(&file).unwrap();

    stage
        .plan_settings(&base)
        .unwrap()
        .unwrap()
        .install(&root)
        .unwrap();
    confirm_settings(&root, &expected).unwrap();
    assert_eq!(fs::read(&file).unwrap(), incoming);
    let restored = appearance::Storage::open(&root)
        .unwrap()
        .snapshot()
        .unwrap();
    assert_eq!(
        restored.theme.as_deref(),
        Some(r#"["paper","first","mist"]"#)
    );
    assert_eq!(
        fs::read(root.join(".situate/layout.json")).unwrap(),
        b"local layout"
    );
    assert_files(&root, V3);
}

#[test]
fn live_settings_may_not_change_compatibility_or_remove_a_record() {
    let source = fixture(V3);
    let base = capture_header(source.path()).unwrap();
    let marker = source.path().join(".situate");
    let staging = tempfile::tempdir().unwrap();
    let plan = || {
        let wire = capture_header(source.path()).unwrap();
        stage_header(&wire, staging.path(), NEWER)
            .unwrap()
            .plan_settings(&base)
            .unwrap()
    };
    fs::write(
        marker.join("appearance.json"),
        br#"{"version":1,"accent":"sky"}"#,
    )
    .unwrap();
    fs::write(marker.join("migrations.json"), V3_EPOCH).unwrap();
    assert!(plan().is_none());
    fs::write(marker.join("migrations.json"), V3).unwrap();
    let destination = fixture(V3);
    fs::write(
        destination.path().join(".situate/keyboard-shortcuts.json"),
        br#"{"version":1,"bindings":{}}"#,
    )
    .unwrap();
    let base = capture_header(destination.path()).unwrap();
    let incoming = capture_header(source.path()).unwrap();
    let staged = stage_header(&incoming, staging.path(), NEWER).unwrap();
    assert!(staged.plan_settings(&base).unwrap().is_none());
}

#[test]
fn settings_steps_have_exact_reopenable_postimages_and_check_for_later_edits() {
    let source = fixture(V3);
    let receiver = fixture(V3);
    let root = receiver.path().canonicalize().unwrap();
    let records: [(&str, &[u8]); 3] = [
        (appearance::FILE, br#"{"version":1,"accent":"sky","retained":true}"#),
        (localization::FILE, br#"{"version":1,"language":"en","formats":{"time":"24","date":"ymd","number":"comma-dot"},"retained":true}"#),
        (keyboard_shortcuts::FILE, br#"{"version":1,"bindings":{},"retained":true}"#),
    ];
    for (name, bytes) in records {
        fs::write(source.path().join(MARKER).join(name), bytes).unwrap();
    }
    let incoming = capture_header(source.path()).unwrap();
    let staging = tempfile::tempdir().unwrap();

    for (index, (name, bytes)) in records.into_iter().enumerate() {
        let local = capture_header(&root).unwrap();
        let staged = stage_header(&incoming, staging.path(), NEWER).unwrap();
        let plan = staged.plan_settings(&local).unwrap().unwrap();
        let after = plan.postimage().to_vec();
        assert_eq!(after == incoming, index == 2);
        if index == 1 {
            let appearance = root.join(MARKER).join(appearance::FILE);
            let original = fs::read(&appearance).unwrap();
            let changed = br#"{"version":1,"accent":"cobalt"}"#;
            fs::write(&appearance, changed).unwrap();
            assert_eq!(
                plan.install(&root).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
            assert_eq!(fs::read(&appearance).unwrap(), changed);
            assert!(!root.join(MARKER).join(name).exists());
            fs::write(&appearance, original).unwrap();
            staged
                .plan_settings(&local)
                .unwrap()
                .unwrap()
                .install(&root)
                .unwrap();
        } else {
            plan.install(&root).unwrap();
        }
        drop(staged);
        confirm_settings(&root, &after).unwrap();
        assert_eq!(fs::read(root.join(MARKER).join(name)).unwrap(), bytes);
        for (future, _) in &records[index + 1..] {
            assert!(!root.join(MARKER).join(future).exists());
        }
    }
    assert_eq!(capture_header(&root).unwrap(), incoming);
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
fn header_checks_both_capture_and_restore_against_the_settings_owners() {
    let source = fixture(V3);
    let marker = source.path().join(MARKER);
    let previous = json!({
        "version": 1,
        "identity": IDENTITY,
        "compatibility": V3,
        "onboarding": null,
    });
    let old_header = serde_json::to_vec(&previous).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&capture_header(source.path()).unwrap()).unwrap(),
        previous,
    );
    let staging = tempfile::tempdir().unwrap();
    let staged = stage_header(&old_header, staging.path(), NEWER).unwrap();
    let installed = staged.path().join(STAGED_MARKER);
    assert!(!installed.join(appearance::FILE).exists());
    assert!(!installed.join(keyboard_shortcuts::FILE).exists());
    drop(staged);

    for (name, field) in [
        (appearance::FILE, "appearance"),
        (keyboard_shortcuts::FILE, "keyboardShortcuts"),
    ] {
        fs::write(marker.join(name), "{}").unwrap();
        assert!(capture_header(source.path()).is_err());
        assert_eq!(fs::read(marker.join(name)).unwrap(), b"{}");
        fs::remove_file(marker.join(name)).unwrap();

        let mut incoming: Value = serde_json::from_slice(&old_header).unwrap();
        incoming[field] = json!("{}");
        assert!(
            stage_header(
                &serde_json::to_vec(&incoming).unwrap(),
                staging.path(),
                NEWER
            )
            .is_err()
        );
    }
    assert_eq!(fs::read_dir(staging.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn inventory_does_not_follow_unowned_links_or_accept_links_at_owned_paths() {
    use std::os::unix::fs::symlink;
    let source = fixture(V3);
    let marker = source.path().join(MARKER);
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("settings.json");
    fs::write(&target, br#"{"version":1,"accent":"cobalt"}"#).unwrap();
    symlink(&target, marker.join("some-other-file")).unwrap();
    validate_workspace_inventory(source.path()).unwrap();
    let header = capture_header(source.path()).unwrap();
    assert!(!String::from_utf8_lossy(&header).contains("cobalt"));
    symlink(&target, marker.join(appearance::FILE)).unwrap();
    assert!(validate_workspace_inventory(source.path()).is_err());
    assert!(capture_header(source.path()).is_err());
    assert_eq!(
        fs::read(&target).unwrap(),
        br#"{"version":1,"accent":"cobalt"}"#
    );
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
    assert_eq!(compatibility["lastAppliedMigration"], 5);
    assert_eq!(compatibility["minimumReaderEpoch"], 5);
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
fn local_artifacts_do_not_change_the_bootstrap_inventory() {
    let source = fixture(V3);
    let expected = capture(source.path()).unwrap();
    for file in [".Garden.md.swp", ".situate/.DS_Store", "Thumbs.db"] {
        let path = source.path().join(file);
        fs::write(&path, "local").unwrap();
        assert_eq!(capture(source.path()).unwrap(), expected);
        assert_eq!(fs::read(path).unwrap(), b"local");
    }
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
