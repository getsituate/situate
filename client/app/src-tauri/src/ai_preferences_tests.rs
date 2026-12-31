use super::*;
use serde_json::json;
use std::cell::RefCell;

#[derive(Default)]
struct Keys(RefCell<HashMap<String, Vec<u8>>>);
impl KeyStore for Keys {
    fn get(&self, id: &str) -> Result<Vec<u8>, String> {
        self.0
            .borrow()
            .get(id)
            .cloned()
            .ok_or_else(|| KEY_ERROR.into())
    }
    fn set(&self, id: &str, bytes: &[u8]) -> Result<(), String> {
        self.0.borrow_mut().insert(id.into(), bytes.into());
        Ok(())
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        self.0.borrow_mut().remove(id);
        Ok(())
    }
}
struct Fixture {
    root: tempfile::TempDir,
    keys: Keys,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("content/.situate")).unwrap();
        std::fs::create_dir(root.path().join("device")).unwrap();
        Self {
            root,
            keys: Keys::default(),
        }
    }
    fn storage(&self) -> Storage {
        let root = self.root.path().canonicalize().unwrap();
        Storage::open(&root.join("content"), "scope")
            .unwrap()
            .with_device_store(&root.join("device"))
            .unwrap()
    }
    fn connect(&self) -> Connection {
        let storage = self.storage();
        let config: Config =
            serde_json::from_value(json!({"provider":"openai","auth":"api_key","endpoint":null}))
                .unwrap();
        let (config, _) = connections::prepare_config(&storage, config).unwrap();
        let mut connection = Connection {
            catalog_key: None,
            catalog: Some(discovery::Catalog::static_models(&config)),
            config,
            key: "synthetic".into(),
            oauth: None,
        };
        connections::save(&storage, &self.keys, &Ai::default(), "scope", &mut connection, false).unwrap();
        initialize(
            &storage,
            &connection.config,
            &discovery::catalog(&connection),
        )
        .unwrap();
        connection
    }
}
fn file_snapshot(
    root: &std::path::Path,
) -> std::collections::BTreeMap<std::path::PathBuf, Option<Vec<u8>>> {
    let mut snapshot = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            snapshot.insert(path.clone(), None);
            snapshot.extend(file_snapshot(&path));
        } else {
            snapshot.insert(path.clone(), Some(std::fs::read(path).unwrap()));
        }
    }
    snapshot
}

#[test]
fn preview_inherits_workspace_preferences_without_creating_a_conversation_or_preferences() {
    let fixture = Fixture::new();
    let storage = fixture.storage();
    let connection = fixture.connect();
    let mut defaults = settings(&storage, &connection.config).unwrap();
    defaults.chat.as_mut().unwrap().thinking = "high".into();
    save_current_settings(&storage, &connection, defaults, None).unwrap();
    let before = file_snapshot(fixture.root.path());

    let status = preview_conversation_status(
        &storage,
        &connection.config,
        discovery::status(&storage, &connection, ConnectionAccess::default()),
        None,
        None,
    );
    assert!(status.available);
    assert!(status.model_error.is_none());
    assert_eq!(status.selected_model.as_deref(), Some("gpt-6.1-sol"));
    assert!(status.model_inherited);
    assert!(status.thinking_inherited);
    assert_eq!(status.thinking_preference.as_deref(), Some("high"));
    assert_eq!(status.thinking_level.as_deref(), Some("high"));
    assert_eq!(status.inherited_thinking_level.as_deref(), Some("high"));
    assert_eq!(status.recommended_thinking_level.as_deref(), Some("medium"));
    assert_eq!(file_snapshot(fixture.root.path()), before);

    let mut defaults = settings(&storage, &connection.config).unwrap();
    defaults.chat.as_mut().unwrap().model = "gpt-4o-mini".into();
    defaults.chat.as_mut().unwrap().thinking = "recommended".into();
    save_current_settings(&storage, &connection, defaults, None).unwrap();
    let before = file_snapshot(fixture.root.path());
    let status = preview_conversation_status(
        &storage,
        &connection.config,
        discovery::status(&storage, &connection, ConnectionAccess::default()),
        None,
        None,
    );
    assert!(status.model_error.is_none());
    assert!(status.model_inherited);
    assert!(status.thinking_inherited);
    assert_eq!(status.selected_model.as_deref(), Some("gpt-4o-mini"));
    assert_eq!(status.thinking_level.as_deref(), Some("off"));
    assert_eq!(file_snapshot(fixture.root.path()), before);
}

#[test]
fn preview_overrides_use_the_conversation_policy_without_writing_files() {
    let fixture = Fixture::new();
    let storage = fixture.storage();
    let connection = fixture.connect();
    let mut defaults = settings(&storage, &connection.config).unwrap();
    defaults.chat.as_mut().unwrap().thinking = "high".into();
    save_current_settings(&storage, &connection, defaults, None).unwrap();
    let before = file_snapshot(fixture.root.path());
    let preview = |model: Option<&str>, thinking: Option<&str>| {
        preview_conversation_status(
            &storage,
            &connection.config,
            discovery::status(&storage, &connection, ConnectionAccess::default()),
            model.map(str::to_owned),
            thinking.map(|level| (level.to_owned(), target(&connection, "gpt-6.1-sol"))),
        )
    };
    let status = preview(Some("gpt-4o-mini"), None);
    assert!(status.model_error.is_none());
    assert_eq!(status.selected_model.as_deref(), Some("gpt-4o-mini"));
    assert_eq!(status.model_preference.as_deref(), Some("gpt-4o-mini"));
    assert!(!status.model_inherited);
    assert!(status.thinking_inherited);
    assert_eq!(status.thinking_level.as_deref(), Some("off"));

    let other = preview(Some("gpt-4o-mini"), Some("low"));
    assert!(other.thinking_inherited);
    assert_eq!(other.thinking_level.as_deref(), Some("off"));

    let status = preview(None, Some("low"));
    assert!(status.model_error.is_none());
    assert!(status.model_inherited);
    assert!(!status.thinking_inherited);
    assert_eq!(status.thinking_level.as_deref(), Some("low"));

    let status = preview(Some("recommended"), Some("recommended"));
    assert!(status.model_error.is_none());
    assert!(!status.model_inherited);
    assert!(!status.thinking_inherited);
    assert_eq!(status.model_preference.as_deref(), Some("recommended"));
    assert_eq!(status.selected_model.as_deref(), Some("gpt-6.1-sol"));
    assert_eq!(status.thinking_preference.as_deref(), Some("recommended"));
    assert_eq!(status.thinking_level.as_deref(), Some("medium"));
    assert_eq!(status.inherited_thinking_level.as_deref(), Some("high"));

    assert!(
        preview(Some("unavailable-model"), None)
            .model_error
            .is_some()
    );
    assert!(
        preview(None, Some("unavailable-level"))
            .model_error
            .is_some()
    );
    let inherited = preview(None, None);
    assert!(inherited.model_inherited);
    assert!(inherited.thinking_inherited);
    assert_eq!(inherited.thinking_level.as_deref(), Some("high"));
    assert_eq!(file_snapshot(fixture.root.path()), before);
}

#[test]
fn account_bound_overrides_survive_default_changes_and_orphans_can_restore_inheritance() {
    let fixture = Fixture::new();
    let storage = fixture.storage();
    let a = fixture.connect();
    let b = fixture.connect();
    let a_id = a.config.connection_id.as_deref().unwrap();
    let b_id = b.config.connection_id.as_deref().unwrap();
    assert_ne!(a.config.label, b.config.label);
    assert_eq!(storage.selected_connection().unwrap().unwrap().id, a_id);
    assert_eq!(
        discovery::status(&storage, &b, ConnectionAccess::default())
            .config
            .unwrap()
            .connection_id
            .as_deref(),
        Some(b_id)
    );
    let conversation = storage.create_conversation("one", "").unwrap();
    select_conversation_model(&storage, Some(&a), "one", Some(target(&a, "gpt-4o-mini"))).unwrap();
    storage.select_connection(b_id).unwrap();
    assert_eq!(
        effective_record(&storage, Some("one")).unwrap().unwrap().id,
        a_id
    );
    assert_eq!(
        effective_record(&storage, Some("two")).unwrap().unwrap().id,
        b_id
    );
    let snapshot = admit_conversation(&storage, &a, "one").unwrap();
    assert_eq!(snapshot.model, "gpt-4o-mini");
    select_conversation_model(&storage, Some(&a), "one", Some(target(&a, "recommended"))).unwrap();
    let reopened = fixture.storage();
    let status = conversation_status(
        &reopened,
        &a.config,
        discovery::status(&reopened, &a, ConnectionAccess::default()),
        &conversation,
    );
    assert!(!status.model_inherited);
    assert_eq!(status.model_preference.as_deref(), Some("recommended"));
    assert_eq!(status.selected_model.as_deref(), Some("gpt-6.1-sol"));
    assert_eq!(snapshot.model, "gpt-4o-mini");
    storage
        .remove_connection(&fixture.keys, Some(a_id))
        .unwrap();
    assert!(effective_record(&storage, Some("one")).is_err());
    let missing = unavailable_conversation_status(
        &storage,
        Some("one"),
        Some("native.ai.access.required".into()),
    )
    .unwrap();
    assert!(!missing.available);
    assert!(!missing.model_inherited);
    assert_eq!(missing.model_preference.as_deref(), Some("recommended"));
    select_conversation_model(&storage, None, "one", None).unwrap();
    assert_eq!(
        effective_record(&storage, Some("one")).unwrap().unwrap().id,
        b_id
    );
    assert_eq!(
        admit_conversation(&storage, &b, "one").unwrap().model,
        "gpt-6.1-sol"
    );
    assert_eq!(
        storage.read_conversation("one").unwrap().unwrap().revision,
        conversation.revision
    );
    storage
        .remove_connection(&fixture.keys, Some(b_id))
        .unwrap();
    assert!(storage.selected_connection().unwrap().is_none());
}
fn target(connection: &Connection, model: &str) -> ModelOverride {
    ModelOverride {
        connection_id: connection.config.connection_id.clone().unwrap(),
        model: model.into(),
    }
}

#[test]
fn stale_thinking_writes_and_resets_cannot_change_another_model_or_account() {
    let fixture = Fixture::new();
    let storage = fixture.storage();
    let mut connection = fixture.connect();
    let mut other = fixture.connect();
    storage.create_conversation("one", "").unwrap();
    let initial = target(&connection, "gpt-6.1-sol");
    let other_account = target(&other, "gpt-4o-mini");
    let restricted = discovery::Catalog {
        source: discovery::Source::Account,
        models: vec!["gpt-4o-mini".into()],
        ..Default::default()
    };
    for catalog in [other.catalog.take(), Some(restricted.clone())] {
        other.catalog = catalog;
        let stale = target(&connection, "gpt-6.1-sol");
        assert_eq!(
            select_conversation_model(&storage, Some(&other), "one", Some(stale))
                .err().as_deref(),
            Some("native.ai.model.selectionChanged")
        );
        assert!(preferences(&storage, "one").unwrap().model.is_none());
    }
    connection.catalog = Some(restricted);
    let actual = target(&connection, "gpt-4o-mini");
    select_conversation_thinking(&storage, &connection, "one", Some("off".into()), &actual).unwrap();
    let before = storage.read_conversation_preferences("one").unwrap();
    for stale in [initial, other_account] {
        for level in [Some("recommended".into()), None] {
            assert_eq!(
                select_conversation_thinking(&storage, &connection, "one", level, &stale).err().as_deref(),
                Some("native.ai.model.selectionChanged")
            );
            assert_eq!(storage.read_conversation_preferences("one").unwrap(), before);
        }
    }
}

#[test]
fn thinking_is_remembered_per_concrete_model_and_recommended_is_distinct_from_inheritance() {
    let fixture = Fixture::new();
    let storage = fixture.storage();
    let connection = fixture.connect();
    let config = &connection.config;
    let record = storage.create_conversation("one", "").unwrap();
    let mut defaults = settings(&storage, config).unwrap();
    defaults.chat.as_mut().unwrap().thinking = "high".into();
    let saved = save_current_settings(&storage, &connection, defaults.clone(), None).unwrap();
    assert_eq!(saved.chat.as_ref().unwrap().model, "recommended");
    assert_eq!(saved.chat.as_ref().unwrap().thinking, "high");
    assert_eq!(
        admit_conversation(&storage, &connection, "one")
            .unwrap()
            .thinking,
        "high"
    );
    select_conversation_thinking(&storage, &connection, "one", Some("recommended".into()), &target(&connection, "gpt-6.1-sol")).unwrap();
    assert_eq!(
        admit_conversation(&storage, &connection, "one")
            .unwrap()
            .thinking,
        "medium"
    );
    let status = conversation_status(
        &storage,
        config,
        discovery::status(&storage, &connection, ConnectionAccess::default()),
        &record,
    );
    assert!(!status.thinking_inherited);
    assert_eq!(status.thinking_preference.as_deref(), Some("recommended"));
    assert_eq!(status.thinking_level.as_deref(), Some("medium"));
    assert_eq!(status.inherited_thinking_level.as_deref(), Some("high"));
    assert_eq!(status.recommended_thinking_level.as_deref(), Some("medium"));
    let serialized = serde_json::to_value(&status).unwrap();
    assert_eq!(serialized["inheritedThinkingLevel"], "high");
    assert_eq!(serialized["recommendedThinkingLevel"], "medium");
    select_conversation_thinking(&storage, &connection, "one", Some("low".into()), &target(&connection, "gpt-6.1-sol")).unwrap();
    let snapshot = admit_conversation(&storage, &connection, "one").unwrap();
    select_conversation_model(
        &storage,
        Some(&connection),
        "one",
        Some(target(&connection, "gpt-4o-mini")),
    )
    .unwrap();
    assert_eq!(
        admit_conversation(&storage, &connection, "one")
            .unwrap()
            .thinking,
        "off"
    );
    select_conversation_model(
        &storage,
        Some(&connection),
        "one",
        Some(target(&connection, "gpt-6.1-sol")),
    )
    .unwrap();
    assert_eq!(
        admit_conversation(&fixture.storage(), &connection, "one")
            .unwrap()
            .thinking,
        "low"
    );
    select_conversation_thinking(&storage, &connection, "one", None, &target(&connection, "gpt-6.1-sol")).unwrap();
    assert_eq!(
        admit_conversation(&storage, &connection, "one")
            .unwrap()
            .thinking,
        "high"
    );
    defaults.chat = Some(ModelChoice {
        model: "gpt-4o-mini".into(),
        thinking: "recommended".into(),
        catalog_revision: None,
    });
    save_current_settings(&storage, &connection, defaults.clone(), None).unwrap();
    defaults.chat.as_mut().unwrap().model = "gpt-6.1-sol".into();
    let restored = save_current_settings(&storage, &connection, defaults.clone(), None).unwrap();
    assert_eq!(restored.chat.unwrap().thinking, "high");
    defaults.chat.as_mut().unwrap().thinking = "recommended".into();
    let explicit = save_current_settings(&storage, &connection, defaults, None).unwrap();
    assert_eq!(explicit.chat.unwrap().thinking, "recommended");
    assert_eq!(snapshot.thinking, "low");
    assert_eq!(
        admit_conversation(&storage, &connection, "one")
            .unwrap()
            .thinking,
        "medium"
    );
}
#[test]
fn an_unavailable_saved_thinking_level_can_restore_inheritance() {
    let fixture = Fixture::new();
    let storage = fixture.storage();
    let connection = fixture.connect();
    let record = storage.create_conversation("one", "").unwrap();
    let mut saved = preferences(&storage, "one").unwrap();
    saved.thinking.insert(
        thinking_key(&connection.config, "gpt-6.1-sol").unwrap(),
        "retired-level".into(),
    );
    save_preferences(&storage, "one", &saved).unwrap();
    assert!(admit_conversation(&storage, &connection, "one").is_err());
    let status = conversation_status(
        &storage,
        &connection.config,
        discovery::status(&storage, &connection, ConnectionAccess::default()),
        &record,
    );
    assert!(!status.thinking_inherited);
    assert_eq!(status.thinking_preference.as_deref(), Some("retired-level"));
    select_conversation_thinking(&storage, &connection, "one", None, &target(&connection, "gpt-6.1-sol")).unwrap();
    assert_eq!(
        admit_conversation(&storage, &connection, "one")
            .unwrap()
            .thinking,
        "medium"
    );
}
#[test]
fn next_request_changes_do_not_modify_running_or_unsaved_snapshots() {
    let fixture = Fixture::new();
    let storage = fixture.storage();
    let connection = fixture.connect();
    storage.create_conversation("one", "").unwrap();
    let state = Ai::default();
    let key = RunKey::new("scope", "one");
    state.reserve(key.clone(), "turn".into()).unwrap();
    let snapshot = admit_conversation(&storage, &connection, "one").unwrap();
    state.active.lock().unwrap().get_mut(&key).unwrap().choice = Some(snapshot);
    for unsaved in [false, true] {
        if unsaved {
            state
                .active
                .lock()
                .unwrap()
                .get_mut(&key)
                .unwrap()
                .network_done = true;
        }
        select_conversation_model(
            &storage,
            Some(&connection),
            "one",
            Some(target(&connection, "gpt-4o-mini")),
        )
        .unwrap();
        let active = state.active.lock().unwrap();
        let captured = active.get(&key).unwrap().choice.as_ref().unwrap();
        assert_eq!(captured.model, "gpt-6.1-sol");
        assert_eq!(captured.thinking, "medium");
        assert_eq!(
            admit_conversation(&storage, &connection, "one")
                .unwrap()
                .model,
            "gpt-4o-mini"
        );
    }
}
#[test]
fn override_settings_remain_usable_after_the_workspace_default_is_removed() {
    let fixture = Fixture::new();
    let storage = fixture.storage();
    let a = fixture.connect();
    let b = fixture.connect();
    let a_id = a.config.connection_id.as_deref().unwrap();
    let b_id = b.config.connection_id.as_deref().unwrap();
    storage.create_conversation("one", "").unwrap();
    select_conversation_model(&storage, Some(&a), "one", Some(target(&a, "gpt-4o-mini"))).unwrap();
    storage.select_connection(b_id).unwrap();
    storage
        .remove_connection(&fixture.keys, Some(b_id))
        .unwrap();
    assert!(storage.selected_connection().unwrap().is_none());
    let mut defaults = load_connection_settings(&storage, &fixture.keys, Some(a_id)).unwrap();
    defaults.show_inline_model = true;
    defaults.show_context_usage = true;
    save_current_settings(&storage, &a, defaults, None).unwrap();
    let reopened = load_connection_settings(&fixture.storage(), &fixture.keys, Some(a_id)).unwrap();
    assert!(reopened.show_inline_model);
    assert!(reopened.show_context_usage);
    assert_eq!(
        admit_conversation(&storage, &a, "one").unwrap().model,
        "gpt-4o-mini"
    );
    assert!(storage.selected_connection().unwrap().is_none());
}
#[test]
fn one_shot_model_override_leaves_the_workspace_default_and_storage_untouched() {
    let fixture = Fixture::new();
    let connection = fixture.connect();
    let storage = fixture.storage();
    let mut defaults = settings(&storage, &connection.config).unwrap();
    defaults.chat.as_mut().unwrap().model = "gpt-4o-mini".into();
    save_current_settings(&storage, &connection, defaults, None).unwrap();
    let before = file_snapshot(fixture.root.path());

    assert_eq!(admit_prompt_model(&storage, &connection, None).unwrap().model, "gpt-4o-mini");
    assert_eq!(admit_prompt_model(&storage, &connection, Some("gpt-6.1-sol".into())).unwrap().model, "gpt-6.1-sol");
    let error = admit_prompt_model(&storage, &connection, Some("unknown-model".into())).err();
    assert_eq!(error.as_deref(), Some("native.ai.prompt.modelUnavailable"));
    assert_eq!(file_snapshot(fixture.root.path()), before);
    assert!(storage.list_conversations().unwrap().is_empty());
}

#[test]
fn rejected_access_is_scoped_to_the_effective_account_and_workspace() {
    let fixture = Fixture::new();
    let storage = fixture.storage();
    let a = fixture.connect();
    let b = fixture.connect();
    let a_id = a.config.connection_id.as_deref().unwrap();
    let b_id = b.config.connection_id.as_deref().unwrap();
    storage.create_conversation("one", "").unwrap();
    select_conversation_model(&storage, Some(&a), "one", Some(target(&a, "gpt-4o-mini"))).unwrap();
    storage.select_connection(b_id).unwrap();
    let state = Ai::default();
    state
        .reject_request("scope", a_id, 0, a.credential_fingerprint())
        .unwrap();
    state.admit_connection("scope", &b).unwrap();
    state.admit_connection("other", &a).unwrap();
    assert!(state.connection_status(&storage, "scope", &b).unwrap().available);
    let effective = effective_record(&storage, Some("one")).unwrap().unwrap();
    assert_eq!(effective.id, a_id);
    assert_eq!(state.admit_connection("scope", &a).err().as_deref(), Some(REJECTED));
    let status = state.connection_status(&storage, "scope", &a).unwrap();
    assert!(!status.available);
    assert_eq!(status.reason.as_deref(), Some(REJECTED));
    state.clear_rejected("scope", Some(b_id)).unwrap();
    assert_eq!(state.admit_connection("scope", &a).err().as_deref(), Some(REJECTED));
    state.model_changed("scope", Some(a_id)).unwrap();
    state.admit_connection("scope", &a).unwrap();
}
#[test]
fn unrelated_edits_preserve_thinking_when_the_recommended_model_changes_before_save() {
    let fixture = Fixture::new();
    let storage = fixture.storage();
    let mut connection = fixture.connect();
    let mut edit = settings(&storage, &connection.config).unwrap();
    edit.chat.as_mut().unwrap().thinking = "high".into();
    save_current_settings(&storage, &connection, edit.clone(), None).unwrap();
    connection.catalog = Some(discovery::Catalog {
        source: discovery::Source::Account,
        models: vec!["gpt-4o-mini".into()],
        ..Default::default()
    });
    let mut current = settings_for_catalog(&storage, &connection.config, &discovery::catalog(&connection)).unwrap();
    current.chat.as_mut().unwrap().thinking = "off".into();
    save_current_settings(&storage, &connection, current, None).unwrap();
    let before = read_settings_bytes(&storage, &connection.config).unwrap();
    let mut stale = edit.clone();
    stale.chat.as_mut().unwrap().thinking = "recommended".into();
    assert_eq!(
        save_current_settings(
            &storage,
            &connection,
            stale,
            Some(ChatEdit::ThinkingFor("gpt-6.1-sol".into())),
        ).err().as_deref(),
        Some("native.ai.model.selectionChanged")
    );
    assert_eq!(read_settings_bytes(&storage, &connection.config).unwrap(), before);
    edit.show_inline_model = true;
    let saved = save_current_settings(&storage, &connection, edit, Some(ChatEdit::Preserve)).unwrap();
    assert!(saved.show_inline_model);
    assert_eq!(saved.chat.unwrap().thinking, "off");
    assert_eq!(inherited_thinking(&storage, &connection.config, "gpt-4o-mini").unwrap(), "off");
}

#[test]
fn recommendations_follow_observation_but_explicit_choices_never_fall_back() {
    let fixture = Fixture::new();
    let storage = fixture.storage();
    let mut connection = fixture.connect();
    storage.create_conversation("one", "").unwrap();
    let mut defaults = settings(&storage, &connection.config).unwrap();
    defaults.chat.as_mut().unwrap().thinking = "high".into();
    save_current_settings(&storage, &connection, defaults, None).unwrap();
    let before = read_settings_bytes(&storage, &connection.config).unwrap();
    connection.catalog = Some(discovery::Catalog {
        source: discovery::Source::Account,
        models: vec!["gpt-4o-mini".into()],
        checked_at: None,
        selectable: vec![],
    });
    assert_eq!(
        admit_conversation(&storage, &connection, "one")
            .unwrap()
            .model,
        "gpt-4o-mini"
    );
    assert_eq!(
        admit_conversation(&storage, &connection, "one")
            .unwrap()
            .thinking,
        "off"
    );
    assert_eq!(
        settings_for_catalog(
            &storage,
            &connection.config,
            &discovery::catalog(&connection)
        )
        .unwrap()
        .chat
        .unwrap()
        .thinking,
        "recommended"
    );
    assert_eq!(
        read_settings_bytes(&storage, &connection.config).unwrap(),
        before
    );
    select_conversation_model(
        &storage,
        Some(&connection),
        "one",
        Some(target(&connection, "gpt-4o-mini")),
    )
    .unwrap();
    connection.catalog.as_mut().unwrap().models = vec!["gpt-6.1-sol".into()];
    assert!(admit_conversation(&storage, &connection, "one").is_err());
    assert_eq!(
        preferences(&storage, "one").unwrap().model.unwrap().model,
        "gpt-4o-mini"
    );
    select_conversation_model(&storage, None, "one", None).unwrap();
    assert_eq!(
        admit_conversation(&storage, &connection, "one")
            .unwrap()
            .model,
        "gpt-6.1-sol"
    );
}
