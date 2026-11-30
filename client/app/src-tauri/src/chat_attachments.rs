use serde::{Deserialize, Serialize};
use situate_core::{attachment::AttachmentRef, conversation_runtime::ContentReference};
#[cfg(desktop)]
use std::path::{Path, PathBuf};

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSelection {
    attachments: Vec<AttachmentRef>,
    references: Vec<ContentReference>,
    failed: bool,
}

#[cfg(desktop)]
fn selected_path(root: &Path, path: &Path) -> Result<(PathBuf, Option<String>), String> {
    let canonical = path.canonicalize().map_err(|_| "chat.attachmentFailed")?;
    if !canonical.is_file() {
        return Err("chat.attachmentFailed".into());
    }
    let relative = canonical
        .strip_prefix(root)
        .ok()
        .map(|relative| {
            relative
                .iter()
                .map(|part| part.to_str())
                .collect::<Option<Vec<_>>>()
                .filter(|parts| !parts.is_empty())
                .map(|parts| parts.join("/"))
                .ok_or("chat.attachmentFailed")
        })
        .transpose()?;
    Ok((canonical, relative))
}

#[tauri::command]
pub async fn ai_attachment_pick(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
) -> Result<FileSelection, String> {
    #[cfg(mobile)]
    {
        let _ = (app, window, scope);
        Err("chat.attachmentFailed".into())
    }
    #[cfg(desktop)]
    {
        let authorization = crate::workspaces::authorization_session(&app, window.label(), &scope)?;
        let Some(files) = rfd::AsyncFileDialog::new()
            .set_parent(&window)
            .pick_files()
            .await
        else {
            return Ok(FileSelection::default());
        };
        let paths = files.iter().map(|file| file.path().to_path_buf()).collect();
        select_files(app, window, authorization, paths).await
    }
}

#[cfg(desktop)]
async fn select_files(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    authorization: crate::workspaces::AuthorizationSession,
    paths: Vec<PathBuf>,
) -> Result<FileSelection, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::workspaces::with_authorization_session(
            &app,
            window.label(),
            &authorization,
            |location| {
                let root = crate::files::local_root(&app, location)?
                    .ok_or("native.files.workspace.folderUnavailable")?;
                let root = root
                    .canonicalize()
                    .map_err(|_| "native.files.workspace.folderUnavailable")?;
                let mut selection = FileSelection::default();
                for path in paths {
                    let result = selected_path(&root, &path).and_then(|(path, relative)| {
                        if let Some(relative) = relative {
                            let reference = crate::files::with_content_store(
                                &app,
                                &authorization.file_context(),
                                |store| {
                                    store
                                        .capture_reference(&location.id, &relative, None)
                                        .map_err(|error| error.to_string())
                                },
                            )?;
                            selection.references.push(reference);
                        } else {
                            let storage = crate::ai::unrecovered_storage(&app, location)?;
                            selection
                                .attachments
                                .push(storage.put_path_attachment(&path)?);
                        }
                        Ok(())
                    });
                    selection.failed |= result.is_err();
                }
                Ok(selection)
            },
        )
    })
    .await
    .map_err(|_| "chat.attachmentFailed".to_owned())?
}

#[tauri::command]
pub async fn ai_attachment_drop(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    drop_id: String,
) -> Result<FileSelection, String> {
    #[cfg(target_os = "macos")]
    {
        use tauri::Manager;

        let drop = app
            .state::<FileDrops>()
            .take(window.label(), &scope, &drop_id)?;
        select_files(app, window, drop.session, drop.paths).await
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, window, scope, drop_id);
        Err("chat.attachmentFailed".into())
    }
}

#[cfg(target_os = "macos")]
pub(crate) use native_drop::{FileDrops, file_dropped, forget_window};

#[cfg(target_os = "macos")]
mod native_drop {
    use crate::workspaces::{AuthorizationSession, file_drop_session};
    use serde::Serialize;
    use std::{
        collections::HashMap,
        path::PathBuf,
        sync::Mutex,
        time::{Duration, Instant},
    };
    use tauri::{Emitter, Manager};
    use uuid::Uuid;

    pub(super) struct PendingDrop {
        id: Uuid,
        scope: String,
        expires: Instant,
        pub(super) session: AuthorizationSession,
        pub(super) paths: Vec<PathBuf>,
    }

    #[derive(Default)]
    pub(crate) struct FileDrops(Mutex<HashMap<String, PendingDrop>>);

    impl FileDrops {
        pub(super) fn take(
            &self,
            window: &str,
            scope: &str,
            id: &str,
        ) -> Result<PendingDrop, String> {
            let invalid = || "chat.attachmentFailed".to_owned();
            let id = Uuid::parse_str(id).map_err(|_| invalid())?;
            let mut pending = self.0.lock().map_err(|_| invalid())?;
            if !pending.get(window).is_some_and(|drop| {
                drop.id == id && drop.scope == scope && drop.expires > Instant::now()
            }) {
                return Err(invalid());
            }
            pending.remove(window).ok_or_else(invalid)
        }
    }

    #[derive(Clone, Serialize)]
    struct FileDrop {
        id: Uuid,
        x: f64,
        y: f64,
    }

    pub(crate) fn file_dropped(window: &tauri::WebviewWindow, paths: Vec<PathBuf>, x: f64, y: f64) {
        let app = window.app_handle();
        let Some(session) = file_drop_session(app, window.label()) else {
            return;
        };
        let (location, _) = session.file_context();
        let id = Uuid::new_v4();
        let state = app.state::<FileDrops>();
        let Ok(mut pending) = state.0.lock() else {
            return;
        };
        pending.insert(
            window.label().to_owned(),
            PendingDrop {
                id,
                scope: location.id,
                expires: Instant::now() + Duration::from_secs(30),
                session,
                paths,
            },
        );
        drop(pending);
        let _ = window.emit_to(window.label(), "chat-file-drop", FileDrop { id, x, y });
    }

    pub(crate) fn forget_window(app: &tauri::AppHandle, window: &str) {
        let state = app.state::<FileDrops>();
        if let Ok(mut pending) = state.0.lock() {
            pending.remove(window);
        }
    }

    #[cfg(test)]
    #[test]
    fn a_drop_is_redeemable_only_once_by_its_window_and_workspace() {
        let state = FileDrops::default();
        let id = Uuid::new_v4();
        let paths = vec![PathBuf::from("/synthetic/report.pdf")];
        state.0.lock().unwrap().insert(
            "owner".into(),
            PendingDrop {
                id,
                scope: "authorization-test".into(),
                expires: Instant::now() + Duration::from_secs(30),
                session: AuthorizationSession::for_test(),
                paths: paths.clone(),
            },
        );
        let id = id.to_string();
        assert!(
            state
                .take("owner", "authorization-test", &Uuid::nil().to_string())
                .is_err()
        );
        assert!(state.take("other", "authorization-test", &id).is_err());
        assert!(state.take("owner", "other", &id).is_err());
        assert_eq!(
            state
                .take("owner", "authorization-test", &id)
                .unwrap()
                .paths,
            paths
        );
        assert!(state.take("owner", "authorization-test", &id).is_err());
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum PreviewTarget {
    Attachment { id: String },
    TextAttachment { id: String },
    Reference { reference: ContentReference },
}

#[tauri::command]
pub async fn ai_attachment_preview(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    target: PreviewTarget,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::workspaces::with_open_storage(&app, window.label(), &scope, |location| {
            let bytes = match target {
                PreviewTarget::Attachment { id } => {
                    let storage = crate::ai::local_storage(&app, location)?;
                    let (reference, bytes) = storage.read_attachment(&id)?;
                    if situate_core::attachment::is_path_attachment(&reference, &bytes) {
                        crate::ai::unrecovered_storage(&app, location)?
                            .read_path_attachment_preview(&reference)?
                    } else {
                        bytes
                    }
                }
                PreviewTarget::TextAttachment { id } => {
                    let storage = crate::ai::local_storage(&app, location)?;
                    let (reference, bytes) = storage.read_attachment(&id)?;
                    return text_attachment_preview(&reference, bytes);
                }
                PreviewTarget::Reference { reference } => {
                    if reference.workspace_id() != scope || !reference.validate() {
                        return Err("native.content.reference.invalid".into());
                    }
                    let session = crate::workspaces::file_session(&app, window.label(), &scope)?;
                    crate::files::with_content_store(&app, &session, |store| match &reference {
                        ContentReference::Live { .. } => {
                            let path = store
                                .resolve_reference_path(&reference)
                                .map_err(|error| error.to_string())?
                                .ok_or("references.unavailable")?;
                            let root = crate::files::local_root(&app, location)?
                                .ok_or("references.unavailable")?;
                            crate::files::read_local(&root, &path)
                        }
                        ContentReference::Historical { path, revision, .. } => store
                            .read_revision_bounded(
                                path,
                                revision,
                                situate_core::attachment::MAX_ATTACHMENT_BYTES as u64,
                            )
                            .map_err(|error| error.to_string()),
                    })?
                }
            };
            crate::files::image_bytes(&bytes)
        })
    })
    .await
    .map_err(|_| "chat.attachmentUnavailable".to_owned())?
}

fn text_attachment_preview(
    reference: &situate_core::attachment::AttachmentRef,
    bytes: Vec<u8>,
) -> Result<String, String> {
    if reference.mime_type != "text/plain"
        || situate_core::attachment::is_path_attachment(reference, &bytes)
    {
        return Ok(String::new());
    }
    String::from_utf8(bytes).map_err(|_| "chat.attachmentEncoding".into())
}

#[cfg(all(test, desktop))]
mod tests {
    use super::*;

    #[test]
    fn text_preview_reads_the_saved_text_but_not_an_external_path_placeholder() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let device = root.join("device");
        std::fs::create_dir_all(workspace.join(".situate")).unwrap();
        std::fs::create_dir(&device).unwrap();
        let storage = situate_core::ai_storage::Storage::open(&workspace, "workspace")
            .unwrap()
            .with_device_store(&device)
            .unwrap();
        let attachment = storage
            .put_attachment("text/plain", "Inbox item", b"Exact text <context>\n")
            .unwrap();
        let external = storage
            .put_path_attachment(&root.join("outside.pdf"))
            .unwrap();
        let (attachment, bytes) = storage.read_attachment(&attachment.id).unwrap();
        assert_eq!(
            text_attachment_preview(&attachment, bytes).unwrap(),
            "Exact text <context>\n"
        );
        let (external, bytes) = storage.read_attachment(&external.id).unwrap();
        assert_eq!(text_attachment_preview(&external, bytes).unwrap(), "");
    }

    #[test]
    fn separates_workspace_paths_and_unfiltered_external_files() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().canonicalize().unwrap().join("workspace");
        std::fs::create_dir(&root).unwrap();
        let inside = root.join("report.xlsx");
        let outside = root.with_file_name("workspace-copy.dat");
        std::fs::write(&inside, [0, 255]).unwrap();
        std::fs::write(&outside, []).unwrap();
        assert_eq!(
            selected_path(&root, &inside).unwrap().1.as_deref(),
            Some("report.xlsx")
        );
        assert_eq!(selected_path(&root, &outside).unwrap(), (outside, None));
        assert!(selected_path(&root, &root).is_err());
    }
}
