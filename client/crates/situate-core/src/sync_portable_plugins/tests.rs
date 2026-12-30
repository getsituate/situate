use super::*;
use crate::plugins::{self, drafts, runtime, sources, storage};
use serde_json::{Value, json};
use std::fs;

#[path = "tests/git.rs"]
mod git;
#[path = "tests/shared.rs"]
mod shared;
#[path = "tests/workspace.rs"]
mod workspace;

const ID: &str = "sample";
const DRAFT: &str = "1a2b3c4d-1111-4111-8111-111111111111";
const ATTEMPT: &str = "1a2b3c4d-2222-4222-8222-222222222222";
const MANIFEST: &str = "{\n  \"description\":\"Synthetic plugin\",\n  \"id\":\"sample\", \"schemaVersion\":3, \"name\":\"Sample\",\n  \"skills\": [\"SKILL.md\"]\n}\n";
const STATE: &str = "runtime-state.json";

fn plan_step<'a>(
    root: &Path,
    original: &'a [u8],
    base: &[u8],
    incoming: &[u8],
    private: &'a Path,
) -> io::Result<Option<PluginStep<'a>>> {
    let db = git2::Odb::new().unwrap();
    db.add_new_mempack_backend(1).unwrap();
    let repo = git2::Repository::from_odb(db).unwrap();
    let base = (base != original)
        .then(|| write_git_tree(&repo, base))
        .transpose()?;
    let tree = write_git_tree(&repo, incoming)?;
    plan_portable_step(root, original, &repo, base, tree, incoming, private)
}

impl StagedPlugins {
    fn plan_portable_step<'a>(
        &'a self,
        root: &Path,
        original: &'a [u8],
        base: &[u8],
    ) -> io::Result<Option<PluginStep<'a>>> {
        plan_step(
            root,
            original,
            base,
            &encode(self.records.as_ref().unwrap())?,
            self.path(),
        )
    }
}

fn temp() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

fn workspace() -> tempfile::TempDir {
    let root = temp();
    fs::create_dir(root.path().join(".situate")).unwrap();
    root
}

fn source(root: &Path) -> sources::PackageRevision {
    sources::create(root, ID).unwrap();
    sources::write(root, ID, "plugin.json", MANIFEST, None).unwrap();
    sources::write(root, ID, "SKILL.md", "Before\n", None).unwrap();
    sources::snapshot(root, ID).unwrap()
}

fn activation_record(package: &sources::PackageRevision) -> Vec<u8> {
    format!("{{\n \"publication\":\"{ATTEMPT}\", \"generation\":\"{DRAFT}\",\n \"version\":1, \"plugins\":[{{\"id\":\"{ID}\",\"incarnation\":\"{}\",\"enabled\":true,\"revision\":\"{}\"}}]\n}}\n", package.incarnation.as_ref().unwrap(), package.revision).into_bytes()
}

fn fork_sources() -> (
    tempfile::TempDir,
    tempfile::TempDir,
    sources::PackageRevision,
) {
    let local = workspace();
    let incoming = workspace();
    let base = source(local.path());
    let stage = temp();
    let copy = reconstruct(&capture(local.path()).unwrap(), stage.path()).unwrap();
    fs::rename(
        copy.path().join("plugins"),
        incoming.path().join(".situate/plugins"),
    )
    .unwrap();
    (local, incoming, base)
}

fn edit_source(root: &Path, text: &str) -> sources::PackageRevision {
    let old = sources::read(root, ID, "SKILL.md").unwrap();
    sources::write(root, ID, "SKILL.md", text, Some(&old.revision)).unwrap();
    sources::snapshot(root, ID).unwrap()
}

#[test]
fn first_receive_installs_only_the_selected_package_and_its_history() {
    let parent = temp();
    let location = crate::workspaces::create(parent.path(), "Garden").unwrap();
    let root = Path::new(&location.handle);
    let remote = workspace();
    source(remote.path());
    drafts::create(remote.path(), DRAFT, "second").unwrap();
    drafts::write(remote.path(), DRAFT, "notes.md", "Later", None).unwrap();
    let private = temp();
    let base = capture_portable(root).unwrap();
    assert!(!root.join(".situate/plugins").exists());
    let incoming = capture_portable(remote.path()).unwrap();
    let pending = plan_step(root, &base, &base, &incoming, private.path())
        .unwrap()
        .unwrap();
    let package = pending.change.stage.path().join("plugins/sample");
    fs::write(package.join("code/SKILL.md"), "changed after verification").unwrap();
    assert_eq!(
        pending.change.install(root).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(!package.exists());
    assert_eq!(capture_portable(root).unwrap(), base);
    for (id, complete) in [(ID, false), ("second", true)] {
        let before = capture_portable(root).unwrap();
        let step = plan_step(root, &before, &base, &incoming, private.path())
            .unwrap()
            .unwrap();
        assert_eq!(fs::read_dir(private.path()).unwrap().count(), 1);
        assert_eq!(step.change.id(), id);
        assert_eq!(step.complete, complete);
        let packages = step.change.stage.path().join("plugins");
        assert!(packages.join(id).is_dir());
        assert_eq!(fs::read_dir(&packages).unwrap().count(), 1);
        let area = if id == ID {
            packages.join(id)
        } else {
            packages.join(format!("{id}/drafts/{DRAFT}"))
        };
        assert!(!area.join(".situate/history.git").exists());
        step.change.install(root).unwrap();
        assert_eq!(fs::read_dir(private.path()).unwrap().count(), 0);
        assert_eq!(root.join(".situate/plugins/second").exists(), complete);
        assert_eq!(capture_portable(root).unwrap(), step.postimage);
    }
    assert_eq!(capture_portable(root).unwrap(), incoming);
    assert_eq!(drafts::read(root, DRAFT, "notes.md").unwrap().text, "Later");
    assert!(
        !root
            .join(format!(
                ".situate/plugins/second/drafts/{DRAFT}/.situate/history.git"
            ))
            .exists()
    );
}

#[test]
fn draft_only_conflicts_preserve_both_edits_and_respect_deletion() {
    let remote = workspace();
    drafts::create(remote.path(), DRAFT, ID).unwrap();
    drafts::write(remote.path(), DRAFT, "plugin.json", MANIFEST, None).unwrap();
    drafts::write(remote.path(), DRAFT, "SKILL.md", "In progress", None).unwrap();
    drafts::validate(remote.path(), DRAFT).unwrap();
    drafts::write(remote.path(), DRAFT, "notes.md", "Before", None).unwrap();
    let base = capture_portable(remote.path()).unwrap();
    let previous = drafts::read(remote.path(), DRAFT, "notes.md").unwrap();
    drafts::write(
        remote.path(),
        DRAFT,
        "notes.md",
        "Remote",
        Some(&previous.revision),
    )
    .unwrap();
    let incoming = capture_portable(remote.path()).unwrap();
    let private = temp();
    let mut saved = Vec::new();
    for deleted in [false, true] {
        let local = workspace();
        let root = local.path();
        if !deleted {
            let copy = reconstruct(&base, private.path()).unwrap();
            fs::rename(copy.path().join("plugins"), root.join(".situate/plugins")).unwrap();
            drafts::write(root, DRAFT, "notes.md", "Local", Some(&previous.revision)).unwrap();
        }
        let stage = reconstruct(&incoming, private.path()).unwrap();
        let before = capture_portable(root).unwrap();
        let step = stage
            .plan_portable_step(root, &before, &base)
            .unwrap()
            .unwrap();
        let id = step.change.id().to_owned();
        let recovered = step.change.copied_drafts();
        assert!(id.starts_with("sample-conflict-"));
        assert!(step.complete);
        step.change.install(root).unwrap();
        let after = capture_portable(root).unwrap();
        assert_eq!(after, step.postimage);
        assert!(
            stage
                .plan_portable_step(root, &after, &base)
                .unwrap()
                .is_none()
        );
        let drafts = drafts::list(root).unwrap();
        assert_eq!(drafts.len(), if deleted { 1 } else { 2 });
        let copy = drafts.iter().find(|d| d.id != DRAFT).unwrap();
        assert_eq!(copy.info.as_ref().unwrap().plugin_id, id);
        assert_eq!(recovered, [(copy.id.clone(), "Sample".to_owned())]);
        assert_eq!(drafts::validate(root, &copy.id).unwrap().id, id);
        assert_eq!(
            plugins::activation::snapshot(root, &copy.id)
                .unwrap()
                .manifest()
                .id,
            id
        );
        assert_eq!(
            drafts::read(root, &copy.id, "notes.md").unwrap().text,
            "Remote"
        );
        assert!(
            !root
                .join(".situate/plugins")
                .join(&id)
                .join("code")
                .exists()
        );
        assert_eq!(root.join(".situate/plugins/sample").exists(), !deleted);
        if !deleted {
            assert_eq!(drafts::read(root, DRAFT, "notes.md").unwrap().text, "Local");
        }
        let original = drafts::read(root, &copy.id, "notes.md").unwrap();
        drafts::write(
            root,
            &copy.id,
            "notes.md",
            "Edited",
            Some(&original.revision),
        )
        .unwrap();
        let edited = capture_portable(root).unwrap();
        assert!(
            stage
                .plan_portable_step(root, &edited, &base)
                .unwrap()
                .is_none()
        );
        saved.push((id, copy.id.clone()));
    }
    assert_eq!(saved[0], saved[1]);
}

#[cfg(any(target_vendor = "apple", windows))]
#[test]
fn a_new_publication_advances_a_partially_received_source_without_a_copy() {
    let (local, remote, _) = fork_sources();
    let root = local.path();
    let base = capture_portable(root).unwrap();
    let private = temp();
    drafts::create(remote.path(), DRAFT, "second").unwrap();
    let first = edit_source(remote.path(), "First");
    let incoming = capture_portable(remote.path()).unwrap();
    let stage = reconstruct(&incoming, private.path()).unwrap();
    let step = stage
        .plan_portable_step(root, &base, &base)
        .unwrap()
        .unwrap();
    assert_eq!(step.change.id(), ID);
    assert!(!step.complete);
    step.change.install(root).unwrap();
    assert_eq!(sources::head(root, ID).unwrap(), first);

    let second = edit_source(remote.path(), "Second");
    let incoming = capture_portable(remote.path()).unwrap();
    for complete in [false, true] {
        let stage = reconstruct(&incoming, private.path()).unwrap();
        let before = capture_portable(root).unwrap();
        let step = stage
            .plan_portable_step(root, &before, &base)
            .unwrap()
            .unwrap();
        assert!(
            matches!(step.change.id(), ID | "second"),
            "unexpected copy: {}",
            step.change.id()
        );
        assert_eq!(step.complete, complete);
        step.change.install(root).unwrap();
        assert_eq!(capture_portable(root).unwrap(), step.postimage);
    }
    assert_eq!(sources::head(root, ID).unwrap(), second);
    assert_eq!(capture_portable(root).unwrap(), incoming);
    // The first publication must not fork or rewind the newer source.
    assert!(
        stage
            .plan_portable_step(root, &incoming, &base)
            .unwrap()
            .is_none()
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn steps_install_independent_packages_and_never_resurrect_a_local_deletion() {
    let (local, remote, _) = fork_sources();
    let base = capture_portable(local.path()).unwrap();
    edit_source(remote.path(), "Remote");
    for id in ["second", "third"] {
        sources::create(remote.path(), id).unwrap();
        sources::write(
            remote.path(),
            id,
            "plugin.json",
            &MANIFEST.replace(ID, id),
            None,
        )
        .unwrap();
        sources::write(remote.path(), id, "SKILL.md", "Example", None).unwrap();
        sources::snapshot(remote.path(), id).unwrap();
    }
    fs::remove_dir_all(local.path().join(".situate/plugins/sample")).unwrap();
    let incoming = capture_portable(remote.path()).unwrap();
    let private = temp();
    for id in ["second", "third"] {
        let staged = reconstruct(&incoming, private.path()).unwrap();
        let before = capture_portable(local.path()).unwrap();
        let plan = staged
            .plan_portable_step(local.path(), &before, &base)
            .unwrap()
            .unwrap();
        assert_eq!(plan.change.id(), id);
        assert!(!plan.complete);
        plan.change.install(local.path()).unwrap();
        assert_eq!(plan.postimage, capture_portable(local.path()).unwrap());
        assert_eq!(
            sources::head(local.path(), id).unwrap(),
            sources::head(remote.path(), id).unwrap()
        );
    }
    let before = capture_portable(local.path()).unwrap();
    let stage = reconstruct(&incoming, private.path()).unwrap();
    let plan = stage
        .plan_portable_step(local.path(), &before, &base)
        .unwrap()
        .unwrap();
    assert!(plan.complete);
    let id = plan.change.id().to_owned();
    assert!(id.starts_with("sample-conflict-"));
    plan.change.install(local.path()).unwrap();
    assert!(!local.path().join(".situate/plugins/sample").exists());
    assert_eq!(
        sources::read(local.path(), &id, "SKILL.md").unwrap().text,
        "Remote"
    );
    let after = capture_portable(local.path()).unwrap();
    assert_eq!(after, plan.postimage);
    assert!(
        stage
            .plan_portable_step(local.path(), &after, &base)
            .unwrap()
            .is_none()
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn concurrent_configuration_keeps_a_disabled_editable_copy_without_device_access() {
    let (local, remote, _) = fork_sources();
    let data = temp();
    let _activation =
        plugins::device_activation::DeviceActivation::prepare(local.path(), data.path()).unwrap();
    let base = capture_portable(local.path()).unwrap();
    for (root, value) in [(local.path(), "left"), (remote.path(), "right")] {
        storage::write(root, ID, storage::Area::Config, "settings.txt", value, None).unwrap();
    }
    let published = sources::head(remote.path(), ID).unwrap();
    plugins::device_setup::share_selection(remote.path(), &published).unwrap();
    let listing = runtime::list(local.path()).unwrap();
    runtime::set_enabled(local.path(), ID, true, listing.revision.as_deref()).unwrap();
    runtime::prepare(local.path()).unwrap();
    let private = temp();
    let incoming = capture_portable(remote.path()).unwrap();
    let stage = reconstruct(&incoming, private.path()).unwrap();
    let before = capture_portable(local.path()).unwrap();
    let plan = stage
        .plan_portable_step(local.path(), &before, &base)
        .unwrap()
        .unwrap();
    let id = plan.change.id().to_owned();
    assert_eq!(plan.change.copy_name().as_deref(), Some("Sample"));
    let packages = plan.change.stage.path().join("plugins");
    assert!(packages.join(&id).is_dir());
    assert!(!packages.join(ID).exists());
    assert!(plan.complete);
    let retry = stage
        .plan_portable_step(local.path(), &before, &base)
        .unwrap()
        .unwrap();
    assert_eq!(plan.postimage, retry.postimage);
    plan.change.install(local.path()).unwrap();
    assert!(retry.change.install(local.path()).is_err());
    let after = capture_portable(local.path()).unwrap();
    assert_eq!(plan.postimage, after);
    assert!(
        stage
            .plan_portable_step(local.path(), &after, &base)
            .unwrap()
            .is_none()
    );
    let repo = git2::Repository::init_bare(private.path().join("projection.git")).unwrap();
    let (tree, parents) = write_workspace_tree(&repo, &after).unwrap();
    assert_eq!(read_workspace_tree(&repo, tree, &parents).unwrap(), after);
    let listing = runtime::list(local.path()).unwrap();
    let original = listing.plugins.iter().find(|p| p.id == ID).unwrap();
    let copy = listing.plugins.iter().find(|p| p.id == id).unwrap();
    assert!(original.enabled && !copy.enabled && copy.error.is_none());
    assert_ne!(original.incarnation, copy.incarnation);
    assert!(
        plugins::device_setup::suggested_revision(local.path(), &id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        storage::read(local.path(), ID, storage::Area::Config, "settings.txt")
            .unwrap()
            .text,
        "left"
    );
    assert_eq!(
        storage::read(local.path(), &id, storage::Area::Config, "settings.txt")
            .unwrap()
            .text,
        "right"
    );
    let file = sources::read(local.path(), &id, "SKILL.md").unwrap();
    sources::write(local.path(), &id, "SKILL.md", "New", Some(&file.revision)).unwrap();
    assert_eq!(
        sources::read(local.path(), ID, "SKILL.md").unwrap().text,
        "Before\n"
    );
    sources::snapshot(local.path(), &id).unwrap();
    storage::write(
        local.path(),
        &id,
        storage::Area::Data,
        "later",
        "Mine",
        None,
    )
    .unwrap();
    let edited = capture_portable(local.path()).unwrap();
    assert!(
        stage
            .plan_portable_step(local.path(), &edited, &base)
            .unwrap()
            .is_none()
    );
    let identity = local
        .path()
        .join(".situate/plugins")
        .join(&id)
        .join(".runtime/identity");
    let known = fs::read(&identity).unwrap();
    fs::write(&identity, uuid::Uuid::new_v4().to_string()).unwrap();
    let unrelated = capture_portable(local.path()).unwrap();
    assert!(
        matches!(stage.plan_portable_step(local.path(), &unrelated, &base),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists)
    );
    fs::write(identity, known).unwrap();
    runtime::uninstall(local.path(), &id, listing.revision.as_deref()).unwrap();
    assert!(runtime::list(local.path()).unwrap().plugins[0].enabled);
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn independent_plugin_trees_converge_without_forking_or_rewriting_history() {
    let (left, right, _) = fork_sources();
    drafts::create(left.path(), ATTEMPT, "unrelated").unwrap();
    let private = temp();
    let baseline = reconstruct(&capture_portable(left.path()).unwrap(), private.path()).unwrap();
    fs::rename(
        baseline.path().join("plugins/unrelated"),
        right.path().join(".situate/plugins/unrelated"),
    )
    .unwrap();
    let base = capture_portable(left.path()).unwrap();
    let successor = edit_source(left.path(), "Edited source");
    drafts::create(right.path(), DRAFT, ID).unwrap();
    drafts::write(right.path(), DRAFT, "later.md", "In progress", None).unwrap();
    storage::write(
        right.path(),
        ID,
        storage::Area::Config,
        "folder",
        "Inbox",
        None,
    )
    .unwrap();
    let old_left = capture_portable(left.path()).unwrap();
    let old_right = capture_portable(right.path()).unwrap();
    let private = temp();
    for (root, original, peer) in [
        (left.path(), &old_left, &old_right),
        (right.path(), &old_right, &old_left),
    ] {
        let stage = reconstruct(peer, private.path()).unwrap();
        let step = stage
            .plan_portable_step(root, original, &base)
            .unwrap()
            .unwrap();
        assert_eq!(step.change.id(), ID);
        assert!(step.complete);
        assert!(!step.change.stage.path().join("plugins/unrelated").exists());
        step.change.install(root).unwrap();
        let after = capture_portable(root).unwrap();
        assert_eq!(after, step.postimage);
        assert_eq!(sources::head(root, ID).unwrap(), successor);
        assert_eq!(
            drafts::read(root, DRAFT, "later.md").unwrap().text,
            "In progress"
        );
        assert_eq!(
            storage::read(root, ID, storage::Area::Config, "folder")
                .unwrap()
                .text,
            "Inbox"
        );
        assert!(
            stage
                .plan_portable_step(root, &after, &base)
                .unwrap()
                .is_none()
        );
    }
    let merged = capture_portable(left.path()).unwrap();
    assert_eq!(merged, capture_portable(right.path()).unwrap());
    assert_eq!(git::round_trip(&merged), merged);
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn unchanged_local_configuration_adopts_the_peers_settings_without_copying_code() {
    let (local, remote, _) = fork_sources();
    let base = capture_portable(local.path()).unwrap();
    storage::write(
        remote.path(),
        ID,
        storage::Area::Config,
        "settings.txt",
        "new",
        None,
    )
    .unwrap();
    let private = temp();
    let incoming = capture_portable(remote.path()).unwrap();
    let stage = reconstruct(&incoming, private.path()).unwrap();
    let step = stage
        .plan_portable_step(local.path(), &base, &base)
        .unwrap()
        .unwrap();
    assert_eq!(step.change.id(), ID);
    assert_eq!(step.postimage, incoming);
    step.change.install(local.path()).unwrap();
    assert_eq!(capture_portable(local.path()).unwrap(), incoming);
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn incoming_deletion_waits_for_a_verified_copy_of_local_edits() {
    let (local, remote, _) = fork_sources();
    let base = capture_portable(local.path()).unwrap();
    edit_source(local.path(), "Mine");
    fs::remove_dir_all(remote.path().join(".situate/plugins/sample")).unwrap();
    let private = temp();
    let stage = reconstruct(&capture_portable(remote.path()).unwrap(), private.path()).unwrap();
    let before = capture_portable(local.path()).unwrap();
    let plan = stage
        .plan_portable_step(local.path(), &before, &base)
        .unwrap()
        .unwrap();
    let id = plan.change.id().to_owned();
    assert!(!plan.complete);
    plan.change.install(local.path()).unwrap();
    assert_eq!(
        sources::read(local.path(), ID, "SKILL.md").unwrap().text,
        "Mine"
    );
    let after = capture_portable(local.path()).unwrap();
    let plan = stage
        .plan_portable_step(local.path(), &after, &base)
        .unwrap()
        .unwrap();
    assert!(plan.complete);
    plan.change.install(local.path()).unwrap();
    assert_eq!(capture_portable(local.path()).unwrap(), plan.postimage);
    assert!(!local.path().join(".situate/plugins/sample").exists());
    assert_eq!(
        sources::read(local.path(), &id, "SKILL.md").unwrap().text,
        "Mine"
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_draft_after_publication_syncs_without_becoming_the_suggested_revision() {
    let (local, remote, _) = fork_sources();
    let published = edit_source(remote.path(), "Published");
    plugins::device_setup::share_selection(remote.path(), &published).unwrap();
    let draft = edit_source(remote.path(), "Draft");
    let before = capture_portable(local.path()).unwrap();
    let incoming = capture_portable(remote.path()).unwrap();
    let stage = temp();
    let staged = reconstruct(&incoming, stage.path()).unwrap();
    staged
        .plan_portable_change(local.path(), &before)
        .unwrap()
        .unwrap()
        .install(local.path())
        .unwrap();
    assert_eq!(sources::head(local.path(), ID).unwrap(), draft);
    assert!(plugins::device_setup::suggested(local.path(), &published).unwrap());
    assert!(!plugins::device_setup::suggested(local.path(), &draft).unwrap());
    assert!(!runtime::list(local.path()).unwrap().plugins[0].enabled);
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_source_update_with_settings_requires_the_unchanged_package_baseline() {
    let (local, remote, _) = fork_sources();
    let stage = temp();
    for description in ["Second", "Third"] {
        let next = edit_source(remote.path(), description);
        plugins::device_setup::share_selection(remote.path(), &next).unwrap();
        let before = capture_portable(local.path()).unwrap();
        let incoming = capture_portable(remote.path()).unwrap();
        let staged = reconstruct(&incoming, stage.path()).unwrap();
        staged
            .plan_portable_change(local.path(), &before)
            .unwrap()
            .unwrap()
            .install(local.path())
            .unwrap();
        assert_eq!(capture_portable(local.path()).unwrap(), incoming);
        assert!(plugins::device_setup::suggested(local.path(), &next).unwrap());
        assert!(!runtime::list(local.path()).unwrap().plugins[0].enabled);
    }
    let next = edit_source(remote.path(), "Other");
    plugins::device_setup::share_selection(remote.path(), &next).unwrap();
    storage::write(
        remote.path(),
        ID,
        storage::Area::Config,
        "preferences.txt",
        "unrelated",
        None,
    )
    .unwrap();
    let incoming = capture_portable(remote.path()).unwrap();
    let staged = reconstruct(&incoming, stage.path()).unwrap();
    let before = capture_portable(local.path()).unwrap();
    assert!(
        staged
            .plan_portable_change(local.path(), &before)
            .unwrap()
            .is_none()
    );
    let step = staged
        .plan_portable_step(local.path(), &before, &before)
        .unwrap()
        .unwrap();
    assert_eq!(step.change.id(), ID);
    assert_eq!(step.postimage, incoming);
    step.change.install(local.path()).unwrap();
    assert_eq!(capture_portable(local.path()).unwrap(), incoming);
    assert!(plugins::device_setup::suggested(local.path(), &next).unwrap());
    assert!(!runtime::list(local.path()).unwrap().plugins[0].enabled);
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn an_update_cannot_replace_live_settings_even_if_enabled_after_planning() {
    let (local, remote, base) = fork_sources();
    let data = temp();
    let _activation =
        plugins::device_activation::DeviceActivation::prepare(local.path(), data.path()).unwrap();
    let before = capture_portable(local.path()).unwrap();
    let next = edit_source(remote.path(), "Needs new settings");
    plugins::device_setup::share_selection(remote.path(), &next).unwrap();
    storage::write(
        remote.path(),
        ID,
        storage::Area::Config,
        "preferences.txt",
        "new",
        None,
    )
    .unwrap();
    let stage = temp();
    let incoming = reconstruct(&capture_portable(remote.path()).unwrap(), stage.path()).unwrap();
    let plan = || {
        incoming
            .plan_portable_step(local.path(), &before, &before)
            .unwrap()
    };
    let step = plan().unwrap();
    let listing = runtime::list(local.path()).unwrap();
    runtime::set_enabled(local.path(), ID, true, listing.revision.as_deref()).unwrap();
    runtime::prepare(local.path()).unwrap();
    assert!(plan().is_none());
    assert_eq!(
        step.change.install(local.path()).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(capture_portable(local.path()).unwrap(), before);
    assert_eq!(sources::head(local.path(), ID).unwrap(), base);
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_portable_successor_does_not_replace_a_locally_running_revision() {
    let (local, remote, base) = fork_sources();
    let data = temp();
    let _activation =
        plugins::device_activation::DeviceActivation::prepare(local.path(), data.path()).unwrap();
    let next = edit_source(remote.path(), "Revised notes\n");
    let stage = temp();
    let staged = reconstruct(&capture_portable(remote.path()).unwrap(), stage.path()).unwrap();
    let before = capture_portable(local.path()).unwrap();
    assert!(!runtime::list(local.path()).unwrap().plugins[0].enabled);
    assert!(
        staged
            .plan_portable_change(local.path(), &before)
            .unwrap()
            .is_some()
    );

    let listing = runtime::list(local.path()).unwrap();
    runtime::set_enabled(local.path(), ID, true, listing.revision.as_deref()).unwrap();
    assert!(
        staged
            .plan_portable_step(local.path(), &before, &before)
            .unwrap()
            .is_none()
    );
    runtime::prepare(local.path()).unwrap();
    assert_eq!(capture_portable(local.path()).unwrap(), before);
    assert!(
        staged
            .plan_portable_change(local.path(), &before)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        runtime::load(local.path(), ID).unwrap().skills[0].text,
        "Before\n"
    );
    assert_eq!(sources::head(local.path(), ID).unwrap(), base);
    assert_ne!(base.revision, next.revision);
    let step = staged
        .plan_portable_step(local.path(), &before, &before)
        .unwrap()
        .unwrap();
    step.change.install(local.path()).unwrap();
    assert_eq!(sources::head(local.path(), ID).unwrap(), next);
    assert_eq!(
        runtime::load(local.path(), ID).unwrap().skills[0].text,
        "Before\n"
    );
    let listing = runtime::list(local.path()).unwrap();
    assert!(plugins::device_setup::offer(local.path(), &listing.plugins[0]).is_none());
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_published_update_survives_reopen_without_switching_the_running_revision() {
    use plugins::{device_activation::DeviceActivation, device_setup, publication};
    let (local, remote, base) = fork_sources();
    let data = temp();
    let activation = DeviceActivation::prepare(local.path(), data.path()).unwrap();
    let listing = runtime::list(local.path()).unwrap();
    runtime::set_enabled(local.path(), ID, true, listing.revision.as_deref()).unwrap();
    runtime::prepare(local.path()).unwrap();
    let original = capture_portable(local.path()).unwrap();
    let next = edit_source(remote.path(), "Published");
    device_setup::share_selection(remote.path(), &next).unwrap();
    let bytes = capture_portable(remote.path()).unwrap();
    let stage = temp();
    let incoming = reconstruct(&bytes, stage.path()).unwrap();
    let step = incoming
        .plan_portable_step(local.path(), &original, &original)
        .unwrap()
        .unwrap();
    assert!(step.complete);
    assert_eq!(step.postimage, bytes);
    step.change.install(local.path()).unwrap();
    assert_eq!(capture_portable(local.path()).unwrap(), bytes);
    drop(activation);
    let _reopened = DeviceActivation::prepare(local.path(), data.path()).unwrap();
    let listing = runtime::list(local.path()).unwrap();
    let active = &listing.plugins[0];
    assert!(active.enabled && !active.activation_pending);
    assert_eq!(active.revision.as_ref(), Some(&base.revision));
    assert_eq!(
        runtime::load(local.path(), ID).unwrap().skills[0].text,
        "Before\n"
    );
    assert_eq!(
        device_setup::offer(local.path(), active),
        Some(next.clone())
    );
    assert!(
        runtime::adopt(
            local.path(),
            &next,
            true,
            listing.revision.as_deref().unwrap()
        )
        .is_err()
    );
    let checked = publication::checked_closure(local.path(), std::slice::from_ref(&next)).unwrap();
    assert_eq!(
        sources::at_revision(local.path(), &next).unwrap().skills[0].text,
        "Published"
    );
    let switched =
        publication::publish(local.path(), std::slice::from_ref(&next), &checked, &[]).unwrap();
    assert_eq!(switched.status, publication::PublicationStatus::Published);
    assert_eq!(
        runtime::load(local.path(), ID).unwrap().skills[0].text,
        "Published"
    );
    assert!(
        device_setup::offer(
            local.path(),
            &runtime::list(local.path()).unwrap().plugins[0]
        )
        .is_none()
    );
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn an_inactive_plugin_adopts_a_successor_without_discarding_local_files() {
    let (local, remote, _) = fork_sources();
    let before = capture(local.path()).unwrap();
    edit_source(remote.path(), "Revised notes\n");
    let incoming = capture(remote.path()).unwrap();
    let staging = temp();
    let staged = reconstruct(&incoming, staging.path()).unwrap();
    let credentials = local
        .path()
        .join(".situate/plugins/sample/.runtime/credentials.json");
    fs::write(&credentials, b"local-only fixture").unwrap();
    let error = staged
        .plan_change(&before)
        .unwrap()
        .unwrap()
        .install(local.path())
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(fs::read(&credentials).unwrap(), b"local-only fixture");
    assert_eq!(
        sources::read(local.path(), ID, "SKILL.md").unwrap().text,
        "Before\n"
    );
    fs::remove_file(credentials).unwrap();

    let local_skill = local.path().join(".situate/plugins/sample/code/SKILL.md");
    fs::write(&local_skill, b"Edit not committed to plugin history\n").unwrap();
    assert!(
        staged
            .plan_change(&capture(local.path()).unwrap())
            .unwrap()
            .is_none()
    );
    fs::write(local_skill, b"Before\n").unwrap();
    staged
        .plan_change(&before)
        .unwrap()
        .unwrap()
        .install(local.path())
        .unwrap();
    assert_eq!(capture(local.path()).unwrap(), incoming);
    assert_eq!(
        sources::read(local.path(), ID, "SKILL.md").unwrap().text,
        "Revised notes\n"
    );
    assert!(!runtime::list(local.path()).unwrap().plugins[0].enabled);
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn source_update_preserves_writes_through_an_open_editor() {
    use std::io::Write as _;
    let (receiver, publisher, _) = fork_sources();
    let before = capture(receiver.path()).unwrap();
    edit_source(publisher.path(), "Remote notes\n");
    let incoming = capture(publisher.path()).unwrap();
    let staging = temp();
    let package = reconstruct(&incoming, staging.path()).unwrap();
    let local = receiver
        .path()
        .join(".situate/plugins/sample/code/SKILL.md");
    let mut editor = fs::OpenOptions::new().append(true).open(&local).unwrap();
    fs::write(local.with_file_name(".SKILL.md.swp"), b"unsaved").unwrap();
    let extra = package.path().join("plugins/sample/code/.SKILL.md.swp");
    fs::write(&extra, b"unexpected").unwrap();
    assert!(
        package
            .plan_change(&before)
            .unwrap()
            .unwrap()
            .install(receiver.path())
            .is_err()
    );
    fs::remove_file(extra).unwrap();

    let installed = package
        .plan_change(&before)
        .unwrap()
        .unwrap()
        .install(receiver.path());
    drop(package);
    editor.write_all(b"Late local edit\n").unwrap();
    editor.sync_all().unwrap();
    #[cfg(windows)]
    {
        assert_eq!(
            installed.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(fs::read(&local).unwrap(), b"Before\nLate local edit\n");
        assert_eq!(
            fs::read(local.with_file_name(".SKILL.md.swp")).unwrap(),
            b"unsaved"
        );
    }
    #[cfg(target_os = "macos")]
    {
        installed.unwrap();
        let recovery = receiver.path().join(".situate").join(SOURCE_RECOVERY);
        let entries: Vec<_> = fs::read_dir(recovery)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            fs::read(entries[0].join("code/SKILL.md")).unwrap(),
            b"Before\nLate local edit\n"
        );
        assert_eq!(
            fs::read(entries[0].join("code/.SKILL.md.swp")).unwrap(),
            b"unsaved"
        );
        assert_eq!(fs::read(local).unwrap(), b"Remote notes\n");
        assert_eq!(capture(receiver.path()).unwrap(), incoming);
        confirm_plugin_addition(receiver.path()).unwrap();
    }
}

#[test]
fn fork_proof_exposes_only_exact_source_commits_and_trees() {
    use git2::{Oid, Repository};

    let (local, incoming, base) = fork_sources();
    let left = edit_source(local.path(), "Left change\n");
    let right = edit_source(incoming.path(), "Right change\n");
    let left_export = capture(local.path()).unwrap();
    let right_export = capture(incoming.path()).unwrap();
    let revision = |root: &Path, revision: &str| {
        let repo = Repository::open_bare(root.join(".situate/plugins/sample/.situate/history.git"))
            .unwrap();
        let commit = Oid::from_str(revision).unwrap();
        let tree = repo.find_commit(commit).unwrap().tree_id();
        DetachedSourceRevision { commit, tree }
    };
    assert_eq!(
        detached_source_ancestry(&left_export, &right_export).unwrap(),
        vec![DetachedSourceAncestry {
            plugin_id: ID.into(),
            common: Oid::from_str(&base.revision).unwrap(),
            local: revision(local.path(), &left.revision),
            incoming: revision(incoming.path(), &right.revision),
        }]
    );
    assert_eq!(capture(local.path()).unwrap(), left_export);
    assert_eq!(capture(incoming.path()).unwrap(), right_export);
}

#[test]
fn source_metadata_does_not_infer_forks_from_updates_or_reused_package_ids() {
    let (local, incoming, _) = fork_sources();
    let base = capture(local.path()).unwrap();
    edit_source(incoming.path(), "Next\n");
    let next = capture(incoming.path()).unwrap();
    assert!(detached_source_ancestry(&base, &next).unwrap().is_empty());
    assert!(detached_source_ancestry(&next, &base).unwrap().is_empty());
    edit_source(local.path(), "Another edit\n");
    let local = capture(local.path()).unwrap();
    assert_eq!(detached_source_ancestry(&local, &next).unwrap().len(), 1);
    fs::write(
        incoming
            .path()
            .join(".situate/plugins/sample/.runtime/identity"),
        DRAFT,
    )
    .unwrap();
    let replacement = capture(incoming.path()).unwrap();
    assert!(
        detached_source_ancestry(&local, &replacement)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn requires_distinct_source_trees_and_two_valid_exports() {
    let (local, incoming, _) = fork_sources();
    edit_source(local.path(), "Left\n");
    edit_source(incoming.path(), "Right\n");
    let left = edit_source(local.path(), "Same result\n");
    let right = edit_source(incoming.path(), "Same result\n");
    assert_ne!(left.revision, right.revision);
    let local = capture(local.path()).unwrap();
    let incoming = capture(incoming.path()).unwrap();
    assert!(
        detached_source_ancestry(&local, &incoming)
            .unwrap()
            .is_empty()
    );
    let mut invalid: Value = serde_json::from_slice(&incoming).unwrap();
    invalid["records"].as_array_mut().unwrap().retain(|record| {
        !record["path"]
            .as_str()
            .unwrap()
            .ends_with("/refs/heads/main")
    });
    assert!(detached_source_ancestry(&local, &serde_json::to_vec(&invalid).unwrap()).is_err());
}

#[test]
fn release_shaped_storage_reopens_without_applying_activation() {
    let root = workspace();
    let original = source(root.path());
    let prior = sources::read(root.path(), ID, "SKILL.md").unwrap();
    sources::write(
        root.path(),
        ID,
        "SKILL.md",
        "After\n",
        Some(&prior.revision),
    )
    .unwrap();
    let latest = sources::snapshot(root.path(), ID).unwrap();
    assert_ne!(latest.revision, original.revision);
    let package = root.path().join(".situate/plugins/sample");
    let receipt_name = format!("plugin-publication-{ATTEMPT}.json");
    let receipt = format!("{{ \"status\": \"published\", \"attempt\": \"{ATTEMPT}\" }}\n");
    let state = activation_record(&original);
    fs::write(package.join(".runtime").join(STATE), &state).unwrap();
    fs::write(package.join(".runtime").join(&receipt_name), &receipt).unwrap();
    fs::write(package.join(".runtime/credential-migration"), b"complete").unwrap();
    fs::write(
        package.join(".runtime/credentials.json"),
        b"synthetic device envelope",
    )
    .unwrap();
    fs::write(
        root.path().join(".situate/layout.json"),
        b"synthetic device preferences",
    )
    .unwrap();
    storage::write(
        root.path(),
        ID,
        storage::Area::Config,
        "my settings.json",
        "{ \"amount\": 1 }\n",
        None,
    )
    .unwrap();
    storage::write(
        root.path(),
        ID,
        storage::Area::Data,
        "entries/start.txt",
        "first",
        None,
    )
    .unwrap();
    let before = storage::read(root.path(), ID, storage::Area::Data, "entries/start.txt").unwrap();
    storage::write(
        root.path(),
        ID,
        storage::Area::Data,
        "entries/start.txt",
        "second",
        Some(&before.revision),
    )
    .unwrap();
    drafts::create(root.path(), DRAFT, ID).unwrap();
    drafts::write(root.path(), DRAFT, "unfinished.js", "// retained\n", None).unwrap();
    let code = package.join("code");
    fs::write(code.join("SKILL.md"), b"Uncommitted\n").unwrap();
    fs::write(code.join("asset.bin"), [0, 0xff, 7]).unwrap();
    fs::create_dir(code.join("empty")).unwrap();

    let parent = temp();
    let original_bundle = capture(root.path()).unwrap();
    let portable = capture_portable(root.path()).unwrap();
    assert_ne!(portable, original_bundle);
    assert_eq!(portable_projection(&original_bundle).unwrap(), portable);
    assert_eq!(portable_projection(&portable).unwrap(), portable);
    let portable = git::round_trip(&portable);
    let portable_stage = reconstruct(&portable, parent.path()).unwrap();
    assert!(!portable_stage.path().join("activation").exists());
    let staged = reconstruct(&original_bundle, parent.path()).unwrap();
    let empty = capture(workspace().path()).unwrap();
    assert!(staged.plan_change(&empty).unwrap().is_none());
    let staged_package = staged.path().join("plugins/sample");
    assert!(!staged.path().join(".situate").exists());
    assert_eq!(
        fs::read(staged.path().join("activation/sample").join(STATE)).unwrap(),
        state
    );
    assert_eq!(
        fs::read_to_string(staged.path().join("activation/sample").join(&receipt_name)).unwrap(),
        receipt
    );
    assert!(!staged_package.join(".runtime").join(STATE).exists());
    assert!(!staged_package.join(".runtime/credentials.json").exists());
    assert!(
        !staged_package
            .join(".runtime/credential-migration")
            .exists()
    );
    assert_eq!(fs::read(code.join("SKILL.md")).unwrap(), b"Uncommitted\n");
    assert_eq!(
        fs::read(package.join(".runtime").join(STATE)).unwrap(),
        state
    );

    let reopened = workspace();
    fs::rename(
        staged.path().join("plugins"),
        reopened.path().join(".situate/plugins"),
    )
    .unwrap();
    assert_eq!(
        plugins::read_bytes(reopened.path(), ID, "plugin.json").unwrap(),
        MANIFEST.as_bytes()
    );
    assert_eq!(
        plugins::read_bytes(reopened.path(), ID, "asset.bin").unwrap(),
        [0, 0xff, 7]
    );
    assert!(
        reopened
            .path()
            .join(".situate/plugins/sample/code/empty")
            .is_dir()
    );
    assert_eq!(sources::head(reopened.path(), ID).unwrap(), latest);
    assert_eq!(
        sources::revision(reopened.path(), ID, "SKILL.md", &original.revision).unwrap(),
        b"Before\n"
    );
    assert_eq!(
        storage::read(
            reopened.path(),
            ID,
            storage::Area::Config,
            "my settings.json"
        )
        .unwrap()
        .text,
        "{ \"amount\": 1 }\n"
    );
    assert_eq!(
        storage::read(
            reopened.path(),
            ID,
            storage::Area::Data,
            "entries/start.txt"
        )
        .unwrap()
        .text,
        "second"
    );
    let data = reopened.path().join(".situate/plugins/sample/data");
    let history =
        crate::content::ContentStore::open_existing_history(&data, &data.join(".situate")).unwrap();
    let versions = history.file_history("entries/start.txt").unwrap();
    assert!(versions.len() >= 2);
    assert_eq!(
        drafts::read(reopened.path(), DRAFT, "unfinished.js")
            .unwrap()
            .text,
        "// retained\n"
    );
    assert!(!runtime::list(reopened.path()).unwrap().plugins[0].enabled);
    assert!(runtime::load(reopened.path(), ID).is_err());
    drop(history);
    let mut expected: Value = serde_json::from_slice(&original_bundle).unwrap();
    expected["records"].as_array_mut().unwrap().retain(|record| {
        !matches!(record["path"].as_str().unwrap().rsplit('/').next().unwrap(), name if name == STATE || name == receipt_name)
    });
    let restored: Value = serde_json::from_slice(&capture(reopened.path()).unwrap()).unwrap();
    assert!(
        restored == expected,
        "all staged package bytes must round-trip"
    );
    let stage_path = staged.path().to_owned();
    drop(staged);
    assert!(!stage_path.exists());
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_later_run_history_can_arrive_without_changing_the_device_schedule() {
    use crate::plugins::scheduling::store::{self, Progress, Run, Status, Stream};
    let (a, b, _) = fork_sources();
    let stream = Stream::scheduled(uuid::Uuid::new_v4());
    let epoch = uuid::Uuid::new_v4();
    let mut progress = Progress::default();
    let completed = |due| Run {
        due,
        status: Status::Completed,
        conversation: None,
    };
    progress.advance(epoch, completed(1));
    for root in [&a, &b] {
        store::save_progress(root.path(), ID, "daily", stream, &progress).unwrap();
    }
    let base = capture_portable(a.path()).unwrap();
    progress.advance(epoch, completed(2));
    store::save_progress(b.path(), ID, "daily", stream, &progress).unwrap();
    let incoming = git::round_trip(&capture_portable(b.path()).unwrap());
    let private = temp();
    let stage = reconstruct(&incoming, private.path()).unwrap();
    let step = stage
        .plan_portable_step(a.path(), &base, &base)
        .unwrap()
        .unwrap();
    assert!(step.complete);
    step.change.install(a.path()).unwrap();
    assert_eq!(
        store::progress(a.path(), ID, "daily", stream).unwrap(),
        progress
    );
    assert!(!runtime::list(a.path()).unwrap().plugins[0].enabled);
    assert!(store::devices(a.path()).unwrap().is_empty());
}

#[test]
fn schedules_and_run_history_reopen_without_copying_the_device_registry() {
    use crate::plugins::scheduling::{
        Action, CatchUp, Definition, Rule,
        store::{self, ActivationOrigin, Device, Progress, Run, Schedule, Status, Stream},
    };

    let root = workspace();
    let original = capture(root.path()).unwrap();
    let device = Device {
        id: uuid::Uuid::new_v4(),
        name: "Synthetic workstation".into(),
        fields: Default::default(),
    };
    store::register_device(root.path(), &device).unwrap();
    let roster = root.path().join(".situate/schedule-devices");
    let registered = roster.join(format!("{}.json", device.id));
    let before = fs::read(&registered).unwrap();

    crate::sync_portable_inventory::validate_workspace_inventory(root.path()).unwrap();
    let with_device = capture(root.path()).unwrap();
    assert_eq!(with_device, original);
    let staging = temp();
    let restored = reconstruct(&with_device, staging.path()).unwrap();
    assert!(restored.path().is_dir());
    assert!(!restored.path().join("schedule-devices").exists());

    let revision = source(root.path());
    let rule = Rule::Interval {
        start: 100,
        seconds: 60,
    };
    let epoch = uuid::Uuid::new_v4();
    let definition = Definition {
        id: "daily".into(),
        title: "Garden review".into(),
        description: String::new(),
        rule: rule.clone(),
        catch_up: CatchUp::Latest,
        allow_multiple_devices: false,
        action: Action::Agent {
            prompt: "Summarize the garden notes".into(),
        },
    };
    let selected = [(device.id, 100)].into_iter().collect();
    let schedule = Schedule {
        definition,
        rule,
        paused: false,
        withdrawn: false,
        selected,
        epoch,
    };
    let schedules = [("daily".into(), schedule)].into_iter().collect();
    store::save_schedules(root.path(), ID, &schedules).unwrap();
    store::remember_activation(
        root.path(),
        ID,
        &revision.revision,
        &ActivationOrigin {
            device: device.id,
            time_zone: Some("Etc/UTC".into()),
        },
    )
    .unwrap();
    let mut progress = Progress::default();
    for due in 1..=513 {
        progress.advance(
            epoch,
            Run {
                due,
                status: Status::Completed,
                conversation: Some("daily-review".into()),
            },
        );
    }
    let stream = Stream::scheduled(device.id);
    store::save_progress(root.path(), ID, "daily", stream, &progress).unwrap();
    let package = git::round_trip(&capture_portable(root.path()).unwrap());
    let restored = reconstruct(&package, staging.path()).unwrap();
    let target = workspace();
    restored
        .plan_change(&original)
        .unwrap()
        .unwrap()
        .install(target.path())
        .unwrap();
    assert!(!runtime::list(target.path()).unwrap().plugins[0].enabled);
    assert!(runtime::load(target.path(), ID).is_err());
    assert!(store::devices(target.path()).unwrap().is_empty());
    assert_eq!(store::schedules(target.path(), ID).unwrap(), schedules);
    assert_eq!(
        store::progress(target.path(), ID, "daily", stream).unwrap(),
        store::progress(root.path(), ID, "daily", stream).unwrap()
    );
    assert_eq!(capture(target.path()).unwrap(), package);
    assert_eq!(fs::read(registered).unwrap(), before);

    let other = workspace();
    source(other.path());
    let restored = reconstruct(&package, staging.path()).unwrap();
    let error = restored
        .plan_change(&original)
        .unwrap()
        .unwrap()
        .install(other.path())
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert!(store::schedules(other.path(), ID).unwrap().is_empty());

    let mut paused = schedules;
    paused.get_mut("daily").unwrap().set_paused(true, 200);
    store::save_schedules(root.path(), ID, &paused).unwrap();
    let changed = capture(root.path()).unwrap();
    let staged = reconstruct(&changed, staging.path()).unwrap();
    let credentials = target
        .path()
        .join(".situate/plugins/sample/.runtime/credentials.json");
    fs::write(&credentials, b"keep on receiver").unwrap();
    staged
        .plan_change(&package)
        .unwrap()
        .unwrap()
        .install(target.path())
        .unwrap();
    assert_eq!(store::schedules(target.path(), ID).unwrap(), paused);
    assert_eq!(fs::read(credentials).unwrap(), b"keep on receiver");
    assert!(!runtime::list(target.path()).unwrap().plugins[0].enabled);
    assert_eq!(capture(target.path()).unwrap(), changed);

    let runtime = root.path().join(".situate/plugins/sample/.runtime");
    let schedule_file = runtime.join("schedules.json");
    fs::write(&schedule_file, b"preserve").unwrap();
    assert!(capture(root.path()).is_err());
    assert_eq!(fs::read(&schedule_file).unwrap(), b"preserve");
}

#[test]
fn preserves_valid_migration_refs_and_requires_proof_before_omitting_a_retained_deletion() {
    let source_root = workspace();
    let base = source(source_root.path());
    let package = source_root.path().join(".situate/plugins/sample");
    let mut store = crate::content::ContentStore::open_existing_history(
        &package.join("code"),
        &package.join(".situate"),
    )
    .unwrap();
    let manifest = MANIFEST.replace("Synthetic plugin", "Revised description");
    let reference = format!("refs/situate/migrations/plugin-manifests/{}", base.revision);
    let migrated = store
        .retain_revision_edit(
            &base.revision,
            "plugin.json",
            manifest.as_bytes(),
            &reference,
        )
        .unwrap();
    store
        .create_text("retired.txt", "Previously part of the plugin")
        .unwrap();
    assert!(matches!(
        store.delete_entry("retired.txt").unwrap(),
        crate::content::OperationOutcome::Complete { .. }
    ));
    drop(store);
    let marker = source_root.path().join(".situate/plugins/sample/.situate");
    let local = fs::read_dir(&marker)
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| entry.file_name().to_string_lossy().starts_with("deleted-"))
        .unwrap();
    let bundle = git::round_trip(&capture_portable(source_root.path()).unwrap());
    let parent = temp();
    let restored = reconstruct(&bundle, parent.path()).unwrap();
    let receiving_marker = restored.path().join("plugins/sample/.situate");
    assert_eq!(
        fs::read_to_string(receiving_marker.join("history.git").join(&reference)).unwrap(),
        format!("{migrated}\n")
    );
    assert!(!receiving_marker.join(local.file_name()).exists());
    assert_eq!(
        fs::read(local.path()).unwrap(),
        b"Previously part of the plugin"
    );
    fs::write(local.path(), b"changed outside Situate").unwrap();
    assert!(capture(source_root.path()).is_err());
    assert_eq!(fs::read(local.path()).unwrap(), b"changed outside Situate");
    fs::write(local.path(), b"Previously part of the plugin").unwrap();
    fs::write(
        marker.join("history.git").join(&reference),
        format!("{}\n", base.revision),
    )
    .unwrap();
    assert!(capture(source_root.path()).is_err());
}

#[test]
fn leaves_unowned_workspace_siblings_and_system_files_out_of_the_plugin_export() {
    let root = workspace();
    source(root.path());
    let original = capture(root.path()).unwrap();
    let marker = root.path().join(".situate");
    let foreign = [
        "plugin-notes.txt",
        "plugins/README.txt",
        "plugins/sample/.DS_Store",
        "plugins/sample/code/.DS_Store",
    ];
    for name in foreign {
        fs::write(marker.join(name), "local only").unwrap();
    }
    assert_eq!(capture(root.path()).unwrap(), original);
    for name in foreign {
        assert_eq!(fs::read(marker.join(name)).unwrap(), b"local only");
    }
}

#[test]
fn unknown_or_interrupted_plugin_state_is_not_rewritten() {
    let root = workspace();
    let original = source(root.path());
    let package = root.path().join(".situate/plugins/sample");
    let mut state: Value = serde_json::from_slice(&activation_record(&original)).unwrap();
    state["futureField"] = json!({"value": 7});
    let bytes = serde_json::to_vec_pretty(&state).unwrap();
    let legacy = format!(
        r#"{{"version":1,"generation":"{DRAFT}","plugins":[{{"id":"{ID}","enabled":true,"revision":"{}"}}]}}"#,
        original.revision
    );
    for (path, raw) in [
        (package.join(".runtime").join(STATE), bytes.as_slice()),
        (
            package.join(".runtime/credential-migration"),
            b"pending".as_slice(),
        ),
        (
            root.path().join(".situate/plugin-state.json"),
            legacy.as_bytes(),
        ),
        (package.join("unknown-area"), b"keep"),
        (package.join("code/.env"), b"synthetic environment"),
        (
            package.join(".situate/history.git/objects/info/alternates"),
            b"/unavailable",
        ),
        (
            package.join(".situate/history.git/objects/pack/pack-unclassified.pack"),
            b"keep",
        ),
    ] {
        fs::write(&path, raw).unwrap();
        assert!(capture(root.path()).is_err(), "{}", path.display());
        assert_eq!(fs::read(&path).unwrap(), raw);
        fs::remove_file(path).unwrap();
    }
}

#[test]
fn rejects_unclassified_wire_entries_and_never_uses_workspace_as_staging() {
    let root = workspace();
    source(root.path());
    let good = capture(root.path()).unwrap();
    let staging = temp();
    assert!(reconstruct(&good, root.path()).is_err());
    for path in [
        "plugins/sample/code/../../escape",
        "plugins/sample/.runtime/credentials.json",
        "plugins/sample/config/unknown/.git/hooks/post-checkout",
    ] {
        let mut bundle: Value = serde_json::from_slice(&good).unwrap();
        bundle["records"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path":path,"bytes":[1]}));
        bundle["records"]
            .as_array_mut()
            .unwrap()
            .sort_by_cached_key(|record| record["path"].as_str().unwrap().to_owned());
        assert!(reconstruct(&serde_json::to_vec(&bundle).unwrap(), staging.path()).is_err());
    }
    assert_eq!(fs::read_dir(staging.path()).unwrap().count(), 0);
    assert_eq!(
        plugins::read_bytes(root.path(), ID, "plugin.json").unwrap(),
        MANIFEST.as_bytes()
    );
}

#[test]
fn refuses_incomplete_history_and_unbound_activation() {
    let root = workspace();
    let original = source(root.path());
    let package = root.path().join(".situate/plugins/sample");
    let history = package.join(".situate/history.git");
    let sha = &original.revision;
    let object = history.join("objects").join(&sha[..2]).join(&sha[2..]);
    let valid = fs::read(&object).unwrap();
    let truncated = object.with_file_name("truncated");
    fs::write(&truncated, &valid[..valid.len() - 1]).unwrap();
    let saved = temp();
    let saved_object = saved.path().join("loose");
    fs::rename(&object, &saved_object).unwrap();
    fs::rename(truncated, &object).unwrap();
    assert!(capture(root.path()).is_err());
    fs::remove_file(&object).unwrap();
    fs::rename(saved_object, &object).unwrap();
    assert!(capture(root.path()).is_ok());

    let state = activation_record(&original);
    fs::write(package.join(".runtime").join(STATE), &state).unwrap();
    assert!(capture(root.path()).is_err(), "missing publication receipt");
    let receipt = package
        .join(".runtime")
        .join(format!("plugin-publication-{ATTEMPT}.json"));
    fs::write(
        &receipt,
        format!(r#"{{"attempt":"{ATTEMPT}","status":"outcomeUnknown"}}"#),
    )
    .unwrap();
    assert!(
        capture(root.path()).is_err(),
        "uncertain publication receipt"
    );
    fs::write(
        receipt,
        format!(r#"{{"attempt":"{ATTEMPT}","status":"published"}}"#),
    )
    .unwrap();
    let foreign = std::str::from_utf8(&state)
        .unwrap()
        .replace(sha, &"0".repeat(40));
    fs::write(package.join(".runtime").join(STATE), foreign).unwrap();
    assert!(capture(root.path()).is_err(), "missing pinned source");
}

#[cfg(unix)]
#[test]
fn refuses_linked_plugin_paths() {
    let root = workspace();
    source(root.path());
    let outside = temp();
    fs::write(outside.path().join("local"), b"unrelated").unwrap();
    let dest = root.path().join(".situate/plugins/sample/code/local");
    let local = outside.path().join("local");
    std::os::unix::fs::symlink(&local, &dest).unwrap();
    assert!(capture(root.path()).is_err());
    fs::remove_file(&dest).unwrap();
    fs::hard_link(&local, &dest).unwrap();
    assert!(capture(root.path()).is_err());
    assert_eq!(fs::read(dest).unwrap(), b"unrelated");
}
