use super::*;

fn choose(keep_local: bool) {
    let (local, peer, base) = fork_sources();
    let left = edit_source(local.path(), "local work");
    let right = edit_source(peer.path(), "peer work");
    let original = capture_portable(local.path()).unwrap();
    let incoming = capture_portable(peer.path()).unwrap();
    let private = temp();
    let staged = reconstruct(&incoming, private.path()).unwrap();
    assert!(
        staged
            .plan_portable_change(local.path(), &original)
            .unwrap()
            .is_none()
    );
    let conflict = staged
        .source_conflict(local.path(), &original)
        .unwrap()
        .unwrap();
    assert_eq!(conflict.local, left);
    assert_eq!(conflict.incoming, right);
    assert_eq!(conflict.local_version, None);
    assert_eq!(conflict.incoming_version, None);
    assert_eq!(conflict.changed_paths, ["SKILL.md"]);
    assert_eq!(conflict.changed_count, 1);
    assert!(
        staged
            .prepare_source_choice(local.path(), &original, &base, private.path())
            .is_err()
    );
    let selection = if keep_local { &left } else { &right };
    let selected = staged
        .prepare_source_choice(local.path(), &original, selection, private.path())
        .unwrap();
    assert_eq!(selected == incoming, !keep_local);
    assert!(
        staged
            .plan_source_choice(local.path(), &original, &selected, private.path())
            .unwrap()
            .is_none()
    );
    let saved = checkpoint(local.path(), &original, &[]);
    assert!(
        staged
            .plan_source_choice(local.path(), &original, &original, private.path())
            .unwrap()
            .is_none()
    );
    let plan = || {
        staged
            .plan_source_choice(local.path(), &original, &selected, private.path())
            .unwrap()
            .unwrap()
    };
    let interrupted = plan();
    assert_eq!(interrupted.id(), ID);
    drop(interrupted);
    assert_eq!(capture_portable(local.path()).unwrap(), original);
    plan().install(local.path()).unwrap();
    assert_eq!(capture_portable(local.path()).unwrap(), selected);
    // Reopen before any publication or receipt update. The original local
    // revision must already be readable, even after the incoming choice.
    drop(crate::content::ContentStore::open(local.path()).unwrap());
    assert_eq!(
        sources::revision(local.path(), ID, "SKILL.md", &left.revision).unwrap(),
        b"local work"
    );
    assert_eq!(
        sources::revision(local.path(), ID, "SKILL.md", &right.revision).unwrap(),
        b"peer work"
    );
    assert!(
        staged
            .plan_source_choice(local.path(), &original, &selected, private.path())
            .unwrap()
            .is_none()
    );
    let head = sources::head(local.path(), ID).unwrap();
    if keep_local {
        assert_ne!(head, left);
        assert_ne!(head, right);
        let repo = Repository::open_bare(local.path().join(".situate/history.git")).unwrap();
        let commit = repo
            .find_commit(Oid::from_str(&head.revision).unwrap())
            .unwrap();
        assert_eq!(commit.parent_count(), 1);
        assert_eq!(commit.parent_id(0).unwrap().to_string(), right.revision);
        let next = reconstruct(&selected, private.path()).unwrap();
        next.plan_portable_change(peer.path(), &incoming)
            .unwrap()
            .unwrap()
            .install(peer.path())
            .unwrap();
        assert_eq!(
            sources::read(peer.path(), ID, "SKILL.md").unwrap().text,
            "local work"
        );
    } else {
        assert_eq!(head, right);
        assert_eq!(
            sources::read(local.path(), ID, "SKILL.md").unwrap().text,
            "peer work"
        );
    }
    let published = checkpoint(local.path(), &incoming, &[]);
    checkpoint(local.path(), &selected, &[published, saved]);
    let history = sources::history(local.path(), ID).unwrap();
    for selected in [&base, &left, &right, &head] {
        assert_eq!(
            history
                .iter()
                .filter(|entry| entry.revision == selected.revision)
                .count(),
            1
        );
    }
    for root in [local.path(), peer.path()] {
        assert_eq!(capture_portable(root).unwrap(), selected);
        assert!(!runtime::list(root).unwrap().plugins[0].enabled);
    }
}

#[test]
fn incoming_choice_preserves_local_history_without_activation() {
    choose(false);
}

#[test]
fn local_choice_is_an_ordinary_successor_for_the_peer() {
    choose(true);
}

#[test]
fn a_choice_rechecks_checkpoint_source_and_activation_before_swap() {
    let (local, peer, _) = fork_sources();
    edit_source(local.path(), "local");
    edit_source(peer.path(), "peer");
    let data = temp();
    let _activation =
        plugins::device_activation::DeviceActivation::prepare(local.path(), data.path()).unwrap();
    let root = local.path();
    let original = capture_portable(root).unwrap();
    let incoming = capture_portable(peer.path()).unwrap();
    let private = temp();
    let staged = reconstruct(&incoming, private.path()).unwrap();
    checkpoint(root, &original, &[]);
    let plan = || {
        staged
            .plan_source_choice(root, &original, &incoming, private.path())
            .unwrap()
            .unwrap()
    };
    let change = plan();
    let pointer = root.join(".situate/history.git/refs/heads/main");
    let saved = fs::read(&pointer).unwrap();
    fs::remove_file(&pointer).unwrap();
    assert!(change.install(root).is_err());
    assert_eq!(capture_portable(root).unwrap(), original);
    fs::write(pointer, saved).unwrap();
    let change = plan();
    let code = root.join(".situate/plugins/sample/code/SKILL.md");
    fs::write(&code, "late edit").unwrap();
    assert!(change.install(root).is_err());
    assert_eq!(fs::read(&code).unwrap(), b"late edit");
    assert!(
        staged
            .source_conflict(root, &capture_portable(root).unwrap())
            .unwrap()
            .is_none()
    );
    fs::write(&code, "local").unwrap();
    let change = plan();
    let listing = runtime::list(root).unwrap();
    runtime::set_enabled(root, ID, true, listing.revision.as_deref()).unwrap();
    runtime::prepare(root).unwrap();
    assert!(staged.source_conflict(root, &original).unwrap().is_none());
    assert!(change.install(root).is_err());
    assert_eq!(capture_portable(root).unwrap(), original);
    assert_eq!(runtime::load(root, ID).unwrap().skills[0].text, "local");
}

#[test]
fn unrelated_successors_and_modified_stages_are_not_selected_source() {
    let (local, peer, _) = fork_sources();
    edit_source(local.path(), "selected local");
    edit_source(peer.path(), "selected peer");
    let original = capture_portable(local.path()).unwrap();
    let incoming = capture_portable(peer.path()).unwrap();
    checkpoint(local.path(), &original, &[]);
    let download = temp();
    let private = temp();
    let staged = reconstruct(&incoming, download.path()).unwrap();
    let code = peer.path().join(".situate/plugins/sample/code/SKILL.md");
    fs::write(code, "unrelated successor").unwrap();
    sources::snapshot(peer.path(), ID).unwrap();
    let unrelated = capture_portable(peer.path()).unwrap();
    assert!(
        staged
            .plan_source_choice(local.path(), &original, &unrelated, private.path())
            .unwrap()
            .is_none()
    );
    let choice = staged
        .plan_source_choice(local.path(), &original, &incoming, private.path())
        .unwrap()
        .unwrap();
    let stage = fs::read_dir(private.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(
        stage.join("plugins/sample/code/SKILL.md"),
        "changed after planning",
    )
    .unwrap();
    assert!(choice.install(local.path()).is_err());
    assert_eq!(capture_portable(local.path()).unwrap(), original);
}

#[test]
fn comparison_counts_changed_code_files_only_and_refuses_other_differences() {
    let local = workspace();
    let peer = workspace();
    let private = temp();
    source(local.path());
    storage::write(
        local.path(),
        ID,
        storage::Area::Data,
        "private.txt",
        "secret",
        None,
    )
    .unwrap();
    let original = reconstruct(&capture_portable(local.path()).unwrap(), private.path()).unwrap();
    fs::rename(
        original.path().join("plugins"),
        peer.path().join(".situate/plugins"),
    )
    .unwrap();
    let code = local.path().join(".situate/plugins/sample/code");
    for index in 0..22 {
        fs::write(code.join(format!("entry-{index:02}.js")), "added").unwrap();
    }
    sources::snapshot(local.path(), ID).unwrap();
    edit_source(peer.path(), "changed");
    let remote = peer.path().join(".situate/plugins/sample/code");
    fs::write(remote.join("removed.js"), "peer only").unwrap();
    sources::snapshot(peer.path(), ID).unwrap();
    let original = capture_portable(local.path()).unwrap();
    let conflict = || {
        reconstruct(&capture_portable(peer.path()).unwrap(), private.path())
            .unwrap()
            .source_conflict(local.path(), &original)
            .unwrap()
    };
    let comparison = conflict().unwrap();
    assert_eq!(comparison.changed_count, 24);
    let expected: Vec<_> = std::iter::once("SKILL.md".to_owned())
        .chain((0..19).map(|i| format!("entry-{i:02}.js")))
        .collect();
    assert_eq!(comparison.changed_paths, expected);
    fs::write(remote.join("removed.js"), "dirty").unwrap();
    assert!(conflict().is_none());
    fs::write(remote.join("removed.js"), "peer only").unwrap();
    storage::write(
        peer.path(),
        ID,
        storage::Area::Config,
        "preferences.txt",
        "different",
        None,
    )
    .unwrap();
    assert!(conflict().is_none());
}
