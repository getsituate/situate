use serde::Deserialize;
use situate_core::{
    content,
    conversation_runtime::{ContentReference, Runtime},
    first_day::{Action, FirstDay, Snapshot, Started, Suggestion},
};
use tauri::Emitter;
use uuid::Uuid;

const FAILED: &str = "native.onboarding.storage.failed";

async fn authorized<T: Send + 'static>(
    app: tauri::AppHandle,
    label: String,
    scope: String,
    saving_context: bool,
    operation: impl FnOnce(
        &tauri::AppHandle,
        &str,
        &crate::workspaces::AuthorizationSession,
        &situate_core::workspaces::Location,
    ) -> Result<T, String>
    + Send
    + 'static,
) -> Result<T, String> {
    if !cfg!(any(desktop, target_os = "ios")) {
        return Err("native.onboarding.storage.unsupported".into());
    }
    use crate::workspaces;
    let session = if saving_context {
        workspaces::storage_authorization_session(&app, &label, &scope)?
    } else {
        workspaces::authorization_session(&app, &label, &scope)?
    };
    tauri::async_runtime::spawn_blocking(move || {
        let write = |location: &situate_core::workspaces::Location| {
            if cfg!(target_os = "ios") && location.kind != "ios-documents" {
                return Err("native.onboarding.storage.unsupported".into());
            }
            operation(&app, &label, &session, location)
        };
        if saving_context {
            workspaces::with_retained_session(&app, &label, &session, write)
        } else {
            workspaces::with_authorization_session(&app, &label, &session, write)
        }
    })
    .await
    .map_err(|_| FAILED.to_owned())?
}

#[tauri::command]
pub(crate) async fn first_day_load(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
) -> Result<Snapshot, String> {
    authorized(
        app,
        window.label().to_owned(),
        scope,
        false,
        |app, label, session, location| {
            crate::ai_conversations::with_first_day_verification(
                app,
                label,
                session,
                location,
                |first_day, verified| first_day.load(verified),
            )
        },
    )
    .await
}

#[tauri::command]
pub(crate) async fn first_day_update(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    expected_revision: Option<Uuid>,
    action: Action,
) -> Result<Snapshot, String> {
    let saving_context = matches!(action, Action::Context { .. });
    authorized(
        app,
        window.label().to_owned(),
        scope,
        saving_context,
        move |app, label, session, location| {
            if !saving_context {
                crate::updates::ensure_mutation_admitted(app)?;
            }
            crate::ai_conversations::with_first_day_verification(
                app,
                label,
                session,
                location,
                |first_day, verified| first_day.update(expected_revision, action, verified),
            )
        },
    )
    .await
}

#[tauri::command]
pub(crate) async fn workspace_context_document(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
) -> Result<String, String> {
    #[cfg(target_os = "ios")]
    if scope.starts_with("ios:") {
        let label = window.label().to_owned();
        return tauri::async_runtime::spawn_blocking(move || {
            let session = crate::workspaces::storage_authorization_session(&app, &label, &scope)?;
            let provider = session.provider()?;
            crate::workspaces::with_retained_session(&app, &label, &session, |_| {
                crate::updates::ensure_mutation_admitted(&app)?;
                provider.with_provider(true, &[], |root, _| {
                    let id = situate_core::workspace_identity::admit(root).ok_or(FAILED)?;
                    let path = content::workspace_context_filename(&id);
                    let _ = provider.provider_identity.set(id);
                    Ok(path)
                })
            })
        })
        .await
        .map_err(|_| FAILED.to_owned())?;
    }
    authorized(
        app,
        window.label().to_owned(),
        scope,
        true,
        |app, _, session, location| {
            crate::updates::ensure_mutation_admitted(app)?;
            let (root, path, has_seed) = {
                let storage = crate::ai::local_storage(app, location)?;
                let root = crate::files::local_root(app, location)?.ok_or(FAILED)?;
                situate_core::workspace_identity::admit(&root).ok_or(FAILED)?;
                let path = content::workspace_context_path(&root).ok_or(FAILED)?;
                (root, path, FirstDay(&storage).has_workspace_context_seed()?)
            };
            if has_seed {
                crate::files::with_content_store(app, &session.file_context(), |store| {
                    let storage = situate_core::ai_storage::Storage::open(&root, &location.id)?;
                    FirstDay(&storage).migrate_workspace_context(&root, store)
                })?;
            }
            Ok(path)
        },
    )
    .await
}

#[tauri::command]
pub(crate) async fn first_day_has_tasks(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
) -> Result<Option<bool>, String> {
    authorized(
        app,
        window.label().to_owned(),
        scope,
        false,
        |app, _, _, location| match crate::files::local_root(app, location)? {
            Some(root) => {
                let _access = crate::files::CoordinatedAccess::begin(app, location)?;
                situate_core::content::has_saved_task(&root).map_err(|_| FAILED.into())
            }
            None => Ok(None),
        },
    )
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WorkspaceDocument {
    About,
    Method,
}

fn document_reference(
    app: &tauri::AppHandle,
    session: &crate::workspaces::AuthorizationSession,
    path: &str,
    expected_revision: Option<&str>,
) -> Result<Option<ContentReference>, String> {
    let Some(revision) = expected_revision else {
        return Ok(None);
    };
    crate::files::with_content_store(app, &session.file_context(), |store| {
        store
            .capture_reference(session.workspace_id(), path, Some(revision))
            .map(Some)
            .map_err(|error| error.to_string())
    })
}

#[tauri::command]
pub(crate) async fn workspace_context_chat_draft(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    document: WorkspaceDocument,
    expected_revision: Option<String>,
    title: String,
) -> Result<Uuid, String> {
    if title.trim().is_empty() || title.len() > 512 {
        return Err("native.ai.conversation.invalid".into());
    }
    let label = window.label().to_owned();
    let id = authorized(
        app.clone(),
        label.clone(),
        scope.clone(),
        false,
        move |app, _, session, location| {
            crate::updates::ensure_mutation_admitted(app)?;
            let root = crate::files::local_root(app, location)?.ok_or(FAILED)?;
            let path = match document {
                WorkspaceDocument::About => content::workspace_context_path(&root).ok_or(FAILED)?,
                WorkspaceDocument::Method => content::WORKING_METHOD_PATH.to_owned(),
            };
            let reference = document_reference(app, session, &path, expected_revision.as_deref())?;
            let storage = crate::ai::local_storage(app, location)?;
            let id = Uuid::new_v4();
            storage.create_conversation_with_draft(
                &id.to_string(),
                &title,
                String::new(),
                Runtime {
                    draft_references: reference.into_iter().collect(),
                    ..Default::default()
                },
                None,
                false,
            )?;
            Ok(id)
        },
    )
    .await?;
    let _ = app.emit_to(label, "ai-conversations-changed", scope);
    Ok(id)
}

#[tauri::command]
pub(crate) async fn first_day_start_suggestion(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    suggestion: Suggestion,
    title: String,
    prompt: String,
    expected_revision: Option<String>,
) -> Result<Started, String> {
    let label = window.label().to_owned();
    let started = authorized(
        app.clone(),
        label.clone(),
        scope.clone(),
        false,
        move |app, _, session, location| {
            crate::updates::ensure_mutation_admitted(app)?;
            let reference = if suggestion == Suggestion::WorkingMethod {
                document_reference(
                    app,
                    session,
                    content::WORKING_METHOD_PATH,
                    expected_revision.as_deref(),
                )?
            } else {
                None
            };
            let storage = crate::ai::local_storage(app, location)?;
            let first_day = FirstDay(&storage);
            first_day.start_suggestion_with_reference(suggestion, &title, prompt, reference)
        },
    )
    .await?;
    let _ = app.emit_to(label, "ai-conversations-changed", scope);
    Ok(started)
}
