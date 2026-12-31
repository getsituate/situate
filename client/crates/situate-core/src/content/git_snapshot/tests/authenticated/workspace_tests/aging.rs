use super::*;
use crate::content::history_records::{Envelope, Fact};
use git2::Oid;

// Pack the synthetic history in one write rather than flushing three loose
// objects for each observation.
pub(super) fn append_edits(repo: &Repository, root: &Path, target: u32) {
    let head = repo.head().unwrap();
    let mut parent = head.target().unwrap();
    let mut tree = repo.find_commit(parent).unwrap().tree_id();
    let mut data = repo.odb().unwrap().read(tree).unwrap().data().to_vec();
    let offset = data.windows(10).position(|w| w == b"Garden.md\0").unwrap() + 10;
    let mut pack = b"PACK\0\0\0\x02".to_vec();
    pack.extend_from_slice(&(target * 3).to_be_bytes());
    for i in 1..=target {
        let when = 1609459200u64 + u64::from(i) * 864;
        let file = append(&mut pack, 3, format!("Garden log {i}\n").as_bytes());
        data[offset..offset + 20].copy_from_slice(file.as_bytes());
        let prior = tree;
        tree = append(&mut pack, 2, &data);
        let message = Envelope {
            version: 1,
            parent_tree: Some(prior.to_string()),
            result_tree: tree.to_string(),
            fact: Fact::Observation,
        }
        .message("native.history.externalChanges")
        .unwrap();
        let body = format!(
            "tree {tree}\nparent {parent}\nauthor Test <test@example.invalid> {when} +0000\ncommitter Test <test@example.invalid> {when} +0000\n\n{message}"
        );
        parent = append(&mut pack, 1, body.as_bytes());
    }
    let mut checksum = sha1collisiondetection::Sha1CD::default();
    checksum.update(&pack);
    pack.extend_from_slice(&checksum.finalize_cd().unwrap());
    let database = repo.odb().unwrap();
    let mut writer = database.packwriter().unwrap();
    std::io::Write::write_all(&mut writer, &pack).unwrap();
    writer.commit().unwrap();

    repo.reference(head.name().unwrap(), parent, true, "synthetic")
        .unwrap();
    fs::write(root.join("Garden.md"), format!("Garden log {target}\n")).unwrap();
}

#[test]
#[ignore = "Migrates 2,800 source revisions from a package repository"]
fn long_plugin_history_round_trips_with_original_revision_ids() {
    let source = workspace_folder();
    let root = source.path().canonicalize().unwrap();
    let id = "garden";
    sources::create(&root, id).unwrap();
    sources::write(&root, id, "plugin.json", r#"{"description":"Garden","id":"garden","schemaVersion":3,"name":"Garden","skills":["SKILL.md"]}"#, None).unwrap();
    sources::write(&root, id, "SKILL.md", "First", None).unwrap();
    let first = sources::snapshot(&root, id).unwrap();
    let package = root.join(".situate/plugins/garden");
    let repo = Repository::open_bare(package.join(".situate/history.git")).unwrap();
    let author = git2::Signature::now("Situate", "content@situate.invalid").unwrap();
    let mut previous = repo.head().unwrap().peel_to_commit().unwrap();
    for index in 1..=2800 {
        let mut builder = repo.treebuilder(Some(&previous.tree().unwrap())).unwrap();
        let blob = repo
            .blob(format!("Observation {index}").as_bytes())
            .unwrap();
        builder.insert("SKILL.md", blob, 0o100644).unwrap();
        let tree = repo.find_tree(builder.write().unwrap()).unwrap();
        let message = Envelope {
            version: 1,
            parent_tree: Some(previous.tree_id().to_string()),
            result_tree: tree.id().to_string(),
            fact: Fact::Observation,
        }
        .message("native.history.externalChanges")
        .unwrap();
        let next = repo
            .commit(
                Some("HEAD"),
                &author,
                &author,
                &message,
                &tree,
                &[&previous],
            )
            .unwrap();
        previous = repo.find_commit(next).unwrap();
    }
    fs::write(package.join("code/SKILL.md"), "Observation 2800").unwrap();
    let last = previous.id();
    drop(previous);
    drop(repo);
    let _lease = situate_migrations::prepare_with_history(
        &root,
        sources::migrate_manifest_revision,
        crate::workspace_history::migrate,
    )
    .unwrap();
    let shared = Repository::open_bare(root.join(".situate/history.git")).unwrap();
    assert!(!package.join(".situate/history.git").try_exists().unwrap());
    assert_eq!(sources::head(&root, id).unwrap().revision, last.to_string());
    assert!(
        shared
            .references_glob("refs/situate/plugins/*")
            .unwrap()
            .any(|reference| reference.unwrap().target() == Some(last))
    );
    assert!(
        shared
            .graph_descendant_of(shared.head().unwrap().target().unwrap(), last)
            .unwrap()
    );
    assert_eq!(
        sources::revision(&root, id, "SKILL.md", &first.revision).unwrap(),
        b"First"
    );
    let bytes = sync_portable_plugins::capture_portable(&root).unwrap();
    let target = tempfile::tempdir().unwrap();
    let workspace = Repository::init_bare(target.path()).unwrap();
    let (tree, roots) = sync_portable_plugins::write_workspace_tree(&workspace, &bytes).unwrap();
    assert_eq!(roots, [last]);
    assert!(
        workspace
            .graph_descendant_of(roots[0], Oid::from_str(&first.revision).unwrap())
            .unwrap()
    );
    let restored = sync_portable_plugins::read_workspace_tree(&workspace, tree, &roots).unwrap();
    assert_eq!(restored, bytes);
    let private = tempfile::tempdir().unwrap();
    let staged = sync_portable_plugins::reconstruct(&restored, private.path()).unwrap();
    let peer_folder = workspace_folder();
    let peer = peer_folder.path().canonicalize().unwrap();
    fs::rename(staged.path().join("plugins"), peer.join(".situate/plugins")).unwrap();
    let package = peer.join(".situate/plugins/garden");
    let mut writer =
        ContentStore::open_with_history(&package.join("code"), &package.join(".situate")).unwrap();
    let expected = writer.read_text("SKILL.md").unwrap();
    assert_eq!(expected.text, "Observation 2800");
    writer
        .agent_write("SKILL.md", Some(&expected.revision), "Next")
        .unwrap();
    let next = writer.record_external_changes().unwrap();
    drop(writer);
    assert_eq!(
        sources::revision(&peer, id, "SKILL.md", &first.revision).unwrap(),
        b"First"
    );
    let portable = sync_portable_plugins::capture_portable(&peer).unwrap();
    let (_, heads) = sync_portable_plugins::write_workspace_tree(&workspace, &portable).unwrap();
    assert_eq!(heads, [Oid::from_str(&next).unwrap()]);
    assert!(workspace.graph_descendant_of(heads[0], last).unwrap());
}

fn append(pack: &mut Vec<u8>, code: u8, bytes: &[u8]) -> Oid {
    let kind = match code {
        1 => git2::ObjectType::Commit,
        2 => git2::ObjectType::Tree,
        3 => git2::ObjectType::Blob,
        _ => unreachable!(),
    };
    let mut size = bytes.len();
    let mut header = (code << 4) | (size & 0x0f) as u8;
    size >>= 4;
    while size != 0 {
        pack.push(header | 0x80);
        header = (size & 0x7f) as u8;
        size >>= 7;
    }
    pack.push(header);
    pack.extend_from_slice(&[0x78, 0x01]);
    let mut chunks = bytes.chunks(u16::MAX as usize).peekable();
    while let Some(chunk) = chunks.next() {
        let length = u16::try_from(chunk.len()).unwrap();
        pack.push(u8::from(chunks.peek().is_none()));
        pack.extend_from_slice(&length.to_le_bytes());
        pack.extend_from_slice(&(!length).to_le_bytes());
        pack.extend_from_slice(chunk);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in bytes {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    pack.extend_from_slice(&((b << 16) | a).to_be_bytes());

    Oid::hash_object(kind, bytes).unwrap()
}
