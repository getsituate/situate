use super::*;
use git2::{Indexer, Signature, Time};
use std::fs;
use tempfile::tempdir;

fn commit(repo: &Repository, name: &str, parent: Option<Oid>, content: &str) -> Oid {
    let mut tree = repo.treebuilder(None).unwrap();
    tree.insert("note.md", repo.blob(content.as_bytes()).unwrap(), 0o100644)
        .unwrap();
    let notes = tree.write().unwrap();
    tree.clear().unwrap();
    tree.insert("notes", notes, 0o040000).unwrap();
    let tree = repo.find_tree(tree.write().unwrap()).unwrap();
    let parent = parent.map(|id| repo.find_commit(id).unwrap());
    let parents: Vec<_> = parent.iter().collect();
    let signature = Signature::new("Test", "test@example.invalid", &Time::new(1, 0)).unwrap();
    repo.commit(Some(name), &signature, &signature, content, &tree, &parents)
        .unwrap()
}

#[test]
fn reconstructs_selected_revisions_and_ancestors_without_changing_source() {
    let workspace = tempdir().unwrap();
    let history = workspace.path().join("history.git");
    let repo = Repository::init_bare(&history).unwrap();
    let active = "refs/heads/main";
    let retained = "refs/heads/retained";
    repo.set_head(active).unwrap();
    let base = commit(&repo, active, None, "base");
    let pinned = commit(&repo, active, Some(base), "pinned");
    let side_parent = commit(&repo, retained, Some(base), "side parent");
    let side = commit(&repo, retained, Some(side_parent), "side");
    let current = commit(&repo, active, Some(pinned), "not selected");
    let note = workspace.path().join("note.md");
    fs::write(&note, "uncommitted").unwrap();
    let config = fs::read(history.join("config")).unwrap();

    let staging = tempdir().unwrap();
    let mut pack = export_commits(
        &repo,
        workspace.path(),
        &[pinned, side],
        staging.path(),
        1024 * 1024,
    )
    .unwrap();
    let target_dir = tempdir().unwrap();
    let target = Repository::init_bare(target_dir.path()).unwrap();
    let mut indexer = Indexer::new(None, &target.path().join("objects/pack"), 0, true).unwrap();
    io::copy(&mut pack, &mut indexer).unwrap();
    indexer.commit().unwrap();
    drop(pack);
    assert!(staging.path().read_dir().unwrap().next().is_none());

    for (id, parent, content) in [
        (base, None, "base"),
        (pinned, Some(base), "pinned"),
        (side_parent, Some(base), "side parent"),
        (side, Some(side_parent), "side"),
    ] {
        let commit = target.find_commit(id).unwrap();
        assert_eq!(commit.parent_ids().collect::<Vec<_>>(), parent.as_slice());
        let tree = commit.tree().unwrap();
        let entry = tree.get_path(Path::new("notes/note.md")).unwrap();
        let blob = target.find_blob(entry.id()).unwrap();
        assert_eq!(blob.content(), content.as_bytes());
    }
    assert!(!target.odb().unwrap().exists(current));
    assert!(target.references().unwrap().next().is_none());
    assert_eq!(repo.head().unwrap().target(), Some(current));
    assert_eq!(repo.refname_to_id(retained).unwrap(), side);
    assert_eq!(repo.references().unwrap().count(), 2);
    assert_eq!(fs::read(note).unwrap(), b"uncommitted");
    assert_eq!(fs::read(history.join("config")).unwrap(), config);
}

#[test]
fn rejects_empty_missing_and_non_commit_roots_without_staging_output() {
    let workspace = tempdir().unwrap();
    let repo = Repository::init_bare(workspace.path()).unwrap();
    let staging = tempdir().unwrap();
    let valid = commit(&repo, "refs/heads/main", None, "note");
    let missing = Oid::from_str("1234567890123456789012345678901234567890").unwrap();
    let blob = repo.blob(b"not a commit").unwrap();
    for roots in [&[][..], &[valid, missing], &[valid, blob]] {
        let error =
            export_commits(&repo, workspace.path(), roots, staging.path(), u64::MAX).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(staging.path().read_dir().unwrap().next().is_none());
    }
}

#[test]
fn rejects_incomplete_history() {
    let workspace = tempdir().unwrap();
    let repo = Repository::init_bare(workspace.path()).unwrap();
    let parent = commit(&repo, "refs/heads/main", None, "parent");
    let root = commit(&repo, "refs/heads/main", Some(parent), "child");
    drop(repo);
    let parent = parent.to_string();
    fs::remove_file(
        workspace
            .path()
            .join("objects")
            .join(&parent[..2])
            .join(&parent[2..]),
    )
    .unwrap();
    let repo = Repository::open_bare(workspace.path()).unwrap();
    let staging = tempdir().unwrap();
    assert!(export_commits(&repo, workspace.path(), &[root], staging.path(), u64::MAX).is_err());
    assert!(staging.path().read_dir().unwrap().next().is_none());
}

#[test]
fn enforces_byte_limit_and_discards_partial_output() {
    let workspace = tempdir().unwrap();
    let repo = Repository::init_bare(workspace.path()).unwrap();
    let root = commit(&repo, "refs/heads/main", None, "note");
    let staging = tempdir().unwrap();
    let export = |limit| export_commits(&repo, workspace.path(), &[root], staging.path(), limit);
    let size = export(u64::MAX).unwrap().metadata().unwrap().len();
    assert_eq!(export(size).unwrap().metadata().unwrap().len(), size);
    assert_eq!(
        export(size - 1).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
    assert!(staging.path().read_dir().unwrap().next().is_none());
}

#[test]
fn rejects_staging_inside_workspace_and_unusable_staging() {
    let workspace = tempdir().unwrap();
    let staging = tempdir().unwrap();
    let source = Repository::init_bare(staging.path().join("history.git")).unwrap();
    let root = commit(&source, "refs/heads/main", None, "note");
    let child = workspace.path().join("child");
    fs::create_dir(&child).unwrap();
    let export =
        |directory: &Path| export_commits(&source, workspace.path(), &[root], directory, u64::MAX);
    for inside in [&child, source.path()] {
        assert_eq!(
            export(inside).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    #[cfg(unix)]
    {
        let alias = staging.path().join("alias");
        std::os::unix::fs::symlink(&child, &alias).unwrap();
        assert_eq!(
            export(&alias).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert!(child.read_dir().unwrap().next().is_none());
    assert_eq!(
        export(&staging.path().join("missing")).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}
