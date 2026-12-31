use super::*;
use git2::{Oid, Repository};

#[test]
fn legacy_compression_and_templates_do_not_affect_native_history_or_retries() {
    use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
    use std::io::Write;
    let root = workspace();
    let first = source(root.path());
    let history = root
        .path()
        .join(".situate/plugins/sample/.situate/history.git");
    let canonical = capture_portable(root.path()).unwrap();
    let config = history.join("config");
    let original = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        original
            .replace('\t', "   ")
            .replacen('\n', "\r\n", 1)
            .trim_end(),
    )
    .unwrap();
    let (fanout, name) = first.revision.split_at(2);
    let object = history.join("objects").join(fanout).join(name);
    let compressed = fs::read(&object).unwrap();
    let mut different = ZlibEncoder::new(Vec::new(), Compression::none());
    std::io::copy(&mut ZlibDecoder::new(compressed.as_slice()), &mut different).unwrap();
    different.flush().unwrap();
    let different = different.finish().unwrap();
    assert_ne!(compressed, different);
    fs::remove_file(&object).unwrap();
    fs::write(&object, &different).unwrap();
    let empty = (0..256)
        .map(|byte| history.join(format!("objects/{byte:02x}")))
        .find(|path| !path.exists())
        .unwrap();
    fs::create_dir(&empty).unwrap();
    let before = capture_portable(root.path()).unwrap();
    let private = temp();
    let repo = Repository::init_bare(private.path()).unwrap();
    let (tree, roots) = write_workspace_tree(&repo, &before).unwrap();
    assert_eq!(roots, [Oid::from_str(&first.revision).unwrap()]);
    assert!(read_workspace_tree(&repo, tree, &[]).is_err());
    let revision = roots[0].to_string();
    let loose = repo
        .path()
        .join("objects")
        .join(&revision[..2])
        .join(&revision[2..]);
    drop(repo);
    fs::remove_file(loose).unwrap();
    let repo = Repository::open_bare(private.path()).unwrap();
    assert!(read_workspace_tree(&repo, tree, &roots).is_err());
    assert_eq!(capture_portable(root.path()).unwrap(), before);
    assert_eq!(
        write_workspace_tree(&repo, &before).unwrap(),
        (tree, roots.clone())
    );
    let restored = git::round_trip(&before);
    let copy = reconstruct(&restored, private.path()).unwrap();
    let installed = copy.path().join("plugins/sample/.situate/history.git");
    assert_eq!(canonical, before);
    let reopened = Repository::open_bare(installed).unwrap();
    assert_eq!(reopened.head().unwrap().target(), Some(roots[0]));
    assert_eq!(reopened.find_commit(roots[0]).unwrap().id(), roots[0]);
}

#[test]
fn installed_native_sources_keep_their_selectors_across_writes() {
    let root = workspace();
    let first = source(root.path());
    let next = edit_source(root.path(), "second");
    let private = temp();
    let bytes = git::round_trip(&capture_portable(root.path()).unwrap());
    let copy = reconstruct(&bytes, private.path()).unwrap();
    let receiver = workspace();
    fs::rename(
        copy.path().join("plugins"),
        receiver.path().join(".situate/plugins"),
    )
    .unwrap();
    let package = receiver.path().join(".situate/plugins/sample");
    drop(crate::content::ContentStore::open(receiver.path()).unwrap());
    plugins::migrate_workspace_history(receiver.path()).unwrap();
    let mut writer = crate::content::ContentStore::open_with_history(
        &package.join("code"),
        &package.join(".situate"),
    )
    .unwrap();
    let expected = writer.read_text("SKILL.md").unwrap();
    writer
        .agent_write("SKILL.md", Some(&expected.revision), "legacy edit")
        .unwrap();
    let last = writer.record_external_changes().unwrap();
    drop(writer);
    let repo = Repository::init_bare(private.path()).unwrap();
    let portable = capture_portable(receiver.path()).unwrap();
    let (tree, parents) = write_workspace_tree(&repo, &portable).unwrap();
    assert_eq!(parents, [Oid::from_str(&last).unwrap()]);
    let previous = Oid::from_str(&next.revision).unwrap();
    assert!(repo.graph_descendant_of(parents[0], previous).unwrap());
    assert!(
        repo.graph_descendant_of(previous, Oid::from_str(&first.revision).unwrap())
            .unwrap()
    );
    let history = sources::file_history(receiver.path(), ID, "SKILL.md").unwrap();
    for (revision, expected) in [
        (first.revision, "Before\n"),
        (next.revision, "second"),
        (last, "legacy edit"),
    ] {
        assert!(history.iter().any(|entry| entry.revision == revision));
        let commit = repo.find_commit(Oid::from_str(&revision).unwrap()).unwrap();
        let blob = commit.tree().unwrap().get_name("SKILL.md").unwrap().id();
        assert_eq!(repo.find_blob(blob).unwrap().content(), expected.as_bytes());
        assert_eq!(
            sources::revision(receiver.path(), ID, "SKILL.md", &revision).unwrap(),
            expected.as_bytes()
        );
    }
    assert_eq!(
        read_workspace_tree(&repo, tree, &parents).unwrap(),
        portable
    );
    assert!(repo.references().unwrap().next().is_none());
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_pinned_successor_requires_verified_local_deletions_and_an_exact_stage() {
    let local = workspace();
    let root = local.path();
    source(root);
    sources::write(root, ID, "retired.txt", "previous content", None).unwrap();
    sources::remove(root, ID, "retired.txt").unwrap();
    let package = root.join(".situate/plugins/sample");
    let retained = fs::read_dir(package.join(".situate"))
        .unwrap()
        .map(Result::unwrap)
        .find(|e| e.file_name().to_string_lossy().starts_with("deleted-"))
        .unwrap();
    let profile = temp();
    let _activation =
        plugins::device_activation::DeviceActivation::prepare(root, profile.path()).unwrap();
    let listing = runtime::list(root).unwrap();
    runtime::set_enabled(root, ID, true, listing.revision.as_deref()).unwrap();
    runtime::prepare(root).unwrap();
    let before = capture_portable(root).unwrap();
    let staging = temp();
    let remote = workspace();
    let copy = reconstruct(&before, staging.path()).unwrap();
    fs::rename(
        copy.path().join("plugins"),
        remote.path().join(".situate/plugins"),
    )
    .unwrap();
    let next = edit_source(remote.path(), "incoming");
    let after = capture_portable(remote.path()).unwrap();
    let staged = reconstruct(&after, staging.path()).unwrap();
    let plan = || {
        staged
            .plan_portable_step(root, &before, &before)
            .unwrap()
            .unwrap()
            .change
    };
    let pending = plan();
    fs::write(retained.path(), "unrecorded edit").unwrap();
    assert!(pending.install(root).is_err());
    assert!(staged.plan_portable_step(root, &before, &before).is_err());
    assert_eq!(fs::read(retained.path()).unwrap(), b"unrecorded edit");
    fs::write(retained.path(), "previous content").unwrap();
    let pending = plan();
    let extra = pending
        .stage
        .path()
        .join("plugins/sample/.situate")
        .join(retained.file_name());
    fs::copy(retained.path(), &extra).unwrap();
    assert_eq!(
        pending.install(root).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(!extra.exists());
    assert_eq!(capture_portable(root).unwrap(), before);
    plan().install(root).unwrap();
    assert_eq!(capture_portable(root).unwrap(), after);
    assert_eq!(sources::head(root, ID).unwrap(), next);
    assert_eq!(runtime::load(root, ID).unwrap().skills[0].text, "Before\n");
    assert!(
        staged
            .plan_portable_step(root, &after, &before)
            .unwrap()
            .is_none()
    );
    let recovery = root.join(".situate").join(SOURCE_RECOVERY);
    let mut slots = fs::read_dir(recovery).unwrap();
    let saved = slots
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join(".situate")
        .join(retained.file_name());
    assert_eq!(fs::read(saved).unwrap(), b"previous content");
    assert!(slots.next().is_none());
}

#[test]
fn an_incoming_add_cannot_reuse_a_device_grant_after_planning() {
    let local = workspace();
    let root = local.path();
    let profile = temp();
    let _activation =
        plugins::device_activation::DeviceActivation::prepare(root, profile.path()).unwrap();
    let before = capture_portable(root).unwrap();
    let remote = workspace();
    source(remote.path());
    let staging = temp();
    let staged = reconstruct(&capture_portable(remote.path()).unwrap(), staging.path()).unwrap();
    let pending = staged
        .plan_portable_step(root, &before, &before)
        .unwrap()
        .unwrap();
    let packages = root.join(".situate/plugins");
    fs::rename(remote.path().join(".situate/plugins"), &packages).unwrap();
    let listing = runtime::list(root).unwrap();
    runtime::set_enabled(root, ID, true, listing.revision.as_deref()).unwrap();
    fs::rename(&packages, remote.path().join(".situate/plugins")).unwrap();
    assert_eq!(capture_portable(root).unwrap(), before);
    assert_eq!(
        pending.change.install(root).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert!(
        staged
            .plan_portable_step(root, &before, &before)
            .unwrap()
            .is_none()
    );
    assert!(!packages.exists());
}

fn checkpoint(root: &Path, records: &[u8], branches: &[Oid]) -> Oid {
    use crate::sync_git_snapshot::{WORKSPACE_DIRS, WORKSPACE_MESSAGE};
    drop(crate::content::ContentStore::open(root).unwrap());
    let repo = Repository::open_bare(root.join(".situate/history.git")).unwrap();
    let files = crate::content::git_storage::file_head(&repo)
        .unwrap()
        .peel_to_commit()
        .unwrap();
    repo.reference(crate::sync_git_snapshot::FILE_REF, files.id(), true, "")
        .unwrap();
    let (packages, sources) = write_workspace_tree(&repo, records).unwrap();
    let empty = repo.treebuilder(None).unwrap().write().unwrap();
    let mut marker = repo.treebuilder(None).unwrap();
    for owner in WORKSPACE_DIRS {
        marker
            .insert(
                owner,
                if owner == "plugins" { packages } else { empty },
                0o040000,
            )
            .unwrap();
    }
    let mut tree = repo.treebuilder(Some(&files.tree().unwrap())).unwrap();
    tree.insert(".situate", marker.write().unwrap(), 0o040000)
        .unwrap();
    let author = git2::Signature::now("Situate", "workspace@situate.invalid").unwrap();
    let mut parents: Vec<_> = branches
        .iter()
        .chain(&sources)
        .map(|id| repo.find_commit(*id).unwrap())
        .collect();
    parents.push(files);
    let id = repo
        .commit(
            None,
            &author,
            &author,
            WORKSPACE_MESSAGE,
            &repo.find_tree(tree.write().unwrap()).unwrap(),
            &parents.iter().collect::<Vec<_>>(),
        )
        .unwrap();
    repo.reference("refs/heads/main", id, true, WORKSPACE_MESSAGE)
        .unwrap();
    id
}

#[test]
fn checkpoint_history_is_scoped_to_the_current_installation_and_bound_source_parents() {
    let (local, remote, _) = fork_sources();
    let retained = edit_source(remote.path(), "only in checkpoint");
    let other = workspace();
    source(other.path());
    let previous = edit_source(other.path(), "previous installation");
    let old = checkpoint(local.path(), &capture_portable(other.path()).unwrap(), &[]);
    sources::create(remote.path(), "second").unwrap();
    sources::write(
        remote.path(),
        "second",
        "SKILL.md",
        "unrelated package",
        None,
    )
    .unwrap();
    let second = sources::snapshot(remote.path(), "second").unwrap();
    let tip = checkpoint(
        local.path(),
        &capture_portable(remote.path()).unwrap(),
        &[old],
    );
    let root = local.path();
    let repo = Repository::open_bare(root.join(".situate/history.git")).unwrap();
    let files = crate::content::git_storage::file_head(&repo)
        .unwrap()
        .peel_to_commit()
        .unwrap();
    let entries = sources::history(root, ID).unwrap();
    assert!(
        entries
            .iter()
            .any(|entry| entry.revision == retained.revision)
    );
    for denied in [
        previous.revision,
        second.revision,
        files.id().to_string(),
        tip.to_string(),
    ] {
        assert!(repo.find_commit(Oid::from_str(&denied).unwrap()).is_ok());
        assert!(entries.iter().all(|entry| entry.revision != denied));
        assert!(sources::revision(root, ID, "SKILL.md", &denied).is_err());
        assert!(sources::files_at_revision(root, ID, &denied).is_err());
    }
    let mut stale = retained.clone();
    stale.incarnation = previous.incarnation;
    assert!(sources::at_revision(root, &stale).is_err());
    assert!(plugins::publication::checked_closure(root, &[stale]).is_err());
    assert_eq!(
        plugins::publication::checked_closure(root, std::slice::from_ref(&retained)).unwrap(),
        vec![retained.clone()]
    );
    let author = git2::Signature::now("Situate", "workspace@situate.invalid").unwrap();
    let tree = repo.find_commit(tip).unwrap().tree().unwrap();
    let detached = repo
        .commit(
            None,
            &author,
            &author,
            crate::sync_git_snapshot::WORKSPACE_MESSAGE,
            &tree,
            &[&files],
        )
        .unwrap();
    repo.reference("refs/heads/main", detached, true, "")
        .unwrap();
    assert!(sources::history(root, ID).is_err());
    assert!(sources::revision(root, ID, "SKILL.md", &retained.revision).is_err());
    assert_eq!(
        sources::read(root, ID, "SKILL.md").unwrap().text,
        "Before\n"
    );
    assert!(!runtime::list(root).unwrap().plugins[0].enabled);
}

#[test]
fn a_fork_is_not_an_update_and_restore_cannot_discard_unrecorded_edits() {
    let (local, remote, _) = fork_sources();
    let left = edit_source(local.path(), "left");
    let right = edit_source(remote.path(), "right");
    let before = capture_portable(local.path()).unwrap();
    let incoming = capture_portable(remote.path()).unwrap();
    let stage = temp();
    let candidate = reconstruct(&incoming, stage.path()).unwrap();
    assert!(
        candidate
            .plan_portable_change(local.path(), &before)
            .unwrap()
            .is_none()
    );
    let path = local.path().join(".situate/plugins/sample/code/SKILL.md");
    fs::write(&path, "external edit").unwrap();
    let dirty = capture_portable(local.path()).unwrap();
    checkpoint(local.path(), &incoming, &[]);
    let error = prepare_source_restore(local.path(), &dirty, &right, stage.path()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
    assert_eq!(fs::read(path).unwrap(), b"external edit");
    assert_eq!(sources::head(local.path(), ID).unwrap(), left);
    let mut reused = right;
    reused.incarnation = Some(uuid::Uuid::new_v4().to_string());
    assert!(prepare_source_restore(local.path(), &dirty, &reused, stage.path()).is_err());
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn restoring_a_retained_branch_appends_without_activation() {
    let (local, remote, base) = fork_sources();
    let left = edit_source(local.path(), "local work");
    let right = edit_source(remote.path(), "other work");
    storage::write(
        local.path(),
        ID,
        storage::Area::Data,
        "private.txt",
        "keep",
        None,
    )
    .unwrap();
    drafts::create(local.path(), DRAFT, ID).unwrap();
    drafts::write(local.path(), DRAFT, "unfinished.js", "pending", None).unwrap();
    let before = capture_portable(local.path()).unwrap();
    let incoming = capture_portable(remote.path()).unwrap();
    let stage = temp();
    let private = temp();
    let repo = Repository::init_bare(private.path()).unwrap();
    let (local_tree, local_parents) = write_workspace_tree(&repo, &before).unwrap();
    let (remote_tree, remote_parents) = write_workspace_tree(&repo, &incoming).unwrap();
    drop(repo);
    let repo = Repository::open_bare(private.path()).unwrap();
    let before = read_workspace_tree(&repo, local_tree, &local_parents).unwrap();
    let incoming = read_workspace_tree(&repo, remote_tree, &remote_parents).unwrap();
    assert_eq!(
        repo.merge_base(
            Oid::from_str(&left.revision).unwrap(),
            Oid::from_str(&right.revision).unwrap()
        )
        .unwrap()
        .to_string(),
        base.revision
    );
    assert_eq!(
        detached_source_ancestry(&before, &incoming).unwrap().len(),
        1
    );
    assert!(
        reconstruct(&incoming, stage.path())
            .unwrap()
            .plan_portable_change(local.path(), &before)
            .unwrap()
            .is_none()
    );
    let other = checkpoint(local.path(), &incoming, &[]);
    let current = checkpoint(local.path(), &before, &[]);
    checkpoint(local.path(), &before, &[current, other]);
    drop(remote);
    assert_eq!(sources::head(local.path(), ID).unwrap(), left);
    assert_eq!(
        sources::revision(local.path(), ID, "SKILL.md", &right.revision).unwrap(),
        b"other work"
    );
    assert_eq!(
        sources::at_revision(local.path(), &right).unwrap().skills[0].text,
        "other work"
    );
    assert!(
        sources::files_at_revision(local.path(), ID, &right.revision)
            .unwrap()
            .iter()
            .any(|e| e.path == "SKILL.md")
    );
    let changes =
        sources::changes_between(local.path(), ID, &left.revision, &right.revision).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "SKILL.md");
    for entries in [
        sources::history(local.path(), ID).unwrap(),
        sources::file_history(local.path(), ID, "SKILL.md").unwrap(),
    ] {
        for revision in [&left.revision, &right.revision, &base.revision] {
            assert_eq!(
                entries.iter().filter(|e| &e.revision == revision).count(),
                1
            );
        }
    }
    let mut unavailable = right.clone();
    unavailable.revision = other.to_string();
    assert!(prepare_source_restore(local.path(), &before, &unavailable, stage.path()).is_err());
    let selected = prepare_source_restore(local.path(), &before, &right, stage.path()).unwrap();
    assert_eq!(capture_portable(local.path()).unwrap(), before);
    let staged = reconstruct(&selected, stage.path()).unwrap();
    staged
        .plan_portable_change(local.path(), &before)
        .unwrap()
        .unwrap()
        .install(local.path())
        .unwrap();
    drop(staged);
    drop(crate::content::ContentStore::open(local.path()).unwrap());
    let result = sources::head(local.path(), ID).unwrap();
    assert_ne!(result, left);
    assert_ne!(result, right);
    assert_eq!(
        sources::revision(local.path(), ID, "SKILL.md", &right.revision).unwrap(),
        b"other work"
    );
    assert!(
        sources::history(local.path(), ID)
            .unwrap()
            .iter()
            .any(|entry| entry.revision == right.revision)
    );
    assert_eq!(
        sources::revision(local.path(), ID, "SKILL.md", &left.revision).unwrap(),
        b"local work"
    );
    assert_eq!(
        sources::read(local.path(), ID, "SKILL.md").unwrap().text,
        "other work"
    );
    assert_eq!(
        storage::read(local.path(), ID, storage::Area::Data, "private.txt")
            .unwrap()
            .text,
        "keep"
    );
    assert_eq!(
        drafts::read(local.path(), DRAFT, "unfinished.js")
            .unwrap()
            .text,
        "pending"
    );
    assert!(!runtime::list(local.path()).unwrap().plugins[0].enabled);
    let (_, parents) =
        write_workspace_tree(&repo, &capture_portable(local.path()).unwrap()).unwrap();
    let selected = Oid::from_str(&result.revision).unwrap();
    let previous = Oid::from_str(&left.revision).unwrap();
    assert!(parents.contains(&selected));
    assert!(local_parents.contains(&previous));
    assert_eq!(
        repo.find_commit(selected).unwrap().parent_id(0).unwrap(),
        previous
    );
    assert_eq!(
        read_workspace_tree(&repo, remote_tree, &remote_parents).unwrap(),
        incoming
    );
    let package = local.path().join(".situate/plugins/sample");
    let mut legacy = crate::content::ContentStore::open_with_history(
        &package.join("code"),
        &package.join(".situate"),
    )
    .unwrap();
    let prior = legacy.read_text("SKILL.md").unwrap();
    legacy
        .agent_write("SKILL.md", Some(&prior.revision), "later edit")
        .unwrap();
    let latest = legacy.record_external_changes().unwrap();
    drop(legacy);
    drop(crate::content::ContentStore::open(local.path()).unwrap());
    assert_eq!(sources::head(local.path(), ID).unwrap().revision, latest);
    for (revision, bytes) in [
        (&right.revision, "other work"),
        (&result.revision, "other work"),
        (&left.revision, "local work"),
        (&latest, "later edit"),
    ] {
        assert_eq!(
            sources::revision(local.path(), ID, "SKILL.md", revision).unwrap(),
            bytes.as_bytes()
        );
    }
    assert!(!runtime::list(local.path()).unwrap().plugins[0].enabled);
}
