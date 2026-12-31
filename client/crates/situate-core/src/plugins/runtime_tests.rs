use super::*;
use serde_json::json;
use std::fs;

fn temporary() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

fn fixture() -> tempfile::TempDir {
    let root = temporary();
    let code = root.path().join(".situate/plugins/sample/code");
    fs::create_dir_all(&code).unwrap();
    fs::write(code.join("plugin.json"), json!({"schemaVersion":3,"id":"sample","name":"Sample","description":"Synthetic plugin","serviceEntry":"entry.js","skills":["skill.md"]}).to_string()).unwrap();
    fs::write(code.join("entry.js"), "throw new Error('never execute');").unwrap();
    fs::write(code.join("skill.md"), "# Sample skill").unwrap();
    root
}

fn legacy_mail(root: &Path, id: &str, service: &str) {
    let code = root.join(".situate/plugins").join(id).join("code");
    fs::create_dir_all(&code).unwrap();
    let mut manifest = json!({"schemaVersion":3,"id":id,"name":"Mail","description":"Mail connection","kind":"connection","platforms":["macos"],"serviceEntry":"service.js","uiEntry":"ui.js"});
    if id == "situate-google" {
        manifest["deviceSetup"] = json!(false);
    }
    fs::write(code.join("plugin.json"), manifest.to_string()).unwrap();
    fs::write(code.join("service.js"), service).unwrap();
    fs::write(code.join("ui.js"), "export default () => ({})").unwrap();
}

#[test]
fn mail_retirement_disables_only_affected_plugins_across_reopens() {
    check_retired_consumers(false);
}

#[test]
fn mail_retirement_disables_consumers_if_another_device_removed_the_connection() {
    check_retired_consumers(true);
}

fn check_retired_consumers(already_removed: bool) {
    let workspace = fixture();
    let root = workspace.path();
    let profile = temporary();
    let bind = || device_activation::DeviceActivation::prepare(root, profile.path()).unwrap();
    let original = bind();
    let service = include_str!("../../tests/fixtures/retired-mail-service.txt");
    legacy_mail(root, "situate-google", service);
    for (id, dependency) in [
        ("inbox", "situate-google"),
        ("morning-briefing", "inbox"),
        ("disabled", "situate-google"),
    ] {
        let code = root.join(".situate/plugins").join(id).join("code");
        fs::create_dir_all(&code).unwrap();
        fs::write(
            code.join("plugin.json"),
            json!({
                "schemaVersion":3, "id":id, "name":id, "description":"Mail consumer",
                "serviceEntry":"entry.js", "dependencies":[dependency]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(code.join("entry.js"), "export default () => ({})").unwrap();
    }
    let packages = [
        "situate-google",
        "inbox",
        "morning-briefing",
        "sample",
        "disabled",
    ]
    .map(|id| sources::snapshot(root, id).unwrap());
    let checked = publication::checked_closure(root, &packages).unwrap();
    assert_eq!(
        publication::publish(root, &packages, &checked, &[])
            .unwrap()
            .status,
        publication::PublicationStatus::Published
    );
    let listing = list(root).unwrap();
    set_enabled(root, "disabled", false, listing.revision.as_deref()).unwrap();
    let active = || {
        list(root)
            .unwrap()
            .plugins
            .into_iter()
            .filter(|plugin| plugin.enabled)
            .map(|plugin| plugin.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        active(),
        ["inbox", "morning-briefing", "sample", "situate-google"]
    );
    drop(original);
    let provider = root.join(".situate/plugins/situate-google");
    if already_removed {
        fs::remove_dir_all(&provider).unwrap();
    }
    let inbox = root.join(".situate/plugins/inbox/code/plugin.json");
    let manifest = fs::read(&inbox).unwrap();
    if !already_removed {
        fs::remove_file(&inbox).unwrap();
    }
    publication::inject_failure("mail-consumer");
    assert!(device_activation::DeviceActivation::prepare(root, profile.path()).is_err());
    assert_eq!(provider.exists(), !already_removed);
    for _ in 0..2 {
        let _guard = bind();
        if !inbox.exists() {
            assert_eq!(active(), ["sample"]);
            fs::write(&inbox, &manifest).unwrap();
        }
        assert_eq!(active(), ["sample"]);
        assert_eq!(
            mail_retirement::notice(root, false).unwrap(),
            Some(if already_removed {
                "missing"
            } else {
                "removed"
            })
        );
        let listing = list(root).unwrap();
        for package in &packages[1..] {
            let plugin = listing
                .plugins
                .iter()
                .find(|p| p.id == package.plugin_id)
                .unwrap();
            assert_eq!(plugin.revision.as_ref(), Some(&package.revision));
            assert_eq!(plugin.error, None);
            if plugin.id != "sample" {
                assert_eq!(
                    load(root, &plugin.id).unwrap_err(),
                    "native.plugins.disabled"
                );
            }
        }
    }
}

#[test]
fn mail_retirement_resumes_before_activation_and_keeps_consumers_and_local_edits() {
    let workspace = fixture();
    let root = workspace.path();
    let profile = temporary();
    let bind = || device_activation::DeviceActivation::prepare(root, profile.path());
    let original = bind().unwrap();
    let service = include_str!("../../tests/fixtures/retired-mail-service.txt");
    legacy_mail(root, "situate-google", service);
    legacy_mail(
        root,
        "situate-gmail",
        &service.replace("  \"calendarRequest\",\n", ""),
    );
    let inventory = root.join(".situate/plugins");
    fs::write(inventory.join("situate-google/code/local.txt"), "keep").unwrap();
    let consumer = inventory.join("sample/code/plugin.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&consumer).unwrap()).unwrap();
    manifest["dependencies"] = json!(["situate-google", "situate-gmail"]);
    fs::write(&consumer, manifest.to_string()).unwrap();
    let selected = ["situate-google", "situate-gmail", "sample"]
        .map(|id| sources::snapshot(root, id).unwrap());
    let checked = publication::checked_closure(root, &selected).unwrap();
    assert_eq!(
        publication::publish(root, &selected, &checked, &[])
            .unwrap()
            .status,
        publication::PublicationStatus::Published
    );
    fs::write(
        inventory.join("situate-google/code/service.js"),
        "unpublished change",
    )
    .unwrap();
    drop(original);
    publication::inject_failure("mail-before-retire");
    assert!(bind().is_err());
    assert!(inventory.join("situate-google").exists());
    let guard = bind().unwrap();
    assert!(!inventory.join("situate-google").exists());
    assert!(!inventory.join("situate-gmail").exists());
    assert_eq!(fs::read_to_string(&consumer).unwrap(), manifest.to_string());
    let listing = list(root).unwrap();
    assert_eq!(listing.plugins.len(), 1);
    assert_eq!(listing.plugins[0].id, "sample");
    assert!(!listing.plugins[0].enabled);
    assert_eq!(listing.plugins[0].error, None);
    assert_eq!(
        listing.plugins[0].revision.as_ref(),
        Some(&selected[2].revision)
    );
    assert_eq!(sources::snapshot(root, "sample").unwrap(), selected[2]);
    let backup = fs::read_dir(root.join(".situate"))
        .unwrap()
        .flatten()
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("retired-situate-google-")
        })
        .unwrap();
    assert_eq!(
        fs::read_to_string(backup.path().join("code/service.js")).unwrap(),
        "unpublished change"
    );
    assert_eq!(
        fs::read_to_string(backup.path().join("code/local.txt")).unwrap(),
        "keep"
    );
    assert_eq!(
        mail_retirement::notice(root, false).unwrap(),
        Some("removed")
    );
    drop(guard);
    let guard = bind().unwrap();
    assert_eq!(
        mail_retirement::notice(root, false).unwrap(),
        Some("removed")
    );
    mail_retirement::notice(root, true).unwrap();
    drop(guard);
    let guard = bind().unwrap();
    assert_eq!(mail_retirement::notice(root, false).unwrap(), None);
    drop(guard);
    let other = temporary();
    let _guard = device_activation::DeviceActivation::prepare(root, other.path()).unwrap();
    assert_eq!(
        mail_retirement::notice(root, false).unwrap(),
        Some("missing")
    );
}

#[test]
fn mail_retirement_recognizes_an_install_interrupted_before_the_ui_write() {
    let workspace = fixture();
    let root = workspace.path();
    let profile = temporary();
    legacy_mail(
        root,
        "situate-google",
        include_str!("../../tests/fixtures/retired-mail-service.txt"),
    );
    let provider = root.join(".situate/plugins/situate-google");
    fs::remove_file(provider.join("code/ui.js")).unwrap();
    let _guard = device_activation::DeviceActivation::prepare(root, profile.path()).unwrap();
    assert!(!provider.exists());
    assert_eq!(
        mail_retirement::notice(root, false).unwrap(),
        Some("removed")
    );
}

#[test]
fn mail_retirement_leaves_unreadable_activation_records_isolated() {
    let workspace = fixture();
    let root = workspace.path();
    let profile = temporary();
    let bind = || device_activation::DeviceActivation::prepare(root, profile.path()).unwrap();
    let original = bind();
    let provider = root.join(".situate/plugins/situate-google");
    legacy_mail(
        root,
        "situate-google",
        include_str!("../../tests/fixtures/retired-mail-service.txt"),
    );
    set_enabled(
        root,
        "sample",
        true,
        list(root).unwrap().revision.as_deref(),
    )
    .unwrap();
    let activation = device_activation::local_root(root).unwrap().unwrap();
    let id = folder::incarnation(root, "sample").unwrap();
    let owner = device_activation::owner(&activation, "sample", &id, false)
        .unwrap()
        .unwrap();
    assert!(folder::replace(&owner, folder::STATE, b"unreadable").unwrap());
    drop(original);
    let _guard = bind();
    assert!(!provider.exists());
    assert_eq!(
        folder::read(&owner, folder::STATE).unwrap().unwrap(),
        b"unreadable"
    );
    let listing = list(root).unwrap();
    assert_eq!(listing.plugins[0].id, "sample");
    assert!(listing.plugins[0].error.is_some());
}

#[test]
fn mail_retirement_does_not_remove_a_user_plugin_with_the_same_id() {
    let workspace = fixture();
    let root = workspace.path();
    let profile = temporary();
    legacy_mail(root, "situate-google", "export default () => ({})");
    legacy_mail(root, "situate-gmail", "");
    let invalid = root.join(".situate/plugins/situate-gmail/code/service.js");
    fs::write(&invalid, [0xff]).unwrap();
    let _guard = device_activation::DeviceActivation::prepare(root, profile.path()).unwrap();
    assert_eq!(fs::read(invalid).unwrap(), [0xff]);
    assert!(
        root.join(".situate/plugins/situate-google/code/service.js")
            .exists()
    );
    assert_eq!(mail_retirement::notice(root, false).unwrap(), None);
}

#[test]
fn workspace_setup_survives_interruption_but_does_not_transfer() {
    let workspace = fixture();
    let root = workspace.path();
    let first = temporary();
    let other = temporary();
    let bind = |data: &tempfile::TempDir| {
        device_activation::DeviceActivation::prepare(root, data.path()).unwrap()
    };
    let guard = bind(&first);
    assert!(!device_setup::begin_workspace_setup(root, true).unwrap());
    assert!(device_setup::begin_workspace_setup(root, false).unwrap());
    drop(guard);
    let guard = bind(&first);
    assert!(device_setup::begin_workspace_setup(root, true).unwrap());
    device_setup::finish_workspace_setup(root).unwrap();
    drop(guard);
    let guard = bind(&first);
    assert!(!device_setup::begin_workspace_setup(root, true).unwrap());
    assert!(!device_setup::begin_workspace_setup(root, false).unwrap());
    drop(guard);
    let _guard = bind(&other);
    assert!(device_setup::begin_workspace_setup(root, false).unwrap());
}

#[test]
fn shared_selection_requires_local_trust_and_cannot_override_a_disable_or_adopt_draft_edits() {
    let source = fixture();
    let path = source
        .path()
        .join(".situate/plugins/sample/code/plugin.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["platforms"] = json!(["macos", "windows", "ios"]);
    manifest["deviceSetup"] = json!(false);
    fs::write(path, manifest.to_string()).unwrap();
    let package = sources::capture(source.path(), "sample").unwrap();
    let target = temporary();
    let data = temporary();
    device_setup::share_selection(source.path(), &package).unwrap();
    let bytes = crate::sync_portable_plugins::capture_portable(source.path()).unwrap();
    let stage = crate::sync_portable_plugins::reconstruct(&bytes, data.path()).unwrap();
    let root = target.path();
    fs::create_dir(root.join(".situate")).unwrap();
    fs::rename(stage.path().join("plugins"), root.join(".situate/plugins")).unwrap();
    let guard = device_activation::DeviceActivation::prepare(root, data.path()).unwrap();
    let revision = list(root).unwrap().revision.unwrap();
    assert_eq!(
        adopt_on_platform(root, &package, true, &revision, "macos").unwrap_err(),
        "native.plugins.stateConflict"
    );
    device_setup::set_trusted(root, true).unwrap();
    drop(guard);
    let _guard = device_activation::DeviceActivation::prepare(root, data.path()).unwrap();
    assert_eq!(
        adopt_on_platform(root, &package, true, &revision, "linux").unwrap_err(),
        "native.plugins.unavailable"
    );
    let active = adopt_on_platform(root, &package, true, &revision, "macos").unwrap();
    assert!(check_enabled(root, "sample").is_ok());
    let disabled = set_enabled(root, "sample", false, Some(&active)).unwrap();
    assert_eq!(
        adopt_on_platform(root, &package, true, &disabled, "macos").unwrap_err(),
        "native.plugins.stateConflict"
    );
    assert!(check_enabled(root, "sample").is_err());
    fs::write(
        root.join(".situate/plugins/sample/code/entry.js"),
        "// draft",
    )
    .unwrap();
    let draft = sources::capture(root, "sample").unwrap();
    assert!(!device_setup::suggested(root, &draft).unwrap());
    assert_eq!(
        adopt_on_platform(root, &package, false, &disabled, "macos").unwrap_err(),
        "native.plugins.stateConflict"
    );
}

#[test]
fn legacy_selection_needs_explicit_adoption_even_with_local_trust() {
    let workspace = fixture();
    let data = temporary();
    let root = workspace.path();
    let _guard = device_activation::DeviceActivation::prepare(root, data.path()).unwrap();
    let package = sources::capture(root, "sample").unwrap();
    device_setup::share_selection(root, &package).unwrap();
    device_setup::set_trusted(root, true).unwrap();
    let revision = list(root).unwrap().revision.unwrap();
    assert!(adopt(root, &package, true, &revision).is_err());
    adopt(root, &package, false, &revision).unwrap();
    assert!(check_enabled(root, "sample").is_ok());
}

#[test]
fn postponing_does_not_transfer_or_grant_consent_and_can_be_revisited() {
    let workspace = fixture();
    let data = temporary();
    let root = workspace.path();
    let package = sources::capture(root, "sample").unwrap();
    device_setup::share_selection(root, &package).unwrap();
    let before = crate::sync_portable_plugins::capture_portable(root).unwrap();
    let bind = || device_activation::DeviceActivation::prepare(root, data.path()).unwrap();
    let guard = bind();
    device_setup::set_trusted(root, true).unwrap();
    let revision = list(root).unwrap().revision.unwrap();
    assert!(adopt(root, &package, true, &revision).is_err());
    device_setup::defer(root, &package).unwrap();
    drop(guard);
    let _guard = bind();
    let revision = list(root).unwrap().revision.unwrap();
    assert!(adopt(root, &package, true, &revision).is_err());
    assert_eq!(
        before,
        crate::sync_portable_plugins::capture_portable(root).unwrap()
    );
    adopt(root, &package, false, &revision).unwrap();
    assert!(check_enabled(root, "sample").is_ok());
}

#[test]
fn setup_is_local_to_the_installation_and_version_and_never_grants_execution() {
    let workspace = fixture();
    let root = workspace.path();
    let first = temporary();
    let second = temporary();
    let code = root.join(".situate/plugins/sample/code/plugin.json");
    let declare = |version| {
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&code).unwrap()).unwrap();
        manifest["deviceSetup"] = json!({"version":version,"instructions":"Locate the converter."});
        fs::write(&code, manifest.to_string()).unwrap();
        sources::capture(root, "sample").unwrap()
    };
    let bind = |data: &tempfile::TempDir| {
        device_activation::DeviceActivation::prepare(root, data.path()).unwrap()
    };
    let installation = bind(&first);
    let package = declare(1);
    let listing = list(root).unwrap();
    assert!(listing.plugins[0].activation_pending);
    assert!(listing.plugins[0].device_setup_required);
    assert!(set_enabled(root, "sample", true, listing.revision.as_deref()).is_err());
    let portable = crate::sync_portable_plugins::capture_portable(root).unwrap();
    device_setup::configure(
        root,
        &package,
        &[("tool".into(), "/local/tool".into())].into(),
    )
    .unwrap();
    assert!(!list(root).unwrap().plugins[0].device_setup_required);
    assert!(check_enabled(root, "sample").is_err());
    assert_eq!(
        portable,
        crate::sync_portable_plugins::capture_portable(root).unwrap()
    );
    set_enabled(root, "sample", true, listing.revision.as_deref()).unwrap();
    prepare(root).unwrap();
    drop(installation);
    let peer = bind(&second);
    assert!(list(root).unwrap().plugins[0].device_setup_required);
    assert!(device_setup::read(root, "sample", &package.revision, "tool").is_err());
    drop(peer);
    let _reopened = bind(&first);
    assert!(check_enabled(root, "sample").is_ok());
    let next = declare(2);
    assert!(device_setup::configure(root, &package, &Default::default()).is_err());
    assert!(device_setup::read(root, "sample", &next.revision, "tool").is_err());
    device_setup::configure(root, &next, &Default::default()).unwrap();
    assert_eq!(
        device_setup::read(root, "sample", &package.revision, "tool")
            .unwrap()
            .as_deref(),
        Some("/local/tool")
    );
    let listing = list(root).unwrap();
    set_enabled(root, "sample", false, listing.revision.as_deref()).unwrap();
    assert!(!list(root).unwrap().plugins[0].activation_pending);
}

#[test]
fn minimum_app_version_blocks_a_received_revision_without_editing_workspace_state() {
    let root = fixture();
    let root = root.path();
    let code = root.join(".situate/plugins/sample/code");
    let manifest = code.join("plugin.json");
    let original = fs::read(&manifest).unwrap();
    let legacy = super::super::validate(root, "sample").unwrap();
    assert!(legacy.required_update().is_none());
    assert!(
        serde_json::to_value(legacy)
            .unwrap()
            .get("minimumAppVersion")
            .is_none()
    );

    let mut future: serde_json::Value = serde_json::from_slice(&original).unwrap();
    future["minimumAppVersion"] = json!("9999.10.2");
    fs::write(&manifest, future.to_string()).unwrap();
    let package = sources::snapshot(root, "sample").unwrap();
    let future_manifest = sources::at_revision(root, &package).unwrap().manifest;
    assert_eq!(
        future_manifest.required_update_from("9999.9.12"),
        Some("9999.10.2")
    );
    assert_eq!(future_manifest.required_update_from("9999.10.2"), None);
    assert_eq!(future_manifest.required_update_from("9999.10.10"), None);
    let error = version_error("9999.10.2");
    assert_eq!(
        publication::checked_closure(root, std::slice::from_ref(&package)).unwrap_err(),
        error
    );

    // A newer host can publish this revision; installing it here must not change its desired state.
    let marker = root.join(".situate/plugins/sample/.runtime/runtime-state.json");
    fs::write(&marker, json!({
        "version":1,"generation":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        "plugins":[{"id":"sample","enabled":true,"incarnation":package.incarnation,"revision":package.revision}],
    }).to_string()).unwrap();
    let received = fs::read(&marker).unwrap();
    for _ in 0..2 {
        let listing = prepare(root).unwrap();
        let entry = &listing.plugins[0];
        assert!(!entry.enabled);
        assert!(entry.error.is_none());
        assert_eq!(entry.required_app_version.as_deref(), Some("9999.10.2"));
        assert_eq!(check_enabled(root, "sample").unwrap_err(), error);
        assert_eq!(load(root, "sample").unwrap_err(), error);
        assert_eq!(
            set_enabled(root, "sample", true, listing.revision.as_deref()).unwrap_err(),
            error
        );
        assert_eq!(fs::read(&marker).unwrap(), received);
    }

    sources::create(root, "other").unwrap();
    sources::write(root, "other", "plugin.json", &json!({"schemaVersion":3,"id":"other","name":"Other","description":"Unrelated","serviceEntry":"entry.js"}).to_string(), None).unwrap();
    sources::write(
        root,
        "other",
        "entry.js",
        "export default () => ({});",
        None,
    )
    .unwrap();
    let other = vec![sources::snapshot(root, "other").unwrap()];
    let checked = publication::checked_closure(root, &other).unwrap();
    publication::publish(root, &other, &checked, &[]).unwrap();
    assert!(load(root, "other").is_ok());
    assert_eq!(load(root, "sample").unwrap_err(), error);
}

#[test]
fn minimum_app_version_requires_a_canonical_numeric_triplet() {
    let root = fixture();
    let path = root.path().join(".situate/plugins/sample/code/plugin.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for invalid in [
        json!(null),
        json!(42),
        json!("2026.12"),
        json!("2026.012.1"),
        json!("2026.12.1-rc"),
        json!("18446744073709551616.0.0"),
    ] {
        manifest["minimumAppVersion"] = invalid;
        fs::write(&path, manifest.to_string()).unwrap();
        assert!(matches!(
            super::super::validate(root.path(), "sample"),
            Err(PluginError::InvalidManifest)
        ));
    }
    manifest["minimumAppVersion"] = json!("0.0.1");
    fs::write(&path, manifest.to_string()).unwrap();
    let listing = list(root.path()).unwrap();
    set_enabled(root.path(), "sample", true, listing.revision.as_deref()).unwrap();
    assert!(prepare(root.path()).unwrap().plugins[0].enabled);
    assert!(load(root.path(), "sample").is_ok());
}

#[test]
fn migration_rewrites_the_active_revision_without_activating_editable_code() {
    use crate::plugins::{
        sources,
        storage::{self, Area},
    };

    let fixture = fixture();
    let root = fixture.path();
    let managed = root.join(".situate");
    let package = managed.join("plugins/sample");
    let code = package.join("code");
    let manifest = r#"{"schemaVersion":2,"id":"sample","name":"Sample","description":"Synthetic document source","kind":"connection","serviceEntry":"entry.js","exports":["documentSourceDescribe"]}"#;
    let service = "export default () => ({exports:{documentSourceDescribe:async()=>({})},tools:[{name:'find',description:'Find a document',parameters:{type:'object'},execute:async()=>({content:[]})}]});";
    fs::write(code.join("plugin.json"), manifest).unwrap();
    fs::write(code.join("entry.js"), service).unwrap();
    let active = sources::snapshot(root, "sample").unwrap();
    let incarnation = active.incarnation.as_ref().unwrap();
    let marker = package.join(".runtime/runtime-state.json");
    fs::write(&marker, json!({
        "version":1,"generation":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        "plugins":[{"id":"sample","enabled":true,"incarnation":incarnation,"revision":active.revision}],
    }).to_string()).unwrap();
    fs::write(
        managed.join("migrations.json"),
        br#"{"minimumAppVersion":"0.1.6","lastAppliedMigration":2}"#,
    )
    .unwrap();
    storage::write(
        root,
        "sample",
        Area::Config,
        "account.txt",
        "fixture-account",
        None,
    )
    .unwrap();
    fs::write(code.join("entry.js"), "// Edited but not active").unwrap();
    let draft_head = sources::snapshot(root, "sample").unwrap();
    fs::write(
        code.join("plugin.json"),
        manifest.replace("Sample", "Edited"),
    )
    .unwrap();

    let prepare = || {
        situate_migrations::prepare_with_history(
            root,
            sources::migrate_manifest_revision,
            crate::workspace_history::migrate,
        )
    };
    let original_state = fs::read(&marker).unwrap();
    let error = situate_migrations::prepare_with_history(
        root,
        |root, id, revision, convert| {
            let result = sources::migrate_manifest_revision(root, id, revision, convert)?;
            if result == revision {
                return Err(std::io::Error::other("Synthetic validation failure").into());
            }
            Ok(result)
        },
        |_| panic!("Unexpected workspace conversion"),
    )
    .unwrap_err();
    assert_eq!(
        error.kind(),
        situate_migrations::MigrationErrorKind::MigrationFailed
    );
    assert_eq!(fs::read(&marker).unwrap(), original_state);
    assert_eq!(
        fs::read_to_string(code.join("plugin.json")).unwrap(),
        manifest.replace("Sample", "Edited")
    );
    assert!(
        !package
            .join(format!(
                ".situate/history.git/refs/situate/migrations/plugin-manifests/{}",
                active.revision
            ))
            .exists()
    );
    assert_eq!(sources::head(root, "sample").unwrap(), draft_head);

    let mut migrated_revision = None;
    for _ in 0..2 {
        let _lease = prepare().unwrap();
        let listing = list(root).unwrap();
        let row = &listing.plugins[0];
        assert!(row.enabled);
        assert_eq!(row.incarnation.as_ref(), Some(incarnation));
        assert_ne!(row.revision.as_deref(), Some(active.revision.as_str()));
        if let Some(expected) = migrated_revision {
            assert_eq!(row.revision.as_ref(), Some(&expected));
        }
        migrated_revision = row.revision.clone();
        let active_source = load(root, "sample").unwrap();
        assert_eq!(active_source.manifest.name, "Sample");
        assert_eq!(active_source.manifest.kind, Some(PluginKind::Tool));
        assert_eq!(active_source.service_entry.as_deref(), Some(service));
        assert_eq!(
            active_source.manifest.exports.unwrap(),
            ["documentSourceDescribe"]
        );
        assert_eq!(
            crate::plugins::validate(root, "sample").unwrap().name,
            "Edited"
        );
        assert_eq!(
            fs::read_to_string(code.join("entry.js")).unwrap(),
            "// Edited but not active"
        );
        assert_eq!(
            storage::read(root, "sample", Area::Config, "account.txt")
                .unwrap()
                .text,
            "fixture-account"
        );
        assert_eq!(
            sources::revision(root, "sample", "plugin.json", &active.revision).unwrap(),
            manifest.as_bytes()
        );
    }
    assert_eq!(sources::head(root, "sample").unwrap(), draft_head);
}

#[test]
fn runtime_modules_and_both_entries_are_pinned_not_reread_from_editable_source() {
    let root = fixture();
    let code = root.path().join(".situate/plugins/sample/code");
    fs::create_dir(code.join("parts")).unwrap();
    fs::write(
        code.join("entry.js"),
        "import { value } from './parts/value.js'; export default () => value;",
    )
    .unwrap();
    fs::write(code.join("parts/value.js"), "export const value = 42;").unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(code.join("plugin.json")).unwrap()).unwrap();
    manifest["uiEntry"] = json!("view.js");
    fs::write(code.join("plugin.json"), manifest.to_string()).unwrap();
    let ui = "import { value } from './parts/value.js'; export default { template: '<p>{{ value }}</p>' };";
    fs::write(code.join("view.js"), ui).unwrap();
    let listing = list(root.path()).unwrap();
    set_enabled(root.path(), "sample", true, listing.revision.as_deref()).unwrap();
    prepare(root.path()).unwrap();
    fs::write(code.join("parts/value.js"), "export const value = 99;").unwrap();
    fs::write(code.join("view.js"), "unpublished UI source").unwrap();
    fs::write(code.join("entry.js"), "unpublished service source").unwrap();
    fs::write(code.join("unpublished.js"), "export const value = 100;").unwrap();
    let sources = load(root.path(), "sample").unwrap();
    assert_eq!(sources.ui_entry.as_deref(), Some(ui));
    assert_eq!(
        sources.service_entry.as_deref(),
        Some("import { value } from './parts/value.js'; export default () => value;")
    );
    let serialized = serde_json::to_value(&sources).unwrap();
    assert_eq!(serialized["uiEntry"], ui);
    assert_eq!(
        serialized["serviceEntry"],
        sources.service_entry.as_deref().unwrap()
    );
    assert!(serialized.get("entry").is_none());
    assert_eq!(sources.modules.len(), 1);
    assert_eq!(
        sources.modules["parts/value.js"],
        "export const value = 42;"
    );
    assert_eq!(
        serde_json::to_value(&sources).unwrap()["modules"]["parts/value.js"],
        "export const value = 42;"
    );
    fs::remove_file(code.join("parts/value.js")).unwrap();
    assert_eq!(
        load(root.path(), "sample").unwrap().modules,
        sources.modules
    );
}

#[test]
fn ui_only_and_skills_only_sources_have_no_service_entry() {
    let root = fixture();
    let code = root.path().join(".situate/plugins/sample/code");
    for ui in [true, false] {
        let mut manifest = json!({
            "schemaVersion": 3, "id": "sample", "name": "Sample",
            "description": "Synthetic", "skills": ["skill.md"]
        });
        if ui {
            manifest["uiEntry"] = json!("entry.js");
        }
        fs::write(code.join("plugin.json"), manifest.to_string()).unwrap();
        let source = sources(root.path(), "sample").unwrap();
        let serialized = serde_json::to_value(&source).unwrap();
        assert!(serialized["serviceEntry"].is_null());
        assert_eq!(
            source.ui_entry.as_deref(),
            ui.then_some("throw new Error('never execute');")
        );
        assert_eq!(source.modules.len(), 0);
        assert_eq!(serialized["uiEntry"].is_null(), !ui);
        assert_eq!(serialized["skills"][0]["text"], "# Sample skill");
    }
}

#[test]
fn module_capture_rejects_invalid_utf8_and_combined_text_overflow() {
    let root = fixture();
    let code = root.path().join(".situate/plugins/sample/code");
    fs::write(code.join("helper.js"), [0xff]).unwrap();
    assert!(sources(root.path(), "sample").is_err());
    fs::remove_file(code.join("helper.js")).unwrap();
    for i in 0..8 {
        fs::write(
            code.join(format!("helper-{i}.js")),
            vec![b' '; MAX_TEXT as usize],
        )
        .unwrap();
    }
    assert!(matches!(
        sources(root.path(), "sample"),
        Err(PluginError::TooLarge)
    ));
}

#[test]
fn reads_never_initialize_and_dropped_sources_are_disabled() {
    let empty = temporary();
    assert!(list(empty.path()).unwrap().plugins.is_empty());
    assert_eq!(
        load(empty.path(), "sample").unwrap_err(),
        "native.plugins.disabled"
    );
    assert!(set_enabled(empty.path(), "sample", true, None).is_err());
    assert!(!empty.path().join(".situate").exists());
    let root = fixture();
    let listing = list(root.path()).unwrap();
    assert!(listing.revision.is_some());
    assert!(!listing.plugins[0].enabled);
    assert_eq!(
        load(root.path(), "sample").unwrap_err(),
        "native.plugins.disabled"
    );
    assert!(!root.path().join(".situate/plugin-state.json").exists());
    assert!(!root.path().join(".situate/plugin-state.lock").exists());
}

#[test]
fn inspection_leaves_legacy_preparation_to_the_writer_and_shares_pinned_history_reads() {
    let fixture = fixture();
    let root = fixture.path();
    let package = root.join(".situate/plugins/sample");
    assert!(inspect(root).unwrap().is_none());
    assert!(!package.join(".runtime").exists());

    set_enabled(
        root,
        "sample",
        true,
        list(root).unwrap().revision.as_deref(),
    )
    .unwrap();
    let state = package.join(".runtime/runtime-state.json");
    let legacy = fs::read(&state).unwrap();
    assert!(inspect(root).unwrap().is_none());
    assert_eq!(fs::read(&state).unwrap(), legacy);
    assert!(!package.join(".situate/history.git").exists());

    let listing =
        prepare_with_write_marker(root, || assert_eq!(fs::read(&state).unwrap(), legacy)).unwrap();
    let revision = listing.plugins[0].revision.as_deref().unwrap();
    let state_bytes = fs::read(&state).unwrap();
    let history =
        crate::content::RevisionReader::open(&package.join("code"), &package.join(".situate"))
            .unwrap();
    let observed = inspect(root).unwrap().unwrap();
    assert!(observed.plugins[0].enabled);
    assert_eq!(observed.plugins[0].revision.as_deref(), Some(revision));
    assert_eq!(
        history.read("skill.md", revision, 128).unwrap(),
        b"# Sample skill"
    );
    assert_eq!(fs::read(&state).unwrap(), state_bytes);
    prepare_with_write_marker(root, || panic!("a prepared inventory marked a write")).unwrap();
    drop(history);
    let writer = crate::content::ContentStore::open_existing_history(
        &package.join("code"),
        &package.join(".situate"),
    )
    .unwrap();
    assert_eq!(inspect(root).unwrap_err(), "native.plugins.stateBusy");
    drop(writer);
    assert!(inspect(root).unwrap().unwrap().plugins[0].enabled);
}

// Version 1 package state and publication receipt as written by v2026.12.25.
fn released_activation(root: &Path) -> (String, Vec<u8>, Vec<u8>) {
    let checked = sources::snapshot(root, "sample").unwrap();
    let marker = root.join(".situate/plugins/sample/.runtime");
    let attempt = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let state = json!({
        "version": 1,
        "generation": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
        "plugins": [{
            "id": "sample", "enabled": true, "incarnation": checked.incarnation,
            "revision": checked.revision,
        }],
        "publication": attempt,
    })
    .to_string()
    .into_bytes();
    let receipt = json!({"attempt":attempt,"status":"published"})
        .to_string()
        .into_bytes();
    fs::write(marker.join(folder::STATE), &state).unwrap();
    fs::write(
        marker.join(format!("plugin-publication-{attempt}.json")),
        &receipt,
    )
    .unwrap();
    (attempt.into(), state, receipt)
}

#[test]
fn device_activation_resumes_migration_without_copying_execution_to_another_profile() {
    let workspace = fixture();
    let root = workspace.path();
    let first = temporary();
    let second = temporary();
    let (attempt, state, receipt) = released_activation(root);
    let source = root.join(".situate/plugins/sample/.runtime");
    let portable = crate::sync_portable_plugins::capture_portable(root).unwrap();

    publication::inject_failure("activation-before-retire");
    assert_eq!(
        device_activation::DeviceActivation::prepare_upgrade(root, first.path())
            .err()
            .unwrap(),
        "native.plugins.stateOutcomeUnknown"
    );
    assert!(device_activation::DeviceActivation::prepare(root, first.path()).is_err());
    assert_eq!(fs::read(source.join(folder::STATE)).unwrap(), state);
    assert_eq!(
        fs::read(source.join(format!("plugin-publication-{attempt}.json"))).unwrap(),
        receipt
    );

    let activation =
        device_activation::DeviceActivation::prepare_upgrade(root, first.path()).unwrap();
    assert!(check_enabled(root, "sample").is_ok());
    assert_eq!(
        publication::status(root, &attempt).unwrap().status,
        publication::PublicationStatus::Published
    );
    assert!(!source.join(folder::STATE).exists());
    assert!(
        !source
            .join(format!("plugin-publication-{attempt}.json"))
            .exists()
    );
    assert_eq!(
        crate::sync_portable_plugins::capture(root).unwrap(),
        portable
    );
    drop(activation);

    let other = device_activation::DeviceActivation::prepare(root, second.path()).unwrap();
    assert_eq!(
        check_enabled(root, "sample").unwrap_err(),
        "native.plugins.disabled"
    );
    assert!(publication::current(root).unwrap().is_none());
    drop(other);

    let _reopened = device_activation::DeviceActivation::prepare(root, first.path()).unwrap();
    assert!(check_enabled(root, "sample").is_ok());
    let listing = list(root).unwrap();
    set_enabled(root, "sample", false, listing.revision.as_deref()).unwrap();
    assert_eq!(
        check_enabled(root, "sample").unwrap_err(),
        "native.plugins.disabled"
    );
    assert_eq!(
        crate::sync_portable_plugins::capture_portable(root).unwrap(),
        portable
    );
}

fn copy_directory(source: &Path, target: &Path) {
    fs::create_dir_all(target).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let destination = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_directory(&entry.path(), &destination);
        } else {
            fs::copy(entry.path(), destination).unwrap();
        }
    }
}

#[test]
fn copying_before_or_after_upgrade_never_authorizes_a_plugin_in_the_same_profile() {
    use device_activation::DeviceActivation;
    let original = fixture();
    let profile = temporary();
    let root = original.path();
    let (attempt, _, _) = released_activation(root);
    let metadata = root.join(".situate/plugins/sample/.runtime");
    fs::write(metadata.join("credential-migration"), "pending").unwrap();
    fs::write(metadata.join("credentials.json"), "sealed").unwrap();
    let legacy_copy = temporary();
    copy_directory(root, legacy_copy.path());

    let guard = DeviceActivation::prepare_upgrade(root, profile.path()).unwrap();
    assert!(check_enabled(root, "sample").is_ok());
    assert_eq!(credentials::pending_migration(root).unwrap(), ["sample"]);
    assert!(!metadata.join("credential-migration").exists());
    assert!(!metadata.join("credentials.json").exists());
    credentials::finish_migration(root, "sample").unwrap();
    assert!(!metadata.join("credential-migration").exists());
    drop(guard);

    let upgraded_copy = temporary();
    copy_directory(root, upgraded_copy.path());
    for copy in [legacy_copy, upgraded_copy] {
        for _ in 0..2 {
            let _guard = DeviceActivation::prepare(copy.path(), profile.path()).unwrap();
            assert_eq!(
                check_enabled(copy.path(), "sample").unwrap_err(),
                "native.plugins.disabled"
            );
            assert!(publication::status(copy.path(), &attempt).is_err());
            assert!(
                credentials::pending_migration(copy.path())
                    .unwrap()
                    .is_empty()
            );
            assert!(
                !copy
                    .path()
                    .join(".situate/plugins/sample/.runtime/runtime-state.json")
                    .exists()
            );
        }
    }
    let _guard = DeviceActivation::prepare(root, profile.path()).unwrap();
    assert!(check_enabled(root, "sample").is_ok());
    assert!(credentials::pending_migration(root).unwrap().is_empty());
}

#[test]
fn scheduling_upgrade_retains_local_names_and_defaults_but_only_copies_assignments_and_history() {
    use device_activation::DeviceActivation;
    use scheduling::store::*;
    use uuid::Uuid;

    let original = fixture();
    let root = original.path();
    let profile = temporary();
    let revision = sources::snapshot(root, "sample").unwrap().revision;
    let device = Device {
        id: Uuid::from_u128(1),
        name: "Desktop".into(),
        fields: [("future".into(), json!(true))].into(),
    };
    let origin = ActivationOrigin {
        device: device.id,
        time_zone: Some("Europe/Berlin".into()),
    };
    register_device(root, &device).unwrap();
    remember_activation(root, "sample", &revision, &origin).unwrap();
    let rule = scheduling::Rule::Once { at: 2000 };
    let schedule = Schedule {
        definition: scheduling::Definition {
            id: "daily".into(),
            title: "Report".into(),
            description: String::new(),
            rule: rule.clone(),
            catch_up: scheduling::CatchUp::Skip,
            allow_multiple_devices: false,
            action: scheduling::Action::Agent {
                prompt: "Write a report".into(),
            },
        },
        rule,
        paused: false,
        withdrawn: false,
        selected: [(device.id, 1000)].into(),
        epoch: Uuid::new_v4(),
    };
    let stream = Stream::manual(Uuid::from_u128(2));
    let mut history = Progress::default();
    history.advance(
        schedule.epoch,
        Run {
            due: 1200,
            status: Status::Completed,
            conversation: None,
        },
    );
    let definitions = [("daily".into(), schedule)].into();
    save_schedules(root, "sample", &definitions).unwrap();
    save_progress(root, "sample", "daily", stream, &history).unwrap();

    let roster = root.join(".situate/schedule-devices");
    let origins = root.join(".situate/plugins/sample/.runtime/schedule-origins");
    publication::inject_failure("activation-before-retire");
    assert!(DeviceActivation::prepare_upgrade(root, profile.path()).is_err());
    assert!(roster.join(format!("{}.json", device.id)).is_file());
    assert!(origins.join(format!("{revision}.json")).is_file());
    let guard = DeviceActivation::prepare_upgrade(root, profile.path()).unwrap();
    assert!(!roster.exists());
    assert!(!origins.exists());
    let mut renamed = device.clone();
    renamed.name = "Studio".into();
    renamed.fields.clear();
    register_device(root, &renamed).unwrap();
    renamed.fields = device.fields;
    remember_activation(root, "sample", &"f".repeat(40), &origin).unwrap();
    assert!(!roster.exists());
    assert!(!origins.exists());
    drop(guard);

    let copy = temporary();
    copy_directory(root, copy.path());
    let _copy_guard = DeviceActivation::prepare(copy.path(), profile.path()).unwrap();
    assert!(
        activation_origin(copy.path(), "sample", &revision)
            .unwrap()
            .is_none()
    );
    assert_eq!(schedules(copy.path(), "sample").unwrap(), definitions);
    assert_eq!(
        progress(copy.path(), "sample", "daily", stream).unwrap(),
        history
    );
    let known = devices(copy.path()).unwrap();
    assert_eq!(
        known.iter().map(|d| d.id).collect::<Vec<_>>(),
        [device.id, stream.device]
    );
    assert!(
        known
            .iter()
            .all(|d| d.name == d.id.to_string() && d.fields.is_empty())
    );

    let _guard = DeviceActivation::prepare(root, profile.path()).unwrap();
    assert_eq!(
        activation_origin(root, "sample", &revision).unwrap(),
        Some(origin)
    );
    assert!(devices(root).unwrap().contains(&renamed));
}

#[test]
fn migration_preserves_both_versions_if_legacy_bytes_changed_after_copy() {
    let workspace = fixture();
    let root = workspace.path();
    let data = temporary();
    let (_, state, _) = released_activation(root);
    publication::inject_failure("activation-before-retire");
    assert!(device_activation::DeviceActivation::prepare_upgrade(root, data.path()).is_err());
    let path = root
        .join(".situate/plugins/sample/.runtime")
        .join(folder::STATE);
    let mut changed: serde_json::Value = serde_json::from_slice(&state).unwrap();
    changed["plugins"][0]["enabled"] = json!(false);
    let changed = changed.to_string().into_bytes();
    fs::write(&path, &changed).unwrap();
    assert_eq!(
        device_activation::DeviceActivation::prepare_upgrade(root, data.path())
            .err()
            .unwrap(),
        CONFLICT
    );
    assert_eq!(fs::read(path).unwrap(), changed);
}

#[test]
fn persistence_isolation_stale_revisions_and_deleted_folder_absence() {
    let root = fixture();
    let other = fixture();
    let first = set_enabled(
        root.path(),
        "sample",
        true,
        list(root.path()).unwrap().revision.as_deref(),
    )
    .unwrap();
    assert_eq!(
        list(root.path()).unwrap().revision.as_deref(),
        Some(first.as_str())
    );
    assert!(list(root.path()).unwrap().plugins[0].enabled);
    assert!(!list(other.path()).unwrap().plugins[0].enabled);
    let prepared = prepare(root.path()).unwrap();
    let sources = load(root.path(), "sample").unwrap();
    assert_eq!(
        sources.service_entry.as_deref(),
        Some("throw new Error('never execute');")
    );
    assert_eq!(sources.skills[0].path, "skill.md");
    assert_eq!(sources.skills[0].text, "# Sample skill");
    assert_eq!(
        set_enabled(root.path(), "sample", false, None).unwrap_err(),
        CONFLICT
    );
    assert!(set_enabled(root.path(), "missing", false, prepared.revision.as_deref()).is_err());
    let second = set_enabled(root.path(), "sample", false, prepared.revision.as_deref()).unwrap();
    assert_eq!(
        set_enabled(root.path(), "sample", false, Some(&first)).unwrap_err(),
        CONFLICT
    );
    assert_ne!(second, first);
    fs::remove_dir_all(root.path().join(".situate/plugins")).unwrap();
    assert!(set_enabled(root.path(), "sample", false, Some(&second)).is_err());
    let listing = prepare(root.path()).unwrap();
    assert_eq!(listing.revision, None);
    assert!(listing.plugins.is_empty());
    assert!(!root.path().join(".situate/plugins").exists());
}

#[test]
fn source_observations_do_not_change_retained_state_revision() {
    let root = fixture();
    set_enabled(
        root.path(),
        "sample",
        true,
        list(root.path()).unwrap().revision.as_deref(),
    )
    .unwrap();
    let revision = prepare(root.path()).unwrap().revision;
    let code = root.path().join(".situate/plugins/sample/code");
    fs::write(code.join("plugin.json"), json!({"schemaVersion":3,"id":"sample","name":"Sample","description":"Synthetic skill","skills":["skill.md"]}).to_string()).unwrap();
    let loaded = load(root.path(), "sample").unwrap();
    assert_eq!(
        loaded.service_entry.as_deref(),
        Some("throw new Error('never execute');")
    );
    assert_eq!(loaded.skills.len(), 1);
    assert_eq!(list(root.path()).unwrap().revision, revision);
}

#[test]
fn enabled_checks_do_not_reinterpret_previously_loaded_sources() {
    let root = fixture();
    assert_eq!(
        check_enabled(root.path(), "sample").unwrap_err(),
        "native.plugins.disabled"
    );
    assert_eq!(
        check_enabled(root.path(), "../sample").unwrap_err(),
        "native.plugins.invalidPath"
    );
    set_enabled(
        root.path(),
        "sample",
        true,
        list(root.path()).unwrap().revision.as_deref(),
    )
    .unwrap();
    let revision = prepare(root.path()).unwrap().revision.unwrap();
    let offered = load(root.path(), "sample").unwrap();
    let code = root.path().join(".situate/plugins/sample/code");
    fs::write(code.join("entry.js"), [0xff]).unwrap();
    assert!(check_enabled(root.path(), "sample").is_ok());
    assert!(load(root.path(), "sample").is_ok());
    fs::write(code.join("plugin.json"), "invalid manifest").unwrap();
    assert!(check_enabled(root.path(), "sample").is_ok());
    assert!(load(root.path(), "sample").is_ok());
    fs::remove_dir_all(&code).unwrap();
    assert_eq!(
        check_enabled(root.path(), "sample").unwrap_err(),
        "native.plugins.disabled"
    );
    assert!(load(root.path(), "sample").is_err());
    assert_eq!(
        offered.service_entry.as_deref(),
        Some("throw new Error('never execute');")
    );
    assert!(set_enabled(root.path(), "sample", false, Some(&revision)).is_err());
    assert_eq!(
        check_enabled(root.path(), "sample").unwrap_err(),
        "native.plugins.disabled"
    );
    assert_eq!(
        load(root.path(), "sample").unwrap_err(),
        "native.plugins.disabled"
    );
}

#[test]
fn preparation_pins_running_revisions_before_source_writes_and_never_observes_pinned_edits() {
    let root = fixture();
    set_enabled(
        root.path(),
        "sample",
        true,
        list(root.path()).unwrap().revision.as_deref(),
    )
    .unwrap();
    assert!(list(root.path()).unwrap().plugins[0].revision.is_none());
    assert_eq!(
        load(root.path(), "sample").unwrap_err(),
        "native.plugins.unavailable"
    );
    let prepared = prepare(root.path()).unwrap();
    let active = prepared.plugins[0].revision.clone().unwrap();
    let before = super::super::sources::read(root.path(), "sample", "entry.js").unwrap();
    super::super::sources::write(
        root.path(),
        "sample",
        "entry.js",
        "unchecked edit",
        Some(&before.revision),
    )
    .unwrap();
    let source_head = super::super::sources::head(root.path(), "sample").unwrap();
    assert_ne!(source_head.revision, active);
    assert_eq!(
        load(root.path(), "sample")
            .unwrap()
            .service_entry
            .as_deref(),
        Some("throw new Error('never execute');")
    );
    fs::write(
        root.path().join(".situate/plugins/sample/code/entry.js"),
        vec![b'x'; MAX_TEXT as usize + 1],
    )
    .unwrap();
    let again = prepare(root.path()).unwrap();
    assert_eq!(again.plugins[0].revision.as_deref(), Some(active.as_str()));
    assert_eq!(again.revision, prepared.revision);
    assert!(again.plugins[0].error.is_none());
    assert_eq!(
        super::super::sources::head(root.path(), "sample").unwrap(),
        source_head
    );
}

#[test]
fn preparation_isolates_failed_legacy_packages_and_leaves_disabled_source_untouched() {
    let root = fixture();
    set_enabled(
        root.path(),
        "sample",
        true,
        list(root.path()).unwrap().revision.as_deref(),
    )
    .unwrap();
    for id in ["invalid", "oversized", "disabled"] {
        let code = root.path().join(".situate/plugins").join(id).join("code");
        fs::create_dir_all(&code).unwrap();
        fs::write(code.join("plugin.json"), json!({"schemaVersion":3,"id":id,"name":id,"description":"Synthetic package","serviceEntry":"entry.js"}).to_string()).unwrap();
        fs::write(code.join("entry.js"), "synthetic source").unwrap();
        set_enabled(
            root.path(),
            id,
            id != "disabled",
            list(root.path()).unwrap().revision.as_deref(),
        )
        .unwrap();
    }
    fs::write(
        root.path()
            .join(".situate/plugins/invalid/code/plugin.json"),
        "incomplete manifest",
    )
    .unwrap();
    fs::write(
        root.path().join(".situate/plugins/oversized/code/entry.js"),
        vec![b'x'; MAX_TEXT as usize + 1],
    )
    .unwrap();
    let revision = list(root.path()).unwrap().revision.unwrap();
    let prepared = prepare(root.path()).unwrap();
    assert_ne!(prepared.revision.as_deref(), Some(revision.as_str()));
    let healthy = prepared.plugins.iter().find(|p| p.id == "sample").unwrap();
    assert!(healthy.enabled && healthy.revision.is_some() && healthy.error.is_none());
    assert!(load(root.path(), "sample").is_ok());
    for id in ["invalid", "oversized"] {
        let failed = prepared.plugins.iter().find(|p| p.id == id).unwrap();
        assert!(!failed.enabled && failed.revision.is_none() && failed.error.is_some());
        assert_eq!(
            load(root.path(), id).unwrap_err(),
            "native.plugins.unavailable"
        );
    }
    let disabled = prepared
        .plugins
        .iter()
        .find(|p| p.id == "disabled")
        .unwrap();
    assert!(!disabled.enabled && disabled.revision.is_none());
    assert!(
        !root
            .path()
            .join(".situate/plugins/disabled/.situate")
            .exists()
    );
    assert_eq!(
        load(root.path(), "disabled").unwrap_err(),
        "native.plugins.disabled"
    );
}

#[test]
fn disabling_persists_transitive_consumers_without_reenabling_them_or_observing_source_edits() {
    let root = fixture();
    for (id, dependencies) in [
        ("provider", vec![]),
        ("consumer", vec!["provider"]),
        ("indirect", vec!["consumer"]),
        ("disabled", vec!["provider"]),
        ("broken", vec![]),
    ] {
        let code = root.path().join(".situate/plugins").join(id).join("code");
        fs::create_dir_all(&code).unwrap();
        fs::write(code.join("plugin.json"), json!({"schemaVersion":3,"id":id,"name":id,"description":"Synthetic package","serviceEntry":"entry.js","dependencies":dependencies}).to_string()).unwrap();
        fs::write(code.join("entry.js"), "synthetic source").unwrap();
    }
    let mut revision = list(root.path()).unwrap().revision;
    for (id, enabled) in [
        ("provider", true),
        ("consumer", true),
        ("indirect", true),
        ("sample", true),
        ("disabled", false),
    ] {
        revision = Some(set_enabled(root.path(), id, enabled, revision.as_deref()).unwrap());
    }
    let prepared = prepare(root.path()).unwrap();
    let revision = set_enabled(root.path(), "broken", true, prepared.revision.as_deref()).unwrap();
    let inventory = root.path().join(".situate/plugins");
    fs::write(
        inventory.join("broken/code/plugin.json"),
        "incomplete manifest",
    )
    .unwrap();
    let edited_manifest = json!({"schemaVersion":3,"id":"consumer","name":"Consumer","description":"Unactivated source","serviceEntry":"entry.js","dependencies":[]}).to_string();
    fs::write(
        inventory.join("consumer/code/plugin.json"),
        &edited_manifest,
    )
    .unwrap();
    fs::create_dir_all(inventory.join("provider/config")).unwrap();
    fs::create_dir_all(inventory.join("provider/data")).unwrap();
    fs::write(
        inventory.join("provider/config/settings.json"),
        "synthetic settings",
    )
    .unwrap();
    fs::write(inventory.join("provider/data/state.json"), "synthetic data").unwrap();
    let history_before = super::super::sources::head(root.path(), "consumer").unwrap();
    let state_path = root
        .path()
        .join(".situate/plugins/provider/.runtime/runtime-state.json");
    let before = fs::read(&state_path).unwrap();
    assert_eq!(
        set_enabled(root.path(), "provider", false, prepared.revision.as_deref()).unwrap_err(),
        CONFLICT
    );
    assert_eq!(fs::read(&state_path).unwrap(), before);
    let disabled_revision = set_enabled(root.path(), "provider", false, Some(&revision)).unwrap();
    let listing = list(root.path()).unwrap();
    for id in ["provider", "consumer", "indirect", "disabled"] {
        assert!(
            !listing.plugins.iter().find(|p| p.id == id).unwrap().enabled,
            "{id}"
        );
    }
    assert!(
        listing
            .plugins
            .iter()
            .find(|p| p.id == "sample")
            .unwrap()
            .enabled
    );
    let broken = listing.plugins.iter().find(|p| p.id == "broken").unwrap();
    assert!(!broken.enabled && broken.error.is_some());
    assert!(
        listing
            .plugins
            .iter()
            .find(|p| p.id == "sample")
            .unwrap()
            .error
            .is_none()
    );
    let broken = listing.plugins.iter().find(|p| p.id == "broken").unwrap();
    assert!(broken.error.is_some() && broken.revision.is_none());
    assert!(!inventory.join("broken/.situate").exists());
    for plugin in &prepared.plugins {
        assert_eq!(
            listing
                .plugins
                .iter()
                .find(|p| p.id == plugin.id)
                .unwrap()
                .revision,
            plugin.revision
        );
    }
    let reenabled_revision =
        set_enabled(root.path(), "provider", true, Some(&disabled_revision)).unwrap();
    let reenabled = list(root.path()).unwrap();
    assert_eq!(reenabled.revision, Some(reenabled_revision));
    assert!(
        reenabled
            .plugins
            .iter()
            .find(|p| p.id == "provider")
            .unwrap()
            .enabled
    );
    for id in ["consumer", "indirect", "disabled"] {
        assert!(
            !reenabled
                .plugins
                .iter()
                .find(|p| p.id == id)
                .unwrap()
                .enabled,
            "{id}"
        );
    }
    assert_eq!(
        fs::read_to_string(inventory.join("consumer/code/plugin.json")).unwrap(),
        edited_manifest
    );
    assert_eq!(
        super::super::sources::head(root.path(), "consumer").unwrap(),
        history_before
    );
    assert_eq!(
        fs::read_to_string(inventory.join("provider/config/settings.json")).unwrap(),
        "synthetic settings"
    );
    assert_eq!(
        fs::read_to_string(inventory.join("provider/data/state.json")).unwrap(),
        "synthetic data"
    );
    assert_eq!(
        fs::read_to_string(inventory.join("provider/code/entry.js")).unwrap(),
        "synthetic source"
    );
}

#[test]
fn damaged_state_is_never_reset() {
    let root = fixture();
    let path = root.path().join(".situate/plugin-state.json");
    let generation = "00000000-0000-4000-8000-000000000001";
    for bytes in [
        b"not json".to_vec(),
        json!({"version":2,"generation":generation,"plugins":[]}).to_string().into_bytes(),
        json!({"version":1,"generation":generation,"plugins":[],"extra":true}).to_string().into_bytes(),
        json!({"version":1,"generation":generation,"plugins":[{"id":"sample","enabled":true},{"id":"sample","enabled":false}]}).to_string().into_bytes(),
        json!({"version":1,"generation":generation,"plugins":[{"id":"../bad","enabled":true}]}).to_string().into_bytes(),
        vec![b' '; MAX_STATE as usize + 1],
    ] {
        fs::write(&path, &bytes).unwrap();
        let listing = list(root.path()).unwrap();
        assert!(!listing.plugins[0].enabled);
        assert_eq!(listing.plugins[0].error.as_deref(), Some(INVALID));
        assert_eq!(load(root.path(), "sample").unwrap_err(), INVALID);
        assert_eq!(check_enabled(root.path(), "sample").unwrap_err(), INVALID);
        assert_eq!(set_enabled(root.path(), "sample", false, None).unwrap_err(), INVALID);
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn lock_contention_and_uncertain_durability_do_not_report_success() {
    let root = fixture();
    let store = storage(root.path()).unwrap().unwrap();
    let lock = store.lock_named("plugin-state.lock").unwrap();
    assert_eq!(
        set_enabled(root.path(), "sample", true, None).unwrap_err(),
        "native.plugins.stateBusy"
    );
    assert!(!root.path().join(".situate/plugin-state.json").exists());
    drop(lock);
    let revision = set_enabled(
        root.path(),
        "sample",
        true,
        list(root.path()).unwrap().revision.as_deref(),
    )
    .unwrap();
    let (mut state, _) = retained(root.path()).unwrap();
    state.plugins[0].enabled = false;
    state.generation = uuid::Uuid::new_v4().to_string();
    let bytes = serde_json::to_vec(&state).unwrap();
    let marker = folder::metadata(&folder::plugin(root.path(), "sample").unwrap()).unwrap();
    let renamed = folder::replace(&marker, folder::STATE, &bytes).unwrap();
    assert!(renamed);
    assert_eq!(
        save_result(Ok(false)).unwrap_err(),
        "native.plugins.stateOutcomeUnknown"
    );
    assert_eq!(
        save_result(Err("failed".into())).unwrap_err(),
        "native.plugins.stateSaveFailed"
    );
    let retained = list(root.path()).unwrap();
    assert_ne!(retained.revision.as_deref(), Some(revision.as_str()));
    assert!(!retained.plugins[0].enabled);
    assert_eq!(
        set_enabled(root.path(), "sample", true, Some(&revision)).unwrap_err(),
        CONFLICT
    );
    assert_eq!(
        fs::read(
            root.path()
                .join(".situate/plugins/sample/.runtime/runtime-state.json")
        )
        .unwrap(),
        bytes
    );
}

#[cfg(unix)]
#[test]
fn symlinks_invalid_utf8_and_oversized_sources_fail_closed() {
    use situate_host::unix_test_support::symlink;
    let root = fixture();
    let first = set_enabled(
        root.path(),
        "sample",
        true,
        list(root.path()).unwrap().revision.as_deref(),
    )
    .unwrap();
    let source = root.path().join(".situate/plugins/sample/code/entry.js");
    for bytes in [vec![0xff], vec![b'a'; MAX_TEXT as usize + 1]] {
        fs::write(&source, bytes).unwrap();
        assert!(load(root.path(), "sample").is_err());
        assert!(set_enabled(root.path(), "sample", true, Some(&first)).is_err());
    }
    fs::remove_file(&source).unwrap();
    symlink("skill.md", &source).unwrap();
    assert!(load(root.path(), "sample").is_err());
    assert!(set_enabled(root.path(), "sample", false, Some(&first)).is_ok());
    let state = root
        .path()
        .join(".situate/plugins/sample/.runtime/runtime-state.json");
    fs::remove_file(&state).unwrap();
    symlink("missing", &state).unwrap();
    let listing = list(root.path()).unwrap();
    assert!(!listing.plugins[0].enabled);
    assert_eq!(listing.plugins[0].error.as_deref(), Some(INVALID));
    assert_eq!(
        set_enabled(root.path(), "sample", false, None).unwrap_err(),
        INVALID
    );
}
