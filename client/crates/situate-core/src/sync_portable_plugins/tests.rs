use super::*;
use crate::plugins::{self, drafts, runtime, sources, storage};
use serde_json::{Value, json};
use std::fs;

const ID: &str = "sample";
const DRAFT: &str = "1a2b3c4d-1111-4111-8111-111111111111";
const ATTEMPT: &str = "1a2b3c4d-2222-4222-8222-222222222222";
const MANIFEST: &str = "{\n  \"description\":\"Synthetic plugin\",\n  \"id\":\"sample\", \"schemaVersion\":3, \"name\":\"Sample\",\n  \"skills\": [\"SKILL.md\"]\n}\n";
const STATE: &str = "runtime-state.json";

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
    let staged = reconstruct(&original_bundle, parent.path()).unwrap();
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
