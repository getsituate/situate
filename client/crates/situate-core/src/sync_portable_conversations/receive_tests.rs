use super::*;

fn capture(storage: &Storage) -> ChatSnapshot {
    ChatTrees::default()
        .git_snapshot(storage, STREAM_LIMIT)
        .unwrap()
}

fn step(here: &ChatSnapshot, base: &ChatSnapshot, target: &ChatSnapshot) -> Option<ChatStep> {
    here.plan_independent_tree(
        target.open().unwrap().path(),
        base.tree,
        (target.tree, &target.verified),
        &std::env::temp_dir(),
        STREAM_LIMIT,
    )
    .unwrap()
}

fn direct(here: &ChatSnapshot, target: &ChatSnapshot) -> Option<ChatChange> {
    here.plan_tree_change(
        target.open().unwrap().path(),
        (target.tree, &target.verified),
        target.digest(),
        &std::env::temp_dir(),
        STREAM_LIMIT,
    )
    .unwrap()
}

fn rename(store: &Storage, id: &str, title: &str) {
    let mut metadata = store.read_conversation_metadata(id).unwrap().unwrap();
    metadata.title = title.into();
    store
        .update_conversation_metadata(&metadata, metadata.revision)
        .unwrap();
}

#[test]
fn equivalent_renames_keep_the_higher_revision_and_independent_archive_change() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store.create_conversation("notes", "Notes").unwrap();
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    rename(&local, "notes", "Final");
    local.set_conversation_archived("notes", true).unwrap();
    rename(&remote, "notes", "Draft");
    rename(&remote, "notes", "Final");
    let revision = remote
        .read_conversation_metadata("notes")
        .unwrap()
        .unwrap()
        .revision;
    let here = capture(&local);
    let there = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    base.install(&here.open().unwrap()).unwrap();
    for (store, left, right) in [(&local, &here, &there), (&remote, &there, &here)] {
        let plan = step(left, &base, right).unwrap();
        assert!(plan.complete && plan.copy_details().is_none());
        plan.install(store, &ChatTrees::default()).unwrap();
        let chat = store.read_conversation_metadata("notes").unwrap().unwrap();
        assert_eq!(chat.revision, revision);
        assert_eq!(chat.title, "Final");
        assert!(store.conversation_archived_unlocked("notes").unwrap());
    }
    assert_eq!(capture(&local).digest(), capture(&remote).digest());
}

#[test]
fn deletion_of_an_unchanged_saved_draft_is_independent_of_open_views() {
    struct Open;
    impl RetainedChat for Open {
        fn has_draft(&self) -> io::Result<bool> {
            Ok(false)
        }
    }
    for open in [true, false] {
        let a = Fixture::new();
        let b = Fixture::new();
        let local = a.storage();
        let remote = b.storage();
        for store in [&local, &remote] {
            store
                .create_conversation_with_draft(
                    "notes",
                    "",
                    "Shared".into(),
                    Default::default(),
                    None,
                    false,
                )
                .unwrap();
        }
        let trees = ChatTrees::default();
        let owner = std::sync::Arc::new(Open);
        if open {
            trees.watch_retained("notes", owner.clone());
        }
        let peer = ChatTrees::default();
        let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        remote.delete_conversation("notes").unwrap();
        let deleted = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        let step = step(
            &trees.git_snapshot(&local, STREAM_LIMIT).unwrap(),
            &base,
            &deleted,
        )
        .unwrap();
        assert!(step.copy_details().is_none());
        step.install(&local, &trees).unwrap();
        assert_eq!(snapshot(&local), snapshot(&remote));
    }
}

#[test]
fn a_retained_draft_protects_the_chat_even_after_deletion_was_planned() {
    struct Draft(std::sync::atomic::AtomicBool);
    impl RetainedChat for Draft {
        fn has_draft(&self) -> io::Result<bool> {
            Ok(self.0.load(std::sync::atomic::Ordering::SeqCst))
        }
    }
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let trees = ChatTrees::default();
    let draft = std::sync::Arc::new(Draft(false.into()));
    trees.watch_retained("retained", draft.clone());
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    remote.delete_conversation("retained").unwrap();
    let deleted = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let here = trees.git_snapshot(&local, STREAM_LIMIT).unwrap();
    let plan = direct(&here, &deleted).unwrap();
    draft.0.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(plan.install(&local, &trees).is_err());
    assert!(direct(&here, &deleted).is_none());
    let preserved = step(&here, &base, &deleted).unwrap();
    assert_eq!(preserved.copy_details().unwrap().0, "retained");
    preserved.install(&local, &trees).unwrap();
    rename(&local, "retained", "Writable");
    assert_eq!(
        local.read_conversation("retained").unwrap().unwrap().title,
        "Writable"
    );
}

#[test]
fn a_repeated_matching_rename_accepts_a_continuation_at_a_lower_revision() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    rename(&local, DEVELOPMENT, "One");
    rename(&local, DEVELOPMENT, "Two");
    for store in [&local, &remote] {
        rename(store, DEVELOPMENT, "Same title");
    }
    append_messages(&remote, ["remote".into()]);
    let incoming = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let before = local
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    step(&capture(&local), &base, &incoming)
        .expect("receive the continuation")
        .install(&local, &ChatTrees::default())
        .unwrap();
    let after = local
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    assert!(after.revision > before.revision);
    assert_eq!(after.selected_entry_id.as_deref(), Some("remote"));
    assert_eq!(after.title, "Same title");
}

#[test]
fn an_identical_rename_can_be_acknowledged_after_a_local_continuation() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for store in [&local, &remote] {
        rename(store, DEVELOPMENT, "Same title");
    }
    append_messages(&local, ["local".into()]);
    let here = capture(&local);
    let published = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let confirm = step(&here, &base, &published).unwrap();
    assert!(confirm.complete && confirm.copy_details().is_none());
    assert_eq!(confirm.after, here.digest());
    confirm.install(&local, &ChatTrees::default()).unwrap();
    assert_eq!(capture(&local).digest(), here.digest());
}

fn append_image(remote: &Storage, tip: &str) -> String {
    append_image_to(remote, DEVELOPMENT, tip)
}

fn append_image_to(remote: &Storage, id: &str, tip: &str) -> String {
    let chat = remote.read_conversation_metadata(id).unwrap().unwrap();
    let image = remote
        .put_attachment("image/gif", "design.gif", IMAGE)
        .unwrap();
    let message = crate::conversation_history::HistoryEntry::new(
        tip,
        chat.selected_entry_id,
        "message",
        json!({"message":{"role":"user","timestamp":1,"content":[
            {"type":"image","mimeType":"image/gif","data":format!("attachment:{}", image.id)}
        ]}}),
    );
    remote
        .append_conversation_entries(id, chat.revision, &[message], Some(tip))
        .unwrap();
    image.id
}

fn rename_garden(local: &Storage) -> crate::conversation_history::HistoryEntry {
    let action = crate::conversation_history::HistoryEntry::new(
        "rename-entry",
        Some("start".into()),
        "action",
        json!({"actionId":"rename","action":{"version":1,"type":"renameTitle","expected":"Garden","title":"My garden"}}),
    );
    local
        .append_conversation_entries(
            DEVELOPMENT,
            1,
            std::slice::from_ref(&action),
            Some("rename-entry"),
        )
        .unwrap();
    rename(local, DEVELOPMENT, "My garden");
    action
}

#[test]
fn the_author_of_a_queued_follow_up_can_receive_a_merged_rename() {
    let a = Fixture::new();
    let b = Fixture::new();
    let author = a.storage();
    let editor = b.storage();
    for store in [&author, &editor] {
        development_chat(store);
        append_messages(store, ["start".into()]);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&author, STREAM_LIMIT).unwrap();
    let queued = crate::conversation_history::HistoryEntry::new(
        "queued",
        Some("start".into()),
        "message",
        json!({
            "message":{"role":"user","timestamp":2,"content":"Wait"},
            "input":{"id":"input","kind":"followUp","state":"waiting","timestamp":2,
                     "attachments":[],"references":[]}
        }),
    );
    author
        .append_conversation_entries(DEVELOPMENT, 1, &[queued], Some("queued"))
        .unwrap();
    let pending = || {
        author
            .read_conversation(DEVELOPMENT)
            .unwrap()
            .unwrap()
            .runtime
            .unwrap()
            .pending
    };
    let original = pending();
    assert_eq!(original.len(), 1);
    let continued = peer.git_snapshot(&author, STREAM_LIMIT).unwrap();
    rename_garden(&editor);
    step(&capture(&editor), &base, &continued)
        .expect("merge the rename with the queued input")
        .install(&editor, &ChatTrees::default())
        .unwrap();
    let merged = capture(&editor);
    continued.install(&merged.open().unwrap()).unwrap();
    let receipt = step(&continued, &continued, &merged).expect("receive the merged rename");
    assert!(receipt.complete && receipt.copy_details().is_none());
    receipt.install(&author, &ChatTrees::default()).unwrap();
    let record = author
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    assert_eq!(record.title, "My garden");
    assert_eq!(record.selected_entry_id.as_deref(), Some("queued"));
    assert_eq!(pending(), original);
    assert_eq!(capture(&author).digest(), merged.digest());
}

#[test]
fn a_persisted_rename_action_merges_with_a_continuation_in_both_directions() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
        append_messages(store, ["start".into()]);
    }
    let left = ChatTrees::default();
    let right = ChatTrees::default();
    let base = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let action = rename_garden(&local);
    append_messages(&remote, ["one".into()]);
    append_image(&remote, "two");
    let renamed_branch = reconstruct_stream(
        snapshot(&local).0.as_slice(),
        &std::env::temp_dir(),
        STREAM_LIMIT,
    )
    .unwrap();
    let branch = reconstruct_stream(
        snapshot(&remote).0.as_slice(),
        &std::env::temp_dir(),
        STREAM_LIMIT,
    )
    .unwrap();
    let renamed = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    let continued = right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for (store, here, there) in [
        (&local, &renamed, &continued),
        (&remote, &continued, &renamed),
    ] {
        let change = step(here, &base, there).expect("merge the rename action");
        assert!(change.complete && change.copy_details().is_none());
        change.install(store, &ChatTrees::default()).unwrap();
        let chat = store
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap();
        assert_eq!(chat.title, "My garden");
        assert_eq!(chat.selected_entry_id.as_deref(), Some("two"));
        assert_eq!(
            store
                .read_conversation_entry(DEVELOPMENT, "rename-entry")
                .unwrap()
                .as_ref(),
            Some(&action)
        );
        let installed = capture(store);
        let receipt = step(&installed, &base, there).expect("recognize the merge");
        assert_eq!(receipt.after, installed.digest());
    }
    assert_eq!(snapshot(&local), snapshot(&remote));
    let c = Fixture::new();
    let offline = c.storage();
    development_chat(&offline);
    append_messages(&offline, ["start".into()]);
    append_messages(&offline, ["offline".into()]);
    let published = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    let deleted_fixture = Fixture::new();
    let deleted = deleted_fixture.storage();
    development_chat(&deleted);
    append_messages(&deleted, ["start".into()]);
    deleted.delete_conversation(DEVELOPMENT).unwrap();
    let preserve = step(&capture(&deleted), &base, &renamed).unwrap();
    let copy = preserve.copy_details().unwrap().0.to_owned();
    preserve.install(&deleted, &ChatTrees::default()).unwrap();
    let advance = step(&capture(&deleted), &renamed, &published).expect("advance the renamed copy");
    assert!(advance.complete && advance.copy_details().is_none());
    advance.install(&deleted, &ChatTrees::default()).unwrap();
    let record = deleted.read_conversation_metadata(&copy).unwrap().unwrap();
    assert_eq!(record.selected_entry_id.as_deref(), Some("two"));
    assert_eq!(record.title, "My garden");
    assert_eq!(
        deleted
            .read_conversation_entry(&copy, "rename-entry")
            .unwrap()
            .as_ref(),
        Some(&action)
    );
    assert!(deleted.read_conversation(DEVELOPMENT).unwrap().is_none());
    let installed = capture(&deleted);
    let replay = step(&installed, &renamed, &published).unwrap();
    assert_eq!(replay.after, installed.digest());
    let author = open_records(&renamed_branch, "author").unwrap();
    append_messages(&author, ["after-rename".into()]);
    let split = step(&capture(&author), &renamed, &published)
        .expect("retain the continuation after publishing a rename");
    let second = split.copy_details().unwrap().0.to_owned();
    split.install(&author, &ChatTrees::default()).unwrap();
    for (chat, tip) in [(DEVELOPMENT, "after-rename"), (&second, "two")] {
        assert_eq!(
            author
                .read_conversation_metadata(chat)
                .unwrap()
                .unwrap()
                .selected_entry_id
                .as_deref(),
            Some(tip)
        );
        assert_eq!(
            author
                .read_conversation_entry(chat, "rename-entry")
                .unwrap()
                .as_ref(),
            Some(&action)
        );
    }
    let fork =
        step(&capture(&offline), &base, &published).expect("retain the offline continuation");
    let other = fork.copy_details().unwrap().0.to_owned();
    fork.install(&offline, &ChatTrees::default()).unwrap();
    for (chat, tip) in [(DEVELOPMENT, "offline"), (&other, "two")] {
        assert_eq!(
            offline
                .read_conversation_metadata(chat)
                .unwrap()
                .unwrap()
                .selected_entry_id
                .as_deref(),
            Some(tip)
        );
    }
    assert_eq!(
        offline
            .read_conversation_entry(&other, "rename-entry")
            .unwrap()
            .as_ref(),
        Some(&action)
    );
    let writer = open_records(&branch, "writer").unwrap();
    let peer = ChatTrees::default();
    let prior = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    assert_eq!(continued.digest(), prior.digest());
    append_messages(&writer, ["three".into()]);
    let later = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    let change = step(&capture(&local), &prior, &later).expect("receive another message");
    assert!(change.complete && change.copy_details().is_none());
    change.install(&local, &ChatTrees::default()).unwrap();
    assert_eq!(
        local
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap()
            .selected_entry_id
            .as_deref(),
        Some("three")
    );
    step(&capture(&remote), &prior, &later)
        .unwrap()
        .install(&remote, &ChatTrees::default())
        .unwrap();
    let merged = right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    assert_eq!(capture(&local).digest(), merged.digest());
    append_messages(&writer, ["without-rename".into()]);
    let independent = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    append_messages(&local, ["left".into()]);
    let other =
        step(&capture(&local), &later, &independent).expect("split across a detached rename");
    assert!(other.copy_details().is_some());
    append_messages(&remote, ["right".into()]);
    let incoming = right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let fork = step(&capture(&local), &merged, &incoming)
        .expect("retain both continuations after the rename");
    let copy = fork.copy_details().unwrap().0.to_owned();
    fork.install(&local, &ChatTrees::default()).unwrap();
    for (chat, tip) in [(DEVELOPMENT, "left"), (&copy, "right")] {
        assert_eq!(
            local
                .read_conversation_metadata(chat)
                .unwrap()
                .unwrap()
                .selected_entry_id
                .as_deref(),
            Some(tip)
        );
        assert_eq!(
            local
                .read_conversation_entry(chat, "rename-entry")
                .unwrap()
                .as_ref(),
            Some(&action)
        );
    }
}

#[test]
fn a_rename_and_an_independent_continuation_merge_in_both_directions() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
    }
    let left = ChatTrees::default();
    let right = ChatTrees::default();
    let base = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    rename(&local, DEVELOPMENT, "My garden");
    append_messages(&remote, ["one".into()]);
    append_messages(&remote, ["two".into()]);
    let renamed = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    let continued = right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for (store, here, there) in [
        (&local, &renamed, &continued),
        (&remote, &continued, &renamed),
    ] {
        let change = step(here, &base, there).unwrap();
        assert!(change.complete && change.copy_details().is_none());
        change.install(store, &ChatTrees::default()).unwrap();
        let chat = store
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap();
        assert_eq!(chat.title, "My garden");
        assert_eq!(chat.selected_entry_id.as_deref(), Some("two"));
        assert!(chat.revision > 2);
        let installed = capture(store);
        let receipt = step(&installed, &base, there).unwrap();
        assert!(receipt.complete && receipt.copy_details().is_none());
        assert_eq!(receipt.after, installed.digest());
    }
    assert_eq!(snapshot(&local), snapshot(&remote));
}

#[test]
fn independent_origin_copies_keep_both_development_links() {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let deleting = a.storage();
    let local = b.storage();
    let remote = c.storage();
    for store in [&deleting, &local, &remote] {
        development_chat(store);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&deleting, STREAM_LIMIT).unwrap();
    deleting.delete_conversation("retained").unwrap();
    let deleted = peer.git_snapshot(&deleting, STREAM_LIMIT).unwrap();
    for (store, title) in [(&local, "Local"), (&remote, "Remote")] {
        rename(store, "retained", title);
        step(&capture(store), &base, &deleted)
            .unwrap()
            .install(store, &ChatTrees::default())
            .unwrap();
    }
    let published = capture(&remote);
    deleted.install(&published.open().unwrap()).unwrap();
    let receive = |store: &Storage, base: &ChatSnapshot, target: &ChatSnapshot| {
        for _ in 0..6 {
            let change = step(&capture(store), base, target).expect("receive both origins");
            let complete = change.complete;
            change.install(store, &ChatTrees::default()).unwrap();
            if complete {
                return;
            }
        }
        panic!("origins did not converge");
    };
    receive(&local, &deleted, &published);
    let joined = capture(&local);
    published.install(&joined.open().unwrap()).unwrap();
    receive(&remote, &published, &joined);
    assert_eq!(snapshot(&local), snapshot(&remote));
    for store in [&local, &remote] {
        let mut titles = store
            .list_conversations_for_navigation()
            .unwrap()
            .into_iter()
            .filter_map(|chat| {
                store
                    .read_conversation_metadata(&chat.id)
                    .unwrap()
                    .unwrap()
                    .development
            })
            .map(|dev| {
                store
                    .read_conversation_metadata(dev.origin_conversation_id.as_deref().unwrap())
                    .unwrap()
                    .unwrap()
                    .title
            })
            .collect::<Vec<_>>();
        titles.sort();
        assert_eq!(titles, ["Local", "Remote"]);
    }
}

#[test]
fn a_development_chat_follows_its_preserved_origin_on_both_devices() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
    }
    let left = ChatTrees::default();
    let right = ChatTrees::default();
    let base = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    local.delete_conversation("retained").unwrap();
    rename(&remote, "retained", "Preserved");
    let deleted = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    let edited = right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let receive = step(&deleted, &base, &edited).unwrap();
    let copy = receive.copy_details().unwrap().0.to_owned();
    let complete = receive.complete;
    receive.install(&local, &left).unwrap();
    if !complete {
        let relink = step(&capture(&local), &base, &edited).unwrap();
        assert!(relink.complete);
        relink.install(&local, &left).unwrap();
    }
    step(&edited, &base, &deleted)
        .unwrap()
        .install(&remote, &right)
        .unwrap();
    assert_eq!(
        local
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap()
            .development
            .unwrap()
            .origin_conversation_id
            .as_deref(),
        Some(copy.as_str())
    );
    assert_eq!(snapshot(&local), snapshot(&remote));

    let third = Fixture::new();
    let unchanged = third.storage();
    development_chat(&unchanged);
    let publication = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    for last in [false, false, true] {
        let change = step(&capture(&unchanged), &base, &publication).unwrap();
        assert_eq!(change.complete, last);
        change.install(&unchanged, &ChatTrees::default()).unwrap();
    }
    assert_eq!(snapshot(&unchanged), snapshot(&local));
}

#[test]
fn a_third_device_receives_an_origin_change_and_a_continuation_together() {
    third_device_origin(false);
}

#[test]
fn a_missed_origin_translation_survives_deletion_of_the_preserved_origin() {
    third_device_origin(true);
}

fn third_device_origin(remove: bool) {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let third = c.storage();
    for store in [&local, &remote, &third] {
        development_chat(store);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    local.delete_conversation("retained").unwrap();
    rename(&remote, "retained", "Preserved");
    let edited = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    step(&edited, &base, &capture(&local))
        .unwrap()
        .install(&remote, &peer)
        .unwrap();
    if remove {
        remote.delete_conversation("retained").unwrap();
    } else {
        append_messages(&remote, ["next".into()]);
    }
    let published = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    base.install(&published.open().unwrap()).unwrap();
    for _ in 0..4 {
        let plan = step(&capture(&third), &base, &published).expect("receive the combined change");
        let done = plan.complete;
        plan.install(&third, &ChatTrees::default()).unwrap();
        if done {
            break;
        }
    }
    assert_eq!(capture(&third).digest(), published.digest());
    assert_eq!(
        third
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap()
            .selected_entry_id
            .as_deref(),
        (!remove).then_some("next")
    );
}

#[test]
fn a_later_publication_continues_a_locally_relinked_development_chat() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
        append_messages(store, ["shared".into()]);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    local.delete_conversation("retained").unwrap();
    rename(&remote, "retained", "Preserved");
    let edited = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let keep = step(&capture(&local), &base, &edited).unwrap();
    let copy = keep.copy_details().unwrap().0.to_owned();
    keep.install(&local, &ChatTrees::default()).unwrap();
    let link = step(&capture(&local), &base, &edited).unwrap();
    assert!(link.complete);
    link.install(&local, &ChatTrees::default()).unwrap();

    local.set_conversation_archived(DEVELOPMENT, true).unwrap();
    append_messages(&remote, ["next".into()]);
    let next = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let update = step(&capture(&local), &edited, &next).expect("receive the continuation");
    assert!(update.complete && update.copy_details().is_none());
    update.install(&local, &ChatTrees::default()).unwrap();
    let child = local
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    assert_eq!(child.selected_entry_id.as_deref(), Some("next"));
    assert_eq!(
        child.development.unwrap().origin_conversation_id,
        Some(copy)
    );
    assert!(local.conversation_archived_unlocked(DEVELOPMENT).unwrap());
}

#[test]
fn a_new_assignment_follows_the_advanced_copy_after_reopening_the_batch() {
    for (parent, separate) in [("000", false), ("zzz", false), ("000", true)] {
        let a = Fixture::new();
        let b = Fixture::new();
        let local = a.storage();
        let remote = b.storage();
        for store in [&local, &remote] {
            store.create_conversation(parent, "Origin").unwrap();
        }
        let append = |id: &str| {
            let metadata = remote.read_conversation_metadata(parent).unwrap().unwrap();
            let entry = crate::conversation_history::HistoryEntry::new(
                id,
                metadata.selected_entry_id,
                "message",
                json!({"message":{"role":"user","timestamp":1,"content":id}}),
            );
            remote
                .append_conversation_entries(parent, metadata.revision, &[entry], Some(id))
                .unwrap();
        };
        let peer = ChatTrees::default();
        let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        local.delete_conversation(parent).unwrap();
        append("first");
        let first = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        let keep = step(&capture(&local), &base, &first).unwrap();
        let copy = keep.copy_details().unwrap().0.to_owned();
        keep.install(&local, &ChatTrees::default()).unwrap();
        append("second");
        let prior = if separate {
            let second = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
            step(&capture(&local), &first, &second)
                .unwrap()
                .install(&local, &ChatTrees::default())
                .unwrap();
            second.tree
        } else {
            first.tree
        };
        remote
            .create_development_conversation(DEVELOPMENT, "garden", Some(parent), "Child", "", "")
            .unwrap();
        let next = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        let mut completed = [0u8];
        for index in 0..4 {
            let reopened = a.storage();
            let change = capture(&reopened)
                .plan_batch(
                    next.open().unwrap().path(),
                    (prior, [prior, first.tree, base.tree].into_iter()),
                    (next.tree, &next.verified),
                    &std::env::temp_dir(),
                    STREAM_LIMIT,
                    &completed,
                )
                .unwrap()
                .expect("receive the continuation and assignment");
            if let Some(position) = change.received_chat {
                completed[0] |= 1 << position;
            }
            let done = change.complete;
            assert!(done || index < 3);
            change.install(&reopened, &ChatTrees::default()).unwrap();
            if done {
                break;
            }
        }
        let child = local
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap();
        assert_eq!(
            child.development.unwrap().origin_conversation_id.as_ref(),
            Some(&copy),
            "{parent}"
        );
        assert_eq!(
            local
                .read_conversation_metadata(&copy)
                .unwrap()
                .unwrap()
                .selected_entry_id
                .as_deref(),
            Some("second")
        );
        assert!(local.read_conversation(parent).unwrap().is_none());
    }
}

#[test]
fn both_development_branches_follow_an_independently_preserved_origin() {
    for parent in ["000", "zzz"] {
        let a = Fixture::new();
        let b = Fixture::new();
        let local = a.storage();
        let remote = b.storage();
        for store in [&local, &remote] {
            store.create_conversation(parent, "Origin").unwrap();
            store
                .create_development_conversation(
                    DEVELOPMENT,
                    "garden",
                    Some(parent),
                    "Child",
                    "",
                    "",
                )
                .unwrap();
            append_messages(store, ["shared".into()]);
        }
        let peer = ChatTrees::default();
        let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        local.delete_conversation(parent).unwrap();
        append_messages(&local, ["local".into()]);
        rename(&remote, parent, "Preserved");
        append_messages(&remote, ["remote".into()]);
        let incoming = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        let mut completed = [0u8];
        for index in 0..6 {
            let plan = capture(&local)
                .plan_batch(
                    incoming.open().unwrap().path(),
                    (base.tree, std::iter::empty()),
                    (incoming.tree, &incoming.verified),
                    &std::env::temp_dir(),
                    STREAM_LIMIT,
                    &completed,
                )
                .unwrap()
                .expect("retain both continuations");
            if let Some(position) = plan.received_chat {
                completed[0] |= 1 << position;
            }
            let done = plan.complete;
            assert!(done || index < 5);
            plan.install(&local, &ChatTrees::default()).unwrap();
            if done {
                break;
            }
        }
        let chats = local.list_conversations_for_navigation().unwrap();
        let origin = chats.iter().find(|c| c.title == "Preserved").unwrap();
        let mut tips = Vec::new();
        for chat in chats.iter().filter(|chat| chat.development.is_some()) {
            assert_eq!(
                chat.development
                    .as_ref()
                    .unwrap()
                    .origin_conversation_id
                    .as_ref(),
                Some(&origin.id),
                "{parent}"
            );
            tips.push(
                local
                    .read_conversation_metadata(&chat.id)
                    .unwrap()
                    .unwrap()
                    .selected_entry_id
                    .unwrap(),
            );
        }
        tips.sort();
        assert_eq!(tips, ["local", "remote"]);
    }
}

#[test]
fn opposing_deletions_keep_the_child_linked_to_the_retained_origin() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
    }
    let left = ChatTrees::default();
    let right = ChatTrees::default();
    let base = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    local.delete_conversation("retained").unwrap();
    append_messages(&local, ["keep".into()]);
    rename(&remote, "retained", "Preserved");
    remote.delete_conversation(DEVELOPMENT).unwrap();
    let first = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    let second = right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for (store, incoming) in [(&local, &second), (&remote, &first)] {
        let mut completed = [0u8];
        for index in 0..5 {
            let plan = capture(store)
                .plan_batch(
                    incoming.open().unwrap().path(),
                    (base.tree, std::iter::empty()),
                    (incoming.tree, &incoming.verified),
                    &std::env::temp_dir(),
                    STREAM_LIMIT,
                    &completed,
                )
                .unwrap()
                .unwrap();
            if let Some(position) = plan.received_chat {
                completed[0] |= 1 << position;
            }
            let done = plan.complete;
            assert!(done || index < 4);
            plan.install(store, &ChatTrees::default()).unwrap();
            if done {
                break;
            }
        }
        let chats = store.list_conversations_for_navigation().unwrap();
        let origin = chats.iter().find(|c| c.title == "Preserved").unwrap();
        let development = chats.iter().find_map(|c| c.development.as_ref()).unwrap();
        assert_eq!(
            development.origin_conversation_id.as_ref(),
            Some(&origin.id)
        );
    }
    assert_eq!(capture(&local).digest(), capture(&remote).digest());
}

#[test]
fn simultaneous_delete_edit_copies_converge_regardless_of_origin_order() {
    for parent in ["000", "zzz"] {
        let a = Fixture::new();
        let b = Fixture::new();
        let local = a.storage();
        let remote = b.storage();
        for store in [&local, &remote] {
            store.create_conversation(parent, "Origin").unwrap();
            store
                .create_development_conversation(
                    DEVELOPMENT,
                    "garden",
                    Some(parent),
                    "Child",
                    "",
                    "",
                )
                .unwrap();
        }
        let left = ChatTrees::default();
        let right = ChatTrees::default();
        let base = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
        right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        local.delete_conversation(DEVELOPMENT).unwrap();
        local.delete_conversation(parent).unwrap();
        rename(&remote, parent, "Preserved");
        append_messages(&remote, ["keep".into()]);
        let deleted = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
        let edited = right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        for (store, incoming) in [(&local, &edited), (&remote, &deleted)] {
            for _ in 0..4 {
                let plan = step(&capture(store), &base, incoming).expect("preserve both edits");
                let done = plan.complete;
                plan.install(store, &ChatTrees::default()).unwrap();
                if done {
                    break;
                }
            }
        }
        let chats = local.list_conversations_for_navigation().unwrap();
        let origin = chats.iter().find(|c| c.title == "Preserved").unwrap();
        let child = chats.iter().find(|c| c.title == "Child").unwrap();
        assert_eq!(
            child
                .development
                .as_ref()
                .unwrap()
                .origin_conversation_id
                .as_ref(),
            Some(&origin.id)
        );
        assert_eq!(capture(&local).digest(), capture(&remote).digest());
    }
}

#[test]
fn deletion_after_two_preservations_uses_the_immediate_predecessor() {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let publisher = c.storage();
    for store in [&local, &remote, &publisher] {
        store.create_conversation("notes", "Notes").unwrap();
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    publisher.delete_conversation("notes").unwrap();
    let deleted = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    for store in [&local, &remote] {
        rename(store, "notes", "Preserved");
        step(&capture(store), &base, &deleted)
            .unwrap()
            .install(store, &ChatTrees::default())
            .unwrap();
    }
    let first = capture(&local);
    first.install(&deleted.open().unwrap()).unwrap();
    for store in [&local, &remote] {
        store.set_conversation_archived("notes", true).unwrap();
        step(&capture(store), &first, &deleted)
            .unwrap()
            .install(store, &ChatTrees::default())
            .unwrap();
    }
    assert_eq!(capture(&local).digest(), capture(&remote).digest());
    local.delete_conversation("notes").unwrap();
    let published = capture(&remote);
    deleted.install(&published.open().unwrap()).unwrap();
    let before = capture(&local);
    let change = step(&before, &deleted, &published).unwrap();
    assert!(change.complete && change.copy_details().is_none());
    assert_eq!(change.after, before.digest());
}

#[test]
fn archive_and_restore_does_not_conflict_with_deletion_in_either_direction() {
    let a = Fixture::new();
    let b = Fixture::new();
    let restored = a.storage();
    let deleted = b.storage();
    for store in [&restored, &deleted] {
        store.create_conversation("notes", "Notes").unwrap();
    }
    let left = ChatTrees::default();
    let right = ChatTrees::default();
    let base = left.git_snapshot(&restored, STREAM_LIMIT).unwrap();
    right.git_snapshot(&deleted, STREAM_LIMIT).unwrap();
    restored.set_conversation_archived("notes", true).unwrap();
    restored.set_conversation_archived("notes", false).unwrap();
    deleted.delete_conversation("notes").unwrap();
    let here = left.git_snapshot(&restored, STREAM_LIMIT).unwrap();
    let there = right.git_snapshot(&deleted, STREAM_LIMIT).unwrap();
    assert_ne!(base.digest(), here.digest());
    for (store, local, incoming) in [(&restored, &here, &there), (&deleted, &there, &here)] {
        let change = step(local, &base, incoming).expect("respect the deletion");
        assert!(change.complete && change.copy_details().is_none());
        change.install(store, &ChatTrees::default()).unwrap();
        assert_eq!(capture(store).digest(), there.digest());
    }
}

#[test]
fn archive_and_restore_is_unchanged_against_an_absent_archive_flag() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store.create_conversation("notes", "Notes").unwrap();
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    assert!(!b.chat.with_file_name("notes").join("archive.json").exists());
    local.set_conversation_archived("notes", true).unwrap();
    local.set_conversation_archived("notes", false).unwrap();
    remote.set_conversation_archived("notes", true).unwrap();
    let published = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let change = step(&capture(&local), &base, &published).unwrap();
    change.install(&local, &ChatTrees::default()).unwrap();
    assert!(local.conversation_archived_unlocked("notes").unwrap());
    assert_eq!(capture(&local).digest(), published.digest());
}

#[test]
fn preserving_an_aliased_chat_again_reports_its_physical_identity() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store.create_conversation("notes", "Notes").unwrap();
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    remote.delete_conversation("notes").unwrap();
    rename(&local, "notes", "First");
    let deleted = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let edited = capture(&local);
    step(&edited, &base, &deleted)
        .unwrap()
        .install(&local, &ChatTrees::default())
        .unwrap();
    let receive = step(&deleted, &base, &edited).unwrap();
    let id = receive.copy_details().unwrap().0.to_owned();
    receive.install(&remote, &peer).unwrap();
    let next = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    remote.delete_conversation(&id).unwrap();
    rename(&local, "notes", "Second");
    let change = step(
        &capture(&local),
        &next,
        &peer.git_snapshot(&remote, STREAM_LIMIT).unwrap(),
    )
    .unwrap();
    assert_eq!(change.copy_details(), Some(("notes", "Second")));
    let digest = &change.receipt().unwrap().unwrap();
    assert!(!capture(&local).received_identity(digest));
    change.install(&local, &ChatTrees::default()).unwrap();
    assert!(capture(&local).received_identity(digest));
    assert_eq!(
        a.storage()
            .read_conversation_metadata("notes")
            .unwrap()
            .unwrap()
            .title,
        "Second"
    );
}

#[test]
fn editing_a_preserved_copy_does_not_block_the_next_conflict_on_restart() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        for id in ["one", "two"] {
            store.create_conversation(id, id).unwrap();
        }
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for id in ["one", "two"] {
        local.delete_conversation(id).unwrap();
        rename(&remote, id, "Edited");
    }
    let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let first = step(&capture(&local), &base, &target).unwrap();
    assert!(!first.complete);
    let id = first.copy_details().unwrap().0.to_owned();
    first.install(&local, &ChatTrees::default()).unwrap();
    rename(&local, &id, "Later");
    let reopened = a.storage();
    let second = step(&capture(&reopened), &base, &target).expect("remaining copy");
    assert!(second.complete);
    let other = second.copy_details().unwrap().0.to_owned();
    second.install(&reopened, &ChatTrees::default()).unwrap();
    assert_eq!(
        reopened
            .read_conversation_metadata(&id)
            .unwrap()
            .unwrap()
            .title,
        "Later"
    );
    assert_eq!(
        reopened
            .read_conversation_metadata(&other)
            .unwrap()
            .unwrap()
            .title,
        "Edited"
    );
}

#[test]
fn an_already_published_copy_does_not_duplicate_the_same_local_edit() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let peer = ChatTrees::default();
    let trees = ChatTrees::default();
    for store in [&local, &remote] {
        development_chat(store);
    }
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    trees.git_snapshot(&local, STREAM_LIMIT).unwrap();
    append_messages(&local, ["edit".into()]);
    let edited = trees.git_snapshot(&local, STREAM_LIMIT).unwrap();
    remote.delete_conversation(DEVELOPMENT).unwrap();
    let deleted = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    step(&deleted, &base, &edited)
        .unwrap()
        .install(&remote, &peer)
        .unwrap();
    let published = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let receive = step(&edited, &base, &published).unwrap();
    assert!(receive.complete);
    receive.install(&local, &trees).unwrap();
    assert_eq!(snapshot(&local), snapshot(&remote));
    assert!(local.read_conversation(DEVELOPMENT).unwrap().is_some());
}

#[test]
fn an_offline_continuation_advances_the_copy_of_the_published_turn() {
    for another in [false, true] {
        advance_published_copy(another);
    }
}

fn advance_published_copy(another: bool) {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
    }
    let writer = ChatTrees::default();
    let peer = ChatTrees::default();
    let base = writer.git_snapshot(&local, STREAM_LIMIT).unwrap();
    remote.delete_conversation(DEVELOPMENT).unwrap();
    append_messages(&local, ["published".into()]);
    let published = writer.git_snapshot(&local, STREAM_LIMIT).unwrap();
    let preserve = step(&capture(&remote), &base, &published).unwrap();
    let copy = preserve.copy_details().unwrap().0.to_owned();
    preserve.install(&remote, &peer).unwrap();
    let prior = if another {
        append_messages(&local, ["later".into()]);
        let later = writer.git_snapshot(&local, STREAM_LIMIT).unwrap();
        step(&capture(&remote), &published, &later)
            .unwrap()
            .install(&remote, &peer)
            .unwrap();
        later
    } else {
        published.clone()
    };
    let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let repo = target.open().unwrap();
    published.install(&repo).unwrap();
    prior.install(&repo).unwrap();
    append_messages(&local, ["offline".into()]);
    for index in 0..3 {
        let change = capture(&local)
            .plan_batch(
                repo.path(),
                (prior.tree, [prior.tree, published.tree].into_iter()),
                (target.tree, &target.verified),
                &std::env::temp_dir(),
                STREAM_LIMIT,
                &[],
            )
            .unwrap()
            .expect("advance the published copy");
        let done = change.complete;
        assert!(done || index < 2);
        change.install(&local, &writer).unwrap();
        if done {
            break;
        }
    }
    let updated = capture(&local);
    assert_eq!(updated.identities.wire(DEVELOPMENT), copy);
    assert_eq!(
        local
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap()
            .selected_entry_id
            .as_deref(),
        Some("offline")
    );
    assert_eq!(local.list_conversations_for_navigation().unwrap().len(), 2);
    direct(&target, &updated)
        .unwrap()
        .install(&remote, &peer)
        .unwrap();
    assert_eq!(capture(&remote).digest(), updated.digest());
}

#[test]
fn a_published_copy_can_advance_before_the_original_editor_syncs() {
    receive_published_copy(false, false);
}

#[test]
fn a_published_copy_can_be_archived_before_the_original_editor_syncs() {
    receive_published_copy(true, false);
}

#[test]
fn adding_a_missing_aliased_chat_uses_its_physical_directory() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    rename(&local, "retained", "Edited");
    remote.delete_conversation("retained").unwrap();
    let deleted = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    step(&capture(&local), &base, &deleted)
        .unwrap()
        .install(&local, &ChatTrees::default())
        .unwrap();
    let published = capture(&local);
    local.delete_conversation("retained").unwrap();
    direct(&capture(&local), &published)
        .unwrap()
        .install(&local, &ChatTrees::default())
        .unwrap();
    assert_eq!(
        local
            .read_conversation_metadata("retained")
            .unwrap()
            .unwrap()
            .title,
        "Edited"
    );
    assert_eq!(capture(&local).digest(), published.digest());
}

#[test]
fn deletion_between_alias_and_follow_up_keeps_the_chat_deleted() {
    receive_published_copy(false, true);
}

#[test]
fn an_incoming_assignment_stays_with_its_published_continuation() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let child = "00000000-2222-4333-8444-555555555555";
    for store in [&local, &remote] {
        development_chat(store);
        append_messages(store, ["start".into()]);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    append_messages(&local, ["local".into()]);
    append_messages(&remote, ["remote".into()]);
    remote
        .create_development_conversation(child, "garden", Some(DEVELOPMENT), "Child", "", "")
        .unwrap();
    let incoming = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for _ in 0..3 {
        let plan = step(&capture(&local), &base, &incoming).expect("receive both branches");
        let done = plan.complete;
        plan.install(&local, &ChatTrees::default()).unwrap();
        if done {
            break;
        }
    }
    let check = |store: &Storage| {
        let assignment = store.read_conversation_metadata(child).unwrap().unwrap();
        let parent = assignment
            .development
            .unwrap()
            .origin_conversation_id
            .unwrap();
        assert_eq!(
            store
                .read_conversation_metadata(&parent)
                .unwrap()
                .unwrap()
                .selected_entry_id
                .as_deref(),
            Some("remote")
        );
    };
    check(&local);
    let merged = capture(&local);
    incoming.install(&merged.open().unwrap()).unwrap();
    let plan = step(&capture(&remote), &incoming, &merged).unwrap();
    assert!(plan.complete);
    plan.install(&remote, &peer).unwrap();
    check(&remote);
    assert_eq!(capture(&remote).digest(), merged.digest());
}

#[test]
fn a_title_fork_keeps_its_dependent_on_all_three_devices() {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let first = a.storage();
    let second = b.storage();
    let third = c.storage();
    for store in [&first, &second, &third] {
        development_chat(store);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&first, STREAM_LIMIT).unwrap();
    rename(&first, "retained", "First");
    rename(&second, "retained", "Second");
    rename(&third, "retained", "Second");
    let incoming = peer.git_snapshot(&first, STREAM_LIMIT).unwrap();
    let fork = step(&capture(&second), &base, &incoming).expect("preserve the local title");
    fork.install(&second, &ChatTrees::default()).unwrap();
    let published = capture(&second);
    for (receiver, before) in [(&first, &incoming), (&third, &base)] {
        before.install(&published.open().unwrap()).unwrap();
        for _ in 0..4 {
            let local = capture(receiver);
            if local.digest() == published.digest() {
                break;
            }
            let change = step(&local, before, &published).expect("follow the published title fork");
            change.install(receiver, &ChatTrees::default()).unwrap();
        }
        assert_eq!(capture(receiver).digest(), published.digest());
    }
    for store in [&first, &second, &third] {
        let chats = store.list_conversations_for_navigation().unwrap();
        assert_eq!(chats.len(), 3);
        let child = store
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap();
        let parent = child.development.unwrap().origin_conversation_id.unwrap();
        assert_eq!(
            store
                .read_conversation_metadata(&parent)
                .unwrap()
                .unwrap()
                .title,
            "Second"
        );
        assert!(chats.iter().any(|chat| chat.title == "First"));
    }
}

#[test]
fn a_third_editor_recognizes_the_published_title_fork() {
    receive_title_fork(TitleChange::None);
    receive_title_fork(TitleChange::Archive);
}

#[test]
fn a_third_editor_follows_a_rename_of_the_published_title_fork() {
    receive_title_fork(TitleChange::Rename);
}

#[test]
fn a_deleted_title_fork_is_not_recreated_by_another_receiver() {
    receive_title_fork(TitleChange::LocalDeletion);
}

enum TitleChange {
    None,
    Archive,
    Rename,
    LocalDeletion,
}

fn receive_title_fork(change: TitleChange) {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let first = a.storage();
    let second = b.storage();
    let third = c.storage();
    let publisher = ChatTrees::default();
    let base = publisher.git_snapshot(&first, STREAM_LIMIT).unwrap();
    rename(&first, "retained", "First");
    for store in [&second, &third] {
        rename(store, "retained", "Second");
    }
    let incoming = publisher.git_snapshot(&first, STREAM_LIMIT).unwrap();
    step(&capture(&second), &base, &incoming)
        .unwrap()
        .install(&second, &ChatTrees::default())
        .unwrap();
    match change {
        TitleChange::None => (),
        TitleChange::Archive => second.set_conversation_archived("retained", true).unwrap(),
        TitleChange::Rename => rename(&second, "retained", "Updated"),
        TitleChange::LocalDeletion => {
            step(&capture(&third), &base, &incoming)
                .unwrap()
                .install(&third, &ChatTrees::default())
                .unwrap();
            third.delete_conversation("retained").unwrap();
            let published = capture(&second);
            incoming.install(&published.open().unwrap()).unwrap();
            let local = capture(&third);
            let plan = step(&local, &incoming, &published).unwrap();
            assert!(plan.complete && plan.copy_details().is_none());
            assert_eq!(plan.after, local.digest());
            return;
        }
    }
    let published = capture(&second);
    base.install(&published.open().unwrap()).unwrap();
    for _ in 0..3 {
        let local = capture(&third);
        if local.digest() == published.digest() {
            break;
        }
        let change = step(&local, &base, &published).expect("reuse the published fork");
        change.install(&third, &ChatTrees::default()).unwrap();
    }
    assert_eq!(capture(&third).digest(), published.digest());
    assert_eq!(third.list_conversations_for_navigation().unwrap().len(), 2);
}

#[test]
fn skipping_a_copys_entire_lifetime_does_not_recreate_it_from_the_original() {
    for edited in [false, true] {
        let a = Fixture::new();
        let b = Fixture::new();
        let c = Fixture::new();
        let publisher = a.storage();
        let writer = b.storage();
        let local = c.storage();
        let peer = ChatTrees::default();
        let base = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
        publisher.delete_conversation("retained").unwrap();
        for store in [&local, &writer] {
            store.set_conversation_archived("retained", true).unwrap();
        }
        let edit = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
        let preserve = step(&capture(&publisher), &base, &edit).unwrap();
        let copy = preserve.copy_details().unwrap().0.to_owned();
        preserve.install(&publisher, &ChatTrees::default()).unwrap();
        let published = capture(&publisher);
        publisher.delete_conversation(&copy).unwrap();
        let removed = capture(&publisher);
        let repo = removed.open().unwrap();
        for tree in [&base, &edit, &published] {
            tree.install(&repo).unwrap();
        }
        if edited {
            rename(&local, "retained", "Offline");
        }
        let receive = |here: &ChatSnapshot| {
            here.plan_batch(
                repo.path(),
                (
                    base.tree,
                    [published.tree, edit.tree, base.tree].into_iter(),
                ),
                (removed.tree, &removed.verified),
                &std::env::temp_dir(),
                STREAM_LIMIT,
                &[],
            )
            .unwrap()
        };
        let next = receive(&capture(&local)).unwrap();
        assert_eq!(next.copy_details().is_some(), edited);
        next.install(&local, &ChatTrees::default()).unwrap();
        let result = capture(&local);
        assert!(!result.verified.contains(&copy));
        if edited {
            assert_eq!(
                local.read_conversation("retained").unwrap().unwrap().title,
                "Offline"
            );
        } else {
            assert_eq!(result.digest(), removed.digest());
            assert!(local.read_conversation("retained").unwrap().is_none());
        }
        if let Some(replay) = receive(&result) {
            assert_eq!(replay.after, result.digest());
            assert!(replay.copy_details().is_none());
        }
    }
}

#[test]
fn a_skipped_publication_of_a_copy_still_delivers_its_deletion() {
    for (edited, advanced, skip_first) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (true, true, false),
        (false, true, true),
        (true, true, true),
    ] {
        let a = Fixture::new();
        let b = Fixture::new();
        let c = Fixture::new();
        let local = a.storage();
        let publisher = b.storage();
        let writer = c.storage();
        let profile = tempfile::tempdir().unwrap();
        let _device =
            crate::ai_storage::ConversationDevice::prepare(a.root.path(), profile.path()).unwrap();
        let peer = ChatTrees::default();
        let base = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
        rename(&writer, "retained", "Preserved");
        let edit = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
        for store in [&local, &publisher] {
            store.delete_conversation("retained").unwrap();
            step(&capture(store), &base, &edit)
                .unwrap()
                .install(store, &ChatTrees::default())
                .unwrap();
        }
        let copy = local.list_conversations_for_navigation().unwrap()[0]
            .id
            .clone();
        let published = capture(&publisher);
        assert_eq!(capture(&local).digest(), published.digest());
        if advanced {
            rename(&publisher, &copy, "Later title");
        }
        let latest = capture(&publisher);
        publisher.delete_conversation(&copy).unwrap();
        let removed = capture(&publisher);
        let repo = removed.open().unwrap();
        for tree in [&base, &edit, &published, &latest] {
            tree.install(&repo).unwrap();
        }
        if edited {
            rename(&local, &copy, "Offline edit");
        }
        let receive = |here: &ChatSnapshot| {
            here.plan_batch(
                repo.path(),
                (
                    edit.tree,
                    [latest.tree, published.tree, edit.tree, base.tree]
                        .into_iter()
                        .filter(|tree| !skip_first || *tree != published.tree),
                ),
                (removed.tree, &removed.verified),
                &std::env::temp_dir(),
                STREAM_LIMIT,
                &[],
            )
            .unwrap()
        };
        let change = receive(&capture(&local)).unwrap();
        assert_eq!(change.copy_details().is_some(), edited);
        change.install(&local, &ChatTrees::default()).unwrap();
        let saved = capture(&local);
        if edited {
            assert_eq!(
                local
                    .read_conversation_metadata(&copy)
                    .unwrap()
                    .unwrap()
                    .title,
                "Offline edit"
            );
            assert!(!saved.verified.contains(&copy));
        } else {
            assert_eq!(saved.digest(), removed.digest());
            assert!(local.read_conversation(&copy).unwrap().is_none());
        }
        if let Some(replay) = receive(&saved) {
            assert_eq!(replay.after, saved.digest());
            assert!(replay.copy_details().is_none());
        }
    }
}

#[test]
fn deleting_a_preserved_copy_survives_publication_by_another_receiver() {
    receive_deleted_copy(false, false, false);
}

#[test]
fn a_skipped_publication_does_not_restore_a_deleted_copy() {
    receive_deleted_copy(true, false, false);
}

#[test]
fn an_unseen_edit_to_a_deleted_copy_survives_a_skipped_publication() {
    receive_deleted_copy(true, true, false);
}

#[test]
fn an_older_publication_cannot_restore_a_copy_edited_before_deletion() {
    receive_deleted_copy(true, false, true);
    receive_deleted_copy(true, true, true);
}

fn receive_deleted_copy(skipped: bool, edited: bool, changed_before_deletion: bool) {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let profile = tempfile::tempdir().unwrap();
    let device =
        || crate::ai_storage::ConversationDevice::prepare(a.root.path(), profile.path()).unwrap();
    let runtime = device();
    let local = a.storage();
    let remote = b.storage();
    let publisher = c.storage();
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    rename(&publisher, "retained", "Preserved");
    let edit = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    for store in [&local, &remote] {
        store.delete_conversation("retained").unwrap();
        let change = step(&capture(store), &base, &edit).unwrap();
        assert!(change.complete);
        change.install(store, &ChatTrees::default()).unwrap();
    }
    let id = local.list_conversations_for_navigation().unwrap()[0]
        .id
        .clone();
    if changed_before_deletion {
        rename(&local, &id, "Local title");
        local.set_conversation_archived(&id, true).unwrap();
    }
    local.delete_conversation(&id).unwrap();
    drop(runtime);
    let _reopened = device();
    if edited {
        rename(&remote, &id, "Unseen");
    }
    let published = capture(&remote);
    let deleted = capture(&local);
    let common = if skipped { &deleted } else { &edit };
    common.install(&published.open().unwrap()).unwrap();
    let change = step(&deleted, common, &published).unwrap();
    change.install(&local, &ChatTrees::default()).unwrap();
    let chats = local.list_conversations_for_navigation().unwrap();
    if edited {
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].title, "Unseen");
        assert_ne!(chats[0].id, id);
    } else {
        assert!(chats.is_empty());
    }
}

#[test]
fn independently_edited_physical_drafts_survive_an_intervening_deletion() {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let profile = tempfile::tempdir().unwrap();
    let _device =
        crate::ai_storage::ConversationDevice::prepare(a.root.path(), profile.path()).unwrap();
    let local = a.storage();
    let remote = b.storage();
    let publisher = c.storage();
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    let edit_draft = |store: &Storage, id: &str, text: &str| {
        let mut meta = store.read_conversation_metadata(id).unwrap().unwrap();
        meta.legacy_draft = Some(json!({"text":text,"attachments":[],"references":[]}));
        store
            .update_conversation_metadata(&meta, meta.revision)
            .unwrap();
    };
    edit_draft(&publisher, "retained", "Shared");
    let edit = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    for store in [&local, &remote] {
        store.delete_conversation("retained").unwrap();
        step(&capture(store), &base, &edit)
            .unwrap()
            .install(store, &ChatTrees::default())
            .unwrap();
    }
    let id = local.list_conversations_for_navigation().unwrap()[0]
        .id
        .clone();
    publisher.delete_conversation("retained").unwrap();
    let deleted = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    edit_draft(&local, &id, "Local");
    edit_draft(&remote, &id, "Remote");
    let published = capture(&remote);
    deleted.install(&published.open().unwrap()).unwrap();
    step(&capture(&local), &deleted, &published)
        .expect("retain both physical drafts")
        .install(&local, &ChatTrees::default())
        .unwrap();
    let mut drafts = local
        .list_conversations_for_navigation()
        .unwrap()
        .into_iter()
        .map(|chat| local.read_conversation(&chat.id).unwrap().unwrap().draft)
        .collect::<Vec<_>>();
    drafts.sort();
    assert_eq!(drafts, ["Local", "Remote"]);
}

#[test]
fn an_archived_physical_copy_survives_an_intervening_deletion_publication() {
    for advance in [false, true] {
        let a = Fixture::new();
        let b = Fixture::new();
        let c = Fixture::new();
        let profile = tempfile::tempdir().unwrap();
        let _device =
            crate::ai_storage::ConversationDevice::prepare(a.root.path(), profile.path()).unwrap();
        let local = a.storage();
        let remote = b.storage();
        let publisher = c.storage();
        let peer = ChatTrees::default();
        let base = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
        rename(&publisher, "retained", "Preserved");
        let edit = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
        for store in [&local, &remote] {
            store.delete_conversation("retained").unwrap();
            step(&capture(store), &base, &edit)
                .unwrap()
                .install(store, &ChatTrees::default())
                .unwrap();
        }
        let id = local.list_conversations_for_navigation().unwrap()[0]
            .id
            .clone();
        publisher.delete_conversation("retained").unwrap();
        let deleted = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
        local.set_conversation_archived(&id, true).unwrap();
        if advance {
            rename(&remote, &id, "New title");
        }
        let published = capture(&remote);
        deleted.install(&published.open().unwrap()).unwrap();
        step(&capture(&local), &deleted, &published)
            .expect("merge the independently installed copy")
            .install(&local, &ChatTrees::default())
            .unwrap();
        assert!(local.conversation_archived_unlocked(&id).unwrap());
        assert_eq!(
            local.read_conversation(&id).unwrap().unwrap().title,
            if advance { "New title" } else { "Preserved" }
        );
    }
}

#[test]
fn an_independently_preserved_copy_keeps_its_local_archive_flag() {
    archive_preserved_copy(false);
    archive_preserved_copy(true);
}

fn archive_preserved_copy(append: bool) {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let publisher = c.storage();
    for store in [&local, &remote, &publisher] {
        store.create_conversation("notes", "Notes").unwrap();
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    publisher.delete_conversation("notes").unwrap();
    let deleted = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    for store in [&local, &remote] {
        rename(store, "notes", "Preserved");
        step(&capture(store), &base, &deleted)
            .unwrap()
            .install(store, &ChatTrees::default())
            .unwrap();
    }
    local.set_conversation_archived("notes", true).unwrap();
    if append {
        let entry = crate::conversation_history::HistoryEntry::new(
            "more",
            None,
            "message",
            json!({"message":{"role":"user","timestamp":1,"content":"More"}}),
        );
        let revision = remote
            .read_conversation_metadata("notes")
            .unwrap()
            .unwrap()
            .revision;
        remote
            .append_conversation_entries("notes", revision, &[entry], Some("more"))
            .unwrap();
    }
    let published = capture(&remote);
    deleted.install(&published.open().unwrap()).unwrap();
    let change = step(&capture(&local), &deleted, &published).unwrap();
    change.install(&local, &ChatTrees::default()).unwrap();
    assert!(local.conversation_archived_unlocked("notes").unwrap());
    if append {
        assert_eq!(
            local
                .read_conversation_metadata("notes")
                .unwrap()
                .unwrap()
                .selected_entry_id
                .as_deref(),
            Some("more")
        );
    }
}

#[test]
fn a_deleted_alias_recognizes_the_archived_version_before_a_local_restore() {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let profile = tempfile::tempdir().unwrap();
    let _device =
        crate::ai_storage::ConversationDevice::prepare(a.root.path(), profile.path()).unwrap();
    let local = a.storage();
    let remote = b.storage();
    let writer = c.storage();
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    writer.delete_conversation("retained").unwrap();
    let deleted = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    for store in [&local, &remote] {
        store.set_conversation_archived("retained", true).unwrap();
        step(&capture(store), &base, &deleted)
            .unwrap()
            .install(store, &ChatTrees::default())
            .unwrap();
    }
    let installed = capture(&local);
    let id = installed.identities.wire("retained");
    assert_eq!(
        installed.installed_copy(id).unwrap(),
        installed.verified.chat_digest(id)
    );
    local.set_conversation_archived("retained", false).unwrap();
    local.delete_conversation("retained").unwrap();
    let published = capture(&remote);
    deleted.install(&published.open().unwrap()).unwrap();
    let change = step(&capture(&local), &deleted, &published).unwrap();
    assert!(change.copy_details().is_none());
    change.install(&local, &ChatTrees::default()).unwrap();
    assert_eq!(capture(&local).digest(), deleted.digest());
}

#[test]
fn deletion_of_an_aliased_copy_preserves_unseen_messages_under_a_new_id() {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let publisher = c.storage();
    for store in [&local, &remote, &publisher] {
        store.create_conversation("notes", "Notes").unwrap();
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    publisher.delete_conversation("notes").unwrap();
    let deleted = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    for store in [&local, &remote] {
        rename(store, "notes", "Preserved");
        step(&capture(store), &base, &deleted)
            .unwrap()
            .install(store, &ChatTrees::default())
            .unwrap();
    }
    local.delete_conversation("notes").unwrap();
    local.create_conversation("extra", "Extra").unwrap();
    let entry = crate::conversation_history::HistoryEntry::new(
        "unseen",
        None,
        "message",
        json!({"message":{"role":"user","timestamp":1,"content":"Unseen"}}),
    );
    remote
        .append_conversation_entries("notes", 1, &[entry], Some("unseen"))
        .unwrap();
    let published = capture(&remote);
    deleted.install(&published.open().unwrap()).unwrap();
    let change = step(&capture(&local), &deleted, &published).unwrap();
    let id = change
        .copy_details()
        .expect("retain the continuation")
        .0
        .to_owned();
    change.install(&local, &ChatTrees::default()).unwrap();
    assert!(local.read_conversation("notes").unwrap().is_none());
    assert_eq!(
        local
            .read_conversation_metadata(&id)
            .unwrap()
            .unwrap()
            .selected_entry_id
            .as_deref(),
        Some("unseen")
    );
}

#[test]
fn independent_titles_of_the_same_copy_survive_unequal_revision_counts() {
    independent_copy_titles(false);
}

#[test]
fn independent_titles_of_the_same_copy_survive_a_deleted_base() {
    independent_copy_titles(true);
}

fn independent_copy_titles(deleted_base: bool) {
    let a = Fixture::new();
    let b = Fixture::new();
    let source = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let publisher = source.storage();
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    if deleted_base {
        publisher.delete_conversation("retained").unwrap();
    } else {
        rename(&publisher, "retained", "Preserved");
    }
    let edit = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
    for store in [&local, &remote] {
        if deleted_base {
            rename(store, "retained", "Preserved");
        } else {
            store.delete_conversation("retained").unwrap();
        }
        let change = step(&capture(store), &base, &edit).unwrap();
        change.install(store, &ChatTrees::default()).unwrap();
    }
    let id = local.list_conversations_for_navigation().unwrap()[0]
        .id
        .clone();
    rename(&local, &id, "First title");
    rename(&remote, &id, "Intermediate");
    rename(&remote, &id, "Second title");
    let published = capture(&remote);
    edit.install(&published.open().unwrap()).unwrap();
    let change = step(&capture(&local), &edit, &published).unwrap();
    change.install(&local, &ChatTrees::default()).unwrap();
    let mut titles = local
        .list_conversations_for_navigation()
        .unwrap()
        .into_iter()
        .map(|chat| chat.title)
        .collect::<Vec<_>>();
    titles.sort();
    assert_eq!(titles, ["First title", "Second title"]);
}

fn receive_published_copy(archive: bool, delete: bool) {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store.create_conversation("chat", "Original").unwrap();
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    rename(&local, "chat", "Shared edit");
    remote.delete_conversation("chat").unwrap();
    let edited = capture(&local);
    let deleted = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let copy = step(&deleted, &base, &edited).unwrap();
    let id = copy.copy_details().unwrap().0.to_owned();
    copy.install(&remote, &peer).unwrap();
    if archive {
        remote.set_conversation_archived(&id, true).unwrap();
    } else {
        let entry = crate::conversation_history::HistoryEntry::new(
            "later",
            None,
            "message",
            json!({"message":{"role":"user","timestamp":1,"content":"Later"}}),
        );
        remote
            .append_conversation_entries(&id, 1, &[entry], Some("later"))
            .unwrap();
    }
    let published = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for last in [false, true] {
        let plan = step(&capture(&local), &base, &published).unwrap();
        assert_eq!(plan.complete, last);
        plan.install(&local, &ChatTrees::default()).unwrap();
        if delete && !last {
            local.delete_conversation("chat").unwrap();
        }
    }
    if delete {
        assert!(local.read_conversation("chat").unwrap().is_none());
        return;
    }
    assert_eq!(capture(&local).digest(), published.digest());
    assert_eq!(
        local
            .read_conversation_metadata("chat")
            .unwrap()
            .unwrap()
            .selected_entry_id
            .as_deref(),
        (!archive).then_some("later")
    );
}

#[test]
fn deleting_an_installed_alias_does_not_restore_the_copy_during_a_partial_receive() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        for id in ["first", "second"] {
            store.create_conversation(id, "Original").unwrap();
        }
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for id in ["first", "second"] {
        rename(&local, id, "Shared edit");
        remote.delete_conversation(id).unwrap();
    }
    let edited = capture(&local);
    base.install(&edited.open().unwrap()).unwrap();
    for _ in 0..2 {
        let deleted = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        step(&deleted, &base, &edited)
            .unwrap()
            .install(&remote, &peer)
            .unwrap();
    }
    let published = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let first = step(&edited, &base, &published).unwrap();
    let id = first.copy_details().unwrap().0.to_owned();
    let position = first.received_chat;
    first.install(&local, &ChatTrees::default()).unwrap();
    local.delete_conversation(&id).unwrap();
    let completed = position.map_or(0, |index| 1u8 << index);
    let next = capture(&local)
        .plan_batch(
            published.open().unwrap().path(),
            (base.tree, std::iter::empty()),
            (published.tree, &published.verified),
            &std::env::temp_dir(),
            STREAM_LIMIT,
            &[completed],
        )
        .unwrap()
        .unwrap();
    assert!(next.complete);
    assert_ne!(next.copy_details().unwrap().0, id);
    next.install(&local, &ChatTrees::default()).unwrap();
    assert!(local.read_conversation(&id).unwrap().is_none());
    assert_eq!(local.list_conversations().unwrap().len(), 2);
}

#[test]
fn a_local_continuation_follows_a_remotely_preserved_origin() {
    receive_relinked_origin(false);
}

#[test]
fn divergent_continuations_follow_the_preserved_origin() {
    receive_relinked_origin(true);
}

fn receive_relinked_origin(diverge: bool) {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let here = a.storage();
    let remote = b.storage();
    let other = c.storage();
    for store in [&here, &remote, &other] {
        development_chat(store);
        append_messages(store, ["shared".into()]);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    other.delete_conversation("retained").unwrap();
    rename(&remote, "retained", "Preserved");
    let edited = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    step(&edited, &base, &capture(&other))
        .unwrap()
        .install(&remote, &peer)
        .unwrap();

    let image = diverge.then(|| append_image(&remote, "remote"));
    if !diverge {
        remote.set_conversation_archived(DEVELOPMENT, true).unwrap();
    }
    let published = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    base.install(&published.open().unwrap()).unwrap();
    let local_image = if diverge {
        Some(append_image(&here, "local"))
    } else {
        append_messages(&here, ["local".into()]);
        None
    };
    for _ in 0..4 {
        let change = step(&capture(&here), &base, &published).expect("retain the local message");
        let done = change.complete;
        change.install(&here, &ChatTrees::default()).unwrap();
        if done {
            break;
        }
    }
    if let Some(image) = image {
        let local_image = local_image.unwrap();
        assert_ne!(image, local_image);
        assert_eq!(
            fs::read(a.marker.join(format!("attachment-{local_image}.bin"))).unwrap(),
            IMAGE
        );
        assert_eq!(
            fs::read(a.marker.join(format!("attachment-{image}.bin"))).unwrap(),
            IMAGE
        );
        let chats = here.list_conversations_for_navigation().unwrap();
        let parent = &chats.iter().find(|c| c.title == "Preserved").unwrap().id;
        let mut tips = Vec::new();
        for chat in chats.iter().filter(|chat| chat.development.is_some()) {
            assert_eq!(
                chat.development
                    .as_ref()
                    .unwrap()
                    .origin_conversation_id
                    .as_ref(),
                Some(parent)
            );
            tips.push(
                here.read_conversation_metadata(&chat.id)
                    .unwrap()
                    .unwrap()
                    .selected_entry_id
                    .unwrap(),
            );
        }
        tips.sort();
        assert_eq!(tips, ["local", "remote"]);
    } else {
        assert!(here.conversation_archived_unlocked(DEVELOPMENT).unwrap());
        append_messages(&remote, ["local".into()]);
        assert_eq!(capture(&here).digest(), capture(&remote).digest());
    }
}

#[test]
fn shared_deletion_can_be_confirmed_despite_an_unpublished_local_chat() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store.create_conversation("old", "Old").unwrap();
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    local.create_conversation("mine", "New").unwrap();
    local.delete_conversation("old").unwrap();
    remote.delete_conversation("old").unwrap();
    let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let before = capture(&local);
    let change = step(&before, &base, &target).expect("advance the shared base");
    assert!(change.complete);
    assert_eq!(change.after, before.digest());
    change.install(&local, &ChatTrees::default()).unwrap();
    assert_eq!(capture(&local).digest(), before.digest());
}

#[test]
fn first_messages_on_independently_preserved_copies_keep_both_histories() {
    for alias in [true, false] {
        let a = Fixture::new();
        let b = Fixture::new();
        let c = Fixture::new();
        let profile = tempfile::tempdir().unwrap();
        let _device =
            crate::ai_storage::ConversationDevice::prepare(a.root.path(), profile.path()).unwrap();
        let local = a.storage();
        let remote = b.storage();
        let publisher = c.storage();
        let peer = ChatTrees::default();
        for store in [&local, &remote, &publisher] {
            store.delete_conversation("retained").unwrap();
            store.create_conversation("retained", "").unwrap();
        }
        let base = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
        let changed = |store: &Storage| {
            let mut m = store
                .read_conversation_metadata("retained")
                .unwrap()
                .unwrap();
            m.legacy_draft = Some(json!({"text":"First","attachments":[],"references":[]}));
            store.update_conversation_metadata(&m, m.revision).unwrap();
        };
        if alias {
            publisher.delete_conversation("retained").unwrap();
        } else {
            changed(&publisher);
        }
        let edit = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
        for store in [&local, &remote] {
            if alias {
                changed(store);
            } else {
                store.delete_conversation("retained").unwrap();
            }
            step(&capture(store), &base, &edit)
                .unwrap()
                .install(store, &ChatTrees::default())
                .unwrap();
        }
        if !alias {
            publisher.delete_conversation("retained").unwrap();
        }
        let deleted = peer.git_snapshot(&publisher, STREAM_LIMIT).unwrap();
        let chat = local.list_conversations_for_navigation().unwrap()[0]
            .id
            .clone();
        for (store, id) in [(&local, "local"), (&remote, "remote")] {
            submit_first(store, &chat, id);
        }
        let published = capture(&remote);
        deleted.install(&published.open().unwrap()).unwrap();
        let change = step(&capture(&local), &deleted, &published)
            .expect("retain both first messages on a preserved copy");
        let copy = change.copy_details().unwrap().0.to_owned();
        change.install(&local, &ChatTrees::default()).unwrap();
        assert_eq!(
            local.read_conversation(&chat).unwrap().unwrap().messages[0]["content"],
            "local"
        );
        assert_eq!(
            local.read_conversation(&copy).unwrap().unwrap().messages[0]["content"],
            "remote"
        );
    }
}

#[test]
fn independent_changes_to_recovered_drafts_before_first_publication_converge() {
    for submit in [false, true] {
        let a = Fixture::new();
        let b = Fixture::new();
        let profile = tempfile::tempdir().unwrap();
        let _device =
            crate::ai_storage::ConversationDevice::prepare(a.root.path(), profile.path()).unwrap();
        let local = a.storage();
        let remote = b.storage();
        let peer = ChatTrees::default();
        let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        for (store, text) in [(&local, "Local"), (&remote, "Remote")] {
            let id = store
                .preserve_conversation_draft(
                    "retained",
                    json!({"text":"Shared","attachments":[],"references":[]}),
                )
                .unwrap();
            if submit {
                submit_first(store, &id, text);
            } else {
                let mut m = store.read_conversation_metadata(&id).unwrap().unwrap();
                m.legacy_draft.as_mut().unwrap()["text"] = json!(text);
                store.update_conversation_metadata(&m, m.revision).unwrap();
            }
        }
        let published = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        step(&capture(&local), &base, &published)
            .expect("retain both recovered inputs")
            .install(&local, &ChatTrees::default())
            .unwrap();
        let mut inputs = local
            .list_conversations_for_navigation()
            .unwrap()
            .into_iter()
            .filter(|chat| chat.id != "retained")
            .map(|chat| {
                let record = local.read_conversation(&chat.id).unwrap().unwrap();
                if submit {
                    record.messages[0]["content"].as_str().unwrap().to_owned()
                } else {
                    record.draft
                }
            })
            .collect::<Vec<_>>();
        inputs.sort();
        assert_eq!(inputs, ["Local", "Remote"]);
    }
}

fn submit_first(store: &Storage, chat: &str, id: &str) {
    let entry = crate::conversation_history::HistoryEntry::new(
        id,
        None,
        "message",
        json!({
            "message":{"role":"user","timestamp":1,"content":id},
            "input":{"id":id,"kind":"followUp","state":"waiting","timestamp":1,"attachments":[]}
        }),
    );
    let meta = store.read_conversation_metadata(chat).unwrap().unwrap();
    store
        .append_conversation_batch(chat, meta.revision, &[entry], Some(id), true)
        .unwrap();
}

#[test]
fn a_saved_draft_edit_merges_with_a_rename_receipt_in_both_directions() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store
            .create_conversation_with_draft(
                "shared",
                "Garden",
                "Before".into(),
                Default::default(),
                None,
                false,
            )
            .unwrap();
    }
    let left = ChatTrees::default();
    let right = ChatTrees::default();
    let base = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let action = crate::conversation_history::HistoryEntry::new(
        "rename-entry",
        None,
        "action",
        json!({"actionId":"rename","action":{"version":1,"type":"renameTitle","expected":"Garden","title":"My garden"}}),
    );
    let chat = local.read_conversation_metadata("shared").unwrap().unwrap();
    local
        .append_conversation_entries(
            "shared",
            chat.revision,
            std::slice::from_ref(&action),
            Some("rename-entry"),
        )
        .unwrap();
    rename(&local, "shared", "My garden");
    let mut draft = remote
        .read_conversation_metadata("shared")
        .unwrap()
        .unwrap();
    draft.legacy_draft.as_mut().unwrap()["text"] = json!("Edited");
    remote
        .update_conversation_metadata(&draft, draft.revision)
        .unwrap();
    let renamed = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    let edited = right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for (store, here, there) in [(&local, &renamed, &edited), (&remote, &edited, &renamed)] {
        let change = step(here, &base, there).expect("merge the title and draft");
        assert!(change.complete && change.copy_details().is_none());
        change.install(store, &ChatTrees::default()).unwrap();
        let record = store.read_conversation("shared").unwrap().unwrap();
        assert_eq!(record.title, "My garden");
        assert_eq!(record.draft, "Edited");
        assert_eq!(
            store
                .read_conversation_entry("shared", "rename-entry")
                .unwrap()
                .as_ref(),
            Some(&action)
        );
        let installed = capture(store);
        assert_eq!(
            step(&installed, &base, there).unwrap().after,
            installed.digest()
        );
    }
    assert_eq!(snapshot(&local), snapshot(&remote));
}

#[test]
fn an_edited_draft_survives_a_submission_with_a_displaced_rename() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store
            .create_conversation_with_draft(
                "shared",
                "Garden",
                "Before".into(),
                Default::default(),
                None,
                false,
            )
            .unwrap();
    }
    let left = ChatTrees::default();
    let right = ChatTrees::default();
    let base = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let action = crate::conversation_history::HistoryEntry::new(
        "rename-entry",
        None,
        "action",
        json!({"actionId":"rename","action":{"version":1,"type":"renameTitle","expected":"Garden","title":"My garden"}}),
    );
    let mut meta = local.read_conversation_metadata("shared").unwrap().unwrap();
    local
        .append_conversation_entries("shared", meta.revision, &[action], Some("rename-entry"))
        .unwrap();
    rename(&local, "shared", "My garden");
    let renamed = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    submit_first(&remote, "shared", "Before");
    let consumed = crate::conversation_history::HistoryEntry::new(
        "consumed",
        Some("Before".into()),
        "inputStatus",
        json!({"inputId":"Before","state":"consumed"}),
    );
    let answer = crate::conversation_history::HistoryEntry::new(
        "reply",
        Some("consumed".into()),
        "message",
        json!({"message":{"role":"assistant","content":[{"type":"text","text":"Done"}],"timestamp":2,"stopReason":"stop","usage":null}}),
    );
    let submitted = remote
        .read_conversation_metadata("shared")
        .unwrap()
        .unwrap();
    remote
        .append_conversation_entries(
            "shared",
            submitted.revision,
            &[consumed, answer],
            Some("reply"),
        )
        .unwrap();
    let change =
        step(&capture(&remote), &base, &renamed).expect("merge the rename with the submission");
    assert!(change.copy_details().is_none());
    change.install(&remote, &ChatTrees::default()).unwrap();
    let published = right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    renamed.install(&published.open().unwrap()).unwrap();
    meta = local.read_conversation_metadata("shared").unwrap().unwrap();
    meta.legacy_draft.as_mut().unwrap()["text"] = json!("Edited");
    local
        .update_conversation_metadata(&meta, meta.revision)
        .unwrap();
    let change = step(&capture(&local), &renamed, &published)
        .expect("keep the edit alongside the submitted message");
    let copy = change.copy_details().unwrap().0.to_owned();
    change.install(&local, &ChatTrees::default()).unwrap();
    assert_eq!(
        local.read_conversation("shared").unwrap().unwrap().draft,
        "Edited"
    );
    let submitted = local.read_conversation(&copy).unwrap().unwrap();
    assert_eq!(submitted.title, "My garden");
    assert_eq!(submitted.messages[0]["content"], "Before");
    assert!(submitted.draft.is_empty());
    let installed = capture(&local);
    assert_eq!(
        step(&installed, &renamed, &published).unwrap().after,
        installed.digest()
    );
}

#[test]
fn receiving_an_offline_edit_after_deletion_does_not_visit_older_publications() {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let writer = a.storage();
    let editor = b.storage();
    let receiver = c.storage();
    let data = tempfile::tempdir().unwrap();
    let _device =
        crate::ai_storage::ConversationDevice::prepare(c.root.path(), data.path()).unwrap();
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    writer.delete_conversation("retained").unwrap();
    receiver.delete_conversation("retained").unwrap();
    let deleted = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    rename(&editor, "retained", "Edited offline");
    let preserve = step(&capture(&editor), &base, &deleted).unwrap();
    preserve.install(&editor, &ChatTrees::default()).unwrap();
    let publication = capture(&editor);
    let repo = publication.open().unwrap();
    base.install(&repo).unwrap();
    deleted.install(&repo).unwrap();
    let visits = std::cell::Cell::new(0);
    let history = std::iter::once(deleted.tree)
        .chain(std::iter::repeat_n(base.tree, 100).inspect(|_| visits.set(visits.get() + 1)));
    let change = capture(&receiver)
        .plan_batch(
            repo.path(),
            (deleted.tree, history),
            (publication.tree, &publication.verified),
            &std::env::temp_dir(),
            STREAM_LIMIT,
            &[],
        )
        .unwrap()
        .unwrap();
    change.install(&receiver, &ChatTrees::default()).unwrap();
    assert_eq!(snapshot(&receiver), snapshot(&editor));
    assert_eq!(visits.get(), 0);
}

#[test]
fn a_copy_changed_before_its_first_publication_does_not_block_repeated_preservation() {
    for changed_input in [false, true] {
        let a = Fixture::new();
        let b = Fixture::new();
        let profile = tempfile::tempdir().unwrap();
        let _device =
            crate::ai_storage::ConversationDevice::prepare(a.root.path(), profile.path()).unwrap();
        let local = a.storage();
        let remote = b.storage();
        let peer = ChatTrees::default();
        let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        let draft = json!({"text":"Shared","attachments":[],"references":[]});
        let id = remote
            .preserve_conversation_draft("retained", draft.clone())
            .unwrap();
        let mut copy = remote.read_conversation_metadata(&id).unwrap().unwrap();
        copy.title = "My copy".into();
        if changed_input {
            copy.legacy_draft.as_mut().unwrap()["text"] = json!("Edited");
        }
        let edited = remote
            .update_conversation_metadata(&copy, copy.revision)
            .unwrap();
        let published = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        step(&capture(&local), &base, &published)
            .unwrap()
            .install(&local, &ChatTrees::default())
            .unwrap();
        let preserve = || {
            local
                .preserve_conversation_draft("retained", draft.clone())
                .unwrap()
        };
        let saved = preserve();
        assert_eq!(saved != id, changed_input);
        assert_eq!(preserve(), saved);
        assert_eq!(
            local.read_conversation(&saved).unwrap().unwrap().draft,
            "Shared"
        );
        assert_eq!(
            local.read_conversation_metadata(&id).unwrap().unwrap(),
            edited
        );
    }
}

#[test]
fn receiving_a_recovered_draft_does_not_visit_older_publications() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let id = remote
        .preserve_conversation_draft(
            "retained",
            json!({"text":"Copy","attachments":[],"references":[]}),
        )
        .unwrap();
    let published = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let visits = std::cell::Cell::new(0);
    let history = std::iter::once(base.tree)
        .chain(std::iter::repeat_n(base.tree, 100).inspect(|_| visits.set(visits.get() + 1)));
    let change = capture(&local)
        .plan_batch(
            published.open().unwrap().path(),
            (base.tree, history),
            (published.tree, &published.verified),
            &std::env::temp_dir(),
            STREAM_LIMIT,
            &[],
        )
        .unwrap()
        .unwrap();
    change.install(&local, &ChatTrees::default()).unwrap();
    assert_eq!(local.read_conversation(&id).unwrap().unwrap().draft, "Copy");
    assert_eq!(visits.get(), 0);
}

#[test]
fn first_submissions_from_a_shared_draft_retain_both_messages() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let peer = ChatTrees::default();
    let unrelated = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for store in [&local, &remote] {
        store
            .create_conversation_with_draft(
                "draft",
                "",
                "First".into(),
                Default::default(),
                None,
                false,
            )
            .unwrap();
    }
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for (store, id) in [(&local, "local"), (&remote, "remote")] {
        submit_first(store, "draft", id);
    }
    let incoming = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    assert!(step(&capture(&local), &unrelated, &incoming).is_none());
    let change = step(&capture(&local), &base, &incoming).expect("retain both first messages");
    let copy = change.copy_details().unwrap().0.to_owned();
    change.install(&local, &ChatTrees::default()).unwrap();
    for (id, text) in [("draft", "local"), (copy.as_str(), "remote")] {
        let record = local.read_conversation(id).unwrap().unwrap();
        assert_eq!(record.messages[0]["content"], text);
        assert!(record.draft.is_empty());
    }
}

#[test]
fn a_newly_saved_draft_syncs_with_or_without_a_new_history_entry() {
    for extend in [false, true] {
        let a = Fixture::new();
        let b = Fixture::new();
        let local = a.storage();
        let remote = b.storage();
        for store in [&local, &remote] {
            development_chat(store);
        }
        let base = capture(&remote);
        if extend {
            append_messages(&remote, ["other".into()]);
        }
        let mut meta = remote
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap();
        meta.legacy_draft = Some(json!({"text":"Shortened","attachments":[],"references":[]}));
        remote
            .update_conversation_metadata(&meta, meta.revision)
            .unwrap();
        let incoming = capture(&remote);
        step(&capture(&local), &base, &incoming)
            .expect("receive a new draft")
            .install(&local, &ChatTrees::default())
            .unwrap();
        assert_eq!(
            local.read_conversation(DEVELOPMENT).unwrap().unwrap().draft,
            "Shortened"
        );
        assert_eq!(capture(&local).digest(), incoming.digest());
    }
}

#[test]
fn a_third_editor_does_not_restore_a_deleted_draft_fork() {
    for (different, archive, rename_copy) in [
        (false, true, false),
        (false, false, true),
        (false, false, false),
        (true, false, false),
        (true, true, false),
    ] {
        let a = Fixture::new();
        let b = Fixture::new();
        let c = Fixture::new();
        let writer = a.storage();
        let publisher = b.storage();
        let local = c.storage();
        let peer = ChatTrees::default();
        for store in [&writer, &publisher, &local] {
            store
                .create_conversation_with_draft(
                    "draft",
                    "",
                    "Base".into(),
                    Default::default(),
                    None,
                    false,
                )
                .unwrap();
        }
        let base = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
        let input = if different { "Other" } else { "Local" };
        for (store, text) in [(&writer, "Remote"), (&publisher, "Local"), (&local, input)] {
            let mut meta = store.read_conversation_metadata("draft").unwrap().unwrap();
            meta.legacy_draft.as_mut().unwrap()["text"] = json!(text);
            store
                .update_conversation_metadata(&meta, meta.revision)
                .unwrap();
        }
        let edit = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
        step(&capture(&publisher), &base, &edit)
            .unwrap()
            .install(&publisher, &ChatTrees::default())
            .unwrap();
        if archive {
            publisher.set_conversation_archived("draft", true).unwrap();
        }
        if rename_copy {
            rename(&publisher, "draft", "Other title");
        }
        let published = capture(&publisher);
        let copy = published.identities.wire("draft");
        assert_ne!(copy, "draft");
        publisher.delete_conversation("draft").unwrap();
        let removed = capture(&publisher);
        let repo = removed.open().unwrap();
        for tree in [&base, &edit, &published] {
            tree.install(&repo).unwrap();
        }
        let next = capture(&local)
            .plan_batch(
                repo.path(),
                (
                    base.tree,
                    [published.tree, edit.tree, base.tree].into_iter(),
                ),
                (removed.tree, &removed.verified),
                &std::env::temp_dir(),
                STREAM_LIMIT,
                &[],
            )
            .unwrap()
            .unwrap();
        assert_eq!(next.copy_details().is_some(), different);
        next.install(&local, &ChatTrees::default()).unwrap();
        let result = capture(&local);
        assert!(!result.verified.contains(copy));
        assert_eq!(
            local
                .read_conversation(result.identities.physical("draft"))
                .unwrap()
                .unwrap()
                .draft,
            "Remote"
        );
        if different {
            assert_eq!(
                local.read_conversation("draft").unwrap().unwrap().draft,
                input
            );
        } else {
            assert!(local.read_conversation("draft").unwrap().unwrap().revision > 1);
            direct(&removed, &result)
                .unwrap()
                .install(&publisher, &ChatTrees::default())
                .unwrap();
            assert_eq!(capture(&publisher).digest(), result.digest());
        }
    }
}

#[test]
fn independent_edits_to_a_retained_draft_keep_both_inputs() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store
            .create_conversation_with_draft(
                "draft",
                "",
                "First".into(),
                Default::default(),
                None,
                false,
            )
            .unwrap();
    }
    let trees = ChatTrees::default();
    let base = trees.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for (store, text) in [(&local, "Local"), (&remote, "Remote")] {
        let mut metadata = store.read_conversation_metadata("draft").unwrap().unwrap();
        metadata.legacy_draft = Some(json!({"text":text,"attachments":[],"references":[]}));
        store
            .update_conversation_metadata(&metadata, metadata.revision)
            .unwrap();
    }
    let incoming = trees.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let change = step(&capture(&local), &base, &incoming).expect("retain both drafts");
    let copy = change.copy_details().unwrap().0.to_owned();
    change.install(&local, &ChatTrees::default()).unwrap();
    assert_eq!(
        local.read_conversation("draft").unwrap().unwrap().draft,
        "Local"
    );
    assert_eq!(
        local.read_conversation(&copy).unwrap().unwrap().draft,
        "Remote"
    );
}

#[test]
fn a_batch_receives_an_image_added_to_a_draft_without_a_message() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store
            .create_conversation_with_draft(
                "draft",
                "",
                "First".into(),
                Default::default(),
                None,
                false,
            )
            .unwrap();
    }
    let peer = ChatTrees::default();
    let image = remote
        .put_attachment("image/png", "image.png", b"\x89PNG\r\n\x1a\nsynthetic")
        .unwrap();
    for attachments in [vec![image.clone()], vec![]] {
        let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        let mut metadata = remote.read_conversation_metadata("draft").unwrap().unwrap();
        metadata.legacy_draft.as_mut().unwrap()["attachments"] = json!(attachments);
        remote
            .update_conversation_metadata(&metadata, metadata.revision)
            .unwrap();
        rename(
            &remote,
            "retained",
            if attachments.is_empty() {
                "Removed"
            } else {
                "Added"
            },
        );
        let incoming = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        for _ in 0..2 {
            let plan = step(&capture(&local), &base, &incoming).expect("receive draft attachments");
            plan.install(&local, &ChatTrees::default()).unwrap();
        }
        assert_eq!(capture(&local).digest(), incoming.digest());
        let record = local.read_conversation("draft").unwrap().unwrap();
        assert_eq!(
            record.runtime.unwrap_or_default().draft_attachments,
            attachments
        );
    }
}

#[test]
fn a_recovered_draft_edit_syncs_without_a_submission() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store
            .create_conversation_with_draft(
                "draft",
                "",
                "First".into(),
                Default::default(),
                None,
                false,
            )
            .unwrap();
    }
    for text in ["Second", ""] {
        let mut metadata = remote.read_conversation_metadata("draft").unwrap().unwrap();
        metadata.legacy_draft = Some(json!({"text":text,"attachments":[],"references":[]}));
        remote
            .update_conversation_metadata(&metadata, metadata.revision)
            .unwrap();
        direct(&capture(&local), &capture(&remote))
            .expect("receive draft edit")
            .install(&local, &ChatTrees::default())
            .unwrap();
        assert_eq!(
            local.read_conversation("draft").unwrap().unwrap().draft,
            text
        );
    }
}

#[test]
fn a_history_extension_without_a_submission_cannot_clear_a_retained_draft() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
        let mut metadata = store
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap();
        metadata.legacy_draft = Some(json!({"text":"Unsent","attachments":[],"references":[]}));
        store
            .update_conversation_metadata(&metadata, metadata.revision)
            .unwrap();
    }
    append_messages(&remote, ["other".into()]);
    let mut metadata = remote
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    metadata.legacy_draft = None;
    remote
        .update_conversation_metadata(&metadata, metadata.revision)
        .unwrap();
    assert!(direct(&capture(&local), &capture(&remote)).is_none());
}

#[test]
fn a_new_local_draft_survives_remote_deletion_and_can_be_edited_again() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store.create_conversation("chat", "Notes").unwrap();
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    remote.delete_conversation("chat").unwrap();
    let mut metadata = local.read_conversation_metadata("chat").unwrap().unwrap();
    metadata.legacy_draft = Some(json!({"text":"Unsent","attachments":[],"references":[]}));
    local
        .update_conversation_metadata(&metadata, metadata.revision)
        .unwrap();
    let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let change = step(&capture(&local), &base, &target).unwrap();
    let physical = change.copy_details().unwrap().0.to_owned();
    change.install(&local, &ChatTrees::default()).unwrap();
    let reopened = a.storage();
    assert_eq!(
        reopened
            .read_conversation(&physical)
            .unwrap()
            .unwrap()
            .draft,
        "Unsent"
    );
    reopened.set_conversation_archived(&physical, true).unwrap();
    let archived = capture(&reopened);
    let stage = tempfile::tempdir().unwrap();
    let saved = reconstruct_stream(&snapshot(&reopened).0[..], stage.path(), STREAM_LIMIT).unwrap();
    let other = open_records(&saved, "portable-validation").unwrap();
    assert!(other.read_conversation("chat").unwrap().is_none());
    let copy = other
        .list_conversations_for_navigation()
        .unwrap()
        .into_iter()
        .find(|chat| chat.title == "Notes")
        .unwrap();
    assert!(copy.archived);
    assert_eq!(
        other.read_conversation(&copy.id).unwrap().unwrap().draft,
        "Unsent"
    );
    other.delete_conversation(&copy.id).unwrap();
    direct(&archived, &capture(&other))
        .unwrap()
        .install(&reopened, &ChatTrees::default())
        .unwrap();
    assert!(reopened.read_conversation(&physical).unwrap().is_none());
}

#[test]
fn deletion_accepts_regular_system_artifacts() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    local.create_conversation("old", "Old").unwrap();
    for file in [".DS_Store", "Thumbs.db"] {
        fs::write(a.chat.with_file_name("old").join(file), "cache").unwrap();
    }
    let target = capture(&b.storage());
    direct(&capture(&local), &target)
        .unwrap()
        .install(&local, &ChatTrees::default())
        .unwrap();
    assert_eq!(capture(&local).digest(), target.digest());
}

#[test]
fn deletion_never_discards_untracked_files_saved_after_planning() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    local.create_conversation("old", "Old").unwrap();
    let plan = direct(&capture(&local), &capture(&remote)).unwrap();
    let extra = a.chat.with_file_name("old").join("local-notes.txt");
    fs::write(&extra, "Keep").unwrap();
    assert!(plan.install(&local, &ChatTrees::default()).is_err());
    assert_eq!(fs::read_to_string(extra).unwrap(), "Keep");
    assert!(local.read_conversation("old").unwrap().is_some());
}

#[test]
fn first_receive_handles_a_chat_created_and_deleted_between_publications() {
    let a = Fixture::new();
    let b = Fixture::new();
    fs::remove_dir_all(a.marker.join("conversations")).unwrap();
    let local = a.storage();
    let remote = b.storage();
    remote.delete_conversation("retained").unwrap();
    let target = capture(&remote);
    let initial = capture(&local);
    assert_ne!(initial.digest(), target.digest());
    let partial = step(&initial, &initial, &target).unwrap();
    assert!(partial.complete);
    assert_eq!(partial.after, target.digest());
    direct(&initial, &target)
        .expect("initialize the empty store")
        .install(&local, &ChatTrees::default())
        .unwrap();
    assert_eq!(capture(&a.storage()).digest(), target.digest());
    assert!(a.storage().list_conversations().unwrap().is_empty());
}

#[test]
fn the_first_batch_of_chats_can_arrive_in_multiple_steps() {
    let a = Fixture::new();
    let b = Fixture::new();
    for fixture in [&a, &b] {
        fs::remove_dir_all(fixture.marker.join("conversations")).unwrap();
    }
    let local = a.storage();
    let remote = b.storage();
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for id in ["first", "second"] {
        remote.create_conversation(id, id).unwrap();
    }
    let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    base.install(&target.open().unwrap()).unwrap();
    for last in [false, true] {
        let change = step(&capture(&local), &base, &target).unwrap();
        assert_eq!(change.complete, last);
        change.install(&local, &ChatTrees::default()).unwrap();
    }
    assert_eq!(capture(&local).digest(), target.digest());
}

#[test]
fn a_newer_revision_cannot_silently_replace_a_concurrent_title() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store.create_conversation("chat", "Original").unwrap();
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for (store, title) in [(&local, "Here"), (&remote, "Draft"), (&remote, "There")] {
        let mut metadata = store.read_conversation_metadata("chat").unwrap().unwrap();
        metadata.title = title.into();
        store
            .update_conversation_metadata(&metadata, metadata.revision)
            .unwrap();
    }
    let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let change = step(&capture(&local), &base, &target).expect("two independent titles");
    let id = change.copy_details().unwrap().0.to_owned();
    change.install(&local, &ChatTrees::default()).unwrap();
    assert_eq!(
        local
            .read_conversation_metadata(&id)
            .unwrap()
            .unwrap()
            .title,
        "There"
    );
    assert_eq!(
        local
            .read_conversation_metadata("chat")
            .unwrap()
            .unwrap()
            .title,
        "Here"
    );
}

#[test]
fn an_ordinary_title_fork_can_enter_development_on_another_device() {
    enter_development_after_split(false);
}

fn with_older_alias(a: &Fixture) -> Storage {
    let local = a.storage();
    local.create_conversation(DEVELOPMENT, "Shared").unwrap();
    let hex = "0123456789abcdef".repeat(4);
    let alias = a.marker.join("conversations/.sync-branches-v1").join(&hex);
    fs::create_dir_all(&alias).unwrap();
    fs::write(
        alias.join("identity.json"),
        serde_json::to_vec(&json!({"previous":DEVELOPMENT,"wire":DEVELOPMENT})).unwrap(),
    )
    .unwrap();
    local
}

#[test]
fn an_oversized_merge_keeps_the_valid_title_and_draft_in_separate_chats() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let limit = 1 << 20;
    for store in [&local, &remote] {
        store
            .create_conversation_with_draft(
                DEVELOPMENT,
                "Short",
                "Small".into(),
                Default::default(),
                None,
                false,
            )
            .unwrap();
    }
    let left = ChatTrees::default();
    let right = ChatTrees::default();
    let base = left.git_snapshot(&local, limit).unwrap();
    right.git_snapshot(&remote, limit).unwrap();
    let mut meta = local
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    let input = "a".repeat(65520 - serde_json::to_vec(&meta).unwrap().len());
    meta.legacy_draft.as_mut().unwrap()["text"] = json!(input);
    local
        .update_conversation_metadata(&meta, meta.revision)
        .unwrap();
    let title = "Longer title ".repeat(10).trim().to_owned();
    rename(&remote, DEVELOPMENT, &title);
    let edited = left.git_snapshot(&local, limit).unwrap();
    let renamed = right.git_snapshot(&remote, limit).unwrap();
    for (store, here, there) in [(&local, &edited, &renamed), (&remote, &renamed, &edited)] {
        let change = here
            .plan_independent_tree(
                there.open().unwrap().path(),
                base.tree,
                (there.tree, &there.verified),
                &std::env::temp_dir(),
                limit,
            )
            .unwrap()
            .expect("retain the two valid versions");
        let copy = change.copy_details().unwrap().0.to_owned();
        change.install(store, &ChatTrees::default()).unwrap();
        let mut records =
            [DEVELOPMENT, copy.as_str()].map(|id| store.read_conversation(id).unwrap().unwrap());
        records.sort_by_key(|r| r.draft.len());
        assert_eq!(records[0].title, title);
        assert_eq!(records[0].draft, "Small");
        assert_eq!(records[1].title, "Short");
        assert_eq!(records[1].draft, input);
        ChatTrees::default().git_snapshot(store, limit).unwrap();
    }
}

#[test]
fn a_draft_near_the_limit_accounts_for_longer_legacy_aliases() {
    let a = Fixture::new();
    let local = with_older_alias(&a);
    let mut meta = local
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    meta.legacy_draft = Some(json!({"text":"","attachments":[],"references":[]}));
    let size = 65536 - serde_json::to_vec(&meta).unwrap().len();
    meta.legacy_draft.as_mut().unwrap()["text"] = json!("a".repeat(size));
    assert_eq!(
        local
            .update_conversation_metadata(&meta, meta.revision)
            .unwrap_err(),
        "native.ai.conversation.tooLargeToSave"
    );
    meta.legacy_draft.as_mut().unwrap()["text"] = json!("a".repeat(size - 28));
    local
        .update_conversation_metadata(&meta, meta.revision)
        .unwrap();
    ChatTrees::default().git_snapshot(&local, 1 << 20).unwrap();
}

#[test]
fn a_large_incoming_draft_round_trips_through_a_longer_physical_alias() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = with_older_alias(&a);
    let remote = b.storage();
    let physical = "0123456789abcdef".repeat(4);
    local.create_conversation(&physical, "Incoming").unwrap();
    remote.create_conversation(&physical, "Shared").unwrap();
    remote.create_conversation(DEVELOPMENT, "Incoming").unwrap();
    let trees = ChatTrees::default();
    let snapshot = |store: &Storage| ChatTrees::default().git_snapshot(store, 1 << 20).unwrap();
    assert_eq!(snapshot(&local).digest(), snapshot(&remote).digest());
    let mut meta = remote
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    meta.legacy_draft = Some(json!({"text":"","attachments":[],"references":[]}));
    let input = "a".repeat(65520 - serde_json::to_vec(&meta).unwrap().len());
    meta.legacy_draft.as_mut().unwrap()["text"] = json!(input);
    remote
        .update_conversation_metadata(&meta, meta.revision)
        .unwrap();
    let target = snapshot(&remote);
    trees
        .git_snapshot(&local, 1 << 20)
        .unwrap()
        .plan_tree_change(
            target.open().unwrap().path(),
            (target.tree, &target.verified),
            target.digest(),
            &std::env::temp_dir(),
            1 << 20,
        )
        .unwrap()
        .expect("receive a valid portable draft")
        .install(&local, &trees)
        .unwrap();
    assert_eq!(
        local.read_conversation(&physical).unwrap().unwrap().draft,
        input
    );
    let reopened = snapshot(&local);
    assert_eq!(reopened.digest(), target.digest());
    assert_eq!(
        reopened.stream_digest().unwrap(),
        target.stream_digest().unwrap()
    );
    let edited = input.replacen('a', "b", 1);
    for (store, id) in [(&local, physical.as_str()), (&remote, DEVELOPMENT)] {
        let mut metadata = store.read_conversation_metadata(id).unwrap().unwrap();
        metadata.legacy_draft.as_mut().unwrap()["text"] = json!(edited);
        store
            .update_conversation_metadata(&metadata, metadata.revision)
            .unwrap();
    }
    assert_eq!(
        a.storage()
            .read_conversation(&physical)
            .unwrap()
            .unwrap()
            .draft,
        edited
    );
    assert_eq!(snapshot(&local).digest(), snapshot(&remote).digest());
}

#[test]
fn an_older_alias_cannot_publish_development_metadata_under_a_hexadecimal_id() {
    let a = Fixture::new();
    let local = with_older_alias(&a);
    let mut chat = local
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    chat.set_active_development(Some(crate::conversation_store::Development {
        version: Some(2),
        plugin_id: String::new(),
        origin_conversation_id: None,
    }));
    assert_eq!(
        local.check_development_identity(DEVELOPMENT).unwrap_err(),
        "pluginDevelopment.modeUnavailable"
    );
    assert!(
        local
            .update_conversation_metadata(&chat, chat.revision)
            .is_err()
    );
    assert!(
        local
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap()
            .development
            .is_none()
    );
}

#[test]
fn a_transcript_fork_uses_a_development_id_readable_by_released_clients() {
    enter_development_after_split(true);
}

fn enter_development_after_split(transcript: bool) {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store.create_conversation(DEVELOPMENT, "Original").unwrap();
        if transcript {
            append_messages(store, ["shared".into()]);
        }
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    if transcript {
        append_messages(&local, ["local".into()]);
        append_messages(&remote, ["remote".into()]);
    } else {
        rename(&local, DEVELOPMENT, "First");
        rename(&remote, DEVELOPMENT, "Second");
    }
    let published = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let fork = step(&capture(&local), &base, &published).unwrap();
    let id = fork.copy_details().unwrap().0.to_owned();
    fork.install(&local, &ChatTrees::default()).unwrap();
    let split = capture(&local);
    direct(&published, &split)
        .unwrap()
        .install(&remote, &peer)
        .unwrap();
    let mut chat = local
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    chat.set_active_development(Some(crate::conversation_store::Development {
        version: Some(2),
        plugin_id: String::new(),
        origin_conversation_id: None,
    }));
    local
        .update_conversation_metadata(&chat, chat.revision)
        .unwrap();
    direct(&capture(&remote), &capture(&local))
        .expect("receive mode on retained fork")
        .install(&remote, &peer)
        .unwrap();
    assert!(
        remote
            .read_conversation_metadata(&id)
            .unwrap()
            .unwrap()
            .active_development()
            .is_some()
    );
    assert_eq!(uuid::Uuid::parse_str(&id).unwrap().to_string(), id);
    assert!(crate::conversation_store::Development::supports_conversation_id(&id));
}

#[test]
fn clearing_the_same_draft_on_both_devices_keeps_a_mode_change_and_its_receipt() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        store
            .create_conversation_with_draft(
                DEVELOPMENT,
                "Chat",
                "Shared".into(),
                Default::default(),
                None,
                false,
            )
            .unwrap();
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let metadata = |store: &Storage| {
        store
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap()
    };
    for store in [&local, &remote] {
        let mut meta = metadata(store);
        meta.legacy_draft.as_mut().unwrap()["text"] = json!("");
        store
            .update_conversation_metadata(&meta, meta.revision)
            .unwrap();
    }
    let action = crate::conversation_history::HistoryEntry::new(
        "mode-entry",
        None,
        "action",
        json!({"actionId":"mode","action":{"version":1,"type":"setDevelopmentMode","enabled":true}}),
    );
    remote
        .append_conversation_entries(
            DEVELOPMENT,
            metadata(&remote).revision,
            std::slice::from_ref(&action),
            Some("mode-entry"),
        )
        .unwrap();
    let mut mode = metadata(&remote);
    mode.set_active_development(Some(crate::conversation_store::Development {
        version: Some(2),
        plugin_id: String::new(),
        origin_conversation_id: None,
    }));
    remote
        .update_conversation_metadata(&mode, mode.revision)
        .unwrap();
    let here = capture(&local);
    let there = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    base.install(&here.open().unwrap()).unwrap();
    for (store, ours, theirs) in [(&local, &here, &there), (&remote, &there, &here)] {
        let change = step(ours, &base, theirs).expect("keep the mode change");
        assert!(change.complete && change.copy_details().is_none());
        change.install(store, &ChatTrees::default()).unwrap();
        let result = metadata(store);
        assert!(result.active_development().is_some());
        assert_eq!(result.legacy_draft.as_ref().unwrap()["text"], "");
        assert_eq!(
            store
                .read_conversation_entry(DEVELOPMENT, "mode-entry")
                .unwrap()
                .as_ref(),
            Some(&action)
        );
        assert_eq!(capture(store).digest(), there.digest());
    }
}

#[test]
fn reverting_a_draft_does_not_block_an_independent_mode_change() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let edit = |store: &Storage, text: &str| {
        let mut meta = store
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap();
        meta.legacy_draft = Some(json!({"text":text,"attachments":[],"references":[]}));
        store
            .update_conversation_metadata(&meta, meta.revision)
            .unwrap()
    };
    for store in [&local, &remote] {
        development_chat(store);
        edit(store, "Shared");
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    edit(&local, "Changed");
    let reverted = edit(&local, "Shared");
    let mut meta = remote
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    meta.set_active_development(None);
    remote
        .update_conversation_metadata(&meta, meta.revision)
        .unwrap();
    let here = capture(&local);
    let there = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    base.install(&here.open().unwrap()).unwrap();
    for (store, ours, theirs) in [(&local, &here, &there), (&remote, &there, &here)] {
        step(ours, &base, theirs)
            .expect("merge the mode change")
            .install(store, &ChatTrees::default())
            .unwrap();
        let result = store
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap();
        assert!(result.revision > reverted.revision);
        assert!(result.active_development().is_none());
        assert_eq!(result.legacy_draft, reverted.legacy_draft);
    }
    assert_eq!(capture(&local).digest(), capture(&remote).digest());
}

#[test]
fn independent_title_and_mode_changes_merge_without_a_message() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    rename(&local, DEVELOPMENT, "Renamed");
    let mut chat = remote
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    chat.set_active_development(None);
    remote
        .update_conversation_metadata(&chat, chat.revision)
        .unwrap();
    let renamed = capture(&local);
    let paused = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    base.install(&renamed.open().unwrap()).unwrap();
    for (store, here, there) in [(&local, &renamed, &paused), (&remote, &paused, &renamed)] {
        let change = step(here, &base, there).unwrap();
        change.install(store, &ChatTrees::default()).unwrap();
        let chat = store
            .read_conversation_metadata(DEVELOPMENT)
            .unwrap()
            .unwrap();
        assert_eq!(chat.title, "Renamed");
        assert!(chat.development.is_some() && chat.active_development().is_none());
    }
    assert_eq!(capture(&local).digest(), capture(&remote).digest());
}

#[test]
fn a_mode_change_and_its_following_messages_arrive_together() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
    }
    let mut metadata = remote
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    metadata.set_active_development(None);
    remote
        .update_conversation_metadata(&metadata, metadata.revision)
        .unwrap();
    append_messages(&remote, ["next".into()]);
    let target = capture(&remote);
    direct(&capture(&local), &target)
        .expect("mode followed by an append")
        .install(&local, &ChatTrees::default())
        .unwrap();
    assert_eq!(capture(&local).digest(), target.digest());
}

#[test]
fn deleting_one_of_two_chats_with_the_same_image_keeps_the_other_readable() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for fixture in [&a, &b] {
        for id in ["first", "second"] {
            let path = fixture.chat.with_file_name(id);
            fs::create_dir(&path).unwrap();
            fs::write(
                path.join("metadata.json"),
                METADATA.replace("\"retained\"", &format!("\"{id}\"")),
            )
            .unwrap();
            fs::write(path.join("history.jsonl"), HISTORY).unwrap();
        }
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    remote.delete_conversation("first").unwrap();
    let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let change = step(&capture(&local), &base, &target).unwrap();
    change.install(&local, &ChatTrees::default()).unwrap();
    assert_eq!(snapshot(&local), snapshot(&remote));
    assert_eq!(
        fs::read(a.marker.join(format!("attachment-{ID}.bin"))).unwrap(),
        IMAGE
    );
}

#[test]
fn deletion_and_replacement_finish_after_reopening_a_partial_receive() {
    let receiver = Fixture::new();
    let sender = Fixture::new();
    let local = receiver.storage();
    let remote = sender.storage();
    for store in [&local, &remote] {
        store.create_conversation("first", "Question").unwrap();
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    remote.delete_conversation("first").unwrap();
    remote.create_conversation("second", "Question").unwrap();
    let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for last in [false, true] {
        let local = receiver.storage();
        let change = step(&capture(&local), &base, &target).expect("pending chat change");
        assert_eq!(change.complete, last);
        let after = change.after;
        change.install(&local, &ChatTrees::default()).unwrap();
        let reopened = receiver.storage();
        assert!(reopened.read_conversation("second").unwrap().is_some());
        assert_eq!(reopened.read_conversation("first").unwrap().is_none(), last);
        let saved = capture(&reopened);
        assert_eq!(saved.digest(), after);
        confirm_conversation_addition(&reopened, saved.stream_digest().unwrap(), STREAM_LIMIT)
            .unwrap();
    }
    assert!(local.read_conversation("first").unwrap().is_none());
    assert!(local.read_conversation("second").unwrap().is_some());
    assert_eq!(capture(&local).digest(), target.digest());
    assert!(step(&capture(&local), &base, &target).is_none());
}

#[test]
fn last_chat_deletion_keeps_the_image_on_disk_and_rejects_a_stale_plan() {
    let receiver = Fixture::new();
    let sender = Fixture::new();
    let local = receiver.storage();
    let remote = sender.storage();
    for store in [&local, &remote] {
        store.delete_conversation("retained").unwrap();
    }
    let image = add_transcript(&remote, true);
    let base = capture(&remote);
    let trees = ChatTrees::default();
    direct(&capture(&local), &base)
        .unwrap()
        .install(&local, &trees)
        .unwrap();
    remote.delete_conversation("new-garden").unwrap();
    let target = capture(&remote);
    let plan = direct(&capture(&local), &target).expect("last conversation deletion");
    local.set_conversation_archived("new-garden", true).unwrap();
    assert_eq!(
        plan.install(&local, &trees).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(local.conversation_archived_unlocked("new-garden").unwrap());
    fs::remove_file(
        receiver
            .chat
            .with_file_name("new-garden")
            .join("archive.json"),
    )
    .unwrap();
    direct(&capture(&local), &target)
        .unwrap()
        .install(&local, &trees)
        .unwrap();
    assert_eq!(capture(&receiver.storage()).digest(), target.digest());
    assert_eq!(
        fs::read(receiver.marker.join(format!("attachment-{image}.bin"))).unwrap(),
        IMAGE
    );
}

#[test]
fn multiple_deletions_leave_a_local_addition_and_skip_a_shared_deletion() {
    let receiver = Fixture::new();
    let sender = Fixture::new();
    let local = receiver.storage();
    let remote = sender.storage();
    let peer = ChatTrees::default();
    for id in ["one", "two", "both"] {
        for store in [&local, &remote] {
            store.create_conversation(id, id).unwrap();
        }
    }
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    local.delete_conversation("both").unwrap();
    local.create_conversation("mine", "Draft").unwrap();
    for id in ["one", "two", "both"] {
        remote.delete_conversation(id).unwrap();
    }
    let target = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for last in [false, true] {
        let change = step(&capture(&local), &base, &target).unwrap();
        assert_eq!(change.complete, last);
        change.install(&local, &ChatTrees::default()).unwrap();
    }
    remote.create_conversation("mine", "Draft").unwrap();
    assert_eq!(snapshot(&local), snapshot(&remote));
}

#[test]
fn a_skipped_draft_edit_matches_the_second_of_two_published_copies() {
    for advanced in [false, true] {
        receive_both_drafts(advanced);
    }
}

fn receive_both_drafts(advanced: bool) {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let profile = tempfile::tempdir().unwrap();
    let _device =
        crate::ai_storage::ConversationDevice::prepare(c.root.path(), profile.path()).unwrap();
    let writer = a.storage();
    let early = b.storage();
    let late = c.storage();
    for store in [&writer, &early, &late] {
        store
            .create_conversation_with_draft(
                "notes",
                "Notes",
                "Base".into(),
                Default::default(),
                None,
                false,
            )
            .unwrap();
    }
    let edit = |store: &Storage, id: &str, text: &str| {
        let mut meta = store.read_conversation_metadata(id).unwrap().unwrap();
        meta.legacy_draft.as_mut().unwrap()["text"] = json!(text);
        store
            .update_conversation_metadata(&meta, meta.revision)
            .unwrap();
    };
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    early.delete_conversation("notes").unwrap();
    late.delete_conversation("notes").unwrap();
    edit(&writer, "notes", "First");
    let first = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    let keep = step(&capture(&early), &base, &first).unwrap();
    let first_copy = keep.copy_details().unwrap().0.to_owned();
    keep.install(&early, &ChatTrees::default()).unwrap();
    edit(&early, &first_copy, "Independent");
    edit(&writer, "notes", "Second");
    let second = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    let next = step(&capture(&early), &first, &second).unwrap();
    let second_copy = next.copy_details().unwrap().0.to_owned();
    assert_ne!(first_copy, second_copy);
    next.install(&early, &ChatTrees::default()).unwrap();
    let skipped = capture(&late)
        .plan_batch(
            second.open().unwrap().path(),
            (base.tree, [first.tree, base.tree].into_iter()),
            (second.tree, &second.verified),
            &std::env::temp_dir(),
            STREAM_LIMIT,
            &[],
        )
        .unwrap()
        .unwrap();
    assert_eq!(skipped.copy_details().unwrap().0, first_copy);
    skipped.install(&late, &ChatTrees::default()).unwrap();
    assert_eq!(
        late.read_conversation(&first_copy).unwrap().unwrap().draft,
        "Second"
    );
    if advanced {
        edit(&early, &second_copy, "Further edit");
    }
    let published = capture(&early);
    let repo = published.open().unwrap();
    for tree in [&base, &first, &second] {
        tree.install(&repo).unwrap();
    }
    for _ in 0..3 {
        let reopened = c.storage();
        let receive = capture(&reopened)
            .plan_batch(
                repo.path(),
                (
                    second.tree,
                    [second.tree, first.tree, base.tree].into_iter(),
                ),
                (published.tree, &published.verified),
                &std::env::temp_dir(),
                STREAM_LIMIT,
                &[],
            )
            .unwrap()
            .expect("reconcile both published drafts");
        let done = receive.complete;
        receive.install(&reopened, &ChatTrees::default()).unwrap();
        if done {
            break;
        }
    }
    let installed = capture(&c.storage());
    assert_eq!(installed.digest(), published.digest());
    assert_eq!(
        late.read_conversation(&first_copy).unwrap().unwrap().draft,
        if advanced { "Further edit" } else { "Second" }
    );
    assert_eq!(
        late.read_conversation(installed.identities.physical(&first_copy))
            .unwrap()
            .unwrap()
            .draft,
        "Independent"
    );
    assert!(step(&installed, &published, &published).is_none());
}

#[test]
fn deletions_from_different_publications_converge_on_one_preserved_chat() {
    for (earlier_publishes, archived) in [
        (true, None),
        (false, None),
        (true, Some(true)),
        (false, Some(true)),
        (true, Some(false)),
        (false, Some(false)),
    ] {
        reconcile_copies(earlier_publishes, archived, None, false);
    }
}

#[test]
fn deletion_of_an_equivalent_copy_survives_different_publication_baselines() {
    for earlier_publishes in [true, false] {
        for edited in [false, true] {
            reconcile_copies(
                earlier_publishes,
                None,
                Some(CopyDeletion::Local { edited }),
                false,
            );
        }
    }
}

#[test]
fn equivalent_copies_survive_an_intervening_deletion_publication() {
    for earlier_publishes in [true, false] {
        for deletion in [None, Some(false), Some(true)] {
            reconcile_copies(
                earlier_publishes,
                None,
                deletion.map(|edited| CopyDeletion::Local { edited }),
                true,
            );
        }
    }
}

#[test]
fn a_skipped_deletion_applies_to_the_equivalent_local_copy() {
    for earlier_publishes in [true, false] {
        for edited in [false, true] {
            reconcile_copies(
                earlier_publishes,
                None,
                Some(CopyDeletion::Published { edited }),
                false,
            );
        }
    }
}

enum CopyDeletion {
    Local { edited: bool },
    Published { edited: bool },
}

fn reconcile_copies(
    earlier_publishes: bool,
    archived: Option<bool>,
    deletion: Option<CopyDeletion>,
    intervening: bool,
) {
    let a = Fixture::new();
    let b = Fixture::new();
    let c = Fixture::new();
    let profile = tempfile::tempdir().unwrap();
    let receiver_root = if earlier_publishes { &c.root } else { &a.root };
    let _device =
        crate::ai_storage::ConversationDevice::prepare(receiver_root.path(), profile.path())
            .unwrap();
    let earlier = a.storage();
    let writer = b.storage();
    let later = c.storage();
    for store in [&earlier, &writer, &later] {
        development_chat(store);
        append_messages(store, ["start".into()]);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    earlier.delete_conversation(DEVELOPMENT).unwrap();
    append_messages(&writer, ["first".into()]);
    let first = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    step(&capture(&later), &base, &first)
        .unwrap()
        .install(&later, &ChatTrees::default())
        .unwrap();
    later.delete_conversation(DEVELOPMENT).unwrap();
    append_messages(&writer, ["second".into()]);
    let second = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
    for (store, before) in [(&earlier, &base), (&later, &first)] {
        capture(store)
            .plan_batch(
                second.open().unwrap().path(),
                (before.tree, [first.tree, base.tree].into_iter()),
                (second.tree, &second.verified),
                &std::env::temp_dir(),
                STREAM_LIMIT,
                &[],
            )
            .unwrap()
            .unwrap()
            .install(store, &ChatTrees::default())
            .unwrap();
    }
    let (sender, receiver) = if earlier_publishes {
        (&earlier, &later)
    } else {
        (&later, &earlier)
    };
    let local = receiver
        .list_conversations_for_navigation()
        .unwrap()
        .into_iter()
        .find(|c| c.title == "Garden")
        .unwrap()
        .id;
    let sender_id = sender
        .list_conversations_for_navigation()
        .unwrap()
        .into_iter()
        .find(|c| c.title == "Garden")
        .unwrap()
        .id;

    let common = if intervening {
        writer.delete_conversation(DEVELOPMENT).unwrap();
        let removed = peer.git_snapshot(&writer, STREAM_LIMIT).unwrap();
        for store in [sender, receiver] {
            let confirm = step(&capture(store), &second, &removed).unwrap();
            assert!(confirm.complete && confirm.copy_details().is_none());
            confirm.install(store, &ChatTrees::default()).unwrap();
        }
        removed
    } else {
        second.clone()
    };
    if let Some(CopyDeletion::Published { edited }) = deletion {
        let skipped = capture(sender);
        sender.delete_conversation(&sender_id).unwrap();
        let removed = capture(sender);
        let repo = removed.open().unwrap();
        for tree in [&base, &first, &second, &skipped] {
            tree.install(&repo).unwrap();
        }
        if edited {
            rename(receiver, &local, "Offline edit");
        }
        let change = capture(receiver)
            .plan_batch(
                repo.path(),
                (
                    second.tree,
                    [skipped.tree, second.tree, first.tree, base.tree].into_iter(),
                ),
                (removed.tree, &removed.verified),
                &std::env::temp_dir(),
                STREAM_LIMIT,
                &[],
            )
            .unwrap()
            .unwrap();
        assert_eq!(change.copy_details().is_some(), edited);
        change.install(receiver, &ChatTrees::default()).unwrap();
        if edited {
            assert_eq!(
                receiver
                    .read_conversation_metadata(&local)
                    .unwrap()
                    .unwrap()
                    .title,
                "Offline edit"
            );
            assert!(!capture(receiver).verified.contains(&local));
        } else {
            assert_eq!(capture(receiver).digest(), removed.digest());
        }
        return;
    }
    if let Some(CopyDeletion::Local { edited }) = deletion {
        receiver.delete_conversation(&local).unwrap();
        if edited {
            rename(sender, &sender_id, "New edit");
        }
    }
    match archived {
        Some(true) => receiver.set_conversation_archived(&local, true).unwrap(),
        Some(false) => sender.set_conversation_archived(&sender_id, true).unwrap(),
        None => (),
    }
    let published = capture(sender);
    let repo = published.open().unwrap();
    for tree in [&base, &first, &second, &common] {
        tree.install(&repo).unwrap();
    }
    if intervening && deletion.is_some() {
        let local = capture(receiver);
        assert_eq!(local.digest(), common.digest());
        let addition = direct(&local, &published).unwrap();
        assert!(addition.requires_signed_history(&local));
    }
    for index in 0..2 {
        let receive = capture(receiver)
            .plan_batch(
                repo.path(),
                (
                    common.tree,
                    [common.tree, second.tree, first.tree, base.tree].into_iter(),
                ),
                (published.tree, &published.verified),
                &std::env::temp_dir(),
                STREAM_LIMIT,
                &[],
            )
            .unwrap()
            .expect("recognize the published continuation");
        let done = receive.complete;
        receive.install(receiver, &ChatTrees::default()).unwrap();
        if done {
            break;
        }
        assert_eq!(index, 0);
    }
    if let Some(CopyDeletion::Local { edited }) = deletion {
        let chats = receiver.list_conversations_for_navigation().unwrap();
        assert!(!chats.iter().any(|chat| chat.title == "Garden"));
        let new = chats.iter().find(|chat| chat.title == "New edit");
        assert_eq!(new.is_some(), edited);
        if let Some(new) = new {
            assert_ne!(new.id, local);
            assert_ne!(new.id, sender_id);
        }
        return;
    }
    assert_eq!(
        receiver
            .list_conversations_for_navigation()
            .unwrap()
            .iter()
            .filter(|chat| chat.title == "Garden")
            .count(),
        1
    );
    assert!(receiver.read_conversation(&local).unwrap().is_some());
    assert_eq!(
        receiver.conversation_archived_unlocked(&local).unwrap(),
        archived.is_some()
    );
    if archived == Some(true) {
        sender.set_conversation_archived(&sender_id, true).unwrap();
    }
    assert_eq!(snapshot(receiver), snapshot(sender));
}

#[test]
fn an_archive_update_keeps_the_image_on_a_locally_extended_copy() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
        append_messages(store, ["start".into()]);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    local.delete_conversation(DEVELOPMENT).unwrap();
    append_messages(&remote, ["first".into()]);
    let first = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let change = step(&capture(&local), &base, &first).unwrap();
    let copy = change.copy_details().unwrap().0.to_owned();
    change.install(&local, &ChatTrees::default()).unwrap();
    let image = append_image_to(&local, &copy, "photo");
    remote.set_conversation_archived(DEVELOPMENT, true).unwrap();
    let next = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let change = step(&capture(&local), &first, &next).unwrap();
    assert!(change.complete && change.copy_details().is_none());
    change.install(&local, &ChatTrees::default()).unwrap();
    assert!(local.conversation_archived_unlocked(&copy).unwrap());
    assert_eq!(
        local
            .read_conversation_metadata(&copy)
            .unwrap()
            .unwrap()
            .selected_entry_id
            .as_deref(),
        Some("photo")
    );
    assert_eq!(
        fs::read(a.marker.join(format!("attachment-{image}.bin"))).unwrap(),
        IMAGE
    );
    let installed = capture(&local);
    assert_eq!(
        step(&installed, &first, &next).unwrap().after,
        installed.digest()
    );
}

#[test]
fn a_later_publication_advances_the_preserved_continuation_in_place() {
    receive_later_turn(false, false);
}

#[test]
fn an_archived_copy_receives_later_turns_without_a_duplicate() {
    receive_later_turn(true, false);
}

#[test]
fn a_renamed_copy_receives_later_turns_without_a_duplicate() {
    receive_later_turn(false, true);
}

fn receive_later_turn(archive: bool, renamed: bool) {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    for store in [&local, &remote] {
        development_chat(store);
        append_messages(store, ["start".into()]);
    }
    let peer = ChatTrees::default();
    let base = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    local.delete_conversation(DEVELOPMENT).unwrap();
    append_messages(&remote, ["first".into()]);
    let first = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    let change = step(&capture(&local), &base, &first).unwrap();
    let copy = change.copy_details().unwrap().0.to_owned();
    change.install(&local, &ChatTrees::default()).unwrap();
    if archive {
        local.set_conversation_archived(&copy, true).unwrap();
    }
    if renamed {
        rename(&local, &copy, "Updated");
    }
    let mut previous = first.clone();
    for id in ["second", "third"] {
        append_messages(&remote, [id.into()]);
        let next = peer.git_snapshot(&remote, STREAM_LIMIT).unwrap();
        let receive = |here: &ChatSnapshot| {
            here.plan_batch(
                next.open().unwrap().path(),
                (previous.tree, std::iter::once(first.tree)),
                (next.tree, &next.verified),
                &std::env::temp_dir(),
                STREAM_LIMIT,
                &[],
            )
            .unwrap()
            .unwrap()
        };
        let change = receive(&capture(&local));
        assert!(change.complete && change.copy_details().is_none());
        change.install(&local, &ChatTrees::default()).unwrap();
        let record = local.read_conversation_metadata(&copy).unwrap().unwrap();
        assert_eq!(record.selected_entry_id.as_deref(), Some(id));
        assert!(local.read_conversation(DEVELOPMENT).unwrap().is_none());
        let installed = capture(&local);
        let replay = receive(&installed);
        assert_eq!(replay.after, installed.digest());

        let c = Fixture::new();
        let skipped = c.storage();
        development_chat(&skipped);
        append_messages(&skipped, ["start".into()]);
        skipped.delete_conversation(DEVELOPMENT).unwrap();
        let result = capture(&skipped)
            .plan_batch(
                next.open().unwrap().path(),
                (
                    base.tree,
                    [previous.tree, first.tree, base.tree].into_iter(),
                ),
                (next.tree, &next.verified),
                &std::env::temp_dir(),
                STREAM_LIMIT,
                &[],
            )
            .unwrap()
            .expect("retain the same continuation after skipping a publication");
        assert_eq!(result.copy_details().unwrap().0, copy);
        result.install(&skipped, &ChatTrees::default()).unwrap();
        if archive {
            skipped.set_conversation_archived(&copy, true).unwrap();
        }
        if renamed {
            assert_eq!(record.title, "Updated");
        } else {
            assert_eq!(snapshot(&skipped), snapshot(&local));
        }
        previous = next;
    }
}

#[test]
fn deletion_against_an_edit_converges_on_the_same_copy_in_either_direction() {
    let a = Fixture::new();
    let b = Fixture::new();
    let local = a.storage();
    let remote = b.storage();
    let left = ChatTrees::default();
    let right = ChatTrees::default();
    for store in [&local, &remote] {
        development_chat(store);
        append_messages(store, ["start".into()]);
    }
    let base = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    local.delete_conversation(DEVELOPMENT).unwrap();
    append_messages(&remote, ["answer".into()]);
    let deleted = left.git_snapshot(&local, STREAM_LIMIT).unwrap();
    let edited = right.git_snapshot(&remote, STREAM_LIMIT).unwrap();
    for (store, here, there) in [(&local, &deleted, &edited), (&remote, &edited, &deleted)] {
        let change = step(here, &base, there).expect("preserve the edited chat");
        assert!(change.complete);
        let (id, title) = change.copy_details().unwrap();
        assert_eq!(title, "Garden");
        let id = id.to_owned();
        let expected = change.after;
        change.install(store, &ChatTrees::default()).unwrap();
        let saved = capture(store);
        assert_eq!(saved.digest(), expected);
        let chat = store.read_conversation_metadata(&id).unwrap().unwrap();
        assert_eq!(chat.selected_entry_id.as_deref(), Some("answer"));
        assert_eq!(
            chat.development.unwrap().origin_conversation_id.as_deref(),
            Some("retained")
        );
        if let Some(retry) = step(&saved, &base, there) {
            assert!(retry.complete && retry.copy_details().is_none());
            assert_eq!(retry.after, saved.digest());
            retry.install(store, &ChatTrees::default()).unwrap();
            assert_eq!(capture(store).digest(), saved.digest());
        }
    }
    assert_eq!(snapshot(&a.storage()), snapshot(&b.storage()));
    assert!(local.read_conversation(DEVELOPMENT).unwrap().is_none());
    assert!(remote.read_conversation(DEVELOPMENT).unwrap().is_some());
}

#[test]
fn title_and_development_mode_changes_without_new_history_round_trip() {
    let receiver = Fixture::new();
    let sender = Fixture::new();
    let local = receiver.storage();
    let remote = sender.storage();
    for store in [&local, &remote] {
        development_chat(store);
    }
    let history = || {
        fs::read(
            receiver
                .chat
                .with_file_name(DEVELOPMENT)
                .join("history.jsonl"),
        )
        .unwrap()
    };
    let original = history();
    let mut metadata = remote
        .read_conversation_metadata(DEVELOPMENT)
        .unwrap()
        .unwrap();
    let development = metadata.development.clone();
    for (title, mode) in [
        ("New title", development.clone()),
        ("New title", None),
        ("New title", development),
    ] {
        metadata.title = title.into();
        metadata.set_active_development(mode);
        metadata = remote
            .update_conversation_metadata(&metadata, metadata.revision)
            .unwrap();
        let target = capture(&remote);
        direct(&capture(&local), &target)
            .expect("metadata update")
            .install(&local, &ChatTrees::default())
            .unwrap();
        assert_eq!(
            local
                .read_conversation_metadata(DEVELOPMENT)
                .unwrap()
                .unwrap(),
            metadata
        );
        assert_eq!(history(), original);
    }
}
