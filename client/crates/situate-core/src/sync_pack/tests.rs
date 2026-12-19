use super::*;
use git2::{Signature, Time};
use std::fs;
use tempfile::tempdir;

fn commit(repo: &Repository, name: Option<&str>, parents: &[Oid], content: &str) -> Oid {
    let mut tree = repo.treebuilder(None).unwrap();
    tree.insert("note.md", repo.blob(content.as_bytes()).unwrap(), 0o100644)
        .unwrap();
    let notes = tree.write().unwrap();
    tree.clear().unwrap();
    tree.insert("notes", notes, 0o040000).unwrap();
    let tree = repo.find_tree(tree.write().unwrap()).unwrap();
    let parents: Vec<_> = parents
        .iter()
        .map(|id| repo.find_commit(*id).unwrap())
        .collect();
    let parents: Vec<_> = parents.iter().collect();
    let signature = Signature::new("Test", "test@example.invalid", &Time::new(1, 0)).unwrap();
    repo.commit(name, &signature, &signature, content, &tree, &parents)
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
    let base = commit(&repo, Some(active), &[], "base");
    let first = commit(&repo, Some(active), &[base], "first parent");
    let second = commit(&repo, None, &[base], "second parent");
    let pinned = commit(&repo, Some(active), &[first, second], "pinned merge");
    let side_parent = commit(&repo, Some(retained), &[base], "side parent");
    let side = commit(&repo, Some(retained), &[side_parent], "side");
    let current = commit(&repo, Some(active), &[pinned], "not selected");
    let note = workspace.path().join("note.md");
    fs::write(&note, "uncommitted").unwrap();
    let config = fs::read(history.join("config")).unwrap();

    let staging = tempdir().unwrap();
    let export = |limit| {
        export_commits(
            &repo,
            workspace.path(),
            &[pinned, side],
            staging.path(),
            limit,
        )
    };
    // Leave room for the pack header but not the objects.
    assert_eq!(export(12).unwrap_err().kind(), io::ErrorKind::FileTooLarge);
    assert!(staging.path().read_dir().unwrap().next().is_none());
    let pack = export(1024 * 1024).unwrap();
    let size = pack.0.metadata().unwrap().len();
    let imported = import_commits(pack, &[pinned, side], staging.path(), size).unwrap();
    let target = imported.repository();
    assert!(target.is_bare());
    assert!(
        target
            .path()
            .canonicalize()
            .unwrap()
            .starts_with(staging.path().canonicalize().unwrap())
    );

    for (id, parents, content) in [
        (base, &[][..], "base"),
        (first, &[base], "first parent"),
        (second, &[base], "second parent"),
        (pinned, &[first, second], "pinned merge"),
        (side_parent, &[base], "side parent"),
        (side, &[side_parent], "side"),
    ] {
        let commit = target.find_commit(id).unwrap();
        let original = repo.find_commit(id).unwrap();
        assert_eq!(commit.id(), id);
        assert_eq!(commit.parent_ids().collect::<Vec<_>>(), parents);
        let tree = commit.tree().unwrap();
        let original_tree = original.tree().unwrap();
        assert_eq!(tree.id(), original_tree.id());
        assert_eq!(
            tree.get_name("notes").unwrap().id(),
            original_tree.get_name("notes").unwrap().id()
        );
        let note = Path::new("notes/note.md");
        let entry = tree.get_path(note).unwrap();
        let blob = target.find_blob(entry.id()).unwrap();
        assert_eq!(blob.id(), original_tree.get_path(note).unwrap().id());
        assert_eq!(blob.content(), content.as_bytes());
    }
    assert!(!target.odb().unwrap().exists(current));
    assert!(target.references().unwrap().next().is_none());
    drop(imported);
    assert!(staging.path().read_dir().unwrap().next().is_none());
    assert_eq!(repo.head().unwrap().target(), Some(current));
    assert_eq!(repo.refname_to_id(retained).unwrap(), side);
    assert_eq!(repo.references().unwrap().count(), 2);
    assert_eq!(fs::read(note).unwrap(), b"uncommitted");
    assert_eq!(fs::read(history.join("config")).unwrap(), config);
}

fn import_error(pack: impl Read, roots: &[Oid], staging: &Path, limit: u64) -> io::Error {
    let error = index_commits(pack, roots, staging, limit)
        .err()
        .expect("pack should be rejected");
    assert!(staging.read_dir().unwrap().next().is_none());
    error
}

#[test]
fn import_rejects_excessive_object_count_from_header_alone() {
    let staging = tempdir().unwrap();
    let header = b"PACK\0\0\0\x02\xff\xff\xff\xff";
    let error = import_error(&header[..], &[Oid::ZERO_SHA1], staging.path(), 12);
    assert_eq!(error.kind(), io::ErrorKind::FileTooLarge);
    assert!(error.to_string().contains("object count"));
    let error = prepare_ordinary_pack(
        io::Cursor::new(header),
        12,
        PackPreflightLimits {
            pack_bytes: 12,
            objects: u32::MAX,
            object_bytes: 1024,
            inflated_bytes: 1024,
        },
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::FileTooLarge);
}

#[test]
fn import_rejects_corruption_truncation_trailing_data_and_unsupported_version() {
    let workspace = tempdir().unwrap();
    let repo = Repository::init_bare(workspace.path()).unwrap();
    let root = commit(&repo, Some("refs/heads/main"), &[], "note");
    let staging = tempdir().unwrap();
    let mut pack = Vec::new();
    export_commits(&repo, workspace.path(), &[root], staging.path(), u64::MAX)
        .unwrap()
        .read_to_end(&mut pack)
        .unwrap();
    let size = pack.len();
    let mut bad_checksum = pack.clone();
    bad_checksum[size - 1] ^= 1;
    let mut trailing = pack.clone();
    trailing.push(0);
    let mut bad_version = pack.clone();
    bad_version[7] = 4;
    for invalid in [&pack[..size - 1], &bad_checksum, &trailing, &bad_version] {
        assert_eq!(
            import_error(invalid, &[root], staging.path(), u64::MAX).kind(),
            io::ErrorKind::InvalidData
        );
    }
    assert_eq!(repo.refname_to_id("refs/heads/main").unwrap(), root);
}

struct Chunked(LocalPack);

impl Read for Chunked {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let chunk = buffer.len().min(17);
        self.0.read(&mut buffer[..chunk])
    }
}

#[test]
fn import_stops_reading_at_the_byte_limit_plus_one() {
    let workspace = tempdir().unwrap();
    let repo = Repository::init_bare(workspace.path()).unwrap();
    let root = commit(&repo, None, &[], "note");
    let staging = tempdir().unwrap();
    let pack = export_commits(&repo, workspace.path(), &[root], staging.path(), u64::MAX).unwrap();
    let limit = pack.0.metadata().unwrap().len() / 2;
    let mut pack = Chunked(pack);
    // On Windows the export file remains visible until the last handle closes.
    let imports = tempdir().unwrap();
    assert_eq!(
        import_error(&mut pack, &[root], imports.path(), limit).kind(),
        io::ErrorKind::FileTooLarge
    );
    assert_eq!(pack.0.stream_position().unwrap(), limit + 1);
    let imported = import_commits(pack.0, &[root], imports.path(), u64::MAX).unwrap();
    assert!(staging.path().read_dir().unwrap().next().is_none());
    assert_eq!(imported.repository().find_commit(root).unwrap().id(), root);
}

#[test]
fn packed_byte_budget_is_independent_of_the_size_of_reconstructed_documents() {
    let source = tempdir().unwrap();
    let repo = Repository::init_bare(source.path()).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    let documents = [
        ("a.md", "An ordinary weekly planning note.\n".repeat(4096)),
        ("b.md", "An ordinary weekly review note.\n".repeat(4096)),
    ];
    for (name, content) in &documents {
        let id = repo.blob(content.as_bytes()).unwrap();
        builder.insert(name, id, 0o100644).unwrap();
    }
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = Signature::new("Test", "test@example.invalid", &Time::new(1, 0)).unwrap();
    let root = repo
        .commit(
            None,
            &signature,
            &signature,
            "Planning documents",
            &tree,
            &[],
        )
        .unwrap();
    let staging = tempdir().unwrap();
    let mut bytes = Vec::new();
    export_commits(&repo, source.path(), &[root], staging.path(), u64::MAX)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();

    let packed = bytes.len() as u64;
    assert_eq!(&bytes[8..12], &4_u32.to_be_bytes());
    let document_bytes: usize = documents.iter().map(|(_, document)| document.len()).sum();
    assert!(packed < document_bytes as u64);
    assert_eq!(
        import_error(bytes.as_slice(), &[root], staging.path(), packed - 1).kind(),
        io::ErrorKind::FileTooLarge
    );
    let staged = index_commits(bytes.as_slice(), &[root], staging.path(), packed).unwrap();
    let target = staged.repository();
    let tree = target.find_commit(root).unwrap().tree().unwrap();
    for (name, document) in documents {
        let entry = tree.get_name(name).unwrap();
        assert_eq!(
            target.find_blob(entry.id()).unwrap().content(),
            document.as_bytes()
        );
    }
    drop(tree);
    drop(staged);
    assert!(staging.path().read_dir().unwrap().next().is_none());
}

fn pack_objects(repo: &Repository, objects: &[Oid]) -> git2::Buf {
    let mut builder = repo.packbuilder().unwrap();
    for &id in objects {
        builder.insert_object(id, None).unwrap();
    }
    let mut pack = git2::Buf::new();
    builder.write_buf(&mut pack).unwrap();
    pack
}

fn ordinary_pack() -> (Vec<u8>, Oid, PackPreflightLimits) {
    let source = tempdir().unwrap();
    let repo = Repository::init_bare(source.path()).unwrap();
    let root = commit(
        &repo,
        None,
        &[],
        "notes from an ordinary planning session\n"
            .repeat(1024)
            .as_str(),
    );
    let tree = repo.find_commit(root).unwrap().tree().unwrap();
    let notes = tree.get_name("notes").unwrap().id();
    let blob = tree.get_path(Path::new("notes/note.md")).unwrap().id();
    let empty = repo.blob(b"").unwrap();
    let objects = [root, tree.id(), notes, blob, empty];
    let pack = pack_objects(&repo, &objects).to_vec();
    let odb = repo.odb().unwrap();
    let sizes = objects.map(|id| odb.read(id).unwrap().data().len() as u64);
    let exact = PackPreflightLimits {
        pack_bytes: pack.len() as u64,
        objects: 5,
        object_bytes: sizes.into_iter().max().unwrap(),
        inflated_bytes: sizes.into_iter().sum(),
    };
    assert!(exact.object_bytes > 8 * 1024);
    (pack, root, exact)
}

#[test]
fn ordinary_import_uses_the_preflighted_file_at_exact_budgets() {
    let (pack, root, exact) = ordinary_pack();
    let staging = tempdir().unwrap();
    let mut file = staging_file(staging.path()).unwrap();
    file.write_all(&pack).unwrap();
    let (checked, summary) = prepare_ordinary_pack(file, exact.pack_bytes, exact).unwrap();
    let staged = index_commits(checked, &[root], staging.path(), exact.pack_bytes).unwrap();
    let oid = staged
        .repository()
        .find_commit(root)
        .unwrap()
        .tree()
        .unwrap()
        .get_path(Path::new("notes/note.md"))
        .unwrap()
        .id();
    let blob = staged.repository().find_blob(oid).unwrap();
    assert_eq!(
        blob.content(),
        b"notes from an ordinary planning session\n".repeat(1024)
    );
    assert_eq!(summary.objects, 5);
    assert_eq!(summary.inflated_bytes, exact.inflated_bytes);
    drop(blob);
    drop(staged);
    assert_eq!(staging.path().read_dir().unwrap().count(), 0);
}

#[test]
fn preflight_accepts_a_locally_generated_pack_at_exact_budgets() {
    let (pack, _, exact) = ordinary_pack();
    let summary = preflight_ordinary_pack(pack.as_slice(), exact).unwrap();
    assert_eq!(
        summary,
        PackPreflight {
            objects: 5,
            inflated_bytes: exact.inflated_bytes
        }
    );

    let mut one_byte = OneByte(pack.as_slice());
    assert_eq!(
        preflight_ordinary_pack(&mut one_byte, exact).unwrap(),
        summary
    );
}

struct OneByte<R>(R);

impl<R: Read> Read for OneByte<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let count = out.len().min(1);
        self.0.read(&mut out[..count])
    }
}

#[test]
fn preflight_rejects_each_budget_one_below_exact_usage() {
    let (pack, _, exact) = ordinary_pack();
    for tighter in [
        PackPreflightLimits {
            pack_bytes: exact.pack_bytes - 1,
            ..exact
        },
        PackPreflightLimits {
            objects: exact.objects - 1,
            ..exact
        },
        PackPreflightLimits {
            object_bytes: exact.object_bytes - 1,
            ..exact
        },
        PackPreflightLimits {
            inflated_bytes: exact.inflated_bytes - 1,
            ..exact
        },
    ] {
        assert_eq!(
            prepare_ordinary_pack(io::Cursor::new(pack.as_slice()), exact.pack_bytes, tighter)
                .unwrap_err()
                .kind(),
            io::ErrorKind::FileTooLarge
        );
    }
    let mut input = OneByte(pack.as_slice());
    let rejected = PackPreflightLimits {
        objects: 0,
        ..exact
    };
    assert_eq!(
        preflight_ordinary_pack(&mut input, rejected)
            .unwrap_err()
            .kind(),
        io::ErrorKind::FileTooLarge
    );
    assert_eq!(input.0, &pack[12..]);
}

#[test]
fn preflight_requires_a_complete_pack_and_exact_trailer() {
    let (pack, _, exact) = ordinary_pack();
    assert_eq!(
        prepare_ordinary_pack(
            io::Cursor::new(&pack[..pack.len() - 1]),
            exact.pack_bytes,
            exact
        )
        .unwrap_err()
        .kind(),
        io::ErrorKind::InvalidData
    );
    let mut changed_checksum = pack.clone();
    *changed_checksum.last_mut().unwrap() ^= 1;
    let doubled = [pack.as_slice(), pack.as_slice()].concat();
    let limit = PackPreflightLimits {
        pack_bytes: doubled.len() as u64,
        ..exact
    };
    for input in [
        &pack[..pack.len() / 2],
        &pack[..pack.len() - 1],
        &changed_checksum,
        &doubled,
    ] {
        assert_eq!(
            preflight_ordinary_pack(input, limit).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

#[test]
fn import_requires_selected_commit_roots_and_complete_typed_dependencies() {
    let workspace = tempdir().unwrap();
    let repo = Repository::init_bare(workspace.path()).unwrap();
    let first = commit(&repo, None, &[], "same tree");
    let second = commit(&repo, None, &[first], "same tree");
    let root = commit(&repo, None, &[first, second], "same tree");
    let tree = repo.find_commit(root).unwrap().tree().unwrap();
    let subtree = tree.get_name("notes").unwrap().id();
    let blob = tree.get_path(Path::new("notes/note.md")).unwrap().id();
    let staging = tempdir().unwrap();
    let complete = [root, first, second, tree.id(), subtree, blob];
    for missing in complete {
        let objects: Vec<_> = complete.into_iter().filter(|id| *id != missing).collect();
        let pack = pack_objects(&repo, &objects);
        assert_eq!(
            import_error(&pack[..], &[root], staging.path(), u64::MAX).kind(),
            io::ErrorKind::InvalidData,
            "missing {missing}"
        );
    }
    let pack = pack_objects(&repo, &complete);
    assert_eq!(
        import_error(&pack[..], &[root, blob], staging.path(), u64::MAX).kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        import_error(&pack[..], &[], staging.path(), u64::MAX).kind(),
        io::ErrorKind::InvalidInput
    );

    let mut entry = b"100644 not-a-blob\0".to_vec();
    entry.extend_from_slice(tree.id().as_bytes());
    let mistyped = repo.odb().unwrap().write(ObjectType::Tree, &entry).unwrap();
    let objects = [complete.as_slice(), &[mistyped]].concat();
    let pack = pack_objects(&repo, &objects);
    assert_eq!(
        import_error(&pack[..], &[root], staging.path(), u64::MAX).kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn import_checks_tree_names_in_canonical_git_order() {
    let scratch = tempdir().unwrap();
    let repo = Repository::init_bare(scratch.path()).unwrap();
    let odb = repo.odb().unwrap();
    let blob = repo.blob(b"note").unwrap();
    let directory = repo.treebuilder(None).unwrap().write().unwrap();
    let staging = tempdir().unwrap();
    let flat = (b"100644 notes.txt\0".as_slice(), blob);
    let nested = (b"40000 notes\0".as_slice(), directory);
    let same_name = (b"100644 notes\0".as_slice(), blob);
    let bad_name = (b"100644 nested/name\0".as_slice(), blob);
    for (entries, failure) in [
        (&[flat, nested][..], None),
        (&[nested, flat], Some("out of order")),
        (&[flat, flat], Some("Duplicate")),
        (&[same_name, flat, nested], Some("Duplicate")),
        (&[bad_name], Some("Invalid Git tree entry name")),
    ] {
        let mut bytes = Vec::new();
        for (entry, id) in entries {
            bytes.extend_from_slice(entry);
            bytes.extend_from_slice(id.as_bytes());
        }
        let tree = odb.write(ObjectType::Tree, &bytes).unwrap();
        let tree = repo.find_tree(tree).unwrap();
        let signature = Signature::new("Test", "test@example.invalid", &Time::new(1, 0)).unwrap();
        let root = repo
            .commit(None, &signature, &signature, "note", &tree, &[])
            .unwrap();
        let pack = pack_objects(&repo, &[root, tree.id(), directory, blob]);
        if let Some(message) = failure {
            let error = import_error(&pack[..], &[root], staging.path(), u64::MAX);
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.to_string().contains(message), "{error}");
        } else {
            let imported = index_commits(&pack[..], &[root], staging.path(), u64::MAX).unwrap();
            assert_eq!(
                imported.repository().find_commit(root).unwrap().tree_id(),
                tree.id()
            );
        }
    }
}

#[test]
fn import_does_not_follow_gitlinks() {
    let workspace = tempdir().unwrap();
    let repo = Repository::init_bare(workspace.path()).unwrap();
    let external = Oid::from_str("1234567890123456789012345678901234567890").unwrap();
    let mut tree = repo.treebuilder(None).unwrap();
    tree.insert("linked", external, 0o160000).unwrap();
    let tree = repo.find_tree(tree.write().unwrap()).unwrap();
    let signature = Signature::new("Test", "test@example.invalid", &Time::new(1, 0)).unwrap();
    let root = repo
        .commit(None, &signature, &signature, "note", &tree, &[])
        .unwrap();
    let pack = pack_objects(&repo, &[root, tree.id()]);
    let staging = tempdir().unwrap();
    let imported = index_commits(&pack[..], &[root], staging.path(), u64::MAX).unwrap();
    let target = imported.repository();
    let commit = target.find_commit(root).unwrap();
    assert_eq!(
        commit.tree().unwrap().get_name("linked").unwrap().id(),
        external
    );
    assert!(!target.odb().unwrap().exists(external));
}

#[test]
fn import_requires_delta_bases_in_the_same_pack() {
    let workspace = tempdir().unwrap();
    let repo = Repository::init_bare(workspace.path()).unwrap();
    let root = commit(&repo, None, &[], "note");
    let tree = repo.find_commit(root).unwrap().tree_id();
    let blob = repo
        .find_tree(tree)
        .unwrap()
        .get_path(Path::new("notes/note.md"))
        .unwrap()
        .id();
    let subtree = repo
        .find_tree(tree)
        .unwrap()
        .get_name("notes")
        .unwrap()
        .id();
    let complete = pack_objects(&repo, &[root, tree, subtree, blob]);
    let base = repo.blob(b"a").unwrap();
    let mut thin = complete[..complete.len() - 20].to_vec();
    thin[8..12].copy_from_slice(&5u32.to_be_bytes());
    thin.push(0x74); // REF_DELTA, four bytes after inflation.
    thin.extend_from_slice(base.as_bytes());
    // Zlib-compressed delta: one-byte base and output, insert literal 'b'.
    thin.extend_from_slice(b"\x78\x9c\x63\x64\x64\x4c\x02\x00\x00\x6f\x00\x66");
    let checksum = |pack: &mut Vec<u8>| {
        let mut sha = sha1collisiondetection::Sha1CD::default();
        sha.update(pack.as_slice());
        pack.extend_from_slice(&sha.finalize_cd().unwrap());
    };
    let mut standalone = thin.clone();
    standalone[8..12].copy_from_slice(&6u32.to_be_bytes());
    let base_pack = pack_objects(&repo, &[base]);
    standalone.extend_from_slice(&base_pack[12..base_pack.len() - 20]);
    let mut undercounted = standalone.clone();
    undercounted[8..12].copy_from_slice(&5u32.to_be_bytes());
    checksum(&mut undercounted);
    checksum(&mut thin);
    checksum(&mut standalone);

    let staging = tempdir().unwrap();
    let mut file = staging_file(staging.path()).unwrap();
    file.write_all(&standalone).unwrap();
    let pack_bytes = standalone.len() as u64;
    assert_eq!(
        prepare_ordinary_pack(
            file,
            pack_bytes,
            PackPreflightLimits {
                pack_bytes,
                objects: 6,
                object_bytes: 4096,
                inflated_bytes: 4096,
            },
        )
        .unwrap_err()
        .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(staging.path().read_dir().unwrap().count(), 0);
    // Five ordinary objects and one deferred delta. Counting only indexed
    // objects during append would miss the excess before resolving the delta.
    let error = import_error(&undercounted[..], &[root], staging.path(), u64::MAX);
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(
        error.to_string().contains("more objects than declared"),
        "{error}"
    );
    assert_eq!(
        import_error(&thin[..], &[root], staging.path(), u64::MAX).kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(repo.find_blob(base).unwrap().content(), b"a");
    let imported = index_commits(&standalone[..], &[root], staging.path(), u64::MAX).unwrap();
    let delta_object = repo.blob(b"b").unwrap();
    assert_eq!(
        imported
            .repository()
            .find_blob(delta_object)
            .unwrap()
            .content(),
        b"b"
    );
}

#[test]
fn rejects_empty_missing_and_non_commit_roots_without_staging_output() {
    let workspace = tempdir().unwrap();
    let repo = Repository::init_bare(workspace.path()).unwrap();
    let staging = tempdir().unwrap();
    let valid = commit(&repo, None, &[], "note");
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
    let parent = commit(&repo, None, &[], "parent");
    let root = commit(&repo, Some("refs/heads/main"), &[parent], "child");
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
    let root = commit(&repo, None, &[], "note");
    let staging = tempdir().unwrap();
    let export = |limit| export_commits(&repo, workspace.path(), &[root], staging.path(), limit);
    let size = export(u64::MAX).unwrap().seek(SeekFrom::End(0)).unwrap();
    assert_eq!(export(size).unwrap().seek(SeekFrom::End(0)).unwrap(), size);
    assert_eq!(
        export(size - 1).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
    assert!(staging.path().read_dir().unwrap().next().is_none());
}

#[test]
fn export_checks_object_limit_before_staging() {
    let workspace = tempdir().unwrap();
    let repo = Repository::init_bare(workspace.path()).unwrap();
    let root = commit(&repo, None, &[], "note");
    let staging = tempdir().unwrap();
    let export = |limit| {
        let mut walk = repo.revwalk().unwrap();
        walk.push(root).unwrap();
        let mut builder = repo.packbuilder().unwrap();
        builder.insert_walk(&mut walk).unwrap();
        stage_export(builder, staging.path(), u64::MAX, limit)
    };
    // One commit, two trees and one blob.
    let error = export(3).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::FileTooLarge);
    assert!(error.to_string().contains("object count"));
    assert!(staging.path().read_dir().unwrap().next().is_none());
    assert!(export(4).is_ok());
}

#[test]
fn rejects_staging_inside_workspace_and_unusable_staging() {
    let workspace = tempdir().unwrap();
    let staging = tempdir().unwrap();
    let source = Repository::init_bare(staging.path().join("history.git")).unwrap();
    let root = commit(&source, None, &[], "note");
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
