use super::*;
use git2::{Oid, Repository};

pub(super) fn roundtrip(bytes: &[u8]) -> Vec<u8> {
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    let limit = bytes.len() as u64;
    let tree = write_git_tree(&repo, bytes, limit).unwrap();
    let mut pack = repo.packbuilder().unwrap();
    pack.insert_tree(tree).unwrap();
    let mut buf = git2::Buf::new();
    pack.write_buf(&mut buf).unwrap();
    let target = tempfile::tempdir().unwrap();
    let imported = Repository::init_bare(target.path()).unwrap();
    let odb = imported.odb().unwrap();
    let mut writer = odb.packwriter().unwrap();
    writer.write_all(&buf).unwrap();
    writer.commit().unwrap();
    let mut output = Vec::new();
    read_git_tree(&imported, tree, &mut output, limit).unwrap();
    assert_eq!(output, bytes);
    output
}

#[cfg(target_os = "macos")]
pub(super) fn check_history_append(before: &[u8], after: &[u8]) {
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    let root = |bytes: &[u8]| write_git_tree(&repo, bytes, bytes.len() as u64).unwrap();
    let old = root(before);
    let new = root(after);
    let path = "chats/garden-log/history";
    assert_ne!(at(&repo, old, path), at(&repo, new, path));
    let first = "chats/garden-log/history/0000.jsonl";
    let second = "chats/garden-log/history/0001.jsonl";
    assert_eq!(at(&repo, old, first), at(&repo, new, first));

    // Move one whole line between pages without changing the reconstructed JSONL.
    let a = repo.find_blob(at(&repo, new, first)).unwrap();
    let b = repo.find_blob(at(&repo, new, second)).unwrap();
    let split = a.content()[..a.size() - 1]
        .iter()
        .rposition(|b| *b == b'\n')
        .unwrap()
        + 1;
    let left = repo.blob(&a.content()[..split]).unwrap();
    let right = repo
        .blob(&[&a.content()[split..], b.content()].concat())
        .unwrap();
    let altered = replace(&repo, new, first, left, 0o100644);
    let altered = replace(&repo, altered, second, right, 0o100644);
    assert!(read_git_tree(&repo, altered, io::sink(), after.len() as u64).is_err());
}

pub(super) fn reject_stream(bytes: &[u8]) {
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    assert!(write_git_tree(&repo, bytes, bytes.len() as u64).is_err());
}

fn at(repo: &Repository, tree: Oid, path: &str) -> Oid {
    repo.find_tree(tree)
        .unwrap()
        .get_path(Path::new(path))
        .unwrap()
        .id()
}

#[test]
fn preserves_initialization_without_inventing_a_conversation() {
    for input in [b"SITUCNV2\x00E", b"SITUCNV2\x01E"] {
        roundtrip(input);
    }
    for input in [
        b"SITUCNV2\x02E".as_slice(),
        b"SITUCNV2\x01",
        b"SITUCNV2\x01EE",
    ] {
        reject_stream(input);
    }
}

#[test]
fn changing_one_archive_reuses_other_chats_histories_and_attachments() {
    let source = Fixture::new();
    let storage = source.storage();
    add_transcript(&storage, true);
    // Git sorts new-garden/ before new/, but the capture stream orders plain IDs.
    storage.create_conversation("new", "New").unwrap();
    fs::write(source.marker.join("ai-settings.json"), "not portable").unwrap();
    fs::write(source.chat.join("local.json"), "not portable").unwrap();
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    let capture = || {
        let bytes = snapshot(&storage).0;
        let tree = write_git_tree(&repo, bytes.as_slice(), STREAM_LIMIT).unwrap();
        let mut output = Vec::new();
        read_git_tree(&repo, tree, &mut output, STREAM_LIMIT).unwrap();
        assert_eq!(output, bytes);
        assert!(!output.windows(12).any(|s| s == b"not portable"));
        tree
    };
    let before = capture();
    assert_eq!(capture(), before);
    storage.set_conversation_archived("retained", true).unwrap();
    let after = capture();
    assert_ne!(
        at(&repo, before, "chats/retained"),
        at(&repo, after, "chats/retained")
    );
    for path in [
        "chats/new",
        "chats/new-garden",
        "chats/retained/history",
        "attachments",
    ] {
        assert_eq!(at(&repo, before, path), at(&repo, after, path));
    }
    for (path, expected) in [
        ("chats/retained/metadata.json", METADATA.as_bytes()),
        ("chats/retained/history/0000.jsonl", HISTORY.as_bytes()),
        ("chats/retained/archive.json", b"true"),
        (format!("attachments/{ID}/content.bin").as_str(), IMAGE),
    ] {
        let blob = repo.find_blob(at(&repo, after, path)).unwrap();
        assert_eq!(blob.content(), expected);
    }
    assert!(repo.head().is_err());
}

fn replace(repo: &Repository, tree: Oid, path: &str, id: Oid, mode: i32) -> Oid {
    let tree = repo.find_tree(tree).unwrap();
    let mut builder = repo.treebuilder(Some(&tree)).unwrap();
    if let Some((dir, rest)) = path.split_once('/') {
        let subtree = replace(repo, tree.get_name(dir).unwrap().id(), rest, id, mode);
        builder.insert(dir, subtree, 0o040000).unwrap();
    } else {
        builder.insert(path, id, mode).unwrap();
    }
    builder.write().unwrap()
}

#[test]
fn only_canonical_payload_free_markers_are_allowed_in_ancestors() {
    let source = Fixture::new();
    let bytes = snapshot(&source.storage()).0;
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    let tree = write_git_tree(&repo, bytes.as_slice(), STREAM_LIMIT).unwrap();
    let path = "chats/retained/history/0000.jsonl";
    let tail = HISTORY.replacen(r#""parentId":null"#, r#""parentId":"migration-1""#, 1);
    for (id, data, allowed) in [
        ("migration-1", json!({"scope":"local"}), true),
        (
            "migration-1",
            json!({"scope":"local","value":"private"}),
            false,
        ),
        (
            "migration-1",
            json!({"scope":"runtime","field":"extension","value":"private"}),
            false,
        ),
        ("migration-01", json!({"scope":"local"}), false),
        ("user", json!({"scope":"local"}), false),
    ] {
        let entry = json!({"version":1,"id":id,"type":"legacy","parentId":null,"data":data});
        let history = format!("{entry}\n{}", tail.replace("migration-1", id));
        let blob = repo.blob(history.as_bytes()).unwrap();
        let candidate = replace(&repo, tree, path, blob, 0o100644);
        assert!(read_git_tree(&repo, candidate, io::sink(), STREAM_LIMIT).is_err());
        assert_eq!(
            stream::git_tree::validate_ancestor(&repo, candidate, STREAM_LIMIT).is_ok(),
            allowed,
            "{entry}"
        );
    }
}

#[test]
fn rejects_noncanonical_trees_invalid_ownership_and_insufficient_budgets() {
    let source = Fixture::new();
    let bytes = snapshot(&source.storage()).0;
    let private = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(private.path()).unwrap();
    let limit = bytes.len() as u64;
    let tree = write_git_tree(&repo, bytes.as_slice(), limit).unwrap();
    assert!(write_git_tree(&repo, bytes.as_slice(), limit - 1).is_err());
    assert!(read_git_tree(&repo, tree, io::sink(), limit - 1).is_err());
    let metadata = at(&repo, tree, "chats/retained/metadata.json");
    let chat = at(&repo, tree, "chats/retained");
    let bad_metadata = repo
        .blob(
            METADATA
                .replacen('{', "{\"provider\":\"local\",", 1)
                .as_bytes(),
        )
        .unwrap();
    for (path, id, mode) in [
        ("ai-connection.json", metadata, 0o100644),
        ("chats/retained/metadata.json", metadata, 0o100755),
        ("chats/retained/metadata.json", metadata, 0o120000),
        ("chats/retained/metadata.json", bad_metadata, 0o100644),
        ("chats/retained/history/0001.jsonl", metadata, 0o100644),
        (
            "chats/retained/history/0000.jsonl",
            repo.blob(b"{}\n").unwrap(),
            0o100644,
        ),
        (
            "chats/retained/archive.json",
            repo.blob(b"true\n").unwrap(),
            0o100644,
        ),
        ("chats/Retained", chat, 0o040000),
        ("chats/con", chat, 0o040000),
        ("chats/other", chat, 0o040000),
        ("attachments/unowned", chat, 0o040000),
        (
            format!("attachments/{ID}/content.bin").as_str(),
            metadata,
            0o100644,
        ),
    ] {
        let bad = replace(&repo, tree, path, id, mode);
        assert!(
            read_git_tree(&repo, bad, io::sink(), STREAM_LIMIT).is_err(),
            "{path}"
        );
    }
}
