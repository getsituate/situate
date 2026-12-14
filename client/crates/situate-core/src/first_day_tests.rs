use super::*;
use crate::onboarding::{OnboardingStorage, Step};
use serde_json::json;
use std::{fs, path::Path};

// Schema-1 portable record shape used by v2026.11.7, v2026.12.24 and v2026.12.25.
const LEGACY: &str = r#"{"version":1,"generation":"8422795d-4656-4e13-8e2a-7d95a1f0d6a0","record":{"schemaVersion":1,"step":"proposal","conversationId":"retained-chat","fresh":false,"intent":"keep","entered":false,"description":"Review field notes","approaches":["Friday review"],"feedback":"Keep the original notes","proposal":"Keep the weekly review","instructionBase":null,"instructionRevision":null,"methodConversationId":null,"sourceDescription":"Synthetic field notes","sourceConversationId":null,"supportConversationId":null,"imported":[],"ideas":[],"paused":true}}"#;

fn temp_root() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

fn fixture() -> (tempfile::TempDir, Storage) {
    let root = temp_root();
    let metadata = root.path().join(".situate");
    fs::create_dir(&metadata).unwrap();
    fs::write(metadata.join("native-onboarding.json"), LEGACY).unwrap();
    let storage = Storage::open(root.path(), "scope").unwrap();
    initialize_marker(&storage.dir).unwrap();
    (root, storage)
}

fn about(first_day: &FirstDay<'_>) -> Snapshot {
    let initial = first_day.load(false).unwrap();
    let overview = first_day
        .update(initial.revision, Action::Verified, true)
        .unwrap();
    let plugins = first_day
        .update(
            overview.revision,
            Action::Navigate {
                stage: Stage::Plugins,
            },
            true,
        )
        .unwrap();
    first_day
        .update(
            plugins.revision,
            Action::Navigate {
                stage: Stage::About,
            },
            true,
        )
        .unwrap()
}

fn complete(first_day: &FirstDay<'_>) -> Snapshot {
    let about = about(first_day);
    first_day
        .update(
            about.revision,
            Action::Complete {
                context: "Review notes on Friday".into(),
            },
            true,
        )
        .unwrap()
}

fn legacy_path(root: &Path) -> std::path::PathBuf {
    root.join(".situate/native-onboarding.json")
}

#[test]
fn initial_legacy_file_is_retained_and_finished_projection_only_changes_step() {
    let (root, storage) = fixture();
    let first_day = FirstDay(&storage);
    let about = about(&first_day);
    assert_eq!(
        fs::read_to_string(legacy_path(root.path())).unwrap(),
        LEGACY
    );
    let finished = first_day
        .update(
            about.revision,
            Action::Complete {
                context: String::new(),
            },
            true,
        )
        .unwrap();
    assert_eq!(finished.record.unwrap().stage, Stage::Complete);
    let stored: serde_json::Value =
        serde_json::from_slice(&fs::read(legacy_path(root.path())).unwrap()).unwrap();
    let mut expected: serde_json::Value = serde_json::from_str(LEGACY).unwrap();
    expected["record"]["step"] = json!("complete");
    assert_eq!(stored["record"], expected["record"]);
    assert_ne!(stored["generation"], expected["generation"]);
    let old = OnboardingStorage::open(root.path(), "scope")
        .unwrap()
        .load()
        .unwrap()
        .record
        .unwrap();
    assert!(!old.entered);
    assert_eq!(old.step, Step::Complete);
    assert!(old.instruction_revision.is_none());
}

#[test]
fn old_incomplete_workspace_without_marker_is_not_changed() {
    let root = temp_root();
    fs::create_dir(root.path().join(".situate")).unwrap();
    fs::write(legacy_path(root.path()), LEGACY).unwrap();
    let storage = Storage::open(root.path(), "scope").unwrap();
    let first_day = FirstDay(&storage);
    let loaded = first_day.load(false).unwrap();
    assert!(loaded.record.is_none());
    assert!(loaded.revision.is_none());
    assert_eq!(
        first_day.update(None, Action::Verified, true).unwrap_err(),
        INVALID
    );
    assert_eq!(
        fs::read_to_string(legacy_path(root.path())).unwrap(),
        LEGACY
    );
    assert!(!root.path().join(".situate/first-day.json").exists());
}

#[test]
fn unverified_copy_resumes_at_access_without_discarding_its_progress() {
    let (root, storage) = fixture();
    let first_day = FirstDay(&storage);
    let about = about(&first_day);
    let saved = first_day
        .update(
            about.revision,
            Action::Context {
                context: "Work on field notes".into(),
            },
            false,
        )
        .unwrap();
    let (copy, destination) = fixture();
    fs::copy(
        root.path().join(".situate/first-day.json"),
        copy.path().join(".situate/first-day.json"),
    )
    .unwrap();
    let copied = FirstDay(&destination);
    let snapshot = copied.load(false).unwrap();
    assert!(!snapshot.verified);
    assert_eq!(snapshot.revision, saved.revision);
    assert_eq!(snapshot.record.unwrap().stage, Stage::Access);
    assert_eq!(
        copied
            .update(
                snapshot.revision,
                Action::Complete {
                    context: String::new()
                },
                false
            )
            .unwrap_err(),
        "onboarding.modelCheckFailed"
    );
    let resumed = copied
        .update(snapshot.revision, Action::Verified, true)
        .unwrap()
        .record
        .unwrap();
    assert_eq!(resumed.stage, Stage::About);
    assert_eq!(resumed.context, "Work on field notes");
    first_day
        .update(
            saved.revision,
            Action::Complete {
                context: "Field notes".into(),
            },
            true,
        )
        .unwrap();
    fs::copy(
        root.path().join(".situate/first-day.json"),
        copy.path().join(".situate/first-day.json"),
    )
    .unwrap();
    fs::copy(legacy_path(root.path()), legacy_path(copy.path())).unwrap();
    assert_eq!(
        copied.load(false).unwrap().record.unwrap().stage,
        Stage::Complete
    );
    assert_eq!(
        copied
            .context_for_conversation("draft", false, None)
            .unwrap()
            .as_deref(),
        Some("Field notes")
    );
}

#[test]
fn skipping_examples_requires_verification_and_stops_at_about() {
    let (_root, storage) = fixture();
    let first_day = FirstDay(&storage);
    let initial = first_day.load(false).unwrap();
    let overview = first_day
        .update(initial.revision, Action::Verified, true)
        .unwrap();
    let skip = || Action::Navigate {
        stage: Stage::About,
    };
    assert_eq!(
        first_day
            .update(overview.revision, skip(), false)
            .unwrap_err(),
        "onboarding.modelCheckFailed"
    );
    first_day.update(overview.revision, skip(), true).unwrap();
    let saved = first_day.load(true).unwrap().record.unwrap();
    assert_eq!(saved.stage, Stage::About);
}

#[test]
fn invalid_transition_stale_revision_and_oversized_context_leave_progress_unchanged() {
    let (_root, storage) = fixture();
    let first_day = FirstDay(&storage);
    let initial = first_day.load(false).unwrap();
    assert_eq!(
        first_day
            .update(
                initial.revision,
                Action::Navigate {
                    stage: Stage::About
                },
                true
            )
            .unwrap_err(),
        INVALID
    );
    let about = about(&first_day);
    assert_eq!(
        first_day
            .update(initial.revision, Action::Verified, true)
            .unwrap_err(),
        CONFLICT
    );
    assert_eq!(
        first_day
            .update(
                about.revision,
                Action::Complete {
                    context: "é".repeat(8193)
                },
                true
            )
            .unwrap_err(),
        TOO_LARGE
    );
    assert_eq!(first_day.load(true).unwrap().revision, about.revision);
    assert!(
        first_day
            .context_for_conversation("draft", false, None)
            .unwrap()
            .is_none()
    );
}

#[test]
fn interrupted_projection_merges_a_later_legacy_edit_under_the_same_lock() {
    let (root, storage) = fixture();
    let first_day = FirstDay(&storage);
    let mut state = first_day.read().unwrap().unwrap();
    state.record.stage = Stage::Complete;
    state.record.context = "Retain these notes".into();
    first_day.write(&mut state).unwrap();
    let legacy = OnboardingStorage::open(root.path(), "scope").unwrap();
    let snapshot = legacy.load().unwrap();
    let mut old_write = snapshot.record.unwrap();
    old_write.feedback = "Edited from the older app".into();
    legacy
        .save(snapshot.revision.as_deref(), old_write)
        .unwrap();
    let lock = onboarding::lock(&storage).unwrap();
    assert_eq!(
        first_day.load(false).unwrap_err(),
        "native.onboarding.storage.busy"
    );
    drop(lock);
    assert_eq!(
        first_day.load(false).unwrap().record.unwrap().stage,
        Stage::Complete
    );
    assert_eq!(
        first_day
            .context_for_conversation("draft", false, None)
            .unwrap()
            .as_deref(),
        Some("Retain these notes")
    );
    let projected = legacy.load().unwrap().record.unwrap();
    assert_eq!(projected.step, Step::Complete);
    assert_eq!(projected.feedback, "Edited from the older app");
}

#[test]
fn old_entry_is_authoritative_without_rewriting_its_workflow() {
    let (root, storage) = fixture();
    let legacy = OnboardingStorage::open(root.path(), "scope").unwrap();
    let snapshot = legacy.load().unwrap();
    let mut existing = snapshot.record.unwrap();
    existing.entered = true;
    existing.step = Step::Sources;
    existing.instruction_revision = Some("f7734b90bc108fdb48b59deace363dd8ac92cee9".into());
    legacy.save(snapshot.revision.as_deref(), existing).unwrap();
    let bytes = fs::read(legacy_path(root.path())).unwrap();
    let first_day = FirstDay(&storage);
    assert_eq!(
        first_day.load(false).unwrap().record.unwrap().stage,
        Stage::Complete
    );
    assert_eq!(fs::read(legacy_path(root.path())).unwrap(), bytes);
}

#[test]
fn development_suggestions_open_unsent_drafts_with_workspace_context() {
    let (_root, storage) = fixture();
    let first_day = FirstDay(&storage);
    complete(&first_day);
    for (suggestion, title) in [
        (Suggestion::Plugins, "Explore plugins"),
        (Suggestion::Theme, "Design a theme"),
        (Suggestion::TaskView, "Build your own task view"),
    ] {
        let started = first_day
            .start_suggestion(
                suggestion,
                title,
                "Suggest an approach before making changes.".into(),
            )
            .unwrap();
        let id = started.conversation_id.to_string();
        let draft = storage.read_conversation(&id).unwrap().unwrap();
        let development = draft.development.unwrap();
        assert_eq!(development.version, Some(2));
        assert!(development.plugin_id.is_empty());
        assert_eq!(draft.draft, "Suggest an approach before making changes.");
        assert_eq!(draft.messages, json!([]));
        assert_eq!(
            first_day
                .context_for_conversation(&id, true, None)
                .unwrap()
                .as_deref(),
            Some("Review notes on Friday")
        );
        assert_eq!(
            first_day
                .start_suggestion(suggestion, title, "Keep the original draft".into())
                .unwrap()
                .conversation_id,
            started.conversation_id
        );
    }
    let unrelated = Uuid::new_v4().to_string();
    storage
        .create_assignment_conversation(
            &unrelated,
            None,
            None,
            "Unrelated development",
            "Help me plan another plugin",
            "",
        )
        .unwrap();
    assert!(
        first_day
            .context_for_conversation(&unrelated, true, None)
            .unwrap()
            .is_none()
    );
    assert!(
        first_day
            .context_for_conversation(&unrelated, false, None)
            .unwrap()
            .is_none()
    );
    assert_eq!(storage.list_conversations().unwrap().len(), 4);
}

#[test]
fn dismissing_recommendations_persists_without_creating_drafts_or_removing_old_ones() {
    let (_root, storage) = fixture();
    let first_day = FirstDay(&storage);
    complete(&first_day);
    let id = Uuid::new_v4();
    storage
        .create_conversation_with_draft(
            &id.to_string(),
            "Plan the week",
            "Review the week.".into(),
            Default::default(),
            None,
            false,
        )
        .unwrap();
    let mut previous = first_day.read().unwrap().unwrap();
    previous
        .record
        .started
        .insert(SuggestionId::Known(Suggestion::Week), id);
    previous
        .pending
        .insert(SuggestionId::Known(Suggestion::Notes), Uuid::new_v4());
    first_day.write(&mut previous).unwrap();
    let reopened = FirstDay(&storage);
    let original = reopened.load(false).unwrap();
    assert!(original.record.unwrap().dismissed.is_empty());
    let dismissed = reopened
        .update(
            original.revision,
            Action::DismissSuggestion {
                suggestion: Suggestion::CaptureTask,
            },
            false,
        )
        .unwrap();
    reopened
        .update(
            dismissed.revision,
            Action::DismissSuggestion {
                suggestion: Suggestion::Notes,
            },
            false,
        )
        .unwrap();
    let state = FirstDay(&storage).load(false).unwrap().record.unwrap();
    assert_eq!(
        state.dismissed,
        BTreeSet::from([
            SuggestionId::Known(Suggestion::CaptureTask),
            SuggestionId::Known(Suggestion::Notes)
        ])
    );
    assert_eq!(
        state.started.get(&SuggestionId::Known(Suggestion::Week)),
        Some(&id)
    );
    assert!(reopened.read().unwrap().unwrap().pending.is_empty());
    assert_eq!(storage.list_conversations().unwrap().len(), 1);
    assert_eq!(
        storage
            .read_conversation(&id.to_string())
            .unwrap()
            .unwrap()
            .draft,
        "Review the week."
    );
    assert!(
        first_day
            .start_suggestion(Suggestion::Notes, "Import notes", "Import a note.".into())
            .is_err()
    );
    assert!(
        first_day
            .start_suggestion(Suggestion::CaptureTask, "Create a task", "A task.".into())
            .is_err()
    );
}

#[test]
fn description_moves_to_a_portable_document_and_remains_referable() {
    let (root, storage) = fixture();
    let first_day = FirstDay(&storage);
    let id = crate::workspace_identity::admit(root.path()).unwrap();
    let expected = format!(".situate-context-{id}.md");
    complete(&first_day);
    assert_eq!(
        first_day
            .context_for_conversation("chat", false, Some(root.path()))
            .unwrap()
            .as_deref(),
        Some("Review notes on Friday"),
    );
    assert_eq!(
        content::workspace_context_path(root.path()).as_deref(),
        Some(expected.as_str())
    );
    let mut store = ContentStore::open(root.path()).unwrap();
    assert!(first_day.has_workspace_context_seed().unwrap());
    first_day
        .migrate_workspace_context(root.path(), &mut store)
        .unwrap();
    assert_eq!(first_day.load(false).unwrap().record.unwrap().context, "");
    assert!(content::validate_portable_path(&expected).is_ok());
    let before = store.read_text(&expected).unwrap();
    assert_eq!(before.text, "Review notes on Friday");
    let reference = store
        .capture_reference("scope", &expected, Some(&before.revision))
        .unwrap();
    store
        .save(&expected, &before, "I organize local events.")
        .unwrap();
    assert!(!first_day.has_workspace_context_seed().unwrap());
    first_day
        .migrate_workspace_context(root.path(), &mut store)
        .unwrap();
    assert_eq!(
        store.resolve_reference(&reference).unwrap().unwrap().2.text,
        "I organize local events."
    );
    assert_eq!(
        first_day
            .context_for_conversation("chat", false, Some(root.path()))
            .unwrap()
            .as_deref(),
        Some("I organize local events."),
    );
    assert!(
        first_day
            .context_for_conversation("plugin", true, Some(root.path()))
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_replaced_then_deleted_description_does_not_restore_setup_text() {
    let (root, storage) = fixture();
    let first_day = FirstDay(&storage);
    crate::workspace_identity::admit(root.path()).unwrap();
    let path = content::workspace_context_path(root.path()).unwrap();
    complete(&first_day);
    let mut store = ContentStore::open(root.path()).unwrap();
    store.agent_write(&path, None, "Updated in chat").unwrap();
    first_day
        .migrate_workspace_context(root.path(), &mut store)
        .unwrap();
    assert_eq!(store.read_text(&path).unwrap().text, "Updated in chat");
    store.delete_entry(&path).unwrap();
    drop(store);
    let mut store = ContentStore::open(root.path()).unwrap();
    assert_eq!(
        first_day
            .context_for_conversation("chat", false, Some(root.path()))
            .unwrap(),
        None
    );
    first_day
        .migrate_workspace_context(root.path(), &mut store)
        .unwrap();
    assert!(!root.path().join(path).exists());
}

#[test]
fn deletion_before_the_first_migration_suppresses_the_seed_after_reopening() {
    let (root, storage) = fixture();
    let first_day = FirstDay(&storage);
    crate::workspace_identity::admit(root.path()).unwrap();
    let path = content::workspace_context_path(root.path()).unwrap();
    complete(&first_day);
    let mut store = ContentStore::open(root.path()).unwrap();
    store
        .agent_write(&path, None, "Changed before opening Settings")
        .unwrap();
    store.delete_entry(&path).unwrap();
    drop(store);
    let mut store = ContentStore::open(root.path()).unwrap();
    first_day
        .migrate_workspace_context(root.path(), &mut store)
        .unwrap();
    assert!(!root.path().join(path).exists());
    assert_eq!(
        first_day
            .context_for_conversation("chat", false, Some(root.path()))
            .unwrap(),
        None
    );
}

#[test]
fn interrupted_description_creation_resumes_only_the_exact_seed_draft() {
    for (text, matches_seed) in [("Review notes on Friday", true), ("Unsaved changes", false)] {
        let (root, storage) = fixture();
        let first_day = FirstDay(&storage);
        crate::workspace_identity::admit(root.path()).unwrap();
        let path = content::workspace_context_path(root.path()).unwrap();
        complete(&first_day);
        let draft = content::Draft {
            path: path.clone(),
            base: None,
            text: text.into(),
        };
        ContentStore::open(root.path())
            .unwrap()
            .stage_draft(&draft)
            .unwrap();
        let mut store = ContentStore::open(root.path()).unwrap();
        let result = first_day.migrate_workspace_context(root.path(), &mut store);
        if matches_seed {
            result.unwrap();
            assert_eq!(store.read_text(&path).unwrap().text, text);
            assert!(store.drafts().unwrap().is_empty());
            assert!(!first_day.has_workspace_context_seed().unwrap());
        } else {
            assert!(result.is_err());
            assert!(!root.path().join(path).exists());
            assert_eq!(store.drafts().unwrap(), [draft]);
            assert!(first_day.has_workspace_context_seed().unwrap());
        }
    }
}

#[test]
fn oversized_descriptions_are_not_sent_or_replaced_with_setup_text() {
    let (root, storage) = fixture();
    let first_day = FirstDay(&storage);
    crate::workspace_identity::admit(root.path()).unwrap();
    let path = content::workspace_context_path(root.path()).unwrap();
    complete(&first_day);
    let large = "é".repeat(8193);
    fs::write(root.path().join(&path), &large).unwrap();
    assert_eq!(
        first_day
            .context_for_conversation("chat", false, Some(root.path()))
            .unwrap(),
        None
    );
    let mut store = ContentStore::open(root.path()).unwrap();
    first_day
        .migrate_workspace_context(root.path(), &mut store)
        .unwrap();
    let original = store.read_text(&path).unwrap();
    assert_eq!(original.text, large);
    store.save(&path, &original, "Short description").unwrap();
    assert_eq!(
        first_day
            .context_for_conversation("chat", false, Some(root.path()))
            .unwrap()
            .as_deref(),
        Some("Short description")
    );
}

#[test]
fn agent_description_writes_enforce_the_byte_limit_only_for_the_current_workspace() {
    let (root, _storage) = fixture();
    crate::workspace_identity::admit(root.path()).unwrap();
    let path = content::workspace_context_path(root.path()).unwrap();
    let mut store = ContentStore::open(root.path()).unwrap();
    let large = "é".repeat(8193);
    let foreign = ".situate-context-37eefda8-07a1-4ab9-a59c-101796c0d0dd.md";
    store.agent_write(foreign, None, &large).unwrap();
    assert!(store.agent_write(&path, None, &large).is_err());
    assert!(!root.path().join(&path).exists());
    store.agent_write(&path, None, &"é".repeat(8192)).unwrap();
    let saved = store.read_text(&path).unwrap();
    assert!(
        store
            .agent_write(&path, Some(&saved.revision), &large)
            .is_err()
    );
    assert_eq!(store.read_text(&path).unwrap(), saved);
    assert!(store.drafts().unwrap().is_empty());
}

#[test]
fn migration_preserves_the_seed_if_creation_cannot_finish_and_can_resume_after_publication() {
    let (root, storage) = fixture();
    let first_day = FirstDay(&storage);
    crate::workspace_identity::admit(root.path()).unwrap();
    let path = content::workspace_context_path(root.path()).unwrap();
    complete(&first_day);
    let mut store = ContentStore::open(root.path()).unwrap();
    fs::create_dir(root.path().join(&path)).unwrap();
    assert!(
        first_day
            .migrate_workspace_context(root.path(), &mut store)
            .is_err()
    );
    assert_eq!(
        first_day.load(false).unwrap().record.unwrap().context,
        "Review notes on Friday"
    );

    fs::remove_dir(root.path().join(&path)).unwrap();
    fs::write(root.path().join(&path), "Review notes on Friday").unwrap();
    drop(store);
    let mut store = ContentStore::open(root.path()).unwrap();
    let reopened = FirstDay(&storage);
    reopened
        .migrate_workspace_context(root.path(), &mut store)
        .unwrap();
    assert_eq!(reopened.load(false).unwrap().record.unwrap().context, "");
    assert_eq!(
        fs::read_to_string(root.path().join(&path)).unwrap(),
        "Review notes on Friday"
    );
}

#[test]
fn schema_one_preserves_unrecognized_suggestions_and_fields_on_update_and_reopen() {
    let (root, storage) = fixture();
    let first_day = FirstDay(&storage);
    complete(&first_day);
    let path = root.path().join(".situate/first-day.json");
    let pending = Uuid::new_v4();
    storage
        .create_conversation_with_draft(
            &pending.to_string(),
            "Set up a quick action",
            "Show me how.".into(),
            Default::default(),
            None,
            false,
        )
        .unwrap();
    let original = json!({
        "version": 1,
        "revision": Uuid::new_v4(),
        "record": {
            "stage": "complete",
            "context": "Review field notes",
            "showSuggestions": true,
            "started": { "week": Uuid::new_v4(), "windows.quickAction": Uuid::new_v4() },
            "dismissed": ["windows.filePicker"],
            "tutorialVersions": { "windows.quickAction": 2 }
        },
        "pending": { "notes": Uuid::new_v4(), "windows.voiceShortcut": pending },
        "optionalMetadata": ["keep", { "windows": true }]
    });
    fs::write(&path, serde_json::to_vec(&original).unwrap()).unwrap();

    let loaded = first_day.load(false).unwrap();
    assert_eq!(json!(loaded.revision), original["revision"]);
    assert!(
        first_day
            .context_for_conversation(&pending.to_string(), true, None)
            .unwrap()
            .is_none()
    );
    let started = first_day
        .start_suggestion(
            Suggestion::Theme,
            "Design a theme",
            "Show me some styles.".into(),
        )
        .unwrap();
    let updated = first_day
        .update(
            started.snapshot.revision,
            Action::DismissSuggestion {
                suggestion: Suggestion::Notes,
            },
            false,
        )
        .unwrap();
    assert_eq!(
        FirstDay(&storage).load(false).unwrap().revision,
        updated.revision
    );

    let mut expected = original;
    expected["revision"] = json!(updated.revision);
    expected["record"]["started"]["theme"] = json!(started.conversation_id);
    expected["record"]["dismissed"] = json!(["notes", "windows.filePicker"]);
    expected["pending"] = json!({ "windows.voiceShortcut": pending });
    let after: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(after, expected);
}

#[test]
fn unsupported_schema_versions_are_never_rewritten() {
    let (root, storage) = fixture();
    let first_day = FirstDay(&storage);
    let complete = complete(&first_day);
    let path = root.path().join(".situate/first-day.json");
    let mut original: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    original["version"] = json!(2);
    let bytes = serde_json::to_vec(&original).unwrap();
    fs::write(&path, &bytes).unwrap();

    let unsupported = "native.onboarding.storage.unsupported";
    assert_eq!(first_day.load(false).unwrap_err(), unsupported);
    assert_eq!(
        first_day
            .update(
                complete.revision,
                Action::ShowSuggestions { visible: false },
                false,
            )
            .unwrap_err(),
        unsupported
    );
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn a_metadata_update_cannot_make_a_valid_record_too_large_to_reopen() {
    let (root, storage) = fixture();
    let first_day = FirstDay(&storage);
    let complete = complete(&first_day);
    let path = root.path().join(".situate/first-day.json");
    let mut original: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    original["record"]["optionalMetadata"] = json!("");
    let remaining = MAX_BYTES as usize - serde_json::to_vec(&original).unwrap().len();
    original["record"]["optionalMetadata"] = json!("x".repeat(remaining));
    let bytes = serde_json::to_vec(&original).unwrap();
    fs::write(&path, &bytes).unwrap();
    let loaded = first_day.load(false).unwrap();
    assert_eq!(loaded.revision, complete.revision);
    assert_eq!(
        first_day
            .update(
                loaded.revision,
                Action::DismissSuggestion {
                    suggestion: Suggestion::Notes
                },
                false,
            )
            .unwrap_err(),
        TOO_LARGE
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(
        FirstDay(&storage).load(false).unwrap().revision,
        loaded.revision
    );
}

#[test]
fn task_probe_requires_a_saved_workspace_task_with_an_identity() {
    let (root, _storage) = fixture();
    let mut store = crate::content::ContentStore::open(root.path()).unwrap();
    let task =
        "- [ ] Call the venue. <!-- situate-task-id: b5c1a21b-b1b4-4957-b1da-2a6d92cad63a -->";
    let method = crate::content::WORKING_METHOD_PATH;
    store.create_text(method, task).unwrap();
    store
        .create_text("Notes.md", "- [ ] Confirm the booking.")
        .unwrap();
    store
        .stage_draft(&crate::content::Draft {
            path: "Unsent.md".into(),
            text: task.into(),
            base: None,
        })
        .unwrap();
    assert_eq!(
        crate::content::has_saved_task(root.path()).unwrap(),
        Some(false)
    );
    store.create_folder("Projects").unwrap();
    store.create_text("Projects/Summer party.md", task).unwrap();
    assert_eq!(
        crate::content::has_saved_task(root.path()).unwrap(),
        Some(true)
    );
}

#[test]
fn task_probe_accepts_yaml_escapes_in_a_saved_task_key() {
    let (root, _storage) = fixture();
    fs::write(root.path().join("Tasks.md"), r#"- [ ] Call the venue <!-- {"situate\u002dtask-id": 'b5c1a21b-b1b4-4957-b1da-2a6d92cad63a'} -->"#).unwrap();
    assert_eq!(content::has_saved_task(root.path()).unwrap(), Some(true));
}

#[test]
fn oversized_workspace_content_does_not_confirm_there_are_no_tasks() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("Large.md"), "x".repeat(1024 * 1024 + 1)).unwrap();
    assert_eq!(crate::content::has_saved_task(root.path()).unwrap(), None);
}

#[test]
fn working_method_handoff_is_a_retained_ordinary_draft_without_rule_changes() {
    let (root, storage) = fixture();
    let first_day = FirstDay(&storage);
    complete(&first_day);
    let path = root.path().join(crate::content::WORKING_METHOD_PATH);
    fs::write(&path, "Keep ideas in their project notes.").unwrap();

    let started = first_day
        .start_suggestion(
            Suggestion::WorkingMethod,
            "Working method",
            "Review my rules.".into(),
        )
        .unwrap();
    let id = started.conversation_id;
    let draft = storage.read_conversation(&id.to_string()).unwrap().unwrap();
    assert!(draft.development.is_none());
    assert_eq!(draft.draft, "Review my rules.");
    assert_eq!(draft.messages, json!([]));
    let reopened = FirstDay(&storage);
    assert_eq!(
        reopened.load(false).unwrap().record.unwrap().started
            [&SuggestionId::Known(Suggestion::WorkingMethod)],
        id
    );
    assert_eq!(
        reopened
            .start_suggestion(
                Suggestion::WorkingMethod,
                "Working method",
                "Other draft".into()
            )
            .unwrap()
            .conversation_id,
        id,
    );
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "Keep ideas in their project notes."
    );
}

#[test]
fn suggestion_reconciles_a_published_draft_without_replacing_or_submitting_it() {
    let (_root, storage) = fixture();
    let first_day = FirstDay(&storage);
    assert!(
        first_day
            .start_suggestion(Suggestion::Week, "Plan", "Plan my week".into())
            .is_err()
    );
    complete(&first_day);
    let id = Uuid::new_v4();
    let mut state = first_day.read().unwrap().unwrap();
    state
        .pending
        .insert(SuggestionId::Known(Suggestion::Week), id);
    first_day.write(&mut state).unwrap();
    assert!(
        first_day
            .load(false)
            .unwrap()
            .record
            .unwrap()
            .started
            .is_empty()
    );
    assert!(storage.list_conversations().unwrap().is_empty());
    storage
        .create_conversation_with_draft(
            &id.to_string(),
            "Edited title",
            "Keep this edited draft".into(),
            Default::default(),
            None,
            false,
        )
        .unwrap();
    let recovered = first_day.load(false).unwrap();
    assert_eq!(
        recovered.record.unwrap().started[&SuggestionId::Known(Suggestion::Week)],
        id
    );
    let repeated = first_day
        .start_suggestion(Suggestion::Week, "Plan", "Plan my week".into())
        .unwrap();
    assert_eq!(repeated.conversation_id, id);
    let made = first_day
        .start_suggestion(Suggestion::Notes, "Notes", "Import notes".into())
        .unwrap();
    let draft = storage
        .read_conversation(&made.conversation_id.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(draft.title, "Notes");
    assert_eq!(draft.draft, "Import notes");
    assert_eq!(draft.messages, json!([]));
    assert!(draft.development.is_none());
    let retained = storage.read_conversation(&id.to_string()).unwrap().unwrap();
    assert_eq!(retained.title, "Edited title");
    assert_eq!(retained.draft, "Keep this edited draft");
    assert_eq!(storage.list_conversations().unwrap().len(), 2);
    first_day
        .update(
            made.snapshot.revision,
            Action::ShowSuggestions { visible: false },
            false,
        )
        .unwrap();
    assert!(
        first_day
            .start_suggestion(Suggestion::Email, "Email", "Connect email".into())
            .is_err()
    );
}
