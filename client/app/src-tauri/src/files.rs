#[cfg(feature = "native-smoke")]
#[path = "../tests/support/editor_smoke.rs"]
pub mod smoke;

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;

use crate::external_links::web_url as remote_url;
#[cfg(any(desktop, target_os = "ios"))]
use crate::sync_account::upload::PrepareError;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
#[path = "files_contract.rs"]
mod contracts;
use contracts::Choice;
#[cfg(any(target_os = "ios", test))]
mod provider;
#[path = "files_contract_reply.rs"]
mod replies;
use serde_json::{Value, json};
use situate_core::{
    content::{ContentStore, Draft, SaveOutcome, TextVersion, VersionChoice},
    metadata, rendering,
    workspaces::Location,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{Emitter, Manager};

#[derive(Default)]
pub struct Session {
    inner: Mutex<ContentSession>,
    plugin_check_root: Option<PathBuf>,
    pub detached: AtomicBool,
    pub close_ready: AtomicBool,
    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) sync_dirty: tokio::sync::Notify,
    #[cfg(any(desktop, target_os = "ios"))]
    pub(crate) checkpoint: Arc<tokio::sync::Notify>,
    #[cfg(any(desktop, target_os = "ios"))]
    pub(crate) foreground: Arc<tokio::sync::Notify>,
}
#[derive(Default)]
struct ContentSession {
    store: Option<ContentStore>,
    #[cfg(any(target_os = "ios", test))]
    provider_store: Option<ContentStore>,
    root: Option<PathBuf>,
    reviews: HashMap<String, ReviewInfo>,
    paused: Option<String>,
    pending_paths: HashSet<String>,
    revision: u64,
}

impl Session {
    pub(crate) fn for_plugin_check(root: &tempfile::TempDir) -> Self {
        Self {
            plugin_check_root: Some(root.path().to_owned()),
            ..Self::default()
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn idle_for_update(&self) -> bool {
        self.inner
            .try_lock()
            .is_ok_and(|content| ensure_secured(&content).is_ok())
    }
}

impl ContentSession {
    fn record_write(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

struct ReviewInfo {
    path: String,
    editor_revision: String,
    external_revision: String,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Operation {
    Snapshot,
    ReceivedDrafts,
    RecoverDraftCopy,
    Read,
    InspectTasks,
    CaptureReference,
    ResolveReference,
    Stage,
    Save,
    Resolve,
    Discard,
    Create,
    Mkdir,
    Rename,
    Copy,
    Delete,
    History,
    Revision,
    Restore,
    HistoricalCopy,
    Revert,
    OpenExternal,
    Resource,
    Export,
    Detach,
    QuitReady,
    CancelQuit,
}
#[derive(Debug)]
pub struct Request {
    workspace_id: String,
    plugin_id: Option<String>,
    operation: Operation,
    path: Option<String>,
    destination: Option<String>,
    href: Option<String>,
    text: Option<String>,
    base: Option<TextVersion>,
    token: Option<String>,
    choice: Option<Choice>,
    revision: Option<String>,
    expected_revision: Option<String>,
    reference: Option<situate_core::conversation_runtime::ContentReference>,
    render: bool,
    force: bool,
    confirm_id_change: bool,
    exact_path: bool,
    include_deleted: bool,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestFields {
    workspace_id: String,
    plugin_id: Option<String>,
    operation: Operation,
    path: Option<String>,
    destination: Option<String>,
    href: Option<String>,
    text: Option<String>,
    base: Option<TextVersion>,
    token: Option<String>,
    choice: Option<Choice>,
    revision: Option<String>,
    expected_revision: Option<String>,
    reference: Option<situate_core::conversation_runtime::ContentReference>,
    #[serde(default)]
    render: bool,
    #[serde(default)]
    force: bool,
    #[serde(default)]
    confirm_id_change: bool,
    #[serde(default)]
    exact_path: bool,
    #[serde(default)]
    include_deleted: bool,
}
impl From<RequestFields> for Request {
    fn from(value: RequestFields) -> Self {
        Self {
            workspace_id: value.workspace_id,
            plugin_id: value.plugin_id,
            operation: value.operation,
            path: value.path,
            destination: value.destination,
            href: value.href,
            text: value.text,
            base: value.base,
            token: value.token,
            choice: value.choice,
            revision: value.revision,
            expected_revision: value.expected_revision,
            reference: value.reference,
            render: value.render,
            force: value.force,
            confirm_id_change: value.confirm_id_change,
            exact_path: value.exact_path,
            include_deleted: value.include_deleted,
        }
    }
}
fn required<'a>(value: &'a Option<String>, message: &str) -> Result<&'a str, String> {
    value.as_deref().ok_or_else(|| message.to_owned())
}
fn err(e: impl std::fmt::Display) -> String {
    situate_core::messages::supplied(e, "native.files.operation.failed")
}

#[tauri::command]
pub async fn files_request(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    request: Request,
    diagnostic: Option<Value>,
    background_refresh: Option<bool>,
) -> Result<replies::Reply, String> {
    #[cfg(feature = "native-smoke")]
    let diagnostic_started = std::time::Instant::now();
    let diagnostic = crate::diagnostics::Operation::begin(
        &app,
        window.label(),
        &request.workspace_id,
        crate::diagnostics::OperationKind::File(request.operation.diagnostic_action()),
        diagnostic.and_then(crate::diagnostics::parse_context),
    );
    #[cfg(feature = "native-smoke")]
    crate::diagnostics::smoke::record_file_stage(
        crate::diagnostics::smoke::FileStage::DiagnosticStart,
        diagnostic_started.elapsed(),
    );
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = background_refresh;
    #[cfg(any(target_os = "macos", windows))]
    let _activity = request
        .operation
        .interrupts_idle(background_refresh == Some(true))
        .then(|| crate::updates::file_activity(&app));
    let result = execute_request(app.clone(), window, request).await;
    #[cfg(feature = "native-smoke")]
    let diagnostic_finished = std::time::Instant::now();
    if let Some(diagnostic) = diagnostic {
        let (outcome, error) = diagnostic_outcome(&result);
        diagnostic.finish(outcome, error);
    }
    #[cfg(feature = "native-smoke")]
    crate::diagnostics::smoke::record_file_stage(
        crate::diagnostics::smoke::FileStage::DiagnosticFinish,
        diagnostic_finished.elapsed(),
    );
    result
}

pub(crate) fn recorded_revision(
    root: &Path,
    session: &Session,
    path: &str,
    revision: &str,
) -> Result<Vec<u8>, String> {
    let content = session.inner.lock().map_err(err)?;
    require_active(session, &content)?;
    if let Some(store) = content.store.as_ref() {
        return store
            .read_revision_bounded(path, revision, 1_048_576)
            .map_err(err);
    }
    ContentStore::open_existing_history(root, &root.join(".situate"))
        .map_err(err)?
        .read_revision_bounded(path, revision, 1_048_576)
        .map_err(err)
}

pub(crate) fn recorded_changes_between(
    root: &Path,
    session: &Session,
    before: &str,
    after: &str,
) -> Result<Vec<situate_core::content::RevisionChange>, String> {
    let content = session.inner.lock().map_err(err)?;
    require_active(session, &content)?;
    if let Some(store) = content.store.as_ref() {
        return store.changes_between_revisions(before, after).map_err(err);
    }
    ContentStore::open_existing_history(root, &root.join(".situate"))
        .map_err(err)?
        .changes_between_revisions(before, after)
        .map_err(err)
}

fn diagnostic_outcome(
    result: &Result<replies::Reply, String>,
) -> (&'static str, Option<&'static str>) {
    use replies::Reply;
    match result {
        Err(_) => ("failure", Some("unknown")),
        Ok(Reply::Cancelled) => ("cancelled", None),
        Ok(
            Reply::Conflict { .. }
            | Reply::Changed { .. }
            | Reply::IdentityConfirmation
            | Reply::Deleted,
        ) => ("rejected", Some("conflict")),
        Ok(
            Reply::SavedHistoryFailed { .. }
            | Reply::SavedDraftCleanupFailed { .. }
            | Reply::PartialFailure { .. },
        ) => ("failure", Some("io")),
        Ok(_) => ("success", None),
    }
}

impl Operation {
    fn writes_content(self) -> bool {
        matches!(
            self,
            Self::Stage
                | Self::Save
                | Self::Resolve
                | Self::Discard
                | Self::Create
                | Self::Mkdir
                | Self::Rename
                | Self::Copy
                | Self::HistoricalCopy
                | Self::Delete
                | Self::Restore
                | Self::Revert
                | Self::RecoverDraftCopy
        )
    }

    #[cfg(any(target_os = "macos", windows))]
    fn interrupts_idle(self, background_refresh: bool) -> bool {
        match self {
            Self::QuitReady | Self::CancelQuit => false,
            Self::Snapshot | Self::Read | Self::ResolveReference | Self::Revision => {
                !background_refresh
            }
            _ => true,
        }
    }

    fn diagnostic_action(self) -> &'static str {
        match self {
            Self::Stage => "stage",
            Self::Save | Self::Resolve => "save",
            Self::Create | Self::Mkdir | Self::RecoverDraftCopy => "create",
            Self::Rename => "rename",
            Self::Copy | Self::HistoricalCopy | Self::Export => "copy",
            Self::Delete | Self::Discard => "delete",
            Self::History | Self::Revision => "history",
            Self::Restore | Self::Revert => "restore",
            Self::OpenExternal => "open",
            Self::Detach | Self::QuitReady => "close",
            Self::CancelQuit => "cancel",
            Self::Snapshot
            | Self::ReceivedDrafts
            | Self::Read
            | Self::InspectTasks
            | Self::CaptureReference
            | Self::ResolveReference
            | Self::Resource => "read",
        }
    }
}

async fn execute_request(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    request: Request,
) -> Result<replies::Reply, String> {
    #[cfg(feature = "native-smoke")]
    let authorization_started = std::time::Instant::now();
    let authorization = if matches!(
        request.operation,
        Operation::QuitReady | Operation::CancelQuit
    ) {
        None
    } else {
        Some(super::workspaces::control_authorization_session(
            &app,
            window.label(),
            &request.workspace_id,
        )?)
    };
    #[cfg(feature = "native-smoke")]
    crate::diagnostics::smoke::record_file_stage(
        crate::diagnostics::smoke::FileStage::Authorization,
        authorization_started.elapsed(),
    );
    #[cfg(feature = "native-smoke")]
    let queued = std::time::Instant::now();
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(feature = "native-smoke")]
        let started = std::time::Instant::now();
        #[cfg(feature = "native-smoke")]
        crate::diagnostics::smoke::record_file_stage(
            crate::diagnostics::smoke::FileStage::DispatchQueue,
            queued.elapsed(),
        );
        #[cfg(any(target_vendor = "apple", windows))]
        let persisted = request.operation.writes_content() && request.operation != Operation::Stage;
        let result = (|| {
            let operation = request.operation;
            let value = dispatch(&app, window.label(), request, authorization.as_ref())?;
            replies::Reply::validate(&operation, value)
        })();
        #[cfg(any(target_vendor = "apple", windows))]
        if persisted
            && matches!(
                &result,
                Ok(replies::Reply::Saved { .. } | replies::Reply::Ok { .. })
            )
            && let Some(session) = &authorization
        {
            session.note_sync_change();
        }
        #[cfg(feature = "native-smoke")]
        crate::diagnostics::smoke::record_file_stage(
            crate::diagnostics::smoke::FileStage::Execution,
            started.elapsed(),
        );
        result
    })
    .await
    .map_err(|_| "native.files.operation.failed".to_owned())?
}

fn dispatch(
    app: &tauri::AppHandle,
    window: &str,
    request: Request,
    authorization: Option<&crate::workspaces::AuthorizationSession>,
) -> Result<Value, String> {
    if request.operation == Operation::CancelQuit {
        return crate::lifecycle::cancel_quit(
            app,
            window,
            required(&request.token, "native.files.quit.tokenMissing")?,
        );
    }
    if request.operation == Operation::QuitReady {
        return crate::lifecycle::quit_ready(
            app,
            window,
            required(&request.token, "native.files.quit.tokenMissing")?,
        );
    }
    let authorization = authorization.ok_or("native.files.workspace.sessionRequired")?;
    let (location, session) = authorization.file_context();
    if session.detached.load(Ordering::Acquire) {
        return if request.operation == Operation::Detach {
            Ok(json!({"status":"ok"}))
        } else {
            Err("native.files.editor.closed".into())
        };
    }
    if request.operation == Operation::Export {
        return match export(
            app,
            &session,
            required(&request.text, "native.files.export.textMissing")?,
            request.path.as_deref().unwrap_or(""),
        )? {
            true => Ok(json!({"status":"ok"})),
            false => Ok(json!({"status":"cancelled"})),
        };
    }
    let mut content = session.inner.lock().map_err(err)?;
    require_active(&session, &content)?;
    if request.operation.writes_content() {
        content.record_write();
    }
    if let Some(plugin_id) = &request.plugin_id {
        let root = local_root(app, &location)?.ok_or("native.plugins.unavailable")?;
        let _coordination = CoordinatedAccess::begin(app, &location)?;
        return plugin_request(&root, plugin_id, &request, |target| {
            if remote_url(target).is_ok() {
                return open_external(app, &location, None, target);
            }
            #[cfg(desktop)]
            {
                launch_default(target.as_ref())
            }
            #[cfg(mobile)]
            {
                Err("native.files.provider.unavailableOnDevice".into())
            }
        });
    }
    if request.operation == Operation::Detach {
        prepare_close(&session, &content, request.force)?;
        return Ok(json!({"status":"ok"}));
    }
    #[cfg(target_os = "ios")]
    if location.kind == "ios-bookmark" && request.operation != Operation::OpenExternal {
        return provider::dispatch(
            app,
            &location,
            authorization.provider()?,
            &mut content,
            request,
        );
    }
    if matches!(
        location.kind.as_str(),
        "path" | "android-documents" | "ios-documents"
    ) && (matches!(
        request.operation,
        Operation::Stage | Operation::Save | Operation::Resolve
    ) || request.operation == Operation::Restore && request.text.is_some())
    {
        content
            .pending_paths
            .insert(required(&request.path, "native.files.choose")?.into());
    }
    let root = local_root(app, &location)?;
    let _coordination = CoordinatedAccess::begin(app, &location)?;
    if let Some(root) = &root {
        content.root = Some(root.clone());
        if content.store.is_none() {
            match ContentStore::open(root) {
                Ok(store) => content.store = Some(store),
                Err(error) if request.operation == Operation::Snapshot => {
                    let drafts = situate_core::content::read_recovery_drafts(root).map_err(err)?;
                    let entries = situate_core::content::list_content(root)
                        .map_err(err)?
                        .into_iter()
                        .map(|e| json!({"path":e.path,"isDirectory":e.is_directory}))
                        .collect::<Vec<_>>();
                    return Ok(
                        json!({"status":"ok", "snapshot":{"writable":false,"canExport":cfg!(desktop),"reason":error.to_string(),"entries":entries,"drafts":drafts}}),
                    );
                }
                Err(_) if request.operation == Operation::Discard => {
                    let path = required(&request.path, "native.files.draft.choose")?;
                    let discarded = situate_core::content::discard_recovery_draft(root, path);
                    let local = content.pending_paths.remove(path);
                    if discarded.is_err() && local {
                        return Ok(
                            json!({"status":"ok","message":"native.files.draft.cleanupFailed"}),
                        );
                    }
                    discarded.map_err(err)?;
                    return Ok(json!({"status":"ok"}));
                }
                Err(_)
                    if matches!(
                        request.operation,
                        Operation::Read
                            | Operation::InspectTasks
                            | Operation::Resource
                            | Operation::OpenExternal
                    ) => {}
                Err(error) => return Err(error.to_string()),
            }
        }
    }
    if request.operation == Operation::OpenExternal {
        if let Some(situate_core::conversation_runtime::ContentReference::Historical {
            path,
            revision,
            ..
        }) = &request.reference
        {
            #[cfg(desktop)]
            {
                let expires = open_historical_binary(
                    &app.state::<crate::document_original::Copies>(),
                    content
                        .store
                        .as_ref()
                        .ok_or("native.files.provider.readOnly")?,
                    path,
                    revision,
                    |path| situate_host::external::open(path.as_os_str()),
                )?;
                crate::document_original::expire_copy_at(app.clone(), expires);
                return Ok(json!({"status":"ok"}));
            }
            #[cfg(mobile)]
            {
                let _ = (path, revision);
                return Err("native.files.provider.unavailableOnDevice".into());
            }
        }
        let target = if let Some(reference) = &request.reference {
            external_reference_path(&location.id, content.store.as_ref(), reference)?
        } else {
            open_target(
                request.path.as_deref(),
                request.href.as_deref(),
                request.destination.as_deref(),
            )?
        };
        let target = if let Some(id) = target.strip_prefix("situate:") {
            resolve_identity(app, &location, &content, id)?
        } else {
            target
        };
        if remote_url(&target).is_err()
            && text_from_bytes(&read_bytes(
                app,
                &location,
                content.root.as_deref(),
                &target,
            )?)?
            .is_some()
        {
            if let Some(reference) = &request.reference {
                let store = content
                    .store
                    .as_mut()
                    .ok_or("native.files.provider.readOnly")?;
                let (_, path, version) = store
                    .observe_reference(reference)
                    .map_err(err)?
                    .ok_or("native.files.external.openFailed")?;
                return Ok(
                    json!({"status":"ok","document":document(app,&location,content.root.as_deref(),&path,version,None)}),
                );
            }
            let version = if let Some(store) = &content.store {
                store.read_text(&target).map_err(err)?
            } else {
                unrecorded_text(read_bytes(
                    app,
                    &location,
                    content.root.as_deref(),
                    &target,
                )?)?
            };
            return Ok(
                json!({"status":"ok","document":document(app,&location,content.root.as_deref(),&target,version,None)}),
            );
        }
        if request.reference.is_some() {
            open_external(app, &location, content.root.as_deref(), &target)?;
            return Ok(json!({"status":"ok"}));
        }
        let root = content.root.clone();
        drop(_coordination);
        drop(content);
        open_external(app, &location, root.as_deref(), &target)?;
        return Ok(json!({"status":"ok"}));
    }
    execute(app, &location, &mut content, request)
}

fn unrecorded_text(bytes: Vec<u8>) -> Result<TextVersion, String> {
    let text = String::from_utf8(bytes).map_err(err)?;
    Ok(TextVersion {
        revision: situate_core::content::revision_for_text(&text).map_err(err)?,
        text,
    })
}

fn text_from_bytes(bytes: &[u8]) -> Result<Option<&str>, String> {
    use situate_core::content::{FileContent, classify_file};
    match classify_file(bytes).map_err(err)? {
        FileContent::Text(text) => Ok(Some(text)),
        FileContent::Binary => Ok(None),
    }
}

fn plugin_document(
    root: &Path,
    plugin_id: &str,
    path: &str,
    preview: Option<&str>,
) -> Result<Value, String> {
    let bytes = situate_core::plugins::read_bytes(root, plugin_id, path).map_err(err)?;
    let Some(text) = text_from_bytes(&bytes)? else {
        return Ok(json!({"status":"binary"}));
    };
    let version = TextVersion {
        text: text.into(),
        revision: situate_core::content::revision_for_text(text).map_err(err)?,
    };
    let source = preview.unwrap_or(text);
    let (html, issues) = if markdown(path).is_ok() {
        let html = rendering::render_markdown(source, |url| {
            if remote_url(url).is_ok() {
                return Some(url.into());
            }
            let path = relative_resource(path, url).ok()?;
            let bytes = situate_core::plugins::read_bytes(root, plugin_id, &path).ok()?;
            image_bytes(&bytes).ok()
        });
        (html, metadata::inspect(source).issues)
    } else {
        (String::new(), Vec::new())
    };
    Ok(
        json!({"status":"ok","document":{"path":path,"version":version,"html":html,"issues":issues}}),
    )
}

fn plugin_request(
    root: &Path,
    plugin_id: &str,
    request: &Request,
    open: impl Fn(&str) -> Result<(), String>,
) -> Result<Value, String> {
    match request.operation {
        Operation::Snapshot => {
            let entries = situate_core::plugins::files(root, plugin_id).map_err(err)?;
            Ok(
                json!({"status":"ok","snapshot":{"writable":false,"reason":null,"entries":entries,"drafts":[]}}),
            )
        }
        Operation::Read => plugin_document(
            root,
            plugin_id,
            required(&request.path, "native.files.choose")?,
            request.text.as_deref(),
        ),
        Operation::OpenExternal => {
            let target = open_target(
                request.path.as_deref(),
                request.href.as_deref(),
                request.destination.as_deref(),
            )?;
            // Even remote links must come from an authorized package.
            situate_core::plugins::files(root, plugin_id).map_err(err)?;
            if remote_url(&target).is_ok() {
                return open(&target).map(|_| json!({"status":"ok"}));
            }
            let reply = plugin_document(root, plugin_id, &target, None)?;
            if reply["status"] != "binary" {
                return Ok(reply);
            }
            let bytes = situate_core::plugins::read_bytes(root, plugin_id, &target).map_err(err)?;
            require_external_binary(&target, &bytes)?;
            let path = root
                .join(".situate/plugins")
                .join(plugin_id)
                .join("code")
                .join(&target);
            open(path.to_str().ok_or("native.files.path.unsupported")?)?;
            Ok(json!({"status":"ok"}))
        }
        _ => Err("native.files.provider.readOnly".into()),
    }
}

fn external_reference_path(
    scope: &str,
    store: Option<&ContentStore>,
    reference: &situate_core::conversation_runtime::ContentReference,
) -> Result<String, String> {
    if reference.workspace_id() != scope {
        return Err("native.content.reference.invalid".into());
    }
    store
        .ok_or("native.files.provider.readOnly")?
        .resolve_reference_path(reference)
        .map_err(err)?
        .ok_or_else(|| "references.unavailable".into())
}

fn require_external_binary(path: &str, bytes: &[u8]) -> Result<(), String> {
    if text_from_bytes(bytes)?.is_some() {
        return Err("native.files.external.openFailed".into());
    }
    let extension = Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if crate::external_links::executable_signature(bytes)
        || matches!(
            extension.as_str(),
            "app"
                | "exe"
                | "com"
                | "bat"
                | "cmd"
                | "command"
                | "sh"
                | "bash"
                | "zsh"
                | "fish"
                | "ps1"
                | "scpt"
                | "scptd"
                | "applescript"
                | "workflow"
                | "js"
                | "mjs"
                | "cjs"
                | "py"
                | "rb"
                | "pl"
                | "php"
                | "jar"
                | "desktop"
                | "url"
                | "webloc"
                | "lnk"
                | "vbs"
                | "wsf"
                | "hta"
                | "msi"
                | "msp"
                | "mst"
                | "scr"
                | "cpl"
                | "pif"
                | "reg"
                | "msc"
                | "appref-ms"
                | "application"
                | "appinstaller"
                | "msix"
                | "appx"
                | "appxbundle"
                | "msixbundle"
        )
    {
        return Err("native.files.external.openFailed".into());
    }
    Ok(())
}

#[cfg(desktop)]
fn open_historical_binary(
    copies: &crate::document_original::Copies,
    store: &ContentStore,
    path: &str,
    revision: &str,
    launch: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<std::time::Instant, String> {
    use crate::document_original::MAX_BYTES;
    use std::io::Write;

    let parts = situate_core::content::validate_portable_path(path).map_err(err)?;
    let name = parts.last().ok_or("native.files.choose")?;
    let bytes = store
        .read_revision_bounded(path, revision, MAX_BYTES)
        .map_err(err)?;
    require_external_binary(path, &bytes)?;
    copies.open_named(
        name,
        |target| {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(target)?
                .write_all(&bytes)
        },
        || Ok(()),
        launch,
    )
}

#[cfg(desktop)]
fn launch_default(target: &std::ffi::OsStr) -> Result<(), String> {
    situate_host::external::open(target).map_err(|_| "native.files.external.openFailed".into())
}

fn require_active(session: &Session, content: &ContentSession) -> Result<(), String> {
    if session.detached.load(Ordering::Acquire) {
        return Err("native.files.editor.closed".into());
    }
    if session.close_ready.load(Ordering::Acquire) {
        return Err("native.files.workspace.closing".into());
    }
    if content.paused.is_some() {
        return Err("native.files.quit.otherWindows".into());
    }
    Ok(())
}
fn prepare_close(session: &Session, content: &ContentSession, force: bool) -> Result<(), String> {
    if !force {
        ensure_secured(content)?;
    }
    session.close_ready.store(true, Ordering::Release);
    Ok(())
}
pub fn resume_close(session: &Session) {
    session.close_ready.store(false, Ordering::Release);
}
pub fn complete_close(session: &Session) {
    let mut content = session
        .inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    session.detached.store(true, Ordering::Release);
    content.release_stores();
}

impl ContentSession {
    fn release_stores(&mut self) {
        self.store = None;
        #[cfg(any(target_os = "ios", test))]
        {
            self.provider_store = None;
        }
    }
}

fn detach(session: &Session, content: &mut ContentSession) -> Result<(), String> {
    ensure_secured(content)?;
    session.detached.store(true, Ordering::Release);
    content.release_stores();
    Ok(())
}

fn ensure_secured(content: &ContentSession) -> Result<(), String> {
    if !content.pending_paths.is_empty() {
        return Err("native.files.draft.remain".into());
    }
    Ok(())
}

pub(crate) struct CoordinatedAccess {
    app: tauri::AppHandle,
    scope: String,
    token: Option<String>,
}
impl CoordinatedAccess {
    pub(crate) fn begin(app: &tauri::AppHandle, location: &Location) -> Result<Self, String> {
        #[cfg(target_os = "ios")]
        let token = if location.kind == "ios-documents" {
            let result = native_content(app, location, "beginAccess", "")?;
            Some(
                result["token"]
                    .as_str()
                    .ok_or("native.files.coordination.startFailed")?
                    .to_owned(),
            )
        } else {
            None
        };
        #[cfg(not(target_os = "ios"))]
        let token = None;
        Ok(Self {
            app: app.clone(),
            scope: location.id.clone(),
            token,
        })
    }

    pub(crate) fn needs_release(&self) -> bool {
        self.token.is_some()
    }

    pub(crate) fn finish(&mut self) -> Result<(), String> {
        #[cfg(target_os = "ios")]
        if let Some(token) = &self.token {
            self.app
                .state::<tauri_plugin_workspace_access::Access>()
                .content(json!({"operation":"endAccess","token":token}))?;
        }
        self.token = None;
        Ok(())
    }
}
impl Drop for CoordinatedAccess {
    fn drop(&mut self) {
        if let Err(error) = self.finish() {
            let access = Self {
                app: self.app.clone(),
                scope: self.scope.clone(),
                token: self.token.take(),
            };
            self.app
                .state::<crate::ai::Ai>()
                .retain_failed_access(&self.scope, access, error);
        }
    }
}

pub(crate) fn local_root(
    app: &tauri::AppHandle,
    location: &Location,
) -> Result<Option<PathBuf>, String> {
    #[cfg(desktop)]
    {
        let _ = app;
        if location.kind != "path" {
            return Err("native.files.workspace.handleUnsupported".into());
        }
        Ok(Some(PathBuf::from(&location.handle)))
    }
    #[cfg(mobile)]
    {
        if !matches!(
            location.kind.as_str(),
            "android-documents" | "ios-documents"
        ) {
            return Ok(None);
        }
        let result = native_content(app, location, "localRoot", "")?;
        Ok(Some(PathBuf::from(
            result["path"]
                .as_str()
                .ok_or("native.files.documents.unavailable")?,
        )))
    }
}

fn prepare_agent_creation(path: &str, text: String, prepare_copy: bool) -> Result<String, String> {
    if !prepare_copy || markdown(path).is_err() {
        return Ok(text);
    }
    metadata::regenerate_copy(&text)
}

fn execute(
    app: &tauri::AppHandle,
    location: &Location,
    session: &mut ContentSession,
    request: Request,
) -> Result<Value, String> {
    let path = request.path.as_deref().unwrap_or("");
    match request.operation {
        Operation::Snapshot => {
            if let Some(store) = &mut session.store {
                let entries: Vec<_> = store
                    .observe_listing(request.include_deleted || cfg!(mobile))
                    .map_err(err)?
                    .into_iter()
                    .map(|e| json!({"path":e.path,"isDirectory":e.is_directory}))
                    .collect();
                let mut snapshot = json!({"writable":true,"canExport":cfg!(desktop),"reason":null,"entries":entries,"drafts":store.drafts().map_err(err)?,"hasReceivedDrafts":store.has_received_drafts()});
                if request.include_deleted {
                    snapshot["deleted"] = json!(store.deleted_files().map_err(err)?.into_iter().map(|entry| json!({"path":entry.path,"revision":entry.revision,"isDirectory":entry.is_directory})).collect::<Vec<_>>());
                }
                Ok(json!({"status":"ok", "snapshot":snapshot}))
            } else {
                let entries = provider_list(app, location, "")?;
                Ok(
                    json!({"status":"ok","snapshot":{"writable":false,"canExport":cfg!(desktop),"reason":"native.files.workspace.readOnly","entries":entries,"drafts":[]}}),
                )
            }
        }
        Operation::CaptureReference => {
            let store = session
                .store
                .as_mut()
                .ok_or("native.files.provider.readOnly")?;
            let reference = store
                .capture_reference(&location.id, path, request.expected_revision.as_deref())
                .map_err(err)?;
            Ok(json!({"status":"ok", "reference":reference}))
        }
        Operation::ResolveReference => {
            let store = session
                .store
                .as_mut()
                .ok_or("native.files.provider.readOnly")?;
            let reference = request
                .reference
                .as_ref()
                .ok_or("native.content.reference.invalid")?;
            if reference.workspace_id() != location.id {
                return Err("native.content.reference.invalid".into());
            }
            let selected = if request.render && location.kind != "ios-bookmark" {
                store.observe_reference(reference)
            } else {
                store.resolve_reference(reference)
            }
            .map_err(err)?;
            match selected {
                Some((reference, path, version)) => {
                    let document = if request.render {
                        if matches!(
                            reference,
                            situate_core::conversation_runtime::ContentReference::Historical { .. }
                        ) {
                            historical_view(store, &path, version)
                        } else {
                            document(app, location, session.root.as_deref(), &path, version, None)
                        }
                    } else {
                        // Sending a reference does not load additional files reached
                        // through image links.
                        let html = rendering::render_markdown(&version.text, |_| None);
                        json!({"path":path, "issues":metadata::inspect(&version.text).issues, "html":html, "version":version})
                    };
                    Ok(json!({"status":"ok", "reference":reference, "document":document}))
                }
                None => Ok(json!({"status":"deleted"})),
            }
        }
        Operation::Read | Operation::InspectTasks => {
            if request.operation == Operation::InspectTasks {
                markdown(path)?;
            }
            let bytes = if let Some(root) = &session.root {
                match read_local_if_present(root, path)? {
                    Some(bytes) => bytes,
                    None if request.operation == Operation::Read => {
                        return Ok(json!({"status":"deleted"}));
                    }
                    None => return Err("native.files.operation.failed".into()),
                }
            } else {
                read_bytes(app, location, None, path)?
            };
            if text_from_bytes(&bytes)?.is_none() {
                return if request.operation == Operation::Read {
                    Ok(json!({"status":"binary"}))
                } else {
                    Err("native.content.file.invalidUtf8".into())
                };
            }
            let version = if let Some(store) = &mut session.store {
                store.observe_text(path).map_err(err)?
            } else {
                unrecorded_text(bytes)?
            };
            if request.operation == Operation::InspectTasks {
                let tasks = metadata::inspect_tasks(&version.text)?;
                let html = rendering::render_markdown(&version.text, |_| None);
                Ok(
                    json!({"status":"ok", "document":{"path":path, "issues":metadata::inspect(&version.text).issues, "html":html, "version":version}, "tasks":tasks}),
                )
            } else {
                Ok(
                    json!({"status":"ok","document":document(app, location, session.root.as_deref(), path, version, request.text.as_deref())}),
                )
            }
        }
        Operation::Resource => Ok(
            json!({"status":"ok","dataUrl":image_data(app, location, session.root.as_deref(), path)?}),
        ),
        _ => {
            let store = session
                .store
                .as_mut()
                .ok_or("native.files.provider.readOnly")?;
            let mut submitted_revision = None;
            let outcome = match request.operation {
                Operation::Stage => {
                    safe_parts(path)?;
                    store
                        .stage_draft(&Draft {
                            path: path.into(),
                            base: request.base,
                            text: required(&request.text, "native.files.draft.textMissing")?.into(),
                        })
                        .map_err(err)?;
                    return Ok(json!({"status":"ok"}));
                }
                Operation::Discard => {
                    store.discard_draft(path).map_err(err)?;
                    session.pending_paths.remove(path);
                    return Ok(json!({"status":"ok"}));
                }
                Operation::Save => {
                    safe_parts(path)?;
                    let base = request
                        .base
                        .as_ref()
                        .ok_or("native.files.editor.baseMissing")?;
                    let text = required(&request.text, "native.files.editor.textMissing")?;
                    if markdown(path).is_ok()
                        && !request.confirm_id_change
                        && metadata::requires_identity_confirmation(&base.text, text)
                    {
                        store
                            .stage_draft(&Draft {
                                path: path.into(),
                                base: Some(base.clone()),
                                text: text.into(),
                            })
                            .map_err(err)?;
                        return Ok(json!({"status":"identityConfirmation"}));
                    }
                    submitted_revision =
                        Some(situate_core::content::revision_for_text(text).map_err(err)?);
                    store.save(path, base, text).map_err(err)?
                }
                Operation::Resolve => {
                    safe_parts(path)?;
                    let token = required(&request.token, "native.files.conflict.tokenMissing")?;
                    let review = session
                        .reviews
                        .get(token)
                        .filter(|review| review.path == path)
                        .ok_or("native.files.conflict.reviewRequired")?;
                    let choice = request
                        .choice
                        .ok_or("native.files.conflict.chooseVersion")?;
                    submitted_revision = Some(match choice {
                        Choice::Editor => review.editor_revision.clone(),
                        Choice::External => review.external_revision.clone(),
                    });
                    store
                        .resolve(
                            token,
                            match choice {
                                Choice::Editor => VersionChoice::Editor,
                                Choice::External => VersionChoice::External,
                            },
                        )
                        .map_err(err)?
                }
                Operation::Create => {
                    let destination = request.destination.as_deref().unwrap_or(path);
                    safe_parts(destination)?;
                    let text = request.text.as_deref().unwrap_or("");
                    let outcome = if request.destination.is_some() {
                        store
                            .create_from_draft(path, destination, text)
                            .map_err(err)?
                    } else {
                        store.create_text(destination, text).map_err(err)?
                    };
                    return save_reply(
                        app,
                        location,
                        session.root.as_deref(),
                        destination,
                        outcome,
                    );
                }
                Operation::ReceivedDrafts => {
                    return Ok(
                        json!({"status":"ok","receivedDrafts":store.received_drafts().map_err(err)?}),
                    );
                }
                Operation::RecoverDraftCopy => {
                    let destination = required(&request.destination, "native.files.choose")?;
                    let expected = required(
                        &request.expected_revision,
                        "native.content.draft.receivedChanged",
                    )?;
                    if session.pending_paths.contains(destination) {
                        return Err("native.content.draft.exists".into());
                    }
                    let outcome = store
                        .save_received_draft_copy(path, expected, destination)
                        .map_err(err)?;
                    return save_reply(
                        app,
                        location,
                        session.root.as_deref(),
                        destination,
                        outcome,
                    );
                }
                Operation::History => {
                    return Ok(
                        json!({"status":"ok","history":if path.is_empty() {store.history().map_err(err)?} else if request.exact_path {store.historical_file_history(path,required(&request.revision,"native.files.deleted.chooseRevision")?).map_err(err)?} else {store.file_history(path).map_err(err)?}}),
                    );
                }
                Operation::Revision => {
                    let revision =
                        required(&request.revision, "native.files.history.chooseRevision")?;
                    let historical = if request.exact_path {
                        path.to_owned()
                    } else {
                        match store.resolved_revision_path(path, revision) {
                            Ok(path) => path,
                            Err(situate_core::content::ContentError::Io(error))
                                if error.kind() == std::io::ErrorKind::NotFound =>
                            {
                                return Ok(json!({"status":"deleted"}));
                            }
                            Err(error) => return Err(error.to_string()),
                        }
                    };
                    return historical_document(store, &historical, revision);
                }
                Operation::Mkdir => {
                    return operation_reply(store.create_folder(path).map_err(err)?);
                }
                Operation::Rename => {
                    return operation_reply(
                        store
                            .move_entry(
                                path,
                                required(&request.destination, "native.files.destination.choose")?,
                            )
                            .map_err(err)?,
                    );
                }
                Operation::Copy => {
                    return operation_reply(
                        store
                            .copy_entry(
                                path,
                                required(&request.destination, "native.files.destination.choose")?,
                            )
                            .map_err(err)?,
                    );
                }
                Operation::Delete => {
                    return operation_reply(store.delete_entry(path).map_err(err)?);
                }
                Operation::HistoricalCopy => {
                    let revision =
                        required(&request.revision, "native.files.history.chooseRevision")?;
                    let historical = if request.exact_path {
                        path.to_owned()
                    } else {
                        store.resolved_revision_path(path, revision).map_err(err)?
                    };
                    return operation_reply(
                        store
                            .historical_copy(
                                &historical,
                                revision,
                                required(&request.destination, "native.files.destination.choose")?,
                            )
                            .map_err(err)?,
                    );
                }
                Operation::Restore => {
                    if let Some(revision) = &request.revision {
                        return operation_reply(
                            store
                                .restore_deleted(
                                    path,
                                    revision,
                                    request.destination.as_deref().unwrap_or(path),
                                )
                                .map_err(err)?,
                        );
                    }
                    let base = request
                        .base
                        .as_ref()
                        .ok_or("native.files.deleted.baseMissing")?;
                    let text = required(&request.text, "native.files.draft.retainedTextMissing")?;
                    if markdown(path).is_ok()
                        && metadata::requires_identity_confirmation(&base.text, text)
                    {
                        return Err("native.files.restore.identityChanged".into());
                    }
                    store.restore_draft(path, base, text).map_err(err)?
                }
                Operation::Revert => match store
                    .reverse_entry_change(
                        path,
                        required(&request.revision, "native.files.history.chooseRevision")?,
                    )
                    .map_err(err)?
                {
                    situate_core::content::ReversalOutcome::Content(outcome) => outcome,
                    situate_core::content::ReversalOutcome::Structure(outcome) => {
                        return operation_reply(outcome);
                    }
                },
                _ => return Err("native.files.operation.unavailable".into()),
            };
            if let SaveOutcome::Conflict {
                review_token,
                editor,
                external,
            } = &outcome
            {
                session.reviews.retain(|_, review| review.path != path);
                session.reviews.insert(
                    review_token.clone(),
                    ReviewInfo {
                        path: path.into(),
                        editor_revision: situate_core::content::revision_for_text(editor)
                            .map_err(err)?,
                        external_revision: external.revision.clone(),
                    },
                );
            }
            if matches!(outcome, SaveOutcome::Saved { .. }) {
                session.pending_paths.remove(path);
            }
            let conflict_base = if matches!(
                outcome,
                SaveOutcome::Conflict { .. } | SaveOutcome::ChangedSinceReview
            ) {
                store
                    .drafts()
                    .map_err(err)?
                    .into_iter()
                    .find(|draft| draft.path == path)
                    .and_then(|draft| draft.base)
            } else {
                None
            };
            let mut reply = save_reply(app, location, session.root.as_deref(), path, outcome)?;
            if reply.get("document").is_some() {
                reply["submittedRevision"] = json!(submitted_revision);
            }
            if let Some(base) = conflict_base {
                reply["base"] = json!(base);
            }
            Ok(reply)
        }
    }
}

pub(crate) fn process_capability(path_backed: bool) -> crate::shell_host::ShellCapability {
    let mut capability = crate::shell_host::capability();
    #[cfg(feature = "native-smoke")]
    if crate::agent_e2e::shell_disabled() {
        return crate::agent_e2e::disabled_shell_capability();
    }
    if !path_backed {
        capability.available = false;
        capability.unavailable_reason = Some("pathBackedWorkspaceRequired");
    }
    capability
}

pub(crate) fn validate_process(
    executable: &str,
    args: &[String],
    timeout_ms: u64,
) -> Result<(), String> {
    if !Path::new(executable).is_absolute()
        || executable.len() > 4096
        || executable.contains('\0')
        || args.len() > 256
        || args.iter().map(String::len).sum::<usize>() > 65_536
        || args.iter().any(|arg| arg.contains('\0'))
        || !(1..=300_000).contains(&timeout_ms)
    {
        return Err("native.plugins.invalidPath".into());
    }
    Ok(())
}

pub(crate) fn process_request(
    app: &tauri::AppHandle,
    (location, session): (Location, Arc<Session>),
    executable: String,
    args: Vec<String>,
    timeout_ms: Option<u64>,
    token: tokio_util::sync::CancellationToken,
) -> Result<Value, String> {
    let timeout_ms = timeout_ms.unwrap_or(30_000);
    validate_process(&executable, &args, timeout_ms)?;
    if !cfg!(any(target_os = "macos", target_os = "windows"))
        || !process_capability(location.kind == "path").available
    {
        return Err("native.files.operation.unavailable".into());
    }
    let mut content = session.inner.lock().map_err(err)?;
    require_active(&session, &content)?;
    let root = local_root(app, &location)?.ok_or("native.files.workspace.folderUnavailable")?;
    let _coordination = CoordinatedAccess::begin(app, &location)?;
    content.root = Some(root.clone());
    if content.store.is_none() {
        content.store = ContentStore::open(&root).ok();
    }
    execute_process(
        &mut content,
        crate::shell_host::CommandRequest {
            cwd: root,
            executable: executable.into(),
            args,
            timeout_ms,
            output_limit_bytes: 32_768,
        },
        token,
    )
}

#[cfg(test)]
pub(crate) fn execute_test_process(
    session: &Session,
    request: crate::shell_host::CommandRequest,
    token: tokio_util::sync::CancellationToken,
) -> Result<Value, String> {
    let mut content = session.inner.lock().map_err(err)?;
    require_active(session, &content)?;
    content.root = Some(request.cwd.clone());
    if content.store.is_none() {
        content.store = Some(ContentStore::open(&request.cwd).map_err(err)?);
    }
    execute_process(&mut content, request, token)
}

fn execute_process(
    content: &mut ContentSession,
    request: crate::shell_host::CommandRequest,
    token: tokio_util::sync::CancellationToken,
) -> Result<Value, String> {
    if token.is_cancelled() {
        return Err("native.ai.request.cancelled".into());
    }
    if !content.pending_paths.is_empty() {
        return Err("native.content.store.busy".into());
    }
    content.record_write();
    let store = content
        .store
        .as_mut()
        .ok_or("native.files.operation.unavailable")?;
    if !store.drafts().map_err(err)?.is_empty() {
        return Err("native.content.store.busy".into());
    }
    // The iOS background assertion belongs to the whole mutation, including history reconciliation.
    #[cfg(ios_shell_worker)]
    let activity = crate::shell_host::WorkerActivity::new().map(Arc::new);
    let before_revision = store.record_external_changes().map_err(err)?;
    #[cfg(ios_shell_worker)]
    let outcome = match &activity {
        Ok(activity) => tauri::async_runtime::block_on(crate::shell_host::execute(
            request,
            token,
            Arc::clone(activity),
        )),
        Err(error) => Err(*error),
    };
    #[cfg(not(ios_shell_worker))]
    let outcome = tauri::async_runtime::block_on(crate::shell_host::execute(request, token));
    let reconciliation = store.record_external_changes();
    process_reply(
        outcome,
        Some(before_revision),
        reconciliation.as_ref().ok().cloned(),
        reconciliation.err().map(err),
    )
}

pub(crate) fn process_reply(
    outcome: Result<crate::shell_host::CommandResult, crate::shell_host::ShellError>,
    before_revision: Option<String>,
    after_revision: Option<String>,
    reconciliation_error: Option<String>,
) -> Result<Value, String> {
    let is_error = reconciliation_error.is_some()
        || !matches!(&outcome, Ok(result) if result.outcome == crate::shell_host::CommandOutcome::Exited && result.exit_code == Some(0));
    Ok(
        json!({"isError":is_error,"commandResult":outcome,"beforeHistoryRevision":before_revision,"afterHistoryRevision":after_revision,"reconciliationError":reconciliation_error,"attribution":"uncertainExternalChangesMayCoexist"}),
    )
}

#[cfg(any(desktop, target_os = "ios"))]
pub(crate) fn with_capture_store<T>(
    session: &Session,
    root: &Path,
    capture: impl FnOnce(&ContentStore) -> T,
) -> Result<T, PrepareError> {
    let content = active_sync_content(session)?;
    if let Some(store) = &content.store {
        // A stored draft is a complete portable record even while its editor is open.
        if !content.pending_paths.is_empty() {
            let drafts = store.drafts().map_err(PrepareError::Content)?;
            if content
                .pending_paths
                .iter()
                .any(|path| !drafts.iter().any(|draft| &draft.path == path))
            {
                return Err(PrepareError::SourceBusy);
            }
        }
        return Ok(capture(store));
    }
    if !content.pending_paths.is_empty() {
        return Err(PrepareError::SourceBusy);
    }
    let marker = root.join(".situate");
    // Opening existing history for capture must not record unobserved edits.
    let store = match marker.join("history.git").symlink_metadata() {
        Ok(_) => ContentStore::open_existing_history(root, &marker),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ContentStore::open(root),
        Err(error) => return Err(error.into()),
    }
    .map_err(PrepareError::Content)?;
    Ok(capture(&store))
}

#[cfg(any(desktop, target_os = "ios"))]
pub(crate) fn record_observation(
    session: &Session,
    root: &Path,
    expected: &FileCaptureStamp,
    candidate: situate_core::content::PreparedObservation,
) -> Result<bool, PrepareError> {
    let mut content = active_sync_content(session)?;
    if content.revision != expected.revision || content.pending_paths != expected.pending_paths {
        return Err(PrepareError::SourceChanged);
    }
    let mut temporary;
    let store = match &mut content.store {
        Some(store) => store,
        None => {
            temporary = ContentStore::open_existing_history(root, &root.join(".situate"))
                .map_err(PrepareError::Content)?;
            &mut temporary
        }
    };
    let changed = store
        .record_observation(candidate)
        .map_err(|error| match error {
            situate_core::content::ContentError::Busy => PrepareError::SourceBusy,
            other => PrepareError::Content(other),
        })?;
    if changed {
        content.record_write();
    }
    Ok(changed)
}

#[cfg(any(desktop, target_os = "ios"))]
pub(crate) fn with_close_capture<T>(
    session: &Session,
    root: &Path,
    capture: impl FnOnce(&mut ContentStore) -> T,
) -> Result<T, String> {
    let mut content = session
        .inner
        .try_lock()
        .map_err(|_| "native.content.store.busy")?;
    if !session.close_ready.load(Ordering::Acquire)
        || session.detached.load(Ordering::Acquire)
        || content.paused.is_some()
        || !content.pending_paths.is_empty()
    {
        return Err("native.content.store.busy".into());
    }
    if let Some(store) = &mut content.store {
        return Ok(capture(store));
    }
    let mut store =
        ContentStore::open_existing_history(root, &root.join(".situate")).map_err(err)?;
    Ok(capture(&mut store))
}

#[derive(PartialEq, Eq)]
#[cfg(any(desktop, target_os = "ios"))]
pub(crate) struct FileCaptureStamp {
    revision: u64,
    pub(crate) pending_paths: HashSet<String>,
}

#[cfg(any(desktop, target_os = "ios"))]
pub(crate) fn sync_capture_stamp(session: &Session) -> Result<FileCaptureStamp, PrepareError> {
    let content = active_sync_content(session)?;
    Ok(FileCaptureStamp {
        revision: content.revision,
        pending_paths: content.pending_paths.clone(),
    })
}

#[cfg(any(desktop, target_os = "ios"))]
fn active_sync_content(
    session: &Session,
) -> Result<std::sync::MutexGuard<'_, ContentSession>, PrepareError> {
    // A file operation may be waiting for a shell command; do not wait under the workspace lease.
    let content = session.inner.try_lock().map_err(|error| match error {
        std::sync::TryLockError::WouldBlock => PrepareError::SourceBusy,
        std::sync::TryLockError::Poisoned(_) => {
            PrepareError::Session("native.files.operation.failed".into())
        }
    })?;
    require_active(session, &content).map_err(PrepareError::Session)?;
    Ok(content)
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn with_sync_writer<T>(
    session: &Session,
    root: &Path,
    expected: &FileCaptureStamp,
    apply: impl FnOnce(&mut ContentStore) -> T,
) -> Result<T, PrepareError> {
    let mut content = active_sync_content(session)?;
    if content.revision != expected.revision || content.pending_paths != expected.pending_paths {
        return Err(PrepareError::SourceChanged);
    }
    if !content.pending_paths.is_empty() {
        return Err(PrepareError::SourceBusy);
    }
    content.record_write();
    if let Some(store) = &mut content.store {
        return Ok(apply(store));
    }
    let mut store = ContentStore::open_existing_history(root, &root.join(".situate"))
        .map_err(PrepareError::Content)?;
    Ok(apply(&mut store))
}

#[cfg(all(test, desktop))]
pub(crate) fn test_content_session(store: ContentStore) -> Session {
    Session {
        inner: Mutex::new(ContentSession {
            store: Some(store),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[cfg(all(test, any(target_os = "macos", windows)))]
pub(crate) fn with_test_editor_lock<T>(session: &Session, operation: impl FnOnce() -> T) -> T {
    let _guard = session.inner.lock().unwrap();
    operation()
}

#[cfg(all(test, desktop))]
pub(crate) fn test_editor_store<T>(
    session: &Session,
    operation: impl FnOnce(&mut ContentStore) -> T,
) -> T {
    let mut content = session.inner.lock().unwrap();
    content.record_write();
    operation(content.store.as_mut().unwrap())
}

pub(crate) fn with_content_store<T>(
    app: &tauri::AppHandle,
    (location, session): &(Location, Arc<Session>),
    operation: impl FnOnce(&mut ContentStore) -> Result<T, String>,
) -> Result<T, String> {
    let mut content = session.inner.lock().map_err(err)?;
    require_active(session, &content)?;
    content.record_write();
    let root = local_root(app, location)?.ok_or("native.files.workspace.folderUnavailable")?;
    let _coordination = CoordinatedAccess::begin(app, location)?;
    content.root = Some(root.clone());
    if content.store.is_none() {
        content.store = Some(ContentStore::open(&root).map_err(err)?);
    }
    operation(
        content
            .store
            .as_mut()
            .ok_or("native.files.provider.readOnly")?,
    )
}

pub(crate) fn agent_request_in_window(
    app: &tauri::AppHandle,
    window: &str,
    session: (Location, Arc<Session>),
    request: crate::file_tool::ToolRequest,
    token: Option<tokio_util::sync::CancellationToken>,
) -> Result<Value, String> {
    let mutation = matches!(
        request.operation.as_str(),
        "write" | "edit" | "move" | "copy" | "create_batch" | "shell"
    );
    let scope = session.0.id.clone();
    #[cfg(desktop)]
    let checkpoint = session.1.checkpoint.clone();
    let result = agent_request(app, session, request, token);
    if mutation && result.is_ok() {
        #[cfg(desktop)]
        checkpoint.notify_one();
        let _ = app.emit_to(window, "workspace-content-changed", scope);
    }
    result
}

pub(crate) fn agent_request(
    app: &tauri::AppHandle,
    (location, session): (Location, Arc<Session>),
    request: crate::file_tool::ToolRequest,
    token: Option<tokio_util::sync::CancellationToken>,
) -> Result<Value, String> {
    let mut content = session.inner.lock().map_err(err)?;
    require_active(&session, &content)?;
    if matches!(
        request.operation.as_str(),
        "move" | "copy" | "create_batch" | "write" | "edit"
    ) {
        content.record_write();
    }
    let check_cancelled = || {
        if token.as_ref().is_some_and(|t| t.is_cancelled()) {
            Err("native.ai.request.cancelled".to_owned())
        } else {
            Ok(())
        }
    };
    check_cancelled()?;
    let root = match &session.plugin_check_root {
        Some(path) => Some(path.clone()),
        None => local_root(app, &location)?,
    };
    let _coordination = CoordinatedAccess::begin(app, &location)?;
    if let Some(root) = &root {
        content.root = Some(root.clone());
        if content.store.is_none() {
            content.store = ContentStore::open(root).ok();
        }
    }
    if request.operation == "capabilities" {
        let shell = crate::shell_host::capability();
        #[cfg(feature = "native-smoke")]
        let shell = if crate::agent_e2e::shell_disabled() {
            crate::agent_e2e::disabled_shell_capability()
        } else {
            shell
        };
        let plugin_sources = cfg!(any(
            any(target_os = "macos", windows),
            target_os = "ios",
            target_os = "windows"
        )) && root.is_some();
        #[cfg(feature = "native-smoke")]
        let plugin_sources = plugin_sources && !crate::agent_e2e::enabled();
        return Ok(
            json!({"writable":content.store.is_some(),"history":content.store.is_some(),"conversations":root.is_some(),"pluginSources":plugin_sources,"shell":if content.store.is_some() { Some(shell) } else { None }}),
        );
    }
    if matches!(
        request.operation.as_str(),
        "list_conversations" | "read_conversation"
    ) {
        let root = root
            .as_deref()
            .ok_or("native.files.operation.unavailable")?;
        let storage = situate_core::ai_storage::Storage::open(root, &location.id)?;
        return crate::file_tool::conversation_history(&storage, &request);
    }
    if crate::plugin_source_files::target(&request.path)?.is_some() {
        let root = root.as_deref().ok_or("native.plugins.unavailable")?;
        return crate::plugin_source_files::request(root, &request, check_cancelled);
    }
    if request.operation == "history" {
        let store = content
            .store
            .as_ref()
            .ok_or("native.files.operation.unavailable")?;
        let entries = store
            .file_history(&request.path)
            .map_err(err)?
            .into_iter()
            .map(|entry| serde_json::to_value(entry).map_err(err))
            .collect::<Result<Vec<_>, _>>()?;
        return crate::file_tool::entries_page(
            entries,
            request.offset,
            request.limit.unwrap_or(100),
        );
    }
    if request.operation == "shell" {
        let capability = process_capability(root.is_some());
        let interpreter = capability
            .interpreter
            .filter(|_| capability.available)
            .ok_or("native.files.operation.unavailable")?;
        let command = request.command.ok_or("native.content.base.mismatch")?;
        let args = crate::shell_host::script_args(&capability.interpreter_args, command);
        return execute_process(
            &mut content,
            crate::shell_host::CommandRequest {
                cwd: root.ok_or("native.files.workspace.folderUnavailable")?,
                executable: interpreter.into(),
                args,
                timeout_ms: request.timeout_ms.unwrap_or(30_000),
                output_limit_bytes: 32_768,
            },
            token.ok_or("native.ai.access.rejected")?,
        );
    }
    let read = |path: &str| read_bytes(app, &location, root.as_deref(), path);
    if matches!(request.operation.as_str(), "move" | "copy") {
        if !content.pending_paths.is_empty() {
            return Err("native.content.store.busy".into());
        }
        let store = content
            .store
            .as_mut()
            .ok_or("native.files.operation.unavailable")?;
        check_cancelled()?;
        let outcome = crate::file_tool::relocate(store, &request)?;
        let is_error = matches!(
            outcome,
            situate_core::content::OperationOutcome::PartialFailure { .. }
        );
        return Ok(
            json!({"isError":is_error,"path":request.path,"destination":request.destination,"outcome":outcome}),
        );
    }
    if request.operation == "create_batch" {
        if !content.pending_paths.is_empty() {
            return Err("native.content.store.busy".into());
        }
        let store = content
            .store
            .as_mut()
            .ok_or("native.files.operation.unavailable")?;
        let cancelled = || check_cancelled().map_err(situate_core::content::ContentError::History);
        let batch = if let Some(entries) = request.entries {
            store.create_batch_entries(entries, request.prepare_copy, cancelled)
        } else {
            store.create_batch(&request.path, request.prepare_copy, cancelled)
        }
        .map_err(err)?;
        return Ok(create_batch_reply(&location.id, batch));
    }
    if matches!(request.operation.as_str(), "write" | "edit")
        && !request.prepare_copy
        && situate_core::content::is_batch_manifest_path(&request.path)
    {
        let store = content
            .store
            .as_mut()
            .ok_or("native.files.operation.unavailable")?;
        let text = if request.operation == "edit" {
            let before = store.read_batch_manifest(&request.path).map_err(err)?;
            if request.expected_revision.as_deref() != Some(&before.revision) {
                return Err("native.content.base.mismatch".into());
            }
            situate_core::content::apply_exact_edits(&before.text, &request.edits).map_err(err)?
        } else {
            request.text.ok_or("native.files.export.textMissing")?
        };
        check_cancelled()?;
        let version = store
            .write_batch_manifest(&request.path, request.expected_revision.as_deref(), &text)
            .map_err(err)?;
        return Ok(json!({"path":request.path,"revision":version.revision}));
    }
    if matches!(request.operation.as_str(), "write" | "edit") {
        safe_parts(&request.path)?;
        if content.pending_paths.contains(&request.path) {
            return Err("native.content.store.busy".into());
        }
        let store = content
            .store
            .as_mut()
            .ok_or("native.files.operation.unavailable")?;
        let before = match store.agent_read_source(&request.path) {
            Ok(value) => Some(value),
            Err(situate_core::content::ContentError::Io(e))
                if e.kind() == std::io::ErrorKind::NotFound =>
            {
                None
            }
            Err(e) => return Err(err(e)),
        };
        let text = if request.operation == "edit" {
            let source = before.as_ref().ok_or("native.content.base.mismatch")?;
            if request.expected_revision.as_deref() != Some(&source.revision) {
                return Err("native.content.base.mismatch".into());
            }
            situate_core::content::apply_exact_edits(&source.text, &request.edits).map_err(err)?
        } else {
            request.text.ok_or("native.files.export.textMissing")?
        };
        if text.len() > 1_048_576 {
            return Err("native.files.read.tooLarge".into());
        }
        if before.is_some() && request.prepare_copy {
            return Err("native.content.base.mismatch".into());
        }
        let text = if before.is_none() {
            prepare_agent_creation(&request.path, text, request.prepare_copy)?
        } else {
            text
        };
        if text.len() > 1_048_576 {
            return Err("native.files.read.tooLarge".into());
        }
        let supplied_task_ids: Vec<_> = if request.prepare_copy {
            Vec::new()
        } else {
            metadata::inspect(&text)
                .tasks
                .into_iter()
                .map(|task| task.id)
                .collect()
        };
        check_cancelled()?;
        let outcome = store
            .agent_write(&request.path, request.expected_revision.as_deref(), &text)
            .map_err(err)?;
        let (version, history_revision, warning) = match outcome {
            SaveOutcome::Saved {
                version,
                history_revision,
            } => (version, Some(history_revision), None),
            SaveOutcome::SavedHistoryFailed { version, error } => (version, None, Some(error)),
            SaveOutcome::SavedDraftCleanupFailed {
                version,
                history_revision,
                error,
            } => (version, Some(history_revision), Some(error)),
            other => return Ok(json!({"isError":true,"outcome":other})),
        };
        let generated_task_ids: Vec<_> = if markdown(&request.path).is_ok() {
            metadata::inspect(&version.text)
                .tasks
                .into_iter()
                .map(|task| task.id)
                .filter(|id| !supplied_task_ids.contains(id))
                .collect()
        } else {
            Vec::new()
        };
        return Ok(
            json!({"isError":warning.is_some(),"change":{"path":request.path,"before":before.as_ref().map(|v| &v.text),"after":version.text,"beforeRevision":before.map(|v|v.revision),"afterRevision":version.revision},"historyRevision":history_revision,"warning":warning,"generatedTaskIds":generated_task_ids}),
        );
    }
    if request.operation == "link_file" {
        let reference = content
            .store
            .as_mut()
            .ok_or("native.files.provider.readOnly")?
            .capture_reference(&location.id, &request.path, None)
            .map_err(err)?;
        return Ok(json!({"reference":reference}));
    }
    if matches!(request.operation.as_str(), "read" | "read_revision") {
        let bytes = if request.operation == "read_revision" {
            content
                .store
                .as_ref()
                .ok_or("native.files.operation.unavailable")?
                .read_revision(
                    &request.path,
                    request
                        .revision
                        .as_deref()
                        .ok_or("native.content.base.mismatch")?,
                )
                .map_err(err)?
        } else {
            read(&request.path)?
        };
        if bytes.len() > 16_777_216 {
            return Err("native.files.read.tooLarge".into());
        }
        if let Ok(image) = image_bytes(&bytes) {
            if bytes.len() > 2_097_152 {
                return Err("native.files.read.tooLarge".into());
            }
            return Ok(json!({"image":image,"path":request.path}));
        }
        let text = String::from_utf8(bytes).map_err(|_| "native.files.history.notText")?;
        let mut page =
            crate::file_tool::text_page(&text, request.offset, request.limit.unwrap_or(16_384))?;
        page["revision"] = json!(situate_core::content::revision_for_text(&text).map_err(err)?);
        page["path"] = json!(request.path);
        return Ok(page);
    }
    if request.operation == "instructions" {
        let method = if let Some(store) = &content.store {
            store.working_method().map_err(err)?
        } else {
            working_method_version(app, &location, root.as_deref())?
        };
        let entries = if method.is_some() {
            vec![json!({"path":situate_core::content::WORKING_METHOD_PATH})]
        } else {
            vec![]
        };
        return Ok(json!({"text":crate::file_tool::instructions(&entries, |_| {
            Ok(method.as_ref().ok_or("native.onboarding.storage.invalid")?.text.as_bytes().to_vec())
        })?}));
    }
    let mut entries = if let Some(root) = &root {
        situate_core::content::list_content(root)
            .map_err(err)?
            .into_iter()
            .map(|e| json!({"path":e.path,"isDirectory":e.is_directory}))
            .collect::<Vec<_>>()
    } else {
        provider_list(app, &location, "")?
    };
    entries.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    crate::file_tool::search(&request, entries, read, check_cancelled)
}

fn create_batch_reply(scope: &str, batch: situate_core::content::CreateBatchOutcome) -> Value {
    let references: Vec<_> = match &batch.outcome {
        situate_core::content::OperationOutcome::Complete { history_revision } => batch
            .files
            .iter()
            .map(|file| {
                json!({
                    "kind": "live",
                    "workspaceId": scope,
                    "path": file.path,
                    "anchorRevision": history_revision,
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    json!({
        "isError": !matches!(batch.outcome, situate_core::content::OperationOutcome::Complete { .. }),
        "files": batch.files,
        "references": references,
        "identityMap": batch.identity_map,
        "historyRevision": match &batch.outcome {
            situate_core::content::OperationOutcome::Complete { history_revision } => Some(history_revision),
            _ => None,
        },
        "outcome": batch.outcome,
    })
}

fn historical_document(store: &ContentStore, path: &str, revision: &str) -> Result<Value, String> {
    let entry = store
        .list_revision(revision)
        .map_err(err)?
        .into_iter()
        .find(|e| e.path == path);
    let Some(entry) = entry else {
        return Ok(json!({"status":"deleted"}));
    };
    if entry.is_directory {
        return Err("native.files.history.selectFile".into());
    }
    safe_parts(path)?;
    let bytes = store.read_revision(path, revision).map_err(err)?;
    let text = text_from_bytes(&bytes)?
        .ok_or("native.files.history.notText")?
        .to_owned();
    Ok(
        json!({"status":"ok","document":historical_view(store, path, TextVersion { text, revision: revision.into() })}),
    )
}

fn historical_view(store: &ContentStore, path: &str, version: TextVersion) -> Value {
    if markdown(path).is_err() {
        return json!({"path":path,"issues":[],"html":"","version":version});
    }
    let html = rendering::render_markdown(&version.text, |url| {
        if remote_url(url).is_ok() {
            return Some(url.into());
        }
        let resource = relative_resource(path, url).ok()?;
        let bytes = store.read_revision(&resource, &version.revision).ok()?;
        image_bytes(&bytes).ok()
    });
    json!({"path":path,"issues":metadata::inspect(&version.text).issues,"html":html,"version":version})
}

fn operation_reply(outcome: situate_core::content::OperationOutcome) -> Result<Value, String> {
    use situate_core::content::OperationOutcome;
    match outcome {
        OperationOutcome::Complete { .. } => Ok(json!({"status":"ok"})),
        OperationOutcome::PartialFailure {
            changed_paths,
            recovery_revision,
            error,
        } => Ok(
            json!({"status":"partialFailure","changedPaths":changed_paths,"recoveryRevision":recovery_revision,"message":error}),
        ),
    }
}
fn save_reply(
    app: &tauri::AppHandle,
    location: &Location,
    root: Option<&Path>,
    path: &str,
    outcome: SaveOutcome,
) -> Result<Value, String> {
    let (status, version, message) = match outcome {
        SaveOutcome::Saved { version, .. } => ("saved", version, None),
        SaveOutcome::SavedHistoryFailed { version, error } => {
            ("savedHistoryFailed", version, Some(error))
        }
        SaveOutcome::SavedDraftCleanupFailed { version, error, .. } => {
            ("savedDraftCleanupFailed", version, Some(error))
        }
        SaveOutcome::ExternalDeleted => return Ok(json!({"status":"deleted"})),
        SaveOutcome::ChangedSinceReview => return Ok(json!({"status":"changed"})),
        SaveOutcome::Conflict {
            editor,
            external,
            review_token,
        } => {
            return Ok(
                json!({"status":"conflict","editor":editor,"external":external,"token":review_token}),
            );
        }
    };
    Ok(
        json!({"status":status,"message":message,"document":document(app,location,root,path,version,None)}),
    )
}
fn document(
    app: &tauri::AppHandle,
    location: &Location,
    root: Option<&Path>,
    path: &str,
    version: TextVersion,
    preview: Option<&str>,
) -> Value {
    let source = preview.unwrap_or(&version.text);
    if markdown(path).is_err() {
        return json!({"path":path,"issues":[],"html":"","version":version});
    }
    let html = rendering::render_markdown(source, |url| {
        if remote_url(url).is_ok() {
            return Some(url.into());
        }
        let resolved = relative_resource(path, url).ok()?;
        image_data(app, location, root, &resolved).ok()
    });
    json!({"path":path,"issues":metadata::inspect(source).issues,"html":html,"version":version})
}
fn resolve_identity(
    app: &tauri::AppHandle,
    location: &Location,
    session: &ContentSession,
    id: &str,
) -> Result<String, String> {
    if id.len() != 36 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return Err("native.files.identity.linkInvalid".into());
    }
    let paths: Vec<String> = if let Some(store) = &session.store {
        store
            .list()
            .map_err(err)?
            .into_iter()
            .filter(|e| !e.is_directory)
            .map(|e| e.path)
            .collect()
    } else {
        provider_list(app, location, "")?
            .into_iter()
            .filter(|e| e["isDirectory"] == false)
            .filter_map(|e| e["path"].as_str().map(str::to_owned))
            .collect()
    };
    let mut matches = Vec::new();
    for path in paths.into_iter().filter(|p| markdown(p).is_ok()) {
        let text = String::from_utf8(read_bytes(app, location, session.root.as_deref(), &path)?)
            .map_err(err)?;
        let meta = metadata::inspect(&text);
        for task in meta.tasks {
            if task.id.eq_ignore_ascii_case(id) {
                matches.push(path.clone());
            }
        }
    }
    if matches.len() != 1 {
        return Err("native.files.identity.linkAmbiguous".into());
    }
    Ok(matches.remove(0))
}
fn markdown(path: &str) -> Result<(), String> {
    safe_parts(path)?;
    if !path.to_ascii_lowercase().ends_with(".md")
        && !path.to_ascii_lowercase().ends_with(".markdown")
    {
        return Err("native.files.editor.markdownOnly".into());
    }
    Ok(())
}
fn safe_parts(path: &str) -> Result<Vec<&str>, String> {
    if path == situate_core::content::WORKING_METHOD_PATH
        || situate_core::content::is_batch_manifest_path(path)
    {
        return Ok(path.split('/').collect());
    }
    situate_core::content::validate_provider_path(path).map_err(err)
}
fn open_target(
    path: Option<&str>,
    href: Option<&str>,
    document: Option<&str>,
) -> Result<String, String> {
    if let Some(href) = href {
        if path.is_some() {
            return Err("native.files.link.choosePathOrLink".into());
        }
        let document = document.ok_or("native.files.link.sourceMissing")?;
        safe_parts(document)?;
        if remote_url(href).is_ok() || href.starts_with("situate:") {
            return Ok(href.into());
        }
        safe_parts(document)?;
        if href.starts_with('#') {
            return Ok(document.into());
        }
        relative_resource(document, href)
    } else {
        if document.is_some() {
            return Err("native.files.link.contextMissing".into());
        }
        let path = path.ok_or("native.files.choose")?;
        safe_parts(path)?;
        Ok(path.into())
    }
}
fn relative_resource(document: &str, target: &str) -> Result<String, String> {
    let target = target.split(['#', '?']).next().unwrap_or("");
    let target = percent_encoding::percent_decode_str(target)
        .decode_utf8()
        .map_err(err)?;
    if target.starts_with("//") {
        return Err("native.files.link.protocolRelative".into());
    }
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        document
            .rsplit_once('/')
            .map(|(parent, _)| parent.split('/').collect())
            .unwrap_or_default()
    };
    for part in target.strip_prefix('/').unwrap_or(&target).split('/') {
        match part {
            "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err("native.files.resource.outsideWorkspace".into());
                }
            }
            _ => {
                safe_parts(part)?;
                parts.push(part);
            }
        }
    }
    let result = parts.join("/");
    safe_parts(&result)?;
    Ok(result)
}
pub(crate) fn read_local(root: &Path, path: &str) -> Result<Vec<u8>, String> {
    read_local_if_present(root, path)?.ok_or_else(|| "native.files.operation.failed".into())
}

fn read_local_if_present(root: &Path, path: &str) -> Result<Option<Vec<u8>>, String> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt, OpenOptionsSyncExt};
    use std::io::Read;
    let parts = safe_parts(path)?;
    let mut dir =
        cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority()).map_err(err)?;
    for part in &parts[..parts.len() - 1] {
        let next =
            match cap_primitives::fs::open_dir_nofollow(&dir.into_std_file(), Path::new(part)) {
                Ok(dir) => dir,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(err(error)),
            };
        dir = cap_std::fs::Dir::from_std_file(next);
    }
    let mut options = cap_std::fs::OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No).nonblock(true);
    let file = match dir.open_with(parts.last().unwrap(), &options) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(err(error)),
    };
    if !file.metadata().map_err(err)?.is_file() {
        return Err("native.files.read.regularOnly".into());
    }
    let mut bytes = Vec::new();
    file.take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(err)?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err("native.files.read.tooLarge".into());
    }
    Ok(Some(bytes))
}
fn working_method_version(
    app: &tauri::AppHandle,
    location: &Location,
    root: Option<&Path>,
) -> Result<Option<TextVersion>, String> {
    if let Some(root) = root {
        return situate_core::content::read_working_method(root).map_err(err);
    }
    let response = native_content(app, location, "workingMethod", "")?;
    response
        .get("text")
        .map(|value| {
            let text = value.as_str().ok_or("native.content.file.invalidUtf8")?;
            if text.len() > 65_536 {
                return Err("native.files.read.tooLarge".into());
            }
            Ok(TextVersion {
                text: text.into(),
                revision: situate_core::content::revision_for_text(text).map_err(err)?,
            })
        })
        .transpose()
}

fn read_bytes(
    app: &tauri::AppHandle,
    location: &Location,
    root: Option<&Path>,
    path: &str,
) -> Result<Vec<u8>, String> {
    safe_parts(path)?;
    if let Some(root) = root {
        return read_local(root, path);
    }
    if path == situate_core::content::WORKING_METHOD_PATH {
        return working_method_version(app, location, None)?
            .map(|version| version.text.into_bytes())
            .ok_or("native.files.provider.noContent".into());
    }
    let response = native_content(app, location, "read", path)?;
    STANDARD
        .decode(
            response["base64"]
                .as_str()
                .ok_or("native.files.provider.noContent")?,
        )
        .map_err(err)
}
fn image_data(
    app: &tauri::AppHandle,
    location: &Location,
    root: Option<&Path>,
    path: &str,
) -> Result<String, String> {
    let bytes = read_bytes(app, location, root, path)?;
    image_bytes(&bytes)
}
pub(crate) fn image_mime_type(bytes: &[u8]) -> Result<&'static str, String> {
    Ok(if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else {
        return Err("native.files.image.unsupported".into());
    })
}
pub(crate) fn image_bytes(bytes: &[u8]) -> Result<String, String> {
    let mime = image_mime_type(bytes)?;
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}
fn provider_list(
    app: &tauri::AppHandle,
    location: &Location,
    path: &str,
) -> Result<Vec<Value>, String> {
    let mut result = Vec::new();
    let mut pending = vec![path.to_owned()];
    while let Some(parent) = pending.pop() {
        let response = native_content(app, location, "list", &parent)?;
        for entry in response["entries"]
            .as_array()
            .ok_or("native.files.provider.invalidListing")?
        {
            let name = entry["name"]
                .as_str()
                .ok_or("native.files.provider.invalidName")?;
            if safe_parts(name)?.len() != 1 {
                return Err("native.files.provider.invalidName".into());
            }
            let path = if parent.is_empty() {
                name.into()
            } else {
                format!("{parent}/{name}")
            };
            let directory = entry["directory"]
                .as_bool()
                .ok_or("native.files.provider.invalidEntry")?;
            if directory {
                pending.push(path.clone());
            }
            result.push(json!({"path":path,"isDirectory":directory}));
            if result.len() > 100_000 {
                return Err("native.files.list.tooLarge".into());
            }
        }
    }
    Ok(result)
}
fn native_content(
    app: &tauri::AppHandle,
    location: &Location,
    operation: &str,
    path: &str,
) -> Result<Value, String> {
    #[cfg(mobile)]
    {
        app.state::<tauri_plugin_workspace_access::Access>()
            .content(json!({"operation":operation,"location":location,"path":path}))
    }
    #[cfg(desktop)]
    {
        let _ = (app, location, operation, path);
        Err("native.files.provider.unavailableOnDevice".into())
    }
}

fn open_external(
    app: &tauri::AppHandle,
    location: &Location,
    root: Option<&Path>,
    path: &str,
) -> Result<(), String> {
    #[cfg(desktop)]
    {
        let _ = (app, location);
        if let Ok(url) = remote_url(path) {
            return launch_default(url.as_str().as_ref());
        }
        let root = root.ok_or("native.files.workspace.folderUnavailable")?;
        require_external_binary(path, &read_local(root, path)?)?;
        launch_default(root.join(path).as_os_str())
    }
    #[cfg(mobile)]
    {
        if remote_url(path).is_err() {
            require_external_binary(path, &read_bytes(app, location, root, path)?)?;
        }
        native_content(app, location, "openExternal", path).map(|_| ())
    }
}
#[cfg(desktop)]
fn session_language(
    app: &tauri::AppHandle,
    session: &Session,
) -> situate_core::localization::Language {
    let defaults = super::device_locale::preferences(app);
    session
        .inner
        .lock()
        .ok()
        .and_then(|content| {
            situate_core::localization::Storage::open(content.root.as_deref()?)
                .ok()?
                .snapshot(&defaults, false)
                .ok()
        })
        .map_or(defaults.language, |p| p.language)
}
fn export(
    app: &tauri::AppHandle,
    session: &Session,
    text: &str,
    path: &str,
) -> Result<bool, String> {
    #[cfg(desktop)]
    {
        let recovered_name = situate_core::messages::text(
            session_language(app, session),
            "native.files.dialog.recoveredName",
        );
        let name = Path::new(path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&recovered_name);
        let Some(destination) = rfd::FileDialog::new()
            .set_title(situate_core::messages::text(
                session_language(app, session),
                "native.files.dialog.export",
            ))
            .set_file_name(name)
            .save_file()
        else {
            return Ok(false);
        };
        let roots = super::workspaces::file_locations(app)
            .into_iter()
            .map(|location| local_root(app, &location))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        let content = session.inner.lock().map_err(err)?;
        require_active(session, &content)?;
        persist_export(&destination, &roots, text)?;
        Ok(true)
    }
    #[cfg(mobile)]
    {
        let _ = session;
        app.state::<tauri_plugin_workspace_access::Access>()
            .content(json!({"operation":"export","text":text,"path":path}))
            .map(|_| true)
    }
}

#[cfg(desktop)]
fn persist_export(
    destination: &Path,
    workspace_roots: &[PathBuf],
    text: &str,
) -> Result<(), String> {
    use std::io::Write;
    let parent = destination
        .parent()
        .ok_or("native.files.export.destinationUnavailable")?
        .canonicalize()
        .map_err(err)?;
    for root in workspace_roots {
        if parent.starts_with(root.canonicalize().map_err(err)?) {
            return Err("native.files.export.outsideWorkspaces".into());
        }
    }
    let destination = parent.join(
        destination
            .file_name()
            .ok_or("native.files.filename.choose")?,
    );
    let mut temp = tempfile::NamedTempFile::new_in(&parent).map_err(err)?;
    temp.write_all(text.as_bytes()).map_err(err)?;
    temp.as_file().sync_all().map_err(err)?;
    let saved = temp
        .persist_noclobber(&destination)
        .map_err(|_| "native.files.export.destinationExists".to_owned())?;
    saved.sync_all().map_err(err)?;
    #[cfg(unix)]
    std::fs::File::open(parent)
        .and_then(|file| file.sync_all())
        .map_err(err)?;
    Ok(())
}

#[cfg(feature = "native-smoke")]
use crate::lifecycle::{Quit, QuitAttempt, cancel_quit};
#[cfg(feature = "native-smoke")]
pub use crate::lifecycle::{approve_smoke_exit, quit_pending, request_quit};

pub(crate) fn pause_for_quit(session: &Session, token: &str, force: bool) -> Result<(), String> {
    let mut content = session.inner.lock().map_err(err)?;
    if !force {
        ensure_secured(&content)?;
    }
    content.paused = Some(token.into());
    Ok(())
}

pub(crate) fn resume_quit(session: &Session, token: &str) {
    let mut content = session
        .inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if content.paused.as_deref() == Some(token) {
        content.paused = None;
    }
}

pub(crate) fn commit_quit(sessions: &[Arc<Session>], force: bool) -> Result<(), String> {
    let mut contents = sessions
        .iter()
        .map(|session| session.inner.lock().map_err(err))
        .collect::<Result<Vec<_>, _>>()?;
    if !force {
        for content in &contents {
            ensure_secured(content)?;
        }
    }
    for (session, content) in sessions.iter().zip(contents.iter_mut()) {
        if force {
            session.detached.store(true, Ordering::Release);
            content.release_stores();
        } else {
            detach(session, content)?;
        }
    }
    Ok(())
}
