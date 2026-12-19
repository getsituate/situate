use super::*;
use crate::{
    conversation_history::HistoryEntry, durable_storage::testing, workspace_history::local_tip,
};
use git2::Oid;
use std::{io::Write, path::PathBuf};

fn loose(repo: &Repository, id: Oid) -> PathBuf {
    let hex = id.to_string();
    repo.path().join("objects").join(&hex[..2]).join(&hex[2..])
}

fn seed_packed_tree(source: &Repository, destination: &Repository, tree: Oid) {
    let mut pack = source.packbuilder().unwrap();
    pack.insert_tree(tree).unwrap();
    let mut buf = git2::Buf::new();
    pack.write_buf(&mut buf).unwrap();
    let db = destination.odb().unwrap();
    let mut writer = db.packwriter().unwrap();
    writer.write_all(&buf).unwrap();
    writer.commit().unwrap();
}

#[test]
fn continuation_rechecks_unchanged_chats_and_retries_both_durability_barriers() {
    let source = workspace_folder();
    let root = source.path().canonicalize().unwrap();
    let store = ContentStore::open(&root).unwrap();
    let storage = Storage::open(&root, "sender").unwrap();
    let garden = storage.create_conversation("garden", "Garden").unwrap();
    for i in 0..64 {
        storage
            .create_conversation(&format!("chat{i}"), "Notes")
            .unwrap();
    }
    let private = tempfile::tempdir().unwrap();
    let stage = private.path();
    let selection = store.select_git_history(&root, stage).unwrap();
    let mut log = genesis();
    let _decoder = crate::sync_pack::decode_fixture();
    let mut payloads = Vec::new();
    let mut publish_chats = |previous: Option<workspace::WorkspaceHistory>| {
        let mut bytes = Vec::new();
        sync_portable_conversations::capture_stream(&storage, &mut bytes, LIMIT).unwrap();
        let records = workspace::Records {
            settings: &sync_portable_inventory::capture_header(&root).unwrap(),
            conversations: bytes.as_slice(),
            conversation_limit: LIMIT,
            plugins: &sync_portable_plugins::capture_portable(&root).unwrap(),
            drafts: &portable_drafts::capture(&root).unwrap(),
        };
        let capture =
            workspace::capture(&selection, records, previous.as_ref(), false, LIMIT).unwrap();
        let (roots, manifest, packs) = publish(
            &mut log,
            capture,
            stage,
            std::mem::take(&mut payloads),
            true,
        );
        payloads = manifest.packs;
        let history = match previous {
            None => workspace::stage(
                packs,
                &roots,
                log.git_targets(),
                NETWORK_PREFLIGHT_CAPS,
                stage,
            ),
            Some(base) => workspace::extend(
                base,
                packs,
                &roots,
                log.git_targets(),
                NETWORK_PREFLIGHT_CAPS,
            ),
        }
        .unwrap();
        (history, bytes)
    };
    let (base, before) = publish_chats(None);
    let first = base.target();
    let local = Repository::open_bare(root.join(".situate/history.git")).unwrap();
    let staged = Repository::open_bare(base.files().path()).unwrap();
    let chats = staged.find_tree(base.owner_trees()[0]).unwrap();
    let packed = chats.get_path(Path::new("chats/chat0")).unwrap().id();
    seed_packed_tree(&staged, &local, packed);
    let unchanged = chats
        .get_path(Path::new("chats/chat1/metadata.json"))
        .unwrap()
        .id();
    drop(chats);
    drop(staged);
    let mut config = local
        .config()
        .unwrap()
        .open_level(git2::ConfigLevel::Local)
        .unwrap();
    config.set_bool("core.fsyncObjectFiles", false).unwrap();
    assert!(store.retain_workspace_history(&base).is_err());
    assert!(!local.odb().unwrap().exists(first));
    config.set_bool("core.fsyncObjectFiles", true).unwrap();
    drop(config);
    store.retain_workspace_history(&base).unwrap();
    assert!(!loose(&local, packed).exists());

    let mut image = b"\x89PNG\r\n\x1a\n".to_vec();
    image.resize((1 << 20) + 1, 0);
    let basil = storage
        .put_attachment("image/png", "basil.png", &image)
        .unwrap();
    let entry = HistoryEntry::new(
        "ask",
        None,
        "message",
        serde_json::json!({"message":{
            "role":"user","timestamp":1,"content":[{
                "type":"image","mimeType":"image/png","data":format!("attachment:{}", basil.id)
            }]
        }}),
    );
    storage
        .append_conversation_entries("garden", garden.revision, &[entry], Some("ask"))
        .unwrap();
    let (next, after) = publish_chats(Some(base));
    let path = loose(&local, unchanged);
    let original = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"truncated").unwrap();
    assert!(store.retain_workspace_history(&next).is_err());
    assert_eq!(local_tip(&local).unwrap(), Some(first));
    assert_eq!(fs::read(&path).unwrap(), b"truncated");
    fs::write(&path, &original).unwrap();

    let recording = testing::start();
    recording.fail_after(0);
    assert!(store.retain_workspace_history(&next).is_err());
    assert_eq!(local_tip(&local).unwrap(), Some(first));
    assert!(local.odb().unwrap().exists(next.target()));
    recording.fail_after(1);
    assert!(store.retain_workspace_history(&next).is_err());
    assert_eq!(local_tip(&local).unwrap(), Some(next.target()));
    drop(recording);

    // A matching ref after a failed control flush is not proof of installation.
    fs::remove_file(&path).unwrap();
    assert!(store.retain_workspace_history(&next).is_err());
    fs::write(&path, original).unwrap();
    store.retain_workspace_history(&next).unwrap();
    let second = next.target();
    drop(next);
    drop(store);
    drop(local);

    let reopened = Repository::open_bare(root.join(".situate/history.git")).unwrap();
    assert_eq!(local_tip(&reopened).unwrap(), Some(second));
    assert_eq!(
        reopened.find_commit(second).unwrap().parent_id(0).unwrap(),
        first
    );
    for (id, expected) in [(first, before), (second, after)] {
        let tree = reopened.find_commit(id).unwrap().tree().unwrap();
        let chats = tree
            .get_path(Path::new(".situate/conversations"))
            .unwrap()
            .id();
        let mut actual = Vec::new();
        sync_portable_conversations::read_git_tree(&reopened, chats, &mut actual, LIMIT).unwrap();
        assert_eq!(actual, expected);
    }
}
