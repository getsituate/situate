use super::connections::CatalogRead;
use super::*;
use crate::workspaces::{AuthorizationSession, with_authorization_session};
use situate_core::ai_storage::connections::Record;
use std::collections::HashSet;

const ERROR: &str = "native.ai.catalog.unavailable";
const PAGE_BYTES: usize = 2 * 1024 * 1024;
const TOTAL_BYTES: usize = 8 * 1024 * 1024;
const MAX_MODELS: usize = 2000;
const MAX_PAGES: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Account,
    Provider,
    Static,
    Manual,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub source: Source,
    pub models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selectable: Vec<DiscoveredModel>,
}
impl Default for Catalog {
    fn default() -> Self {
        Self {
            source: Source::Unknown,
            models: vec![],
            checked_at: None,
            selectable: vec![],
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thinking_levels: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reasoning_none: bool,
    pub context_window: u32,
    pub max_tokens: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub image_input: bool,
}

impl DiscoveredModel {
    pub(super) fn minimum_thinking(&self, config: &Config) -> &str {
        if self.reasoning_none || config.provider == "anthropic" {
            return "off";
        }
        self.thinking_levels
            .first()
            .map(String::as_str)
            .unwrap_or("off")
    }

    pub(super) fn supports_thinking(&self, level: &str) -> bool {
        level == "off" || self.thinking_levels.iter().any(|known| known == level)
    }
    pub(super) fn descriptor(&self, config: &Config) -> Option<Value> {
        if config.endpoint.is_some()
            || (config.auth == Some(AuthKind::Oauth) && config.provider != "openai")
        {
            return None;
        }
        let (api, base) = match config.provider.as_str() {
            "openai" => ("openai-responses", "https://api.openai.com/v1"),
            "anthropic" => ("anthropic-messages", "https://api.anthropic.com"),
            "openrouter" => ("openai-completions", "https://openrouter.ai/api/v1"),
            _ => return None,
        };
        let input = if self.image_input {
            vec!["text", "image"]
        } else {
            vec!["text"]
        };
        let mut descriptor = serde_json::json!({
            "id":self.id,"name":self.name.as_deref().unwrap_or(&self.id),"provider":config.provider,"type":"chat",
            "api":api,"baseUrl":base,"input":input,"reasoning":!self.thinking_levels.is_empty(),
            "contextWindow":self.context_window,"maxTokens":self.max_tokens,
            "compat":{"supportsStore":false,"supportsDeveloperRole":false,
                "supportsReasoningEffort":false,"supportsUsageInStreaming":false,
                "maxTokensField":"max_tokens"}
        });
        if config.auth == Some(AuthKind::Oauth) {
            descriptor["compat"]["supportsMaxOutputTokens"] = serde_json::json!(false);
            descriptor["compat"]["requiresDeveloperRole"] = serde_json::json!(true);
        }
        if !self.thinking_levels.is_empty() {
            match config.provider.as_str() {
                "anthropic" => {
                    descriptor["compat"]["forceAdaptiveThinking"] = serde_json::json!(true);
                    if self.id == "claude-sonnet-5-5" {
                        descriptor["compat"]["supportsMidConvoEffort"] = serde_json::json!(true);
                    }
                }
                "openai" | "openrouter" if self.reasoning_none => {
                    descriptor["thinkingLevelMap"]["off"] = serde_json::json!("none");
                }
                _ => descriptor["thinkingLevelMap"]["off"] = Value::Null,
            }
        }
        if config.provider == "openrouter" {
            descriptor["compat"]["openRouterRouting"] =
                serde_json::json!({"require_parameters":true});
        }
        Some(descriptor)
    }
}

impl Catalog {
    pub(super) fn selectable(&self, config: &Config, id: &str) -> Option<DiscoveredModel> {
        if !matches!(self.source, Source::Account | Source::Provider)
            || !self.models.iter().any(|model| model == id)
        {
            return None;
        }
        self.selectable
            .iter()
            .find(|model| model.id == id && model.descriptor(config).is_some())
            .cloned()
    }
    #[cfg(test)]
    pub(super) fn static_models(config: &Config) -> Self {
        let inventory: Value = serde_json::from_str(CATALOG).expect("bundled catalog");
        let models = inventory["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["id"] == config.provider)
            .and_then(|p| p["models"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|m| m["id"].as_str())
            .map(str::to_owned)
            .collect();
        Self {
            source: Source::Provider,
            models,
            checked_at: None,
            selectable: vec![],
        }
    }
    pub(super) fn admits_selection(&self, config: &Config, model: &str) -> Result<(), String> {
        match self.source {
            Source::Manual if config.provider == "custom" => Ok(()),
            Source::Account | Source::Provider if self.models.iter().any(|id| id == model) => {
                Ok(())
            }
            _ => Err("native.ai.model.savedUnavailable".into()),
        }
    }
    pub(super) fn admits(&self, model: &str) -> Result<(), String> {
        if self.source == Source::Account && !self.models.iter().any(|id| id == model) {
            return Err("native.ai.model.savedUnavailable".into());
        }
        Ok(())
    }
}
pub(super) fn catalog(connection: &Connection) -> Catalog {
    let mut catalog = observed(connection);
    super::models_dev::qualify(&connection.config, &mut catalog);
    catalog
}

pub(super) fn observed(connection: &Connection) -> Catalog {
    match &connection.catalog {
        Some(catalog) if catalog.source == Source::Static => Catalog {
            checked_at: catalog.checked_at,
            ..Catalog::default()
        },
        catalog => catalog.clone().unwrap_or_default(),
    }
}
#[path = "ai_model_sources.rs"]
mod sources;
use sources::fetch;
#[cfg(test)]
use sources::{Protocol, Request, collect, observe, request, strategy};

pub(super) fn fetch_for_app(app: &tauri::AppHandle, connection: &Connection) -> Catalog {
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_secs(30), async {
            if request_local_network_permission(app, &connection.config)
                .await
                .is_err()
            {
                return Catalog::default();
            }
            fetch(connection).await
        })
        .await
        .unwrap_or_default()
    })
}
const REFRESH_INTERVAL: u64 = 24 * 60 * 60;

pub(super) fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn due(catalog: &Catalog, now: u64) -> bool {
    catalog.checked_at.is_none_or(|checked| {
        now.checked_sub(checked)
            .is_none_or(|age| age >= REFRESH_INTERVAL)
    })
}

fn checked(mut observed: Catalog) -> Result<Catalog, String> {
    let checked_at = Some(unix_seconds());
    observed.checked_at = checked_at;
    if serde_json::to_vec(&observed).map_err(|_| KEY_ERROR)?.len()
        > situate_core::ai_storage::connections::CATALOG_BYTES
    {
        return Ok(Catalog {
            checked_at,
            ..Catalog::default()
        });
    }
    Ok(observed)
}

pub(super) fn attach(connection: &mut Connection, observed: Catalog) -> Result<(), String> {
    connection.catalog = Some(checked(observed)?);
    Ok(())
}
pub(super) fn status(
    storage: &Storage,
    connection: &Connection,
    access: ConnectionAccess,
) -> Status {
    let mut status = model::status(storage, &connection.config);
    access.decision(connection).apply(&mut status);
    status.catalog = catalog(connection);
    model::resolve_status(storage, &connection.config, status)
}
pub(super) fn ensure_unchanged(
    storage: &Storage,
    expected: &situate_core::ai_storage::connections::Record,
) -> Result<(), String> {
    if storage.connection_record(&expected.id).as_ref() != Ok(expected) {
        return Err("native.ai.catalog.connectionChanged".into());
    }
    Ok(())
}
fn capture_record(
    storage: &Storage,
    connection: &Connection,
) -> Result<situate_core::ai_storage::connections::Record, String> {
    let record = storage.connection_record(
        connection
            .config
            .connection_id
            .as_deref()
            .ok_or(KEY_ERROR)?,
    )?;
    if record.config != serde_json::to_value(&connection.config).map_err(|_| KEY_ERROR)? {
        return Err("native.ai.catalog.connectionChanged".into());
    }
    Ok(record)
}
pub(super) fn finish_setup(
    storage: &Storage,
    app: &tauri::AppHandle,
    connection: &mut Connection,
) -> Result<Status, String> {
    let expected = capture_record(storage, connection)?;
    let observed = fetch_for_app(app, connection);
    complete_login(storage, &expected, connection, observed)
}

fn complete_login(
    storage: &Storage,
    expected: &Record,
    connection: &mut Connection,
    observed: Catalog,
) -> Result<Status, String> {
    // Setup holds the credential lock. The old account's cache need not be readable.
    ensure_unchanged(storage, expected)?;
    attach(connection, observed)?;
    connections::cache_after_setup(storage, connection);
    Ok(setup_status(storage, connection))
}

pub(super) fn setup_status(storage: &Storage, connection: &Connection) -> Status {
    let initialized = model::initialize(storage, &connection.config, &catalog(connection));
    let mut result = status(storage, connection, ConnectionAccess::default());
    if let Err(reason) = initialized {
        result.model_error = Some(reason);
    }
    result
}
#[tauri::command]
pub async fn ai_check_model_catalog(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    connection_id: String,
) {
    let window = window.label().to_owned();
    let Ok(session) = crate::workspaces::authorization_session_async(&app, &window, &scope).await
    else {
        return;
    };
    super::models_dev::refresh(&app);
    schedule_check(app, window, scope, session, connection_id);
}

pub(super) fn check_after_renewal(context: &conversations::Context, connection: &Connection) {
    if let Some(id) = &connection.config.connection_id
        && due(&observed(connection), unix_seconds())
    {
        schedule_check(
            context.app.clone(),
            context.window.clone(),
            context.scope.clone(),
            context.authorization.clone(),
            id.clone(),
        );
    }
}

fn schedule_check(
    app: tauri::AppHandle,
    window: String,
    scope: String,
    session: AuthorizationSession,
    connection_id: String,
) {
    tauri::async_runtime::spawn_blocking(move || {
        let _ = refresh_catalog(&app, &window, &session, &scope, Some(&connection_id), false);
    });
}

type RefreshGate = std::sync::Mutex<()>;
pub(super) type RefreshGates = HashMap<(String, String), std::sync::Weak<RefreshGate>>;

fn refresh_gate(state: &Ai, scope: &str, id: &str) -> Result<std::sync::Arc<RefreshGate>, String> {
    let mut pending = state.catalog_refreshes.lock().map_err(|_| ERROR)?;
    pending.retain(|_, gate| gate.strong_count() > 0);
    let slot = pending.entry((scope.into(), id.into())).or_default();
    let gate = slot.upgrade().unwrap_or_default();
    *slot = std::sync::Arc::downgrade(&gate);
    Ok(gate)
}

#[derive(Debug, PartialEq)]
enum RefreshResult {
    Changed,
    Unchanged,
    Failed,
}

fn persist_refresh(
    storage: &Storage,
    keys: &impl KeyStore,
    record: &Record,
    connection: &mut Connection,
    observed: Catalog,
) -> Result<RefreshResult, String> {
    ensure_unchanged(storage, record)?;
    let observed = checked(observed)?;
    let failed = observed.source == Source::Unknown;
    let snapshot = if connection.catalog_key.is_none() {
        Some(credential_snapshot(storage, connection, keys)?)
    } else {
        let mode = if observed.source != Source::Unknown && connection.catalog.is_none() {
            CatalogRead::Repair
        } else {
            CatalogRead::Strict
        };
        if &connections::read_with_catalog(storage, keys, Some(&record.id), mode)? != connection {
            return Err("native.ai.catalog.connectionChanged".into());
        }
        None
    };
    let previous = self::observed(connection);
    if failed {
        connection.catalog.get_or_insert_default().checked_at = observed.checked_at;
    } else {
        connection.catalog = Some(observed);
    }
    if let Some(snapshot) = snapshot {
        connections::migrate_catalog(storage, connection)?;
        save_rotated_credentials(storage, keys, &snapshot, &connection.encoded()?)?;
    } else {
        connections::write_catalog(storage, connection)?;
    }
    model::initialize(storage, &connection.config, &catalog(connection))?;
    let saved = self::observed(connection);
    let changed = saved.source != previous.source
        || saved.models != previous.models
        || saved.selectable != previous.selectable;
    Ok(if failed {
        RefreshResult::Failed
    } else if changed {
        RefreshResult::Changed
    } else {
        RefreshResult::Unchanged
    })
}

fn refresh_catalog(
    app: &tauri::AppHandle,
    window: &str,
    session: &AuthorizationSession,
    scope: &str,
    connection_id: Option<&str>,
    manual: bool,
) -> Result<Option<Status>, String> {
    let state = app.state::<Ai>();
    let selected;
    let id = match connection_id {
        Some(id) => id,
        None => {
            selected = with_authorization_session(app, window, session, |location| {
                credential_storage(app, location)?
                    .selected_connection()?
                    .ok_or("native.ai.access.required".into())
            })?;
            &selected.id
        }
    };
    // Never wait for catalog I/O while holding a workspace or credential lock.
    let catalog_gate = refresh_gate(&state, scope, id)?;
    let _refresh = if manual {
        catalog_gate.lock().map_err(|_| ERROR)?
    } else {
        let Ok(guard) = catalog_gate.try_lock() else {
            return Ok(None);
        };
        guard
    };
    let connection_id = Some(id);
    let keys = OsKeys(app.clone());
    let token = CancellationToken::new();
    let gate = || tauri::async_runtime::block_on(state.credential_guard(scope, &token));
    let (permit, lock, snapshot) = {
        let permit = gate()?;
        let (storage, lock, connection) =
            with_authorization_session(app, window, session, |location| {
                let storage = credential_storage(app, location)?;
                let lock = storage.lock_credentials()?;
                storage.upgrade_connection_for_use(&keys, connection_id)?;
                let mode = if manual {
                    CatalogRead::Repair
                } else {
                    CatalogRead::Strict
                };
                let connection =
                    connections::read_with_catalog(&storage, &keys, connection_id, mode)?;
                connection.check_renewal()?;
                Ok((storage, lock, connection))
            })?;
        let expired = connection
            .oauth
            .as_ref()
            .is_some_and(|grant| grant.expired());
        model::validate_config(&connection.config)?;
        if !manual
            && (expired
                || state.admit_connection(scope, &connection).is_err()
                || !due(&observed(&connection), unix_seconds()))
        {
            return Ok(None);
        }
        let renewed = if expired {
            let context = conversations::Context::new(
                app.clone(),
                window.into(),
                scope.into(),
                session.clone(),
            );
            let diagnostic = crate::diagnostics::Operation::begin(
                app,
                window,
                scope,
                crate::diagnostics::OperationKind::OpenAiLogin,
                None,
            );
            let result = tauri::async_runtime::block_on(conversations::renew_for_catalog(
                app,
                window,
                session,
                &token,
                native_model::refresh(
                    &context,
                    storage,
                    connection,
                    token.clone(),
                    diagnostic.as_ref(),
                ),
            ));
            if let Some(operation) = diagnostic {
                operation.result(&result);
            }
            result
        } else {
            drop(storage);
            Ok(connection)
        };
        let snapshot = renewed.and_then(|connection| {
            if token.is_cancelled() {
                return Err("native.ai.response.stopped".into());
            }
            with_authorization_session(app, window, session, |location| {
                let storage = unrecovered_storage(app, location)?;
                let record = capture_record(&storage, &connection)?;
                Ok((record, connection))
            })
        });
        (permit, lock, snapshot)
    };
    native_model::publish_renewal(
        lock,
        || {
            drop(permit);
            let (record, mut connection) = snapshot?;
            let observed = fetch_for_app(app, &connection);
            let _gate = gate()?;
            with_authorization_session(app, window, session, |location| {
                let storage = storage(app, location)?;
                let _lock = storage.lock_credentials()?;
                let _preferences = storage.lock_preferences()?;
                let result = persist_refresh(&storage, &keys, &record, &mut connection, observed)?;
                if manual && result == RefreshResult::Failed {
                    return Err("ai.models.lookupFailed".into());
                }
                if !manual && result != RefreshResult::Changed {
                    return Ok(None);
                }
                state
                    .connection_status(&storage, scope, &connection)
                    .map(Some)
            })
        },
        |result| {
            // Preference initialization can fail after the catalog has been published.
            if !matches!(result, Ok(None)) {
                notify_models_changed(app, window, scope);
            }
        },
    )
}

#[tauri::command]
pub async fn ai_refresh_models(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    connection_id: Option<String>,
) -> Result<Status, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let session = crate::workspaces::authorization_session(&app, window.label(), &scope)?;
        refresh_catalog(
            &app,
            window.label(),
            &session,
            &scope,
            connection_id.as_deref(),
            true,
        )?
        .ok_or_else(|| ERROR.into())
    })
    .await
    .map_err(|_| KEY_ERROR.to_owned())?
}

#[cfg(test)]
#[path = "ai_discovery_tests.rs"]
mod tests;
