use super::*;
use crate::{ai_storage::ConversationCache, conversation_history::ConversationMetadata};
use std::time::Instant;
use tempfile::TempDir;

fn workspace() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join(".situate")).unwrap();
    root
}

fn open(workspace: &TempDir, cache: &ConversationCache) -> Storage {
    Storage::open(&workspace.path().canonicalize().unwrap(), "same-scope")
        .unwrap()
        .with_conversation_cache(cache.clone())
}

fn page(storage: &Storage, archived: bool) -> Vec<ConversationSummary> {
    storage
        .list_conversation_navigation_page(archived, None)
        .unwrap()
}

fn seed(workspace: &TempDir, count: usize) {
    let root = workspace.path().join(".situate/conversations");
    fs::create_dir(&root).unwrap();
    for i in 0..count {
        let id = format!("chat-{i:05}");
        let dir = root.join(&id);
        fs::create_dir(&dir).unwrap();
        let mut metadata = ConversationMetadata::new(id, "Synthetic chat");
        metadata.last_user_message_at = Some((i / 2) as f64);
        fs::write(
            dir.join("metadata.json"),
            serde_json::to_vec(&metadata).unwrap(),
        )
        .unwrap();
    }
}

#[test]
fn metadata_storage_errors_fail_the_page_but_invalid_records_are_skipped() {
    let root = workspace();
    seed(&root, 2);
    let storage = open(&root, &ConversationCache::default());
    let path = root
        .path()
        .join(".situate/conversations/chat-00000/metadata.json");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(
        storage
            .list_conversation_navigation_page(false, None)
            .unwrap_err(),
        STORAGE
    );
    fs::remove_dir(&path).unwrap();
    fs::write(path, b"broken").unwrap();
    let rows = page(&storage, false);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "chat-00001");
}

#[test]
fn reopening_rechecks_a_negative_entry_even_with_a_matching_stamp() {
    let root = workspace();
    seed(&root, 1);
    let device = tempfile::tempdir().unwrap();
    let reopen = || {
        open(
            &root,
            &ConversationCache::default().with_navigation_directory(device.path().into()),
        )
    };
    let storage = reopen();
    let id = "chat-00000";
    assert_eq!(page(&storage, false)[0].id, id);
    let chats = storage.conversations_directory(false).unwrap().unwrap();
    let dir = chats.open_dir_nofollow(id).unwrap();
    let mut bytes = stamp(&dir).unwrap();
    bytes.extend_from_slice(id.as_bytes());
    bytes.extend_from_slice(&2_i32.to_le_bytes());
    bytes.extend_from_slice(&0_f64.to_le_bytes());
    let path = cache_path(device.path(), &identity(&storage)).unwrap();
    drop(storage);
    let db = Connection::open(path).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE chats SET archived=2, rank=0, stamp=?1 WHERE id=?2",
            params![digest(&SHA256, &bytes).as_ref(), id],
        )
        .unwrap(),
        1
    );
    drop(db);
    assert_eq!(page(&reopen(), false)[0].id, id);
}

#[test]
fn a_fresh_writer_promotes_off_page_chats_and_updates_both_partitions() {
    let root = workspace();
    seed(&root, 256);
    let cache = ConversationCache::default();
    assert_eq!(page(&open(&root, &cache), false)[0].id, "chat-00254");
    let writer = open(&root, &ConversationCache::default());
    let id = "chat-00100";
    let mut metadata = writer.read_conversation_metadata(id).unwrap().unwrap();
    metadata.last_user_message_at = Some(999.5);
    metadata.title = "Renamed".into();
    writer.update_conversation_metadata(&metadata, 0).unwrap();
    let reader = open(&root, &cache);
    let row = &page(&reader, false)[0];
    assert_eq!((&*row.id, &*row.title, row.revision), (id, "Renamed", 1));
    writer.set_conversation_archived(id, true).unwrap();
    assert_eq!(page(&reader, true)[0].id, id);
    assert_eq!(page(&reader, false)[0].id, "chat-00254");
    writer.set_conversation_archived(id, false).unwrap();
    assert_eq!(page(&reader, false)[0].id, id);
    writer.delete_conversation(id).unwrap();
    assert_eq!(page(&reader, false)[0].id, "chat-00254");
    assert!(page(&reader, true).is_empty());
}

#[test]
fn unannounced_directory_swaps_and_in_place_replacements_reconcile() {
    let root = workspace();
    seed(&root, 200);
    let storage = open(&root, &ConversationCache::default());
    assert_eq!(page(&storage, false)[0].id, "chat-00198");
    let chats = root.path().join(".situate/conversations");
    let swap = root.path().join("replacement");
    fs::create_dir(&swap).unwrap();
    let mut metadata = ConversationMetadata::new("chat-00180", "Received");
    metadata.last_user_message_at = Some(999.0);
    fs::write(
        swap.join("metadata.json"),
        serde_json::to_vec(&metadata).unwrap(),
    )
    .unwrap();
    fs::rename(chats.join("chat-00180"), root.path().join("retired")).unwrap();
    fs::rename(swap, chats.join("chat-00180")).unwrap();
    storage.create_conversation("local", "Local").unwrap();
    assert_eq!(page(&storage, false)[0].title, "Received");
    fs::write(chats.join("chat-00170/archive.json"), "true").unwrap();
    for _ in 0..4 {
        if let Some(row) = page(&storage, true).first() {
            assert_eq!(row.id, "chat-00170");
            return;
        }
    }
    panic!("archive change was not found in a full audit cycle");
}

#[test]
fn stale_or_corrupt_device_index_never_supplies_conversation_content() {
    let root = workspace();
    let device = tempfile::tempdir().unwrap();
    let reopen = || {
        open(
            &root,
            &ConversationCache::default().with_navigation_directory(device.path().to_owned()),
        )
    };
    let storage = reopen();
    storage
        .create_conversation("one", "Private synthetic title")
        .unwrap();
    assert_eq!(page(&storage, false).len(), 1);
    drop(storage);
    let dir = device.path().join("conversation-navigation-v1");
    let path = fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"SQLite format 3"));
    assert!(!String::from_utf8_lossy(&bytes).contains("Private synthetic title"));
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE chats SET archived=1", []).unwrap();
    drop(db);
    assert_eq!(page(&reopen(), false)[0].title, "Private synthetic title");
    let folder = root.path().join(".situate/conversations/one");
    fs::write(folder.join("archive.json"), "true").unwrap();
    assert!(page(&reopen(), false).is_empty());
    fs::write(&path, "not a database").unwrap();
    assert_eq!(page(&reopen(), true)[0].id, "one");
    assert!(fs::read(path).unwrap().starts_with(b"SQLite format 3"));
    let storage = reopen();
    assert_eq!(page(&storage, true).len(), 1);
    fs::write(folder.join("archive.json"), "false").unwrap();
    assert_eq!(page(&storage, false)[0].id, "one");
    fs::write(folder.join("archive.json"), "?").unwrap();
    assert!(
        storage
            .list_conversation_navigation_page(false, None)
            .is_err()
    );
    assert_eq!(fs::read(folder.join("archive.json")).unwrap(), b"?");
}

#[test]
fn a_portable_copy_does_not_inherit_the_original_installations_index() {
    use crate::sync_portable_conversations::{capture, reconstruct};
    let root = workspace();
    let other = workspace();
    let device = tempfile::tempdir().unwrap();
    let cache = ConversationCache::default().with_navigation_directory(device.path().into());
    let first = open(&root, &cache);
    first.create_conversation("one", "Original").unwrap();
    let bytes = capture(&first).unwrap();
    assert_eq!(page(&first, false)[0].title, "Original");
    assert_eq!(capture(&first).unwrap(), bytes);
    let stage = reconstruct(&bytes, device.path()).unwrap();
    fs::rename(
        stage.path().join("conversations"),
        other.path().join(".situate/conversations"),
    )
    .unwrap();
    let second = open(&other, &cache);
    second.set_conversation_archived("one", true).unwrap();
    assert!(page(&second, false).is_empty());
    assert_eq!(page(&second, true)[0].title, "Original");
    assert_eq!(page(&first, false)[0].title, "Original");
    assert_eq!(
        fs::read_dir(device.path().join("conversation-navigation-v1"))
            .unwrap()
            .count(),
        2
    );
    let local = open(
        &root,
        &ConversationCache::default().with_navigation_directory(root.path().into()),
    );
    assert_eq!(page(&local, false).len(), 1);
    assert!(!root.path().join("conversation-navigation-v1").exists());
}

#[test]
fn cursor_seeks_into_the_compound_index_and_preserves_null_and_timestamp_ties() {
    let root = workspace();
    seed(&root, 100);
    let storage = open(&root, &ConversationCache::default());
    storage
        .create_conversation("untimed", "No timestamp")
        .unwrap();
    let cursor = ConversationCursor {
        id: "chat-00000".into(),
        last_user_message_at: Some(0.0),
    };
    let rows = storage
        .list_conversation_navigation_page(false, Some(cursor))
        .unwrap();
    assert_eq!(
        rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["chat-00001", "untimed"]
    );
    let state = storage
        .conversation_indexes
        .navigation
        .state
        .lock()
        .unwrap();
    let db = &state.as_ref().unwrap().db;
    let plan: String = db
        .query_row(
            &format!("EXPLAIN QUERY PLAN {PAGE}"),
            params![false, 0, "chat-00000", 31],
            |row| row.get(3),
        )
        .unwrap();
    assert!(
        plan.contains("SEARCH chats USING COVERING INDEX navigation")
            && plan.contains("(rank,id)>(?,?)"),
        "{plan}"
    );
}

#[test]
#[ignore = "creates 50,000 synthetic chat directories"]
fn fifty_thousand_chat_keyset_pages() {
    let root = workspace();
    seed(&root, 50_000);
    let device = tempfile::tempdir().unwrap();
    let cache = || ConversationCache::default().with_navigation_directory(device.path().into());
    let session = cache();
    let start = Instant::now();
    assert_eq!(page(&open(&root, &session), false)[0].id, "chat-49998");
    eprintln!("cold: {:?}", start.elapsed());
    let mut times = Vec::new();
    for i in (0..50_000).step_by(500) {
        let start = Instant::now();
        let cursor = ConversationCursor {
            id: format!("chat-{i:05}"),
            last_user_message_at: Some((i / 2) as f64),
        };
        let rows = open(&root, &session)
            .list_conversation_navigation_page(false, Some(cursor))
            .unwrap();
        times.push(start.elapsed());
        assert_eq!(rows[0].id, format!("chat-{:05}", i + 1));
    }
    times.sort();
    eprintln!("warm p95: {:?}, max: {:?}", times[94], times[99]);
    drop(session);
    let start = Instant::now();
    assert_eq!(page(&open(&root, &cache()), false)[0].id, "chat-49998");
    eprintln!("reopen: {:?}", start.elapsed());
    assert!(times[94].as_millis() < 100);
}
