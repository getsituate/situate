const RECOMMENDATIONS: &str = include_str!("../../src/ai/model-recommendations.json");
#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ModelChoice {
    pub(super) model: String,
    pub(super) thinking: String,
    pub(super) catalog_revision: Option<String>,
}
impl ModelChoice {
    fn snapshot(self, config: &Config) -> Choice {
        Choice {
            version: 1,
            connection: config.association(),
            model: self.model,
            thinking: self.thinking,
            catalog_revision: self.catalog_revision,
            discovered: None,
        }
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WorkspaceAiSettings {
    version: u8,
    chat: Option<ModelChoice>,
    comment: Option<ModelChoice>,
    generated_comments: bool,
    show_inline_model: bool,
    #[serde(default)]
    show_context_usage: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredSettings {
    connection: Config,
    settings: WorkspaceAiSettings,
    #[serde(default)]
    thinking_by_model: std::collections::BTreeMap<String, String>,
}

pub(super) fn supported_thinking_levels(
    config: &Config,
    model: &str,
) -> Result<Vec<String>, String> {
    let (api, _, _) = target(config, model)?;
    let catalog: Value = serde_json::from_str(RECOMMENDATIONS).map_err(|_| MODEL_ERROR)?;
    let entry = catalog["verifiedThinking"].as_array().and_then(|entries| {
        entries.iter().find(|entry| {
            entry["provider"] == config.provider && entry["modelId"] == model && entry["api"] == api
        })
    });
    Ok(entry
        .and_then(|entry| entry["levels"].as_array())
        .map(|levels| {
            levels
                .iter()
                .filter_map(|level| level.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_else(|| vec!["off".into()]))
}
pub(super) fn comment_thinking(config: &Config, model: &str) -> Result<String, String> {
    let levels = supported_thinking_levels(config, model)?;
    #[cfg(any(test, feature = "native-smoke"))]
    let reasoning = serde_json::from_str::<Value>(CATALOG).map_err(|_| MODEL_ERROR)?["providers"]
        .as_array()
        .and_then(|providers| {
            providers
                .iter()
                .find(|provider| provider["id"] == config.provider)
        })
        .and_then(|provider| provider["models"].as_array())
        .and_then(|models| models.iter().find(|entry| entry["id"] == model))
        .is_some_and(|entry| entry["reasoning"] == true);
    #[cfg(any(test, feature = "native-smoke"))]
    if reasoning && levels == ["off"] {
        return Err(MODEL_ERROR.into());
    }
    Ok(levels[0].clone())
}
fn discovered_default_thinking(
    config: &Config,
    model: &discovery::DiscoveredModel,
) -> Result<String, String> {
    let catalog: Value = serde_json::from_str(RECOMMENDATIONS).map_err(|_| MODEL_ERROR)?;
    let access = if config.auth == Some(AuthKind::Oauth) { "oauth" } else { "api_key" };
    Ok(catalog["rankedCandidates"].as_array().into_iter().flatten()
        .find(|entry| entry["provider"] == config.provider
            && entry["access"] == access && entry["modelId"] == model.id)
        .and_then(|entry| entry["thinking"].as_str())
        .filter(|level| (*level != "off" || model.minimum_thinking(config) == "off")
            && model.supports_thinking(level))
        .unwrap_or_else(|| model.minimum_thinking(config)).to_owned())
}

fn default_thinking(config: &Config, model: &str) -> Result<String, String> {
    let levels = supported_thinking_levels(config, model)?;
    let recommendations: Value = serde_json::from_str(RECOMMENDATIONS).map_err(|_| MODEL_ERROR)?;
    let access = if config.auth == Some(AuthKind::Oauth) {
        "oauth"
    } else {
        "api_key"
    };
    if let Some(level) = recommendations["rankedCandidates"]
        .as_array()
        .and_then(|entries| {
            entries.iter().find(|entry| {
                entry["provider"] == config.provider
                    && entry["access"] == access
                    && entry["modelId"] == model
            })
        })
        .and_then(|entry| entry["thinking"].as_str())
        .filter(|level| levels.iter().any(|supported| supported == level))
    {
        return Ok(level.into());
    }
    Ok(levels[0].clone())
}
pub(super) fn validate_thinking(
    config: &Config,
    model: &str,
    thinking: &str,
) -> Result<(), String> {
    if !supported_thinking_levels(config, model)?
        .iter()
        .any(|level| level == thinking)
    {
        return Err(MODEL_ERROR.into());
    }
    Ok(())
}
fn validate_settings(
    config: &Config,
    settings: &WorkspaceAiSettings,
    observed: &discovery::Catalog,
    previous: Option<&WorkspaceAiSettings>,
) -> Result<(), String> {
    if settings.version != 1 {
        return Err(MODEL_ERROR.into());
    }
    for (choice, prior, is_chat) in [
        (&settings.chat, previous.and_then(|p| p.chat.as_ref()), true),
        (&settings.comment, previous.and_then(|p| p.comment.as_ref()), false),
    ] {
        let Some(choice) = choice else { continue };
        if choice.model == "recommended" {
            continue;
        }
        if choice.catalog_revision.is_none()
            && (observed.selectable(config, &choice.model).is_some_and(|model| {
                choice.thinking == "recommended" || if is_chat {
                    model.supports_thinking(&choice.thinking)
                } else {
                    choice.thinking == model.minimum_thinking(config)
                }
            }) || (prior == Some(choice) && target(config, &choice.model).is_err()))
        {
            continue;
        }
        target(config, &choice.model)?;
        if choice.thinking != "recommended" {
            validate_thinking(config, &choice.model, &choice.thinking)?;
        }
        if let Some(revision) = &choice.catalog_revision {
            let catalog: Value = serde_json::from_str(RECOMMENDATIONS).map_err(|_| MODEL_ERROR)?;
            if revision.len() > 128 || revision.is_empty() || revision.chars().any(char::is_control)
            {
                return Err(MODEL_ERROR.into());
            }
            if revision == catalog["revision"].as_str().unwrap_or_default()
                && !catalog["rankedCandidates"]
                    .as_array()
                    .is_some_and(|entries| {
                        entries.iter().any(|entry| {
                            entry["provider"] == config.provider
                                && entry["modelId"] == choice.model
                                && entry["access"]
                                    == if config.auth == Some(AuthKind::Oauth) {
                                        "oauth"
                                    } else {
                                        "api_key"
                                    }
                        })
                    })
            {
                return Err(MODEL_ERROR.into());
            }
        }
    }
    if let Some(comment) = &settings.comment
        && comment.model != "recommended"
        && comment.thinking != "recommended"
        && comment.thinking != comment_thinking(config, &comment.model)?
    {
        return Err(MODEL_ERROR.into());
    }
    Ok(())
}
fn read_settings(
    storage: &Storage,
    config: &Config,
) -> Result<Option<WorkspaceAiSettings>, String> {
    read_settings_bytes(storage, config)?
        .map(|bytes| {
            let saved: StoredSettings = serde_json::from_slice(&bytes).map_err(|_| MODEL_ERROR)?;
            if saved.settings.version != 1 {
                return Err(MODEL_ERROR.into());
            }
            if saved.connection.association() != config.association() {
                return Ok(WorkspaceAiSettings {
                    version: 1,
                    chat: None,
                    comment: None,
                    generated_comments: saved.settings.generated_comments,
                    show_inline_model: saved.settings.show_inline_model,
                    show_context_usage: saved.settings.show_context_usage,
                });
            }
            Ok(saved.settings)
        })
        .transpose()
}
fn settings(storage: &Storage, config: &Config) -> Result<WorkspaceAiSettings, String> {
    if let Some(settings) = read_settings(storage, config)? {
        return Ok(settings);
    }
    let chat = selected(storage, config)?.map(|choice| ModelChoice {
        model: choice.model,
        thinking: choice.thinking,
        catalog_revision: choice.catalog_revision,
    });
    Ok(WorkspaceAiSettings {
        version: 1,
        chat,
        comment: None,
        generated_comments: true,
        show_inline_model: false,
        show_context_usage: false,
    })
}
#[cfg(test)]
fn write_settings(
    storage: &Storage,
    config: &Config,
    settings: &WorkspaceAiSettings,
) -> Result<(), String> {
    write_settings_observed(
        storage,
        config,
        settings,
        &discovery::Catalog::static_models(config),
    )
}
fn write_settings_observed(
    storage: &Storage,
    config: &Config,
    settings: &WorkspaceAiSettings,
    observed: &discovery::Catalog,
) -> Result<(), String> {
    let previous = read_settings_bytes(storage, config)?
        .map(|bytes| serde_json::from_slice::<StoredSettings>(&bytes).map_err(|_| MODEL_ERROR))
        .transpose()?;
    let previous = previous.filter(|saved| saved.connection.association() == config.association());
    validate_settings(config, settings, observed, previous.as_ref().map(|saved| &saved.settings))?;
    let mut thinking_by_model = previous
        .as_ref()
        .map(|saved| saved.thinking_by_model.clone())
        .unwrap_or_default();
    let mut settings = settings.clone();
    if let Some(choice) = &mut settings.chat {
        let concrete = if choice.model == "recommended" {
            recommendation(config, observed, "chat")
                .ok()
                .map(|choice| choice.model)
        } else {
            Some(choice.model.clone())
        };
        if let Some(concrete) = concrete {
            let changed_model = previous
                .as_ref()
                .and_then(|saved| saved.settings.chat.as_ref())
                .is_some_and(|old| old.model != choice.model);
            if changed_model
                && choice.thinking == "recommended"
                && let Some(thinking) = thinking_by_model.get(&concrete)
            {
                choice.thinking = thinking.clone();
            }
            if choice.thinking != "recommended"
                && !(choice.catalog_revision.is_none()
                    && (observed.selectable(config, &concrete)
                        .is_some_and(|model| model.supports_thinking(&choice.thinking))
                        || (previous.as_ref().and_then(|p| p.settings.chat.as_ref()) == Some(choice)
                            && target(config, &concrete).is_err())))
            {
                validate_thinking(config, &concrete, &choice.thinking)?;
            }
            thinking_by_model.insert(concrete, choice.thinking.clone());
        } else if choice.thinking != "recommended" {
            return Err(MODEL_ERROR.into());
        }
    }
    if let Some(comment) = &settings.comment
        && comment.model == "recommended"
        && comment.thinking != "recommended"
    {
        resolve_choice(comment.clone().snapshot(config), observed, "comment")?;
    }
    if thinking_by_model.len() > 1024 {
        return Err(MODEL_ERROR.into());
    }
    let saved = StoredSettings {
        connection: config.association(),
        settings,
        thinking_by_model,
    };
    save_settings_bytes(
        storage,
        config,
        &serde_json::to_vec(&saved).map_err(|_| MODEL_ERROR)?,
    )
}
fn read_settings_bytes(storage: &Storage, config: &Config) -> Result<Option<Vec<u8>>, String> {
    match config.connection_id.as_deref() {
        Some(id) => storage.read_connection_settings(id),
        None => storage.read_settings(),
    }
}
fn save_settings_bytes(storage: &Storage, config: &Config, bytes: &[u8]) -> Result<(), String> {
    match config.connection_id.as_deref() {
        Some(id) => storage.save_connection_settings(id, bytes),
        None => storage.save_settings(bytes),
    }
}
fn ranked_choice(
    config: &Config,
    kind: &str,
    catalog: &Value,
    available: Option<&[Value]>,
) -> Result<Option<ModelChoice>, String> {
    if config.endpoint.is_some() {
        return Ok(None);
    }
    let Some(available) = available else {
        return Ok(None);
    };
    let transports: Value = serde_json::from_str(TRANSPORTS).map_err(|_| MODEL_ERROR)?;
    let access = if config.auth == Some(AuthKind::Oauth) {
        "oauth"
    } else {
        "api_key"
    };
    let mut candidates: Vec<_> = catalog["rankedCandidates"]
        .as_array()
        .ok_or(MODEL_ERROR)?
        .iter()
        .filter(|entry| {
            entry["provider"] == config.provider
                && entry["access"] == access
                && entry["eligibility"] == "supported"
                && entry["priority"][kind].is_u64()
        })
        .collect();
    candidates.sort_by_key(|entry| entry["priority"][kind].as_u64());
    for entry in candidates {
        let model = entry["modelId"].as_str().ok_or(MODEL_ERROR)?;
        let Some(available_model) = available.iter().find(|item| {
            item["id"] == model
                && item["provider"] == config.provider
                && item["api"] == entry["api"]
                && item.get("type").is_none_or(|kind| kind == "chat")
                && item["input"]
                    .as_array()
                    .is_some_and(|inputs| inputs.iter().any(|input| input == "text"))
        }) else {
            continue;
        };
        let base = available_model["baseUrl"].as_str().unwrap_or_default();
        if !base.starts_with("https://")
            || base.contains(['{', '}'])
            || available_model["headers"]
                .as_object()
                .is_some_and(|headers| {
                    headers.keys().any(|name| {
                        !transports["modelHeaders"]
                            .as_array()
                            .is_some_and(|allowed| {
                                allowed.iter().any(|header| {
                                    header.as_str() == Some(&name.to_ascii_lowercase())
                                })
                            })
                    })
                })
        {
            continue;
        }
        let levels = if let Some(levels) = available_model["observedThinking"].as_array() {
            let mut supported = vec![off()];
            supported.extend(levels.iter().filter_map(Value::as_str).map(str::to_owned));
            supported
        } else if entry["discoveryOnly"] == true {
            continue;
        } else {
            let Ok((api, _, _)) = target(config, model) else {
                continue;
            };
            if entry["api"] != api {
                continue;
            }
            supported_thinking_levels(config, model)?
        };
        let thinking = entry["thinking"].as_str().ok_or(MODEL_ERROR)?;
        if !levels.iter().any(|level| level == thinking)
            || (available_model["reasoning"] == true && levels == ["off"])
        {
            continue;
        }
        return Ok(Some(ModelChoice {
            model: model.into(),
            thinking: if kind == "comment" || (thinking == "off" && available_model["minimumThinking"].is_string()) {
                available_model["minimumThinking"].as_str().unwrap_or(&levels[0]).into()
            } else {
                thinking.into()
            },
            catalog_revision: Some(catalog["revision"].as_str().ok_or(MODEL_ERROR)?.into()),
        }));
    }
    Ok(None)
}
pub(super) fn initialize(
    storage: &Storage,
    config: &Config,
    observed: &discovery::Catalog,
) -> Result<(), String> {
    if read_settings(storage, config)?.is_some() || selected(storage, config)?.is_some() {
        return Ok(());
    }
    let initial = WorkspaceAiSettings {
        version: 1,
        chat: Some(ModelChoice {
            model: "recommended".into(),
            thinking: "recommended".into(),
            catalog_revision: None,
        }),
        comment: Some(ModelChoice {
            model: "recommended".into(),
            thinking: "recommended".into(),
            catalog_revision: None,
        }),
        generated_comments: true,
        show_inline_model: false,
        show_context_usage: false,
    };
    write_settings_observed(storage, config, &initial, observed)
}
fn recommendation(
    config: &Config,
    observed: &discovery::Catalog,
    kind: &str,
) -> Result<ModelChoice, String> {
    let catalog: Value = serde_json::from_str(RECOMMENDATIONS).map_err(|_| MODEL_ERROR)?;
    if super::models_dev::active() {
        let available: Vec<_> = observed.selectable.iter().filter_map(|model| {
            let mut descriptor = model.descriptor(config)?;
            descriptor["observedThinking"] = serde_json::json!(model.thinking_levels);
            descriptor["minimumThinking"] = serde_json::json!(model.minimum_thinking(config));
            Some(descriptor)
        }).collect();
        return ranked_choice(config, kind, &catalog, Some(&available))?.ok_or_else(|| MODEL_ERROR.into());
    }
    legacy_recommendation(config, observed, kind, &catalog)
}

#[cfg(not(any(test, feature = "native-smoke")))]
fn legacy_recommendation(_: &Config, _: &discovery::Catalog, _: &str, _: &Value) -> Result<ModelChoice, String> {
    Err(MODEL_ERROR.into())
}

#[cfg(any(test, feature = "native-smoke"))]
fn legacy_recommendation(config: &Config, observed: &discovery::Catalog, kind: &str, catalog: &Value) -> Result<ModelChoice, String> {
    let inventory: Value = serde_json::from_str(CATALOG).map_err(|_| MODEL_ERROR)?;
    let mut available: Vec<Value> = inventory["providers"]
        .as_array()
        .and_then(|providers| {
            providers
                .iter()
                .find(|provider| provider["id"] == config.provider)
        })
        .and_then(|provider| provider["models"].as_array())
        .into_iter()
        .flatten()
        .filter(|model| {
            model["id"]
                .as_str()
                .is_some_and(|id| observed.models.iter().any(|available| available == id))
        })
        .cloned()
        .collect();
    if kind == "chat" {
        for entry in catalog["rankedCandidates"].as_array().ok_or(MODEL_ERROR)? {
            if entry["discoveryOnly"] == true
                && entry["provider"] == config.provider
                && let Some(model) = entry["modelId"]
                    .as_str()
                    .and_then(|id| observed.selectable(config, id))
                    .and_then(|model| {
                        let mut descriptor = model.descriptor(config)?;
                        descriptor["observedThinking"] = serde_json::json!(model.thinking_levels);
                        descriptor["minimumThinking"] = serde_json::json!(model.minimum_thinking(config));
                        Some(descriptor)
                    })
            {
                available.push(model);
            }
        }
    }
    ranked_choice(config, kind, catalog, Some(&available))?.ok_or_else(|| MODEL_ERROR.into())
}
#[cfg(test)]
#[path = "ai_ranking_tests.rs"]
mod ranking_tests;
#[cfg(test)]
pub(super) fn small_choice(storage: &Storage, config: &Config) -> Result<Option<Choice>, String> {
    small_choice_observed(storage, config, &discovery::Catalog::static_models(config))
}
pub(super) fn small_choice_observed(
    storage: &Storage,
    config: &Config,
    observed: &discovery::Catalog,
) -> Result<Option<Choice>, String> {
    let Some(choice) = settings(storage, config)?.comment else {
        return Ok(None);
    };
    // Custom providers have no ranked recommendations. Optional generation must
    // not block a chat with an explicitly selected model.
    if config.provider == "custom"
        && choice.model == "recommended"
        && choice.thinking == "recommended"
    {
        return Ok(None);
    }
    match resolve_choice(choice.snapshot(config), observed, "comment") {
        Err(error) if super::models_dev::active() && error == MODEL_ERROR => Ok(None),
        result => result.map(Some),
    }
}
#[cfg(test)]
pub(super) fn load_current_settings(
    storage: &Storage,
    keys: &impl KeyStore,
) -> Result<WorkspaceAiSettings, String> {
    load_connection_settings(storage, keys, None)
}
pub(super) fn load_connection_settings(
    storage: &Storage,
    keys: &impl KeyStore,
    connection_id: Option<&str>,
) -> Result<WorkspaceAiSettings, String> {
    let connection = connections::read(storage, keys, connection_id)?;
    initialize(
        storage,
        &connection.config,
        &discovery::catalog(&connection),
    )?;
    settings_for_catalog(
        storage,
        &connection.config,
        &discovery::catalog(&connection),
    )
}
fn settings_for_catalog(
    storage: &Storage,
    config: &Config,
    observed: &discovery::Catalog,
) -> Result<WorkspaceAiSettings, String> {
    let mut current = settings(storage, config)?;
    if let Some(choice) = &mut current.chat
        && choice.model == "recommended"
        && let Ok(resolved) = recommendation(config, observed, "chat")
    {
        choice.thinking = inherited_thinking(storage, config, &resolved.model)?;
    }
    Ok(current)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ChatEdit {
    Preserve,
    ThinkingFor(String),
}

pub(super) fn save_current_settings(
    storage: &Storage,
    connection: &Connection,
    mut next: WorkspaceAiSettings,
    chat_edit: Option<ChatEdit>,
) -> Result<WorkspaceAiSettings, String> {
    let catalog = discovery::catalog(connection);
    let previous = settings_for_catalog(storage, &connection.config, &catalog)?;
    match chat_edit {
        Some(ChatEdit::Preserve) => next.chat.clone_from(&previous.chat),
        Some(ChatEdit::ThinkingFor(expected)) => {
            let current = previous.chat.as_ref().ok_or(MODEL_ERROR)?;
            let requested = next.chat.as_ref().ok_or(MODEL_ERROR)?;
            let actual = if current.model == "recommended" {
                recommendation(&connection.config, &catalog, "chat")?.model
            } else {
                current.model.clone()
            };
            if actual != expected || requested.model != current.model {
                return Err("native.ai.model.selectionChanged".into());
            }
        }
        None => {}
    }
    for (choice, changed) in [
        (&next.chat, next.chat != previous.chat),
        (
            &next.comment,
            next.comment != previous.comment
                || (next.generated_comments && !previous.generated_comments),
        ),
    ] {
        if changed
            && let Some(choice) = choice
            && choice.model != "recommended"
        {
            catalog.admits_selection(&connection.config, &choice.model)?;
        }
    }
    write_settings_observed(storage, &connection.config, &next, &catalog)?;
    read_settings(storage, &connection.config)?.ok_or_else(|| MODEL_ERROR.into())
}
#[tauri::command]
pub async fn ai_settings_load(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    connection_id: Option<String>,
) -> Result<WorkspaceAiSettings, String> {
    tauri::async_runtime::spawn_blocking(move || {
        mutate_preferences(&app, window.label(), &scope, |storage| {
            load_connection_settings(storage, &OsKeys(app.clone()), connection_id.as_deref())
        })
    })
    .await
    .map_err(|_| MODEL_ERROR.to_owned())?
}
#[tauri::command]
pub async fn ai_settings_save(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    settings: WorkspaceAiSettings,
    connection_id: Option<String>,
    chat_edit: Option<ChatEdit>,
) -> Result<WorkspaceAiSettings, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let result = mutate_preferences(&app, window.label(), &scope, |storage| {
            let connection = load_connection_id(storage, &app, connection_id.as_deref())?;
            save_current_settings(storage, &connection, settings, chat_edit)
        });
        notify_models_changed(&app, window.label(), &scope);
        result
    })
    .await
    .map_err(|_| MODEL_ERROR.to_owned())?
}
