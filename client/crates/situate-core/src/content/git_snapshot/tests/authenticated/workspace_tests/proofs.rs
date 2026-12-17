use super::*;
use crate::{content::git_snapshot::additions, workspace_history::WorkspaceSnapshot};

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
    let (roots, manifest, packs) = publish(&mut log, capture, stage, vec![], true);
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
    assert!(visits.get() <= 2);
    let update = workspace::capture(&local, records(), Some(&received), false, LIMIT).unwrap();
    let (roots, _, packs) = publish(&mut log, update, stage, manifest.packs, true);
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
