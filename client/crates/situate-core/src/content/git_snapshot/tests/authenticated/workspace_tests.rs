use super::*;
use crate::{
    ai_storage::Storage,
    content::{ContentStore, Draft, portable_drafts},
    plugins::sources,
    sync_portable_conversations, sync_portable_inventory, sync_portable_plugins,
};
use git2::Repository;
use std::fs;

mod aging;
mod proofs;

fn workspace_folder() -> tempfile::TempDir {
    let source = tempfile::tempdir().unwrap();
    let marker = source.path().join(".situate");
    fs::create_dir(&marker).unwrap();
    fs::write(
        marker.join("workspace.json"),
        include_bytes!("../../../../sync_portable_inventory/fixtures/identity.fixture"),
    )
    .unwrap();
    fs::write(
        marker.join("migrations.json"),
        include_bytes!(
            "../../../../sync_portable_inventory/fixtures/migrations-2026.11.27.fixture"
        ),
    )
    .unwrap();
    source
}

#[test]
fn a_local_only_checkpoint_is_not_exported_after_the_chat_is_removed() {
    let source = workspace_folder();
    let root = source.path().canonicalize().unwrap();
    let private = tempfile::tempdir().unwrap();
    let store = ContentStore::open(&root).unwrap();
    let storage = Storage::open(&root, "sender").unwrap();
    storage
        .create_conversation("garden", "Garden notes")
        .unwrap();
    let chat = root.join(".situate/conversations/garden");
    let metadata = chat.join("metadata.json");
    let mut record: serde_json::Value =
        serde_json::from_slice(&fs::read(&metadata).unwrap()).unwrap();
    record["selectedEntryId"] = "migration-1".into();
    fs::write(metadata, serde_json::to_vec(&record).unwrap()).unwrap();
    fs::write(chat.join("history.jsonl"), concat!(
        r#"{"version":1,"id":"migration-1","parentId":null,"type":"legacy","data":{"scope":"runtime","field":"extension","value":"private"}}"#, "\n"
    )).unwrap();
    let checkpoint = || {
        let snapshot =
            crate::workspace_history::WorkspaceSnapshot::capture(&root, "sender", private.path())
                .unwrap();
        store.record_workspace(&snapshot).unwrap()
    };
    let old = checkpoint();
    fs::remove_dir_all(chat).unwrap();
    assert_ne!(checkpoint(), old);
    let mut conversations = Vec::new();
    sync_portable_conversations::capture_stream(&storage, &mut conversations, LIMIT).unwrap();
    let selection = store.select_git_history(&root, private.path()).unwrap();
    let records = workspace::Records {
        settings: &sync_portable_inventory::capture_header(&root).unwrap(),
        conversations: conversations.as_slice(),
        conversation_limit: LIMIT,
        plugins: &sync_portable_plugins::capture_portable(&root).unwrap(),
        drafts: &portable_drafts::capture(&root).unwrap(),
    };
    assert!(workspace::capture(&selection, records, None, false, LIMIT).is_err());
}

#[test]
fn signed_workspace_ranges_restore_every_owner_without_device_state() {
    round_trip(0);
}

#[test]
#[ignore = "Creates five years of file edits and restores multiple authenticated ranges"]
fn signed_workspace_restores_five_year_history_and_extends_it() {
    round_trip(182_500);
}

fn round_trip(edits: u32) {
    let source = workspace_folder();
    let root = source.path().canonicalize().unwrap();
    let marker = root.join(".situate");
    fs::write(marker.join("working-method.md"), "Ask before pruning.").unwrap();
    fs::write(marker.join("layout.json"), "device-only").unwrap();
    fs::write(root.join("Garden.md"), "Water twice weekly.").unwrap();
    let mut store = ContentStore::open(&root).unwrap();
    store
        .stage_draft(&Draft {
            path: "planning.md".into(),
            base: None,
            text: "Plant bulbs".into(),
        })
        .unwrap();
    let storage = Storage::open(&root, "sender").unwrap();
    storage
        .create_conversation("garden", "Garden notes")
        .unwrap();
    sources::create(&root, "sample").unwrap();
    sources::write(&root, "sample", "plugin.json", r#"{"description":"Garden","id":"sample","schemaVersion":3,"name":"Sample","skills":["SKILL.md"]}"#, None).unwrap();
    sources::write(&root, "sample", "SKILL.md", "Before\n", None).unwrap();
    let header = sync_portable_inventory::capture_header(&root).unwrap();
    let plugins = sync_portable_plugins::capture_portable(&root).unwrap();
    let drafts = portable_drafts::capture(&root).unwrap();
    let mut conversations = Vec::new();
    sync_portable_conversations::capture_stream(&storage, &mut conversations, LIMIT).unwrap();
    let records = || workspace::Records {
        settings: &header,
        conversations: conversations.as_slice(),
        conversation_limit: LIMIT,
        plugins: &plugins,
        drafts: &drafts,
    };
    let check = |history: &workspace::WorkspaceHistory| {
        let mut bytes = Vec::new();
        let restored = history.read_records(&mut bytes, LIMIT).unwrap();
        assert_eq!(restored.settings, header);
        assert_eq!(restored.drafts, drafts);
        assert!(restored.plugins == plugins);
        assert_eq!(bytes, conversations);
        let repo = Repository::open_bare(history.files().path()).unwrap();
        let commit = repo.find_commit(history.target()).unwrap();
        let tree = commit.tree().unwrap();
        for path in [
            "Garden.md",
            ".situate/working-method.md",
            ".situate/settings/workspace.json",
            ".situate/conversations/chats/garden/metadata.json",
            ".situate/plugins/packages/sample/code/SKILL.md",
        ] {
            assert!(tree.get_path(Path::new(path)).is_ok(), "{path}");
        }
        assert!(
            tree.get_path(Path::new(".situate/settings/layout.json"))
                .is_err()
        );
        assert!(
            !repo
                .odb()
                .unwrap()
                .exists(git2::Oid::hash_object(git2::ObjectType::Blob, b"device-only").unwrap())
        );
        assert_eq!(repo.head().unwrap().target(), Some(history.target()));
    };
    let mut log = genesis();
    let private = tempfile::tempdir().unwrap();
    let stage = private.path();
    // Neither unreferenced objects nor duplicate owner content in the file ODB
    // should change the selected closure.
    let odb = Repository::open_bare(marker.join("history.git")).unwrap();
    odb.blob(b"device-only").unwrap();
    odb.blob(&fs::read(marker.join("workspace.json")).unwrap())
        .unwrap();
    store.create_text("copy.md", "Before\n").unwrap();
    if edits > 0 {
        aging::append_edits(&odb, &root, edits);
    }
    let offline =
        crate::workspace_history::WorkspaceSnapshot::capture(&root, "sender", stage).unwrap();
    let checkpoint = store.record_workspace(&offline).unwrap();
    let mut basis = crate::content::GitHistoryBasis::default();
    let reader = crate::content::GitHistoryReader::open(&root).unwrap();
    let timer = std::time::Instant::now();
    let selection = reader
        .select_git_history_with_basis(stage, &mut basis)
        .unwrap();
    let capture = workspace::capture(
        &selection,
        records(),
        None,
        false,
        crate::sync_pack::WORKSPACE_STORAGE_BYTES,
    )
    .unwrap();
    if edits > 0 {
        assert!(capture.packs.len() > 1);
        eprintln!(
            "Initial capture: {:?} ({} packs)",
            timer.elapsed(),
            capture.packs.len()
        );
    }
    assert_eq!(capture.roots.active, checkpoint);
    let (first, manifest, packs) = publish(&mut log, capture, stage, Vec::new(), true);
    let _decoder = crate::sync_pack::decode_fixture();
    let timer = std::time::Instant::now();
    let history = workspace::stage(
        packs,
        &first,
        log.git_targets(),
        NETWORK_PREFLIGHT_CAPS,
        stage,
    )
    .unwrap();
    assert_eq!(history.files().roots(), selection.roots());
    history.recheck(&first, log.git_targets()).unwrap();
    assert!(history.recheck(&first, &[]).is_err());
    let mut wrong = first.clone();
    wrong.active = selection.roots().active;
    assert!(history.recheck(&wrong, log.git_targets()).is_err());
    check(&history);

    if edits > 0 {
        eprintln!(
            "Restored {} pack bytes in {:?}",
            manifest.packs.iter().map(|p| p.byte_length).sum::<u64>(),
            timer.elapsed()
        );
    }
    let timer = std::time::Instant::now();
    store.create_text("spring.md", "Tulips").unwrap();
    let update = store.record_workspace(&offline).unwrap();
    if edits == 0 {
        let pending = workspace::capture(&selection, records(), None, false, LIMIT).unwrap();
        assert_eq!(pending.roots.active, checkpoint);
    }
    drop(selection);
    crate::content::git_snapshot::basis::VISITS.set(0);
    let selection = reader
        .select_git_history_with_basis(stage, &mut basis)
        .unwrap();
    assert!(crate::content::git_snapshot::basis::VISITS.get() <= 2);
    let next = workspace::capture(&selection, records(), Some(&history), false, LIMIT).unwrap();
    assert_eq!(next.roots.active, update);
    let (second, incremental, packs) = publish(&mut log, next, stage, manifest.packs.clone(), true);
    assert_eq!(incremental.packs.len(), manifest.packs.len() + 1);
    assert!(incremental.packs.last().unwrap().byte_length < manifest.packs[0].byte_length);
    let first_tip = history.files().roots().active;
    let repo = Repository::open_bare(marker.join("history.git")).unwrap();
    let (added, removed) = repo
        .graph_ahead_behind(selection.roots().active, first_tip)
        .unwrap();
    assert!(added > 0 && removed == 0);
    crate::content::git_snapshot::basis::VISITS.set(0);
    let history = workspace::extend(
        history,
        packs,
        &second,
        log.git_targets(),
        NETWORK_PREFLIGHT_CAPS,
    )
    .unwrap();
    assert_eq!(crate::content::git_snapshot::basis::VISITS.get(), added);
    assert_eq!(history.files().roots(), selection.roots());
    check(&history);
    let repo = Repository::open_bare(history.files().path()).unwrap();
    let commit = repo.find_commit(second.active).unwrap();
    assert_eq!(commit.parent_id(0).unwrap(), first.active);
    let package = sources::head(&root, "sample").unwrap();
    assert_eq!(
        commit.parent_id(commit.parent_count() - 1).unwrap(),
        selection.roots().active
    );
    assert!(
        commit
            .parent_ids()
            .any(|id| id.to_string() == package.revision)
    );
    assert_eq!(
        repo.refname_to_id("refs/heads/main").unwrap(),
        second.active
    );
    assert!(commit.tree().unwrap().get_name("spring.md").is_some());

    if edits > 0 {
        eprintln!(
            "Added {} bytes and verified the update in {:?}",
            incremental.packs.last().unwrap().byte_length,
            timer.elapsed()
        );
    }
    let fresh = tempfile::tempdir().unwrap();
    let capture = workspace::capture(
        &selection,
        records(),
        Some(&history),
        true,
        crate::sync_pack::WORKSPACE_STORAGE_BYTES,
    )
    .unwrap();
    let (third, replacement, packs) = publish(&mut log, capture, fresh.path(), Vec::new(), true);
    let restored = workspace::stage(
        packs,
        &third,
        log.git_targets(),
        NETWORK_PREFLIGHT_CAPS,
        fresh.path(),
    )
    .unwrap();
    check(&restored);
    assert_eq!(restored.files().roots(), selection.roots());
    let repo = Repository::open_bare(restored.files().path()).unwrap();
    assert!(
        repo.graph_descendant_of(third.active, first.active)
            .unwrap()
    );
    if edits == 0 {
        drop(repo);
        use crate::content::{git_snapshot::restore_history, sync_apply};
        use cap_std::{ambient_authority, fs::Dir};
        let peer = tempfile::tempdir().unwrap();
        let other = Dir::open_ambient_dir(peer.path(), ambient_authority()).unwrap();
        other.create_dir(".situate").unwrap();
        restore_history(
            history.into_files(),
            &other,
            &other.open_dir(".situate").unwrap(),
            ".situate",
        )
        .unwrap();
        let mut writer = ContentStore::open(peer.path()).unwrap();
        writer.create_text("remote.md", "Sage").unwrap();
        let remote = writer.select_git_history(peer.path(), stage).unwrap();
        let proposal =
            workspace::capture(&remote, records(), Some(&restored), false, LIMIT).unwrap();
        let (fourth, previous, packs) = publish(&mut log, proposal, stage, replacement.packs, true);
        let remote_history = workspace::extend(
            restored,
            packs,
            &fourth,
            log.git_targets(),
            NETWORK_PREFLIGHT_CAPS,
        )
        .unwrap();

        let before = store.select_git_history(&root, stage).unwrap();
        crate::content::git_snapshot::basis::VISITS.set(0);
        let preview = sync_apply::prepare_workspace_fast_forward(&before, &remote_history).unwrap();
        assert_eq!(crate::content::git_snapshot::basis::VISITS.get(), 0);
        drop(preview);
        store.create_text("local.md", "Mint").unwrap();
        let branch = store.record_workspace(&offline).unwrap();
        let local = reader
            .select_git_history_with_basis(stage, &mut basis)
            .unwrap();
        assert!(store.git_selection_is_current(&local).unwrap());
        let review = local.stage_for_review().unwrap();
        assert!(store.git_selection_is_current(&local).unwrap());
        let (plan, proof) = sync_apply::prepare_workspace_merge(
            &local,
            &review,
            remote_history.files(),
            "Conflict copy",
            stage,
        )
        .unwrap();
        assert_eq!(proof.local_predecessor, local.roots().active);
        assert_eq!(proof.incoming_source, remote.roots().active);
        assert!(store.git_selection_is_current(&local).unwrap());
        plan.apply(&mut store).unwrap();
        let merged = store.select_git_history(&root, stage).unwrap();
        let proposal =
            workspace::capture(&merged, records(), Some(&remote_history), false, LIMIT).unwrap();
        let (fifth, latest, packs) = publish(&mut log, proposal, stage, previous.packs, true);
        let joined = workspace::extend(
            remote_history,
            packs,
            &fifth,
            log.git_targets(),
            NETWORK_PREFLIGHT_CAPS,
        )
        .unwrap();
        let repo = Repository::open_bare(joined.files().path()).unwrap();
        let target = repo.find_commit(fifth.active).unwrap();
        assert!(fifth.retained.is_empty());
        let merge = repo.find_commit(merged.roots().active).unwrap();
        assert_eq!(target.parent_id(0).unwrap(), fourth.active);
        assert_eq!(target.parent_id(1).unwrap(), branch);
        assert_eq!(
            target.parent_id(target.parent_count() - 1).unwrap(),
            merge.id()
        );
        assert_eq!(
            merge.parent_ids().collect::<Vec<_>>(),
            [local.roots().active, remote.roots().active]
        );
        assert_eq!(
            merge.tree_id(),
            repo.find_commit(merged.roots().active).unwrap().tree_id()
        );
        assert!(writer.retain_workspace_history(&joined).is_err());
        sync_apply::prepare_resolved_addition(&remote, joined.files())
            .unwrap()
            .0
            .apply(&mut writer)
            .unwrap();
        writer.retain_workspace_history(&joined).unwrap();
        writer.retain_workspace_history(&joined).unwrap();
        let installed = Repository::open_bare(peer.path().join(".situate/history.git")).unwrap();
        assert_eq!(
            crate::workspace_history::local_tip(&installed).unwrap(),
            Some(fifth.active)
        );
        drop(writer);
        let reopened = ContentStore::open(peer.path()).unwrap();
        assert_eq!(reopened.read_text("local.md").unwrap().text, "Mint");
        assert_eq!(reopened.read_text("remote.md").unwrap().text, "Sage");

        // A checkpoint completed while the receipt was in flight. A failed
        // ref update must leave it available for retry after reopening.
        let unpublished = store.record_workspace(&offline).unwrap();
        assert_ne!(unpublished, fifth.active);
        let lock = odb.path().join("refs/heads/main.lock");
        fs::write(&lock, "busy").unwrap();
        assert!(store.retain_workspace_history(&joined).is_err());
        assert_eq!(
            crate::workspace_history::local_tip(&odb).unwrap(),
            Some(unpublished)
        );
        fs::remove_file(lock).unwrap();
        drop(store);

        // A loose object left by a partial import is not proof of its contents.
        let prior = third.active.to_string();
        let loose = odb
            .path()
            .join("objects")
            .join(&prior[..2])
            .join(&prior[2..]);
        let staged = Repository::open_bare(joined.files().path()).unwrap();
        let db = staged.odb().unwrap();
        let prior = db.read(third.active).unwrap();
        assert_eq!(
            odb.odb()
                .unwrap()
                .write(prior.kind(), prior.data())
                .unwrap(),
            third.active
        );
        let original = fs::read(&loose).unwrap();
        fs::remove_file(&loose).unwrap();
        fs::write(&loose, b"truncated").unwrap();
        let retry = ContentStore::open(&root).unwrap();
        assert!(retry.retain_workspace_history(&joined).is_err());
        assert_eq!(
            crate::workspace_history::local_tip(&odb).unwrap(),
            Some(unpublished)
        );
        assert_eq!(fs::read(&loose).unwrap(), b"truncated");
        drop(retry);
        fs::write(&loose, original).unwrap();
        let mut store = ContentStore::open(&root).unwrap();
        store.retain_workspace_history(&joined).unwrap();
        let bridge = crate::workspace_history::local_tip(&odb).unwrap().unwrap();
        let commit = odb.find_commit(bridge).unwrap();
        assert_eq!(commit.parent_id(0).unwrap(), fifth.active);
        assert_eq!(commit.parent_id(1).unwrap(), unpublished);
        store.retain_workspace_history(&joined).unwrap();
        assert_eq!(
            crate::workspace_history::local_tip(&odb).unwrap(),
            Some(bridge)
        );

        store.create_text("next.md", "Rose").unwrap();
        let local = store.select_git_history(&root, stage).unwrap();
        let proposal = workspace::capture(&local, records(), Some(&joined), false, LIMIT).unwrap();
        let (sixth, _, packs) = publish(&mut log, proposal, stage, latest.packs, true);
        let next = workspace::extend(
            joined,
            packs,
            &sixth,
            log.git_targets(),
            NETWORK_PREFLIGHT_CAPS,
        )
        .unwrap();
        let verified = Repository::open_bare(next.files().path()).unwrap();
        assert!(
            verified
                .graph_descendant_of(sixth.active, unpublished)
                .unwrap()
        );
        assert_eq!(
            verified
                .find_commit(sixth.active)
                .unwrap()
                .parent_id(0)
                .unwrap(),
            fifth.active
        );
    }
}
