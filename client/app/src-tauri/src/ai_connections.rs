use super::*;
#[cfg(test)]
#[path = "ai_connection_tests.rs"]
mod tests;

pub(super) fn disconnected(reason: Option<String>) -> Status {
    Status {
        catalog: discovery::Catalog::default(),
        config: None,
        available: false,
        reason,
        selected_model: None,
        model_error: None,
        model_preference: None,
        model_inherited: true,
        thinking_inherited: true,
        thinking_preference: None,
        thinking_level: None,
        inherited_thinking_level: None,
        recommended_thinking_level: None,
    }
}
fn record_status(
    storage: &Storage,
    app: &tauri::AppHandle,
    record: &situate_core::ai_storage::connections::Record,
    scope: &str,
) -> Result<Status, String> {
    let config: Config =
        serde_json::from_value(record.config.clone()).map_err(|_| "native.ai.storage.invalid")?;
    let available = model::validate_config(&config)
        .and_then(|()| read(storage, &OsKeys(app.clone()), Some(&record.id)));
    match available {
        Ok(connection) => app
            .state::<Ai>()
            .connection_status(storage, scope, &connection),
        Err(reason) => {
            let mut status = model::status(storage, &config);
            status.available = false;
            status.reason = Some(reason);
            Ok(status)
        }
    }
}
#[tauri::command]
pub async fn ai_status(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    conversation: Option<String>,
) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::workspaces::with_current(&app, window.label(), &scope, |location| {
            let storage = match storage(&app, location) {
                Ok(storage) => storage,
                Err(reason) => return Ok(disconnected(Some(reason))),
            };
            let record = match model::effective_record(&storage, conversation.as_deref()) {
                Ok(record) => record,
                Err(reason) => {
                    return model::unavailable_conversation_status(
                        &storage,
                        conversation.as_deref(),
                        Some(reason),
                    );
                }
            };
            let Some(record) = record else {
                return model::unavailable_conversation_status(
                    &storage,
                    conversation.as_deref(),
                    None,
                );
            };
            let status = record_status(&storage, &app, &record, &scope)?;
            if let Some(id) = conversation.as_deref() {
                let conversation = require_conversation(&storage, id)?;
                let config: Config = serde_json::from_value(record.config)
                    .map_err(|_| "native.ai.storage.invalid")?;
                Ok(model::conversation_status(
                    &storage,
                    &config,
                    status,
                    &conversation,
                ))
            } else {
                Ok(status)
            }
        })
    })
    .await
    .map_err(|_| KEY_ERROR.to_owned())?
}
#[tauri::command]
pub async fn ai_preview_conversation_status(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    model: Option<String>,
    connection_id: Option<String>,
    thinking: Option<String>,
    expected: Option<model::ModelOverride>,
) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::workspaces::with_current(&app, window.label(), &scope, |location| {
            let storage = match unrecovered_storage(&app, location) {
                Ok(storage) => storage,
                Err(reason) => return Ok(disconnected(Some(reason))),
            };
            let record = match model::effective_record(&storage, None) {
                Ok(Some(record)) => record,
                Ok(None) => return Ok(disconnected(None)),
                Err(reason) => return Ok(disconnected(Some(reason))),
            };
            let status = record_status(&storage, &app, &record, &scope)?;
            let config: Config =
                serde_json::from_value(record.config).map_err(|_| "native.ai.storage.invalid")?;
            Ok(model::preview_conversation_status(
                &storage,
                &config,
                status,
                model.filter(|_| connection_id == config.connection_id),
                thinking.zip(expected),
            ))
        })
    })
    .await
    .map_err(|_| KEY_ERROR.to_owned())?
}
#[tauri::command]
pub async fn ai_connections(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
) -> Result<Vec<Status>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let location =
            crate::workspaces::with_current(&app, window.label(), &scope, |l| Ok(l.clone()))?;
        let storage = storage(&app, &location)?;
        let Some(mut manifest) = storage.connection_manifest()? else {
            return Ok(vec![]);
        };
        if let Some(pending) = storage.conflicting_connection_publication()?
            && !manifest.connections.iter().any(|r| r.id == pending.id)
        {
            manifest.connections.push(pending);
        }
        manifest
            .connections
            .iter()
            .map(|r| record_status(&storage, &app, r, &scope))
            .collect()
    })
    .await
    .map_err(|_| KEY_ERROR.to_owned())?
}
#[tauri::command]
pub async fn ai_select_connection(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    connection_id: String,
) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        mutate_connection(&app, window.label(), &scope, |storage| {
            storage.select_connection(&connection_id)?;
            record_status(
                storage,
                &app,
                &storage.connection_record(&connection_id)?,
                &scope,
            )
        })
    })
    .await
    .map_err(|_| KEY_ERROR.to_owned())?
}
#[tauri::command]
pub async fn ai_forget_connection(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    connection_id: String,
) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        discard_connection_access(&app, window.label(), &scope, |storage| {
            storage.forget_connection(&OsKeys(app.clone()), &connection_id)?;
            app.state::<Ai>()
                .clear_rejected(&scope, Some(&connection_id))?;
            match storage
                .connection_manifest()?
                .and_then(|m| m.connections.into_iter().find(|r| r.id == connection_id))
            {
                Some(record) => record_status(storage, &app, &record, &scope),
                None => Ok(disconnected(None)),
            }
        })
    })
    .await
    .map_err(|_| KEY_ERROR.to_owned())?
}
pub(super) fn prepare_config(
    storage: &Storage,
    mut config: Config,
) -> Result<(Config, bool), String> {
    let replacing = config.connection_id.is_some();
    if let Some(id) = &config.connection_id {
        let previous: Config = serde_json::from_value(storage.connection_record(id)?.config)
            .map_err(|_| "native.ai.storage.invalid")?;
        if previous.provider != config.provider
            || previous.auth.unwrap_or(AuthKind::ApiKey) != config.auth.unwrap_or(AuthKind::ApiKey)
        {
            return Err("native.ai.connection.methodMismatch".into());
        }
    } else {
        config.connection_id = Some(Storage::new_connection_id());
    }
    let records = storage
        .connection_manifest()?
        .map(|m| m.connections)
        .unwrap_or_default();
    if config.label.is_none() {
        let base = config.provider.clone();
        let mut label = base.clone();
        let mut suffix = 2;
        while records.iter().any(|r| {
            r.config["label"]
                .as_str()
                .is_some_and(|existing| existing.eq_ignore_ascii_case(&label))
        }) {
            label = format!("{base} {suffix}");
            suffix += 1;
        }
        config.label = Some(label);
    }
    config.label = config.label.map(|label| label.trim().to_owned());
    if records.iter().any(|r| {
        Some(&r.id) != config.connection_id.as_ref()
            && r.config["label"]
                .as_str()
                .zip(config.label.as_deref())
                .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    }) {
        return Err("native.ai.connection.labelInvalid".into());
    }
    if config.label.as_ref().is_some_and(|label| {
        label.trim().is_empty() || label.len() > 256 || label.chars().any(char::is_control)
    }) {
        return Err("native.ai.connection.labelInvalid".into());
    }
    if let Some(endpoint) = &config.endpoint {
        validate_http_consent(&config, endpoint, true)?;
    }
    Ok((config, replacing))
}
#[tauri::command]
pub async fn ai_rename_connection(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    connection_id: String,
    label: String,
) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        mutate_connection(&app, window.label(), &scope, |storage| {
            storage.rename_connection(&OsKeys(app.clone()), &connection_id, &label)?;
            record_status(
                storage,
                &app,
                &storage.connection_record(&connection_id)?,
                &scope,
            )
        })
    })
    .await
    .map_err(|_| KEY_ERROR.to_owned())?
}
fn conversation_status(
    storage: &Storage,
    app: &tauri::AppHandle,
    scope: &str,
    conversation: &str,
) -> Result<Status, String> {
    let record = require_conversation(storage, conversation)?;
    let effective = match model::effective_record(storage, Some(conversation)) {
        Ok(Some(record)) => record,
        Ok(None) => {
            return model::unavailable_conversation_status(storage, Some(conversation), None);
        }
        Err(reason) => {
            return model::unavailable_conversation_status(
                storage,
                Some(conversation),
                Some(reason),
            );
        }
    };
    let config: Config = serde_json::from_value(effective.config.clone()).map_err(|_| KEY_ERROR)?;
    let status = record_status(storage, app, &effective, scope)?;
    Ok(model::conversation_status(
        storage, &config, status, &record,
    ))
}
fn persist_conversation_preferences<T>(
    app: &tauri::AppHandle,
    window: &str,
    authorization: &crate::workspaces::AuthorizationSession,
    operation: impl FnOnce(&Storage) -> Result<T, String>,
) -> Result<T, String> {
    crate::workspaces::with_retained_session(app, window, authorization, |location| {
        let storage = unrecovered_storage(app, location)?;
        let _preferences = storage.lock_preferences()?;
        operation(&storage)
    })
}

#[tauri::command]
pub async fn ai_select_conversation_model(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    conversation: String,
    model: Option<String>,
    connection_id: Option<String>,
) -> Result<Status, String> {
    let authorization =
        crate::workspaces::storage_authorization_session(&app, window.label(), &scope)?;
    tauri::async_runtime::spawn_blocking(move || {
        persist_conversation_preferences(&app, window.label(), &authorization, |storage| {
            require_conversation(storage, &conversation)?;
            let connection = if model.is_some() {
                Some(load_conversation(storage, &app, &conversation)?)
            } else {
                None
            };
            let target = match model {
                Some(model) => Some(model::ModelOverride {
                    connection_id: connection_id.ok_or("native.ai.model.selectionChanged")?,
                    model,
                }),
                None => None,
            };
            model::select_conversation_model(storage, connection.as_ref(), &conversation, target)?;
            conversation_status(storage, &app, &scope, &conversation)
        })
    })
    .await
    .map_err(|_| KEY_ERROR.to_owned())?
}
#[tauri::command]
pub async fn ai_select_conversation_thinking(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    conversation: String,
    thinking: Option<String>,
    expected: model::ModelOverride,
) -> Result<Status, String> {
    let authorization =
        crate::workspaces::storage_authorization_session(&app, window.label(), &scope)?;
    tauri::async_runtime::spawn_blocking(move || {
        persist_conversation_preferences(&app, window.label(), &authorization, |storage| {
            require_conversation(storage, &conversation)?;
            let connection = load_conversation(storage, &app, &conversation)?;
            model::select_conversation_thinking(
                storage,
                &connection,
                &conversation,
                thinking,
                &expected,
            )?;
            conversation_status(storage, &app, &scope, &conversation)
        })
    })
    .await
    .map_err(|_| KEY_ERROR.to_owned())?
}
fn has_conflict(storage: &Storage, id: &str) -> Result<bool, String> {
    Ok(storage
        .conflicting_connection_publication()?
        .is_some_and(|pending| pending.id == id))
}

#[derive(Clone, Copy)]
pub(super) enum CatalogRead {
    Optional,
    Strict,
    Repair,
}

pub(super) fn read(
    storage: &Storage,
    keys: &impl KeyStore,
    id: Option<&str>,
) -> Result<Connection, String> {
    read_with_catalog(storage, keys, id, CatalogRead::Optional)
}

pub(super) fn read_with_catalog(
    storage: &Storage,
    keys: &impl KeyStore,
    id: Option<&str>,
    mode: CatalogRead,
) -> Result<Connection, String> {
    if let Some(id) = id
        && has_conflict(storage, id)?
    {
        return Err("native.ai.storage.publicationConflict".into());
    }
    let bytes = match id {
        Some(id) => storage.load_connection(keys, id)?,
        None => storage.load(keys)?,
    }
    .ok_or("native.ai.access.required")?;
    let connection = decode(storage, &bytes, mode)?;
    if id.is_none()
        && let Some(id) = &connection.config.connection_id
        && has_conflict(storage, id)?
    {
        return Err("native.ai.storage.publicationConflict".into());
    }
    Ok(connection)
}

pub(super) fn decode(
    storage: &Storage,
    bytes: &[u8],
    mode: CatalogRead,
) -> Result<Connection, String> {
    let mut connection = decode_connection(bytes)?;
    if let Some(key) = &connection.catalog_key {
        let id = connection
            .config
            .connection_id
            .as_deref()
            .ok_or(KEY_ERROR)?;
        let cached = storage.load_connection_catalog(id, key).and_then(|bytes| {
            bytes
                .map(|bytes| {
                    serde_json::from_slice(&bytes).map_err(|_| "native.ai.storage.invalid".into())
                })
                .transpose()
        });
        connection.catalog = match (mode, cached) {
            (CatalogRead::Optional, Err(_)) => None,
            (CatalogRead::Repair, Err(error)) if error == "native.ai.storage.invalid" => None,
            (_, result) => result?,
        };
    }
    Ok(connection)
}

pub(super) fn write_catalog(storage: &Storage, connection: &Connection) -> Result<(), String> {
    if let Some(catalog) = &connection.catalog {
        storage.save_connection_catalog(
            connection
                .config
                .connection_id
                .as_deref()
                .ok_or(KEY_ERROR)?,
            connection.catalog_key.as_ref().ok_or(KEY_ERROR)?,
            &serde_json::to_vec(catalog).map_err(|_| KEY_ERROR)?,
        )?;
    }
    Ok(())
}

// The inline copy stays authoritative until its replacement has been verified.
pub(super) fn migrate_catalog(
    storage: &Storage,
    connection: &mut Connection,
) -> Result<(), String> {
    connection.catalog_key = Some(CatalogKey::new()?);
    write_catalog(storage, connection)
}

pub(super) fn save(
    storage: &Storage,
    keys: &impl KeyStore,
    state: &Ai,
    scope: &str,
    connection: &mut Connection,
    replacing: bool,
) -> Result<(), String> {
    connection.catalog_key = Some(CatalogKey::new()?);
    let id = connection
        .config
        .connection_id
        .as_deref()
        .ok_or(KEY_ERROR)?;
    storage.save_connection(
        keys,
        id,
        serde_json::to_value(&connection.config).map_err(|_| KEY_ERROR)?,
        &connection.encoded()?,
        replacing,
    )?;
    state.clear_rejected(scope, Some(id))?;
    cache_after_setup(storage, connection);
    Ok(())
}

pub(super) fn cache_after_setup(storage: &Storage, connection: &mut Connection) {
    // The credentials are already published. Report an unknown catalog, not a failed sign-in.
    if write_catalog(storage, connection).is_err() {
        connection.catalog = None;
    }
}
