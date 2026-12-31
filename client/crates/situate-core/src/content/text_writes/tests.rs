use super::*;
use std::fs;

fn workspace() -> (tempfile::TempDir, ContentStore) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".situate")).unwrap();
    fs::write(dir.path().join("note.md"), "base").unwrap();
    let store = ContentStore::open(dir.path()).unwrap();
    (dir, store)
}

#[test]
fn plugin_ref_upgrade_seals_only_the_interrupted_area_without_replaying_edits() {
    use crate::plugins::{
        sources,
        storage::{self, Area},
    };
    for before in [
        include_str!("../../../../situate-migrations/tests/fixtures/m0004/before/migrations.json"),
        include_str!("../../../../situate-migrations/tests/fixtures/m0005/before/migrations.json"),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let location = crate::workspaces::create(temp.path(), "Garden").unwrap();
        let root = Path::new(&location.handle);
        let managed = root.join(".situate");
        fs::write(managed.join("migrations.json"), before).unwrap();
        sources::create(root, "sample").unwrap();
        sources::write(root,"sample","plugin.json",r#"{"id":"sample","name":"Garden","schemaVersion":3,"description":"Seeds","skills":["SKILL.md"]}"#,None).unwrap();
        sources::write(root, "sample", "SKILL.md", "Plant", None).unwrap();
        storage::write(root, "sample", Area::Data, "note", "old", None).unwrap();
        let note = storage::read(root, "sample", Area::Data, "note").unwrap();
        INTERRUPT.set(2);
        assert!(matches!(
            storage::write(
                root,
                "sample",
                Area::Data,
                "note",
                "edited",
                Some(&note.revision)
            )
            .unwrap(),
            SaveOutcome::SavedHistoryFailed { .. }
        ));
        let data = managed.join("plugins/sample/data");
        assert!(data.join(".situate/history.git").join(INTENT).is_file());
        let _lease = situate_migrations::prepare_with_history(
            root,
            sources::migrate_manifest_revision,
            crate::workspace_history::migrate,
        )
        .unwrap();
        assert!(!data.join(".situate/history.git").exists());
        assert_eq!(fs::read(data.join("note")).unwrap(), b"edited");
        let store = ContentStore::open(&data).unwrap();
        let tip = store.repo.current().unwrap().peel_to_commit().unwrap();
        assert_eq!(Envelope::read(&tip).unwrap().fact, Fact::Interrupted);
        let drafts = store.drafts().unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].text, "edited");
        assert_eq!(drafts[0].base.as_ref().unwrap().text, "old");
        assert!(!store.intent_dir().try_exists(INTENT).unwrap());
        assert!(!managed.join("history.git").join(INTENT).exists());
    }
}

#[test]
fn local_writes_inherit_unrelated_entries_until_the_next_observation() {
    let (dir, mut store) = workspace();
    fs::write(dir.path().join("note.md"), "not yet observed").unwrap();
    let task = "- [ ] Read <!-- situate-task-id: null -->\n";
    let SaveOutcome::Saved { version, .. } = store.agent_write("tasks.md", None, task).unwrap()
    else {
        panic!()
    };
    let checked = version.text.replace("[ ]", "[x]");
    let SaveOutcome::Saved { version, .. } = store
        .agent_write("tasks.md", Some(&version.revision), &checked)
        .unwrap()
    else {
        panic!()
    };
    let local = version.text.replace("Read", "Read report");
    let SaveOutcome::Saved { version, .. } = store.save("tasks.md", &version, &local).unwrap()
    else {
        panic!()
    };
    let external = local.replace("report", "book");
    fs::write(dir.path().join("tasks.md"), &external).unwrap();
    let editor = local.replace("report", "paper");
    let SaveOutcome::Conflict { review_token, .. } =
        store.save("tasks.md", &version, &editor).unwrap()
    else {
        panic!()
    };
    let SaveOutcome::Saved {
        history_revision, ..
    } = store.resolve(&review_token, VersionChoice::Editor).unwrap()
    else {
        panic!()
    };
    let history = store.history().unwrap();
    assert_eq!(history[0].revision, history_revision);
    assert_eq!(
        store
            .read_revision("tasks.md", &history[1].revision)
            .unwrap(),
        external.as_bytes()
    );
    for entry in history {
        assert_eq!(
            store.read_revision("note.md", &entry.revision).unwrap(),
            b"base"
        );
    }
    let observed = store.record_external_changes().unwrap();
    assert_eq!(
        store.read_revision("note.md", &observed).unwrap(),
        b"not yet observed"
    );
    let tip = store
        .repo
        .find_commit(Oid::from_str(&observed).unwrap())
        .unwrap();
    assert_eq!(tip.parent_id(0).unwrap().to_string(), history_revision);
    assert_eq!(Envelope::read(&tip).unwrap().fact, Fact::Observation);
}

#[test]
fn creation_records_a_new_parent_before_publishing_the_file() {
    let (dir, mut store) = workspace();
    fs::create_dir(dir.path().join("new")).unwrap();
    let SaveOutcome::Saved { .. } = store.create_text("new/note.md", "created").unwrap() else {
        panic!()
    };
    let head = store.repo.head().unwrap().peel_to_commit().unwrap();
    let previous = head.parent(0).unwrap();
    assert_eq!(Envelope::read(&previous).unwrap().fact, Fact::Observation);
    let tree = previous.tree().unwrap();
    assert_eq!(tree.get_name("new").unwrap().filemode(), 0o040000);
    assert!(tree.get_path(Path::new("new/note.md")).is_err());
}

#[cfg(unix)]
#[test]
fn save_records_an_external_mode_change_before_replacing_the_file() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, mut store) = workspace();
    let base = store.read_text("note.md").unwrap();
    fs::set_permissions(
        dir.path().join("note.md"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let SaveOutcome::Saved { .. } = store.save("note.md", &base, "edited").unwrap() else {
        panic!()
    };
    let head = store.repo.head().unwrap().peel_to_commit().unwrap();
    let previous = head.parent(0).unwrap();
    assert_eq!(Envelope::read(&previous).unwrap().fact, Fact::Observation);
    for commit in [previous, head] {
        assert_eq!(
            commit
                .tree()
                .unwrap()
                .get_name("note.md")
                .unwrap()
                .filemode(),
            0o100755
        );
    }
}

#[test]
fn a_task_moved_externally_is_not_inherited_at_its_old_path() {
    let (dir, mut store) = workspace();
    let task =
        "- [ ] Read <!-- {\"situate-task-id\":\"11111111-1111-4111-8111-111111111111\"} -->\n";
    store.create_text("source.md", task).unwrap();
    fs::write(dir.path().join("source.md"), "").unwrap();
    fs::write(dir.path().join("note.md"), task).unwrap();
    let base = store.read_text("note.md").unwrap();
    let SaveOutcome::Saved {
        history_revision, ..
    } = store
        .save("note.md", &base, &task.replace("[ ]", "[x]"))
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        store.read_revision("source.md", &history_revision).unwrap(),
        b""
    );
}

#[test]
fn one_commit_per_edit_survives_reopen() {
    let (dir, mut store) = workspace();
    let reference = store.capture_reference("test", "note.md", None).unwrap();
    let base = store.read_text("note.md").unwrap();
    let previous = store.repo.head().unwrap().target().unwrap();
    store.save("note.md", &base, "after").unwrap();
    let revision = store.repo.head().unwrap().target().unwrap();
    {
        let commit = store.repo.find_commit(revision).unwrap();
        assert_eq!(commit.parent_ids().collect::<Vec<_>>(), [previous]);
        assert_eq!(
            Envelope::parse(commit.message().unwrap()).unwrap().fact,
            Fact::Change
        );
        assert_eq!(
            lineage::completed_operation(&store.repo, &commit).unwrap(),
            Some(Operation::Write {
                path: "note.md".into()
            })
        );
    }
    let after = store.read_text("note.md").unwrap();
    store.save("note.md", &after, "second edit").unwrap();
    drop(store);
    let reopened = ContentStore::open(dir.path()).unwrap();
    assert_eq!(
        reopened
            .read_revision("note.md", &revision.to_string())
            .unwrap(),
        b"after"
    );
    assert_eq!(
        reopened
            .resolve_reference_path(&reference)
            .unwrap()
            .as_deref(),
        Some("note.md")
    );
    assert_eq!(reopened.file_history("note.md").unwrap().len(), 3);
}

#[test]
fn forged_write_header_cannot_claim_an_unrelated_path_or_multiple_writes() {
    let (_dir, mut store) = workspace();
    let base = store.read_text("note.md").unwrap();
    store.save("note.md", &base, "after").unwrap();
    let id = store.repo.head().unwrap().target().unwrap();
    let odb = store.repo.odb().unwrap();
    let raw = odb.read(id).unwrap();
    let input = std::str::from_utf8(raw.data()).unwrap();
    for header in [
        "situate-write \"other.md\"",
        "situate-write \"note.md\"\nsituate-write \"note.md\"",
    ] {
        let changed = input.replace("situate-write \"note.md\"", header);
        let id = odb
            .write(git2::ObjectType::Commit, changed.as_bytes())
            .unwrap();
        let forged = store.repo.find_commit(id).unwrap();
        assert!(lineage::completed_operation(&store.repo, &forged).is_err());
    }
}

#[test]
fn observing_a_replaced_file_seals_the_interrupted_save_before_reopen() {
    let (_dir, mut store) = workspace();
    let anchor = store.capture_reference("test", "note.md", None).unwrap();
    let base = store.read_text("note.md").unwrap();
    INTERRUPT.set(2);
    assert!(matches!(
        store.save("note.md", &base, "new").unwrap(),
        SaveOutcome::SavedHistoryFailed { .. }
    ));

    assert_eq!(store.observe_text("note.md").unwrap().text, "new");
    let head = store.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(Envelope::read(&head).unwrap().fact, Fact::Interrupted);
    assert!(matches!(
        Envelope::read(&head.parent(0).unwrap()).unwrap().fact,
        Fact::Boundary { .. }
    ));
    assert!(store.resolve_reference_path(&anchor).is_err());
}

#[test]
fn failed_write_never_replays_even_after_an_observation() {
    for phase in [1, 2, 3, 4, 9] {
        let (dir, mut store) = workspace();
        let anchor = store.capture_reference("test", "note.md", None).unwrap();
        let base = store.read_text("note.md").unwrap();
        INTERRUPT.set(phase);
        let saved = store.save("note.md", &base, "new");
        if phase == 1 {
            assert!(saved.is_err());
        } else {
            assert!(matches!(
                saved.unwrap(),
                SaveOutcome::SavedHistoryFailed { .. }
            ));
        }
        let bytes = fs::read(dir.path().join("note.md")).unwrap();
        if phase == 2 {
            store
                .record_file("note.md", &bytes, "native.history.externalChanges")
                .unwrap();
        }
        let prior = store.repo.head().unwrap().target().unwrap();
        drop(store);
        let recovered = ContentStore::open(dir.path()).unwrap();
        let recovered_tip = recovered.repo.head().unwrap().target().unwrap();
        assert!(!recovered.history_dir.try_exists(INTENT).unwrap());
        drop(recovered);
        let reopened = ContentStore::open(dir.path()).unwrap();
        assert_eq!(reopened.repo.head().unwrap().target(), Some(recovered_tip));
        assert_eq!(fs::read(dir.path().join("note.md")).unwrap(), bytes);
        assert_eq!(reopened.drafts().unwrap()[0].text, "new");
        let head = reopened.repo.head().unwrap().peel_to_commit().unwrap();
        if phase == 4 || phase == 9 {
            assert_eq!(head.id(), prior);
            assert!(reopened.resolve_reference_path(&anchor).unwrap().is_some());
        } else {
            assert_eq!(Envelope::read(&head).unwrap().fact, Fact::Interrupted);
            assert!(reopened.repo.graph_descendant_of(head.id(), prior).unwrap());
            assert!(reopened.resolve_reference_path(&anchor).is_err());
        }
    }
}
