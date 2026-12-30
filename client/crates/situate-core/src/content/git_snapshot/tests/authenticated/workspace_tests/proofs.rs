use super::*;
use crate::{content::git_snapshot::additions, workspace_history::WorkspaceSnapshot};

#[test]
fn signed_chat_diff_checks_the_whole_preimage_and_installs_only_the_addition() {
    use crate::{conversation_history::HistoryEntry, sync_portable_conversations::ChatTrees};
    let source = workspace_folder();
    let root = source.path().canonicalize().unwrap();
    let store = ContentStore::open(&root).unwrap();
    let storage = Storage::open(&root, "sender").unwrap();
    let existing = storage.create_conversation("garden", "Garden").unwrap();
    let image = storage
        .put_attachment("image/png", "beds.png", b"\x89PNG\r\n\x1a\n\0\xff")
        .unwrap();
    let question = HistoryEntry::new(
        "ask",
        None,
        "message",
        serde_json::json!({"message":{
        "role":"user","timestamp":1,"content":[{"type":"image","mimeType":"image/png",
        "data":format!("attachment:{}",image.id)}]}}),
    );
    storage
        .append_conversation_entries(
            "garden",
            existing.revision,
            std::slice::from_ref(&question),
            Some("ask"),
        )
        .unwrap();
    let private = tempfile::tempdir().unwrap();
    let stage = private.path();
    let mut before = Vec::new();
    sync_portable_conversations::capture_stream(&storage, &mut before, LIMIT).unwrap();
    let local =
        sync_portable_conversations::reconstruct_stream(before.as_slice(), stage, LIMIT).unwrap();
    let destination = Storage::from_dir(
        cap_std::fs::Dir::open_ambient_dir(local.path(), cap_std::ambient_authority()).unwrap(),
        local.path(),
        "reader",
    );
    let trees = ChatTrees::default();
    let base = trees.git_snapshot(&destination, LIMIT).unwrap();
    let added = storage.create_conversation("beds", "Beds").unwrap();
    storage
        .append_conversation_entries("beds", added.revision, &[question], Some("ask"))
        .unwrap();
    let mut after = Vec::new();
    sync_portable_conversations::capture_stream(&storage, &mut after, LIMIT).unwrap();
    let digest = ChatTrees::default()
        .git_snapshot(&storage, LIMIT)
        .unwrap()
        .digest();
    let selection = store.select_git_history(&root, stage).unwrap();
    let records = workspace::Records {
        settings: &sync_portable_inventory::capture_header(&root).unwrap(),
        conversations: after.as_slice(),
        conversation_limit: LIMIT,
        plugins: &sync_portable_plugins::capture_portable(&root).unwrap(),
        drafts: &portable_drafts::capture(&root).unwrap(),
    };
    let capture = workspace::capture(&selection, records, None, false, LIMIT).unwrap();
    let mut log = genesis();
    let (roots, _, packs) = publish(&mut log, capture, stage, Vec::new());
    let _decoder = crate::sync_pack::decode_fixture();
    let history = workspace::stage_with_chats(
        packs,
        &roots,
        log.git_targets(),
        NETWORK_PREFLIGHT_CAPS,
        stage,
        Some(&base),
    )
    .unwrap();
    let plan = || {
        base.plan_change(&history, digest, stage, LIMIT)
            .unwrap()
            .unwrap()
    };
    let pending = plan();
    let archive = local.path().join("conversations/garden/archive.json");
    let original = fs::read(&archive).ok();
    fs::write(&archive, b"true").unwrap();
    assert_eq!(
        pending.install(&destination, &trees).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(destination.read_conversation("beds").unwrap().is_none());
    let divergent = trees.git_snapshot(&destination, LIMIT).unwrap();
    assert!(
        divergent
            .plan_change(&history, digest, stage, LIMIT)
            .unwrap()
            .is_none()
    );
    match original {
        Some(bytes) => fs::write(&archive, bytes).unwrap(),
        None => fs::remove_file(&archive).unwrap(),
    }
    plan().install(&destination, &trees).unwrap();
    let mut actual = Vec::new();
    sync_portable_conversations::capture_stream(&destination, &mut actual, LIMIT).unwrap();
    assert_eq!(actual, after);
    assert_eq!(
        destination.read_attachment(&image.id).unwrap().1,
        b"\x89PNG\r\n\x1a\n\0\xff"
    );
}

#[test]
fn signed_settings_update_requires_the_unchanged_plugin_tree_to_keep_its_source_parent() {
    let source = workspace_folder();
    let root = source.path().canonicalize().unwrap();
    let private = tempfile::tempdir().unwrap();
    let stage = private.path();
    let store = ContentStore::open(&root).unwrap();
    let empty = sync_portable_plugins::capture_portable(&root).unwrap();
    sources::create(&root, "sample").unwrap();
    sources::write(&root, "sample", "plugin.json", r#"{"description":"Garden","id":"sample","schemaVersion":3,"name":"Sample","skills":["SKILL.md"]}"#, None).unwrap();
    sources::write(&root, "sample", "SKILL.md", "Start", None).unwrap();
    let capture = || WorkspaceSnapshot::capture(&root, "sender", stage).unwrap();
    let first = store.record_workspace(&capture()).unwrap();
    let original = sync_portable_inventory::capture_header(&root).unwrap();
    fs::write(
        root.join(".situate/appearance.json"),
        br#"{"version":1,"accent":"sky"}"#,
    )
    .unwrap();
    let next = store.record_workspace(&capture()).unwrap();
    let settings = sync_portable_inventory::capture_header(&root).unwrap();
    assert_ne!(original, settings);
    let repo = Repository::open_bare(root.join(".situate/history.git")).unwrap();
    let update = repo.find_commit(next).unwrap();
    assert_eq!(update.parent_count(), 3);
    assert_eq!(update.parent_id(0).unwrap(), first);
    let mut objects = Vec::new();
    repo.odb()
        .unwrap()
        .foreach(|id| {
            if *id != next {
                objects.push(*id);
            }
            true
        })
        .unwrap();
    let _decoder = crate::sync_pack::decode_fixture();
    let receive = |active: git2::Oid| {
        let mut ids = objects.clone();
        ids.push(active);
        ids.sort_unstable();
        let packs = crate::sync_pack::export_workspace_ranges(
            &repo,
            &ids,
            &[active.as_bytes().try_into().unwrap()],
            stage,
            LIMIT,
            None,
        )
        .unwrap();
        let roots = GitHistoryRoots {
            active,
            retained: Vec::new(),
        };
        let mut log = genesis();
        let (roots, _, packs) = publish(
            &mut log,
            workspace::WorkspaceCapture { roots, packs },
            stage,
            vec![],
        );
        workspace::stage(
            packs,
            &roots,
            log.git_targets(),
            NETWORK_PREFLIGHT_CAPS,
            stage,
        )
    };
    let verified = receive(next).unwrap();
    let records = verified.read_other_records().unwrap();
    assert_eq!(records.settings, settings);
    assert!(
        verified
            .plan_plugin_step(
                &root,
                &records.plugins,
                &empty,
                std::iter::empty(),
                Sha256::digest(&records.plugins).into(),
                stage
            )
            .is_err()
    );

    // Every object is still reachable through the previous checkpoint.
    // The new checkpoint itself must attest to the selected source.
    let bytes = crate::workspace_history::checkpoint_bytes(
        &repo,
        &update.tree().unwrap(),
        &[&update.parent(0).unwrap(), &update.parent(2).unwrap()],
    )
    .unwrap();
    let missing = repo
        .odb()
        .unwrap()
        .write(git2::ObjectType::Commit, &bytes)
        .unwrap();
    assert!(receive(missing).is_err());
}

#[test]
fn signed_native_merges_reuse_the_proofs_after_an_edit() {
    let source = workspace_folder();
    let root = source.path().canonicalize().unwrap();
    let private = tempfile::tempdir().unwrap();
    let stage = private.path();
    additions::tests::merged_history(&root, 35);
    let mut store = ContentStore::open(&root).unwrap();
    let offline = WorkspaceSnapshot::capture(&root, "sender", stage).unwrap();
    let tip = store.record_workspace(&offline).unwrap();
    let header = sync_portable_inventory::capture_header(&root).unwrap();
    let plugins = sync_portable_plugins::capture_portable(&root).unwrap();
    let drafts = portable_drafts::capture(&root).unwrap();
    let storage = Storage::open(&root, "sender").unwrap();
    let mut stream = Vec::new();
    sync_portable_conversations::capture_stream(&storage, &mut stream, LIMIT).unwrap();
    let records = || workspace::Records {
        settings: &header,
        conversations: stream.as_slice(),
        conversation_limit: LIMIT,
        plugins: &plugins,
        drafts: &drafts,
    };
    let mut log = genesis();
    let reader = crate::content::GitHistoryReader::open(&root).unwrap();
    let mut basis = crate::content::GitHistoryBasis::default();
    let local = reader
        .select_git_history_with_basis(stage, &mut basis)
        .unwrap();
    assert!(local.roots().retained.is_empty());
    let capture = workspace::capture(&local, records(), None, false, LIMIT).unwrap();
    assert_eq!(capture.roots.active, tip);
    assert!(capture.roots.retained.is_empty());
    let (roots, manifest, packs) = publish(&mut log, capture, stage, vec![]);
    let _decoder = crate::sync_pack::decode_fixture();
    let received = workspace::stage(
        packs,
        &roots,
        log.git_targets(),
        NETWORK_PREFLIGHT_CAPS,
        stage,
    )
    .unwrap();
    assert_eq!(received.files().roots(), local.roots());
    let repo = Repository::open_bare(received.files().path()).unwrap();
    let parent = repo.find_commit(tip).unwrap().parent(0).unwrap();
    assert_eq!(parent.id(), local.roots().active);
    let mut walk = repo.revwalk().unwrap();
    walk.push(parent.id()).unwrap();
    assert_eq!(
        walk.filter(|id| repo
            .find_commit(*id.as_ref().unwrap())
            .unwrap()
            .parent_count()
            == 2)
            .count(),
        35
    );
    drop(local);

    store.create_text("later.md", "Sage").unwrap();
    let visits = &crate::content::git_snapshot::basis::VISITS;
    visits.set(0);
    let local = reader
        .select_git_history_with_basis(stage, &mut basis)
        .unwrap();
    #[cfg(target_os = "macos")]
    assert!(visits.get() <= 2);
    #[cfg(windows)]
    assert!(visits.get() >= 35);
    let update = workspace::capture(&local, records(), Some(&received), false, LIMIT).unwrap();
    let (roots, _, packs) = publish(&mut log, update, stage, manifest.packs);
    visits.set(0);
    let next = workspace::extend(
        received,
        packs,
        &roots,
        log.git_targets(),
        NETWORK_PREFLIGHT_CAPS,
    )
    .unwrap();
    assert!(visits.get() <= 2);
    assert_eq!(next.files().roots(), local.roots());
}
