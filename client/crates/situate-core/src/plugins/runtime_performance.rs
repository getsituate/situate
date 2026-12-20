use super::*;
use crate::plugins::{
    action_store, device_activation::DeviceActivation, sources::workspace::HISTORY_OPENS,
};
use serde_json::json;
use std::{
    fs,
    time::{Duration, Instant},
};

fn write_package(root: &Path, id: &str) {
    let code = root.join(".situate/plugins").join(id).join("code");
    fs::create_dir_all(&code).unwrap();
    let manifest = json!({"schemaVersion":3, "id":id, "name":id, "description":"Sample",
        "serviceEntry":"service.js", "uiEntry":"view.js", "skills":["skill.md"]});
    fs::write(code.join("plugin.json"), manifest.to_string()).unwrap();
    for entry in ["service.js", "view.js", "shared.js"] {
        fs::write(code.join(entry), "export default () => ({});").unwrap();
    }
    fs::write(code.join("skill.md"), "# Sample").unwrap();
}

fn with_plugins(count: usize, run: impl FnOnce(&Path, &Path)) {
    let parent = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let location = crate::workspaces::create(parent.path(), "Sample").unwrap();
    let root = Path::new(&location.handle);
    let profile = parent.path().join("profile");
    fs::create_dir(&profile).unwrap();
    let _activation = DeviceActivation::prepare(root, &profile).unwrap();
    for index in 0..count {
        let id = format!("sample-{index}");
        write_package(root, &id);
    }
    let mut revision = list(root).unwrap().revision;
    for index in 0..count {
        revision =
            Some(set_enabled(root, &format!("sample-{index}"), true, revision.as_deref()).unwrap());
    }
    let listing = prepare(root).unwrap();
    assert_eq!(listing.plugins.len(), count);
    assert!(
        listing
            .plugins
            .iter()
            .all(|p| p.enabled && p.revision.is_some())
    );
    run(root, &profile);
}

fn capture_sources(root: &Path, catalog: &mut Catalog) {
    let listing = catalog.inspect(root).unwrap().unwrap();
    for entry in listing.plugins.into_iter().filter(|p| p.enabled) {
        let package = sources::PackageRevision {
            plugin_id: entry.id,
            incarnation: entry.incarnation,
            revision: entry.revision.unwrap(),
        };
        let source = catalog.source(&package).unwrap();
        std::hint::black_box(serde_json::to_value(source.as_ref()).unwrap());
    }
    assert_eq!(inspect_revision(root).unwrap(), listing.revision);
}

#[test]
fn warm_inventory_and_admission_reuse_sources_but_observe_disable() {
    with_plugins(8, |root, _| {
        let mut catalog = Catalog::default();
        HISTORY_OPENS.set(0);
        capture_sources(root, &mut catalog);
        assert_eq!(HISTORY_OPENS.get(), 8);
        HISTORY_OPENS.set(0);
        let revision = inspect_revision(root).unwrap().unwrap();
        for _ in 0..3 {
            assert!(catalog.unchanged(root, &revision).unwrap());
            capture_sources(root, &mut catalog);
        }
        assert_eq!(HISTORY_OPENS.get(), 0);
        let before = catalog
            .active_revisions(root, "sample-0", |_| false)
            .unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(HISTORY_OPENS.get(), 0);
        let cold = Catalog::default()
            .active_revisions(root, "sample-0", |_| false)
            .unwrap();
        assert_eq!(cold, before);
        assert_eq!(HISTORY_OPENS.get(), 1);
        set_enabled(root, "sample-0", false, Some(&revision)).unwrap();
        assert!(!catalog.unchanged(root, &revision).unwrap());
        HISTORY_OPENS.set(0);
        let changed = catalog.inspect(root).unwrap().unwrap();
        assert_ne!(changed.revision, Some(revision));
        assert!(!changed.plugins[0].enabled);
        assert!(
            catalog
                .active_revisions(root, "sample-0", |_| false)
                .is_err()
        );
        assert_eq!(HISTORY_OPENS.get(), 0);
    });
}

#[test]
fn admission_isolates_uninitialized_packages_without_writing_metadata() {
    with_plugins(1, |root, _| {
        let mut catalog = Catalog::default();
        capture_sources(root, &mut catalog);
        let before = catalog
            .active_revisions(root, "sample-0", |_| false)
            .unwrap();
        write_package(root, "new-plugin");

        assert_eq!(
            catalog
                .active_revisions(root, "sample-0", |_| false)
                .unwrap(),
            before
        );
        assert!(
            catalog
                .active_revisions(root, "new-plugin", |_| false)
                .is_err()
        );
        assert!(catalog.inspect(root).unwrap().is_none());
        assert!(!root.join(".situate/plugins/new-plugin/.runtime").exists());
    });
}

#[test]
fn a_group_switch_checks_evidence_once_and_reloads_only_the_changed_package() {
    with_plugins(4, |root, _| {
        let mut catalog = Catalog::default();
        capture_sources(root, &mut catalog);
        let before = inspect_revision(root).unwrap().unwrap();
        let id = "sample-0";
        let original = catalog.active_revisions(root, id, |_| false).unwrap();
        fs::write(
            root.join(".situate/plugins/sample-0/code/view.js"),
            "export default () => ({views:[]});",
        )
        .unwrap();
        let selected = [sources::snapshot(root, id).unwrap()];
        assert!(catalog.unchanged(root, &before).unwrap());
        let checked = publication::checked_closure(root, &selected).unwrap();
        let result = publication::publish(root, &selected, &checked, &[]).unwrap();
        assert_eq!(result.status, publication::PublicationStatus::Published);
        assert!(!catalog.unchanged(root, &before).unwrap());
        assert_ne!(
            catalog.active_revisions(root, id, |_| false).unwrap(),
            original
        );
        HISTORY_OPENS.set(0);
        publication::STATUS_READS.set(0);
        capture_sources(root, &mut catalog);
        assert_eq!(HISTORY_OPENS.get(), 1);
        assert_eq!(publication::STATUS_READS.get(), 1);
        assert_eq!(
            catalog.source(&selected[0]).unwrap().ui_entry.as_deref(),
            Some("export default () => ({views:[]});")
        );
        publication::STATUS_READS.set(0);
        let active = catalog.active_revisions(root, id, |_| false).unwrap();
        assert_eq!(active[id].as_deref(), Some(selected[0].revision.as_str()));
        assert_eq!(publication::STATUS_READS.get(), 1);
    });
}

#[test]
fn unchanged_revision_does_not_hide_conflicting_publication_evidence() {
    with_plugins(2, |root, _| {
        let id = "sample-0";
        let selected = [sources::snapshot(root, id).unwrap()];
        let checked = publication::checked_closure(root, &selected).unwrap();
        let published = publication::publish(root, &selected, &checked, &[]).unwrap();
        assert_eq!(published.status, publication::PublicationStatus::Published);
        let mut catalog = Catalog::default();
        capture_sources(root, &mut catalog);
        let revision = inspect_revision(root).unwrap().unwrap();
        assert!(catalog.unchanged(root, &revision).unwrap());

        let activation = device_activation::local_root(root).unwrap().unwrap();
        let incarnation = folder::incarnation(root, id).unwrap();
        let owner = device_activation::owner(&activation, id, &incarnation, false)
            .unwrap()
            .unwrap();
        let filename = format!("plugin-publication-{}.json", published.attempt);
        let pending = json!({"attempt":published.attempt,"status":"outcomeUnknown"});
        owner.write(filename, pending.to_string()).unwrap();

        assert_eq!(inspect_revision(root).unwrap().as_ref(), Some(&revision));
        assert!(!catalog.unchanged(root, &revision).unwrap());
        assert_eq!(
            catalog.active_revisions(root, "sample-1", |_| false),
            Err("native.plugins.stateOutcomeUnknown".into())
        );
        write_package(root, "new-plugin");
        assert_eq!(
            catalog.active_revisions(root, "sample-1", |_| false),
            Err("native.plugins.stateOutcomeUnknown".into())
        );
    });
}

fn median(mut run: impl FnMut()) -> Duration {
    run();
    let mut samples = [Duration::ZERO; 21];
    for sample in &mut samples {
        let start = Instant::now();
        run();
        *sample = start.elapsed();
    }
    samples.sort_unstable();
    samples[10]
}

fn admission(root: &Path, catalog: &Catalog, requests: usize) {
    for _ in 0..=requests {
        let active = catalog
            .active_revisions(root, "sample-0", |_| false)
            .unwrap();
        assert_eq!(active.len(), 1);
        for id in active.keys() {
            folder::incarnation(root, id).unwrap();
        }
    }
}

fn action_receipts(store: &action_store::Store) {
    let success = json!({"success":true,"uncertain":false});
    let mut record = store
        .create(
            &uuid::Uuid::new_v4().to_string(),
            &"a".repeat(64),
            "sample-0",
            1,
            "update",
        )
        .unwrap();
    record.buffer_local_read(success.clone()).unwrap();
    record = record.observe_host(success.clone()).unwrap();
    store.save(&record).unwrap();
    record.buffer_local_read(success).unwrap();
    store
        .save(
            &record
                .terminal(action_store::Status::Completed, false)
                .unwrap(),
        )
        .unwrap();
}

#[test]
#[ignore = "local release profile; timings depend on filesystem and machine load"]
fn plugin_runtime_profile() {
    for count in [1, 8, 16, 32, 64] {
        with_plugins(count, |root, profile| {
            let mut catalog = Catalog::default();
            let cold = median(|| capture_sources(root, &mut Catalog::default()));
            let inspect = median(|| {
                catalog.inspect(root).unwrap().unwrap();
            });
            let revision = inspect_revision(root).unwrap().unwrap();
            let poll = median(|| assert!(catalog.unchanged(root, &revision).unwrap()));
            let capture = median(|| capture_sources(root, &mut catalog));
            let access = [0, 2, 3, 4].map(|n| median(|| admission(root, &catalog, n)));
            let store = action_store::Store::new(profile.join("actions"));
            let receipts = median(|| action_receipts(&store));
            println!(
                "plugins={count} cold_capture={cold:?} inventory={inspect:?} unchanged={poll:?} warm_capture={capture:?} admission_0_2_3_4={access:?} read_write_read_receipts={receipts:?}"
            );
        });
    }
}
