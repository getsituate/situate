use super::*;
use git2::{Oid, Repository};

pub(super) fn round_trip(bytes: &[u8]) -> Vec<u8> {
    let private = temp();
    let repo = Repository::init_bare(private.path()).unwrap();
    let tree = write_git_tree(&repo, bytes).unwrap();
    drop(repo);
    let reopened = Repository::open_bare(private.path()).unwrap();
    let restored = read_git_tree(&reopened, tree).unwrap();
    assert!(restored == bytes);
    let (tree, roots) = write_workspace_tree(&reopened, bytes).unwrap();
    assert!(reopened.references().unwrap().next().is_none());
    let parents: Vec<_> = roots
        .iter()
        .map(|id| reopened.find_commit(*id).unwrap())
        .collect();
    let author = git2::Signature::now("Fixture", "test@example.invalid").unwrap();
    let target = reopened
        .commit(
            None,
            &author,
            &author,
            "Plugin snapshot",
            &reopened.find_tree(tree).unwrap(),
            &parents.iter().collect::<Vec<_>>(),
        )
        .unwrap();
    let mut walk = reopened.revwalk().unwrap();
    walk.push(target).unwrap();
    let mut pack = reopened.packbuilder().unwrap();
    pack.insert_walk(&mut walk).unwrap();
    let mut buffer = git2::Buf::new();
    pack.write_buf(&mut buffer).unwrap();
    let cold = temp();
    {
        use std::io::Write;
        let repo = Repository::init_bare(cold.path()).unwrap();
        let odb = repo.odb().unwrap();
        let mut writer = odb.packwriter().unwrap();
        writer.write_all(&buffer).unwrap();
        writer.commit().unwrap();
    }
    let repo = Repository::open_bare(cold.path()).unwrap();
    let snapshot = repo.find_commit(target).unwrap();
    let restored = read_workspace_tree(
        &repo,
        snapshot.tree_id(),
        &snapshot.parent_ids().collect::<Vec<_>>(),
    )
    .unwrap();
    assert!(restored == bytes);
    restored
}

#[test]
fn an_absent_plugin_store_is_distinct_from_an_empty_directory() {
    let root = workspace();
    let absent = round_trip(&capture_portable(root.path()).unwrap());
    fs::create_dir(root.path().join(".situate/plugins")).unwrap();
    let empty = round_trip(&capture_portable(root.path()).unwrap());
    assert_ne!(absent, empty);
}

#[test]
fn released_016_source_and_revision_reopen_without_activation() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let root = workspace();
    let mut lines = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/fixtures/upgrade-016/workspace.mjs"
    ))
    .lines();
    while let Some(line) = lines.next() {
        let Some((name, tail)) = line
            .trim()
            .strip_prefix("\".situate/plugins/")
            .and_then(|s| s.split_once('"'))
        else {
            continue;
        };
        assert!(
            Path::new(name)
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)))
        );
        let path = root.path().join(".situate/plugins").join(name);
        if let Some(value) = tail.strip_prefix(':') {
            let data = if value.is_empty() {
                lines.next().unwrap()
            } else {
                value
            };
            fs::write(
                path,
                STANDARD
                    .decode(data.trim().trim_end_matches(',').trim_matches('"'))
                    .unwrap(),
            )
            .unwrap();
        } else {
            fs::create_dir_all(path).unwrap();
        }
    }
    let history_path = root
        .path()
        .join(".situate/plugins/upgrade-fixture/.situate/history.git");
    let original = Repository::open_bare(&history_path)
        .unwrap()
        .head()
        .unwrap()
        .target()
        .unwrap();
    fs::write(
        root.path().join(".situate/migrations.json"),
        br#"{"minimumAppVersion":"0.1.6","lastAppliedMigration":2}"#,
    )
    .unwrap();
    let _lease = situate_migrations::prepare_with_history(
        root.path(),
        sources::migrate_manifest_revision,
        crate::workspace_history::migrate,
    )
    .unwrap();
    let installed = Repository::open_bare(root.path().join(".situate/history.git")).unwrap();
    let checkpoint = crate::workspace_history::local_tip(&installed)
        .unwrap()
        .unwrap();
    assert!(installed.graph_descendant_of(checkpoint, original).unwrap());
    assert!(
        !Repository::open_bare(&history_path)
            .unwrap()
            .odb()
            .unwrap()
            .exists(original)
    );
    let portable = capture_portable(root.path()).unwrap();
    let private = temp();
    let repo = Repository::init_bare(private.path()).unwrap();
    let (_, parents) = write_workspace_tree(&repo, &portable).unwrap();
    assert!(
        parents
            .iter()
            .any(|tip| *tip == original || repo.graph_descendant_of(*tip, original).unwrap())
    );
    assert!(repo.find_commit(original).is_ok());
    let stage = temp();
    let result = reconstruct(&round_trip(&portable), stage.path()).unwrap();
    let package = result.path().join("plugins/upgrade-fixture");
    let history = Repository::open_bare(package.join(".situate/history.git")).unwrap();
    let head = history.head().unwrap().peel_to_commit().unwrap();
    assert!(head.parent_count() > 0);
    assert!(
        history
            .find_commit(original)
            .unwrap()
            .tree()
            .unwrap()
            .get_name("service.js")
            .is_some()
    );
    assert!(head.tree().unwrap().get_name("service.js").is_some());
    assert!(!package.join(".runtime/runtime-state.json").exists());
    assert!(!result.path().join("activation").exists());
}

#[test]
fn only_the_changed_package_moves_and_old_source_blobs_stay_reachable() {
    let root = workspace();
    let original = source(root.path());
    sources::create(root.path(), "second").unwrap();
    sources::write(
        root.path(),
        "second",
        "plugin.json",
        &MANIFEST.replace("sample", "second"),
        None,
    )
    .unwrap();
    sources::write(root.path(), "second", "SKILL.md", "other", None).unwrap();
    let private = temp();
    let repo = Repository::init_bare(private.path()).unwrap();
    let capture_tree = || {
        let bytes = capture_portable(root.path()).unwrap();
        let id = write_git_tree(&repo, &bytes).unwrap();
        repo.find_tree(id).unwrap()
    };
    let before = capture_tree();
    let current = edit_source(root.path(), "new source");
    let after = capture_tree();
    let lookup = |tree: &git2::Tree<'_>, path: &str| tree.get_path(Path::new(path)).unwrap().id();
    assert_eq!(
        lookup(&before, "packages/second"),
        lookup(&after, "packages/second")
    );
    assert_ne!(
        lookup(&before, "packages/sample"),
        lookup(&after, "packages/sample")
    );
    let source_blob = |revision: &str| {
        let commit = repo.find_commit(Oid::from_str(revision).unwrap()).unwrap();
        lookup(&commit.tree().unwrap(), "SKILL.md")
    };
    assert_eq!(
        source_blob(&original.revision),
        lookup(&before, "packages/sample/code/SKILL.md")
    );
    assert_eq!(
        source_blob(&current.revision),
        lookup(&after, "packages/sample/code/SKILL.md")
    );
    after
        .walk(git2::TreeWalkMode::PreOrder, |_, entry| {
            assert!(!matches!(
                entry.name().unwrap(),
                "history.git"
                    | "revisions"
                    | "deflate"
                    | ".situate"
                    | "objects"
                    | "hooks"
                    | "HEAD"
                    | "refs"
                    | "credentials.json"
                    | STATE
            ));
            git2::TreeWalkResult::Ok
        })
        .unwrap();
}

fn replace_blob(repo: &Repository, tree: Oid, path: &str, blob: Oid) -> Oid {
    let source = repo.find_tree(tree).unwrap();
    let mut builder = repo.treebuilder(Some(&source)).unwrap();
    if let Some((dir, rest)) = path.split_once('/') {
        let child = source.get_name(dir).unwrap().id();
        builder
            .insert(dir, replace_blob(repo, child, rest, blob), 0o040000)
            .unwrap();
    } else {
        builder.insert(path, blob, 0o100644).unwrap();
    }
    builder.write().unwrap()
}

#[test]
fn rejects_activation_and_unclassified_or_nonregular_tree_entries() {
    let root = workspace();
    let original = source(root.path());
    fs::write(
        root.path()
            .join(".situate/plugins/sample/.runtime")
            .join(STATE),
        activation_record(&original),
    )
    .unwrap();
    fs::write(
        root.path().join(format!(
            ".situate/plugins/sample/.runtime/plugin-publication-{ATTEMPT}.json"
        )),
        format!(r#"{{"status":"published","attempt":"{ATTEMPT}"}}"#),
    )
    .unwrap();
    let private = temp();
    let repo = Repository::init_bare(private.path()).unwrap();
    assert!(write_git_tree(&repo, &capture(root.path()).unwrap()).is_err());
    let portable = capture_portable(root.path()).unwrap();
    let id = write_git_tree(&repo, &portable).unwrap();
    let tree = repo.find_tree(id).unwrap();
    let blob = repo.blob(b"extra").unwrap();
    for (name, mode) in [
        ("other", 0o100644),
        ("packages", 0o120000),
        ("packages", 0o100755),
    ] {
        let mut builder = repo.treebuilder(Some(&tree)).unwrap();
        builder.insert(name, blob, mode).unwrap();
        assert!(read_git_tree(&repo, builder.write().unwrap()).is_err());
    }
    let history = "packages/sample/history/source";
    for path in [
        format!("packages/sample/metadata/{STATE}"),
        "packages/sample/metadata/credentials.json".into(),
        format!("{history}/source.json"),
        format!("{history}/deflate"),
        format!("{history}/revisions"),
    ] {
        let tampered = replace_blob(&repo, id, &path, blob);
        assert!(read_git_tree(&repo, tampered).is_err(), "{path}");
    }
    assert!(read_git_tree(&repo, Oid::ZERO_SHA1).is_err());
    let (native, parents) = write_workspace_tree(&repo, &portable).unwrap();
    let tampered = replace_blob(&repo, native, &format!("{history}/source.json"), blob);
    assert!(read_workspace_tree(&repo, tampered, &parents).is_err());
    assert!(read_workspace_tree(&repo, native, &[parents[0], parents[0]]).is_err());
}
