#[cfg(any(desktop, target_os = "ios"))]
mod local_history;
#[cfg(test)]
use situate_fixtures::FixtureConversations;
#[cfg(feature = "native-smoke")]
#[path = "../tests/support/workspace_failure_smoke.rs"]
pub mod failure_smoke;
#[cfg(feature = "native-smoke")]
#[path = "../tests/support/workspace_smoke.rs"]
pub mod smoke;

pub mod setup_edit;

#[cfg(any(desktop, target_os = "ios"))]
use crate::sync_account::upload::PrepareError;
#[cfg(any(target_vendor = "apple", windows))]
use crate::sync_account::upload::{self, PreparedRevision, SealContext};
use serde::Serialize;
use situate_core::{workspace_registry::Registry, workspaces::Location};
use std::path::Path;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{Emitter, Manager};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub display: String,
}
impl From<&Location> for Entry {
    fn from(l: &Location) -> Self {
        Self {
            id: l.id.clone(),
            name: l.name.clone(),
            display: workspace_display_path(&l.display),
        }
    }
}
pub(crate) fn workspace_display_path(path: &str) -> String {
    #[cfg(windows)]
    let path = situate_host_windows::fs::display_path(Path::new(path))
        .to_str()
        .unwrap_or(path);
    path.to_owned()
}

#[cfg(all(test, windows))]
#[test]
fn workspace_display_does_not_expose_verbatim_prefix_on_short_drive_paths() {
    let handle = r"\\?\C:\Users\Test\Documents";
    let location = Location {
        id: format!("path:{handle}"),
        name: "Documents".into(),
        display: handle.into(),
        kind: "path".into(),
        handle: handle.into(),
    };
    let entry = Entry::from(&location);
    assert_eq!(entry.display, r"C:\Users\Test\Documents");
    assert_eq!(entry.id, format!("path:{handle}"));
    assert_eq!(location.handle, handle);
}

#[derive(Serialize)]
struct Failure {
    location: Entry,
    message: String,
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct RestoreReport {
    failures: Vec<Failure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restore_save_error: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    ready: bool,
    mobile: bool,
    first_day_creation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_context_path: Option<String>,
    known: Vec<Entry>,
    open: Vec<Entry>,
    current: Option<Entry>,
    ai_setup: bool,
    device_setup: bool,
    onboarding: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    onboarding_flow: Option<OnboardingFlow>,
    #[serde(flatten)]
    restore_report: RestoreReport,
    error: Option<String>,
}
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
enum OnboardingFlow {
    FirstDay,
    Legacy,
}

#[derive(Clone)]
struct Session {
    location: Location,
    diagnostic_identity: Option<String>,
    window: String,
    files: Arc<super::files::Session>,
    operations: Arc<Mutex<u64>>,
    plugin_catalog: Arc<Mutex<situate_core::plugins::runtime::Catalog>>,
    #[cfg(any(target_vendor = "apple", windows))]
    local_changes: Arc<std::sync::atomic::AtomicU64>,
    #[cfg(any(target_vendor = "apple", windows))]
    chat_trees: situate_core::sync_portable_conversations::ChatTrees,
    model_check: Arc<Mutex<Option<String>>>,
    navigation: Arc<situate_core::ai_storage::ConversationCache>,
    preparation: Option<Arc<crate::workspace_preparation::PreparedWorkspace>>,
    opened_at: i64,
    ai_setup: bool,
    device_setup: bool,
}

impl Session {
    fn restart_storage(&mut self, _app: &tauri::AppHandle) {
        self.files = Default::default();
        self.operations = Default::default();
        self.plugin_catalog = Default::default();
        #[cfg(any(target_vendor = "apple", windows))]
        {
            self.chat_trees = Default::default();
        }
        #[cfg(any(desktop, target_os = "ios"))]
        local_history::start(_app, self);
    }
}

#[derive(Clone)]
pub(crate) struct AuthorizationSession(Session);

#[cfg(any(desktop, target_os = "ios"))]
#[derive(PartialEq, Eq)]
pub(crate) struct SyncCaptureStamp {
    operations: u64,
    pub(crate) files: super::files::FileCaptureStamp,
}

#[derive(Clone)]
pub(crate) struct SessionGeneration(std::sync::Weak<Mutex<u64>>);

impl PartialEq for SessionGeneration {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl AuthorizationSession {
    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn chat_trees(&self) -> &situate_core::sync_portable_conversations::ChatTrees {
        &self.0.chat_trees
    }

    pub(crate) fn generation(&self) -> SessionGeneration {
        SessionGeneration(Arc::downgrade(&self.0.operations))
    }

    pub(crate) fn plugin_catalog(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, situate_core::plugins::runtime::Catalog>, String> {
        self.0
            .plugin_catalog
            .lock()
            .map_err(|_| "native.plugins.unavailable".into())
    }

    pub(crate) fn identity(&self) -> usize {
        Arc::as_ptr(&self.0.operations) as usize
    }

    pub(crate) fn workspace_id(&self) -> &str {
        &self.0.location.id
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn workspace_name(&self) -> &str {
        &self.0.location.name
    }

    pub(crate) fn opened_at(&self) -> i64 {
        self.0.opened_at
    }

    pub(crate) fn model_check(&self) -> &Mutex<Option<String>> {
        &self.0.model_check
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn provider(
        &self,
    ) -> Result<&crate::workspace_preparation::PreparedWorkspace, String> {
        if self.0.location.kind != "ios-bookmark" {
            return Err("native.provider.handle.unsupported".into());
        }
        self.0
            .preparation
            .as_deref()
            .ok_or_else(|| "native.provider.access.grantAgain".into())
    }

    pub(crate) fn file_context(&self) -> (Location, Arc<super::files::Session>) {
        (self.0.location.clone(), self.0.files.clone())
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn note_sync_change(&self) {
        self.0.local_changes.fetch_add(1, Ordering::Release);
        self.0.files.checkpoint.notify_one();
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn sync_change(&self) -> &tokio::sync::Notify {
        &self.0.files.sync_dirty
    }

    #[cfg(any(desktop, target_os = "ios"))]
    pub(crate) fn sync_capture_root(&self) -> Result<PathBuf, PrepareError> {
        let session = &self.0;
        session
            .preparation
            .as_ref()
            .filter(|_| session.location.supports_sync())
            .ok_or_else(|| PrepareError::Session("native.workspace.migration.unavailable".into()))?
            .validate_for_capture()
            .map_err(PrepareError::Migration)?;
        Ok(session.location.sync_root()?.canonicalize()?)
    }

    #[cfg(any(desktop, target_os = "ios"))]
    pub(crate) fn capture_at_close<T>(
        &self,
        capture: impl FnOnce(
            &Path,
            &str,
            &mut situate_core::content::ContentStore,
        ) -> Result<T, PrepareError>,
    ) -> Result<T, PrepareError> {
        let session = &self.0;
        let preparation = session
            .preparation
            .as_ref()
            .filter(|_| session.location.supports_sync())
            .ok_or_else(|| {
                PrepareError::Session("native.workspace.migration.unavailable".into())
            })?;
        let root = session.location.sync_root()?.canonicalize()?;
        super::files::with_close_capture(&session.files, &root, |store| {
            preparation
                .validate_for_capture()
                .map_err(PrepareError::Migration)?;
            let captured = capture(&root, &session.location.id, store)?;
            preparation
                .validate_for_capture()
                .map_err(PrepareError::Migration)?;
            Ok(captured)
        })
        .map_err(PrepareError::Session)?
    }

    #[cfg(any(desktop, target_os = "ios"))]
    pub(crate) fn check_sync_capture_open(&self) -> Result<(), String> {
        if self.0.files.close_ready.load(Ordering::Acquire) {
            return Err("native.files.workspace.closing".into());
        }
        Ok(())
    }
}

#[cfg(test)]
impl AuthorizationSession {
    #[cfg(desktop)]
    pub(crate) fn with_preparation(
        mut self,
        preparation: crate::workspace_preparation::PreparedWorkspace,
    ) -> Self {
        self.0.preparation = Some(Arc::new(preparation));
        self
    }

    pub(crate) fn for_test() -> Self {
        Self(Session {
            location: Location {
                id: "authorization-test".into(),
                name: "Authorization test".into(),
                display: "Authorization test".into(),
                kind: "path".into(),
                handle: "authorization-test".into(),
            },
            diagnostic_identity: None,
            window: "main".into(),
            files: Arc::new(super::files::Session::default()),
            operations: Arc::new(Mutex::new(0)),
            plugin_catalog: Default::default(),
            #[cfg(any(target_vendor = "apple", windows))]
            local_changes: Default::default(),
            #[cfg(any(target_vendor = "apple", windows))]
            chat_trees: Default::default(),
            model_check: Default::default(),
            navigation: Default::default(),
            preparation: None,
            opened_at: 0,
            ai_setup: false,
            device_setup: false,
        })
    }
}

struct Inner {
    registry: Registry,
    path: PathBuf,
    sessions: Vec<Session>,
    parents: HashMap<String, Location>,
    ready: bool,
    error: Option<String>,
    restore_report: RestoreReport,
    #[cfg(desktop)]
    next: u64,
}
pub struct Workspaces {
    #[cfg(any(target_vendor = "apple", windows))]
    turns: crate::ai::TurnActivity,
    inner: Mutex<Inner>,
    quitting: AtomicBool,
}

impl Workspaces {
    fn diagnostic_session(
        &self,
        window: &str,
        runtime_scope: &str,
        mobile: bool,
    ) -> Option<(String, Arc<super::files::Session>)> {
        let inner = self.inner.try_lock().ok()?;
        self.diagnostic_binding(&inner, window, runtime_scope, mobile)
    }

    fn diagnostic_binding(
        &self,
        inner: &Inner,
        window: &str,
        runtime_scope: &str,
        mobile: bool,
    ) -> Option<(String, Arc<super::files::Session>)> {
        if self.quitting.load(Ordering::Relaxed) {
            return None;
        }
        let session = storage_session(&inner.sessions, window, runtime_scope, mobile).ok()?;
        Some((session.diagnostic_identity.clone()?, session.files.clone()))
    }

    // Lock order: session leases (workspace ID order for quit), registry, quit state, participants.
    // Operation callbacks retain only their session lease and must not acquire another lease.
    fn current_session(
        &self,
        window: &str,
        expected: &str,
        mobile: bool,
    ) -> Result<Session, String> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| "native.workspace.state.unavailable")?;
        scoped_session(&inner.sessions, window, expected, mobile).cloned()
    }

    fn with_operation<T>(
        &self,
        window: &str,
        expected: &str,
        mobile: bool,
        quit_pending: impl FnOnce() -> bool,
        operation: impl FnOnce(&Location) -> Result<T, String>,
    ) -> Result<T, String> {
        let candidate = self.current_session(window, expected, mobile)?;
        self.with_operation_candidate(
            window,
            expected,
            mobile,
            candidate,
            quit_pending,
            |location, revision| {
                *revision = revision.wrapping_add(1);
                operation(location)
            },
        )
    }

    fn with_operation_candidate<T>(
        &self,
        window: &str,
        expected: &str,
        mobile: bool,
        candidate: Session,
        quit_pending: impl FnOnce() -> bool,
        operation: impl FnOnce(&Location, &mut u64) -> Result<T, String>,
    ) -> Result<T, String> {
        // Never wait for a workspace lease while holding the registry. Revalidate after waiting:
        // the same workspace ID may now belong to a newly opened session.
        let mut lease = candidate
            .operations
            .lock()
            .map_err(|_| "native.workspace.operations.unavailable")?;
        let location = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "native.workspace.state.unavailable")?;
            let current = scoped_session(&inner.sessions, window, expected, mobile)?;
            require_generation(Some(current), Some(&candidate))?;
            if self.quitting.load(Ordering::SeqCst) || quit_pending() {
                return Err("native.workspace.quitting".into());
            }
            current.location.clone()
        };
        operation(&location, &mut lease)
    }

    fn with_open_storage_operation<T>(
        &self,
        window: &str,
        expected: &str,
        mobile: bool,
        operation: impl FnOnce(&Location) -> Result<T, String>,
    ) -> Result<T, String> {
        self.with_open_storage_access(window, expected, mobile, |location, revision| {
            *revision = revision.wrapping_add(1);
            operation(location)
        })
    }

    fn with_open_storage_access<T>(
        &self,
        window: &str,
        expected: &str,
        mobile: bool,
        operation: impl FnOnce(&Location, &mut u64) -> Result<T, String>,
    ) -> Result<T, String> {
        let candidate = self.storage_candidate(window, expected, mobile)?;
        self.with_storage_candidate(window, expected, mobile, candidate, operation)
    }

    fn storage_candidate(
        &self,
        window: &str,
        expected: &str,
        mobile: bool,
    ) -> Result<Session, String> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| "native.workspace.state.unavailable")?;
        storage_session(&inner.sessions, window, expected, mobile).cloned()
    }

    fn with_storage_candidate<T>(
        &self,
        window: &str,
        expected: &str,
        mobile: bool,
        candidate: Session,
        operation: impl FnOnce(&Location, &mut u64) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut lease = candidate
            .operations
            .lock()
            .map_err(|_| "native.workspace.operations.unavailable")?;
        let location = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "native.workspace.state.unavailable")?;
            let current = storage_session(&inner.sessions, window, expected, mobile)?;
            require_generation(Some(current), Some(&candidate))?;
            if self.quitting.load(Ordering::SeqCst) {
                return Err("native.workspace.quitting".into());
            }
            current.location.clone()
        };
        #[cfg(any(desktop, target_os = "ios"))]
        let before = *lease;
        let result = operation(&location, &mut lease);
        #[cfg(any(desktop, target_os = "ios"))]
        if before != *lease {
            candidate.files.checkpoint.notify_one();
        }
        result
    }

    fn authorization_session(
        &self,
        window: &str,
        expected: &str,
        mobile: bool,
        quit_pending: impl FnOnce() -> bool,
    ) -> Result<AuthorizationSession, String> {
        let candidate = self.current_session(window, expected, mobile)?;
        self.authorize_candidate(window, expected, mobile, candidate, quit_pending)
    }

    fn authorize_candidate(
        &self,
        window: &str,
        expected: &str,
        mobile: bool,
        candidate: Session,
        quit_pending: impl FnOnce() -> bool,
    ) -> Result<AuthorizationSession, String> {
        if candidate.window != window {
            return Err("native.workspace.session.inactive".into());
        }
        self.with_operation_candidate(
            window,
            expected,
            mobile,
            candidate.clone(),
            quit_pending,
            |_, _| Ok(AuthorizationSession(candidate)),
        )
    }

    pub(crate) fn with_authorization_session<T>(
        &self,
        window: &str,
        authorization: &AuthorizationSession,
        quit_pending: impl FnOnce() -> bool,
        operation: impl FnOnce(&Location) -> Result<T, String>,
    ) -> Result<T, String> {
        self.with_authorization_lease(
            window,
            authorization,
            quit_pending,
            true,
            |location, revision| {
                *revision = revision.wrapping_add(1);
                operation(location)
            },
        )
    }

    pub(crate) fn with_retained_storage_read<T>(
        &self,
        window: &str,
        session: &AuthorizationSession,
        operation: impl FnOnce(&Location) -> Result<T, String>,
    ) -> Result<T, String> {
        self.with_authorization_lease(
            window,
            session,
            || false,
            true,
            |location, _| operation(location),
        )
    }

    fn with_authorization_lease<T>(
        &self,
        window: &str,
        authorization: &AuthorizationSession,
        quit_pending: impl FnOnce() -> bool,
        wait: bool,
        operation: impl FnOnce(&Location, &mut u64) -> Result<T, String>,
    ) -> Result<T, String> {
        let candidate = &authorization.0;
        if candidate.window != window {
            return Err("native.workspace.session.inactive".into());
        }
        let mut lease = if wait {
            candidate
                .operations
                .lock()
                .map_err(|_| "native.workspace.operations.unavailable")?
        } else {
            candidate
                .operations
                .try_lock()
                .map_err(|_| "native.workspace.operations.unavailable")?
        };
        let location = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "native.workspace.state.unavailable")?;
            let current = inner
                .sessions
                .iter()
                .find(|session| {
                    session.location.id == candidate.location.id && session.window == window
                })
                .ok_or("native.workspace.session.inactive")?;
            require_generation(Some(current), Some(candidate))?;
            if self.quitting.load(Ordering::SeqCst) || quit_pending() {
                return Err("native.workspace.quitting".into());
            }
            current.location.clone()
        };
        operation(&location, &mut lease)
    }

    #[cfg(any(desktop, target_os = "ios"))]
    fn try_sync_admission<'a>(
        &self,
        window: &str,
        authorization: &'a AuthorizationSession,
        quit_pending: impl FnOnce() -> bool,
    ) -> Result<std::sync::MutexGuard<'a, u64>, PrepareError> {
        let lease = authorization
            .0
            .operations
            .try_lock()
            .map_err(|error| match error {
                std::sync::TryLockError::WouldBlock => PrepareError::SourceBusy,
                std::sync::TryLockError::Poisoned(_) => {
                    PrepareError::Session("native.workspace.operations.unavailable".into())
                }
            })?;
        self.with_authorized_control(window, authorization, quit_pending, || {
            authorization.check_sync_capture_open()
        })
        .map_err(PrepareError::Session)?;
        Ok(lease)
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) async fn prepare_after_replies<F>(
        &self,
        scope: &str,
        authorize: impl Fn() -> Result<(), String>,
        mut waiting: impl FnMut(bool),
        mut prepare: impl FnMut() -> F,
    ) -> Result<PreparedRevision, PrepareError>
    where
        F: Future<Output = Result<PreparedRevision, PrepareError>>,
    {
        loop {
            if self.turns.has_live_reply(scope) == Some(true) {
                waiting(true);
                while self.turns.has_live_reply(scope) == Some(true) {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    authorize().map_err(PrepareError::Session)?;
                }
                waiting(false);
            }
            let result = prepare().await;
            // A reply may start during capture. Only retry the local snapshot,
            // never account setup or publication.
            if !matches!(result, Err(PrepareError::SourceBusy))
                || self.turns.has_live_reply(scope) != Some(true)
            {
                return result;
            }
        }
    }

    #[cfg(any(desktop, target_os = "ios"))]
    pub(crate) fn checkpoint_stamp(
        &self,
        window: &str,
        authorization: &AuthorizationSession,
        quit_pending: impl FnOnce() -> bool,
    ) -> Result<SyncCaptureStamp, PrepareError> {
        let stamp = self.sync_capture_stamp(window, authorization, quit_pending)?;
        // A running turn saves several recoverable journal prefixes. A peer
        // opening one would treat it as an interrupted local execution.
        #[cfg(any(target_vendor = "apple", windows))]
        if self.turns.has_live_reply(authorization.workspace_id()) != Some(false) {
            return Err(PrepareError::SourceBusy);
        }
        Ok(stamp)
    }

    #[cfg(any(desktop, target_os = "ios"))]
    pub(crate) fn sync_capture_stamp(
        &self,
        window: &str,
        authorization: &AuthorizationSession,
        quit_pending: impl FnOnce() -> bool,
    ) -> Result<SyncCaptureStamp, PrepareError> {
        let lease = self.try_sync_admission(window, authorization, quit_pending)?;
        Ok(SyncCaptureStamp {
            operations: *lease,
            files: super::files::sync_capture_stamp(&authorization.0.files)?,
        })
    }

    #[cfg(any(desktop, target_os = "ios"))]
    #[cfg_attr(
        all(not(test), not(any(target_vendor = "apple", windows))),
        expect(
            dead_code,
            reason = "Open-workspace setup is currently unavailable on this platform."
        )
    )]
    pub(crate) fn with_sync_capture<T>(
        &self,
        window: &str,
        authorization: &AuthorizationSession,
        quit_pending: impl FnOnce() -> bool,
        capture: impl FnOnce(
            &Path,
            &str,
            &situate_core::content::ContentStore,
        ) -> Result<T, PrepareError>,
    ) -> Result<T, PrepareError> {
        let session = &authorization.0;
        self.with_authorization_session(window, authorization, quit_pending, |location| {
            let preparation = session
                .preparation
                .as_ref()
                .filter(|_| location.supports_sync())
                .ok_or("native.workspace.migration.unavailable")?;
            if let Err(error) = preparation.validate_for_capture() {
                return Ok(Err(PrepareError::Migration(error)));
            }
            let root = match location.sync_root().and_then(|path| path.canonicalize()) {
                Ok(root) => root,
                Err(error) => return Ok(Err(error.into())),
            };
            let captured = super::files::with_capture_store(&session.files, &root, |store| {
                let captured = capture(&root, &location.id, store)?;
                preparation
                    .validate_for_capture()
                    .map_err(PrepareError::Migration)?;
                Ok(captured)
            });
            Ok(captured.flatten())
        })
        .map_err(PrepareError::Session)?
    }

    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn with_sync_writer<T>(
        &self,
        window: &str,
        authorization: &AuthorizationSession,
        quit_pending: impl FnOnce() -> bool,
        expected: &SyncCaptureStamp,
        apply: impl FnOnce(&Path, &str, &mut situate_core::content::ContentStore) -> T,
    ) -> Result<T, PrepareError> {
        let mut operations = self.try_sync_admission(window, authorization, quit_pending)?;
        if *operations != expected.operations {
            return Err(PrepareError::SourceChanged);
        }
        let root = authorization.sync_capture_root()?;
        super::files::with_sync_writer(&authorization.0.files, &root, &expected.files, |store| {
            *operations = operations.wrapping_add(1);
            apply(&root, authorization.workspace_id(), store)
        })
    }

    fn with_authorized_read<P, T>(
        &self,
        window: &str,
        authorization: &AuthorizationSession,
        quit_pending: impl Fn() -> bool,
        prepare: impl FnOnce(&Location) -> Result<P, String>,
        read: impl FnOnce(&P) -> Result<T, String>,
    ) -> Result<T, String> {
        // Some callers can still prepare legacy state while opening a reader.
        let prepared =
            self.with_authorization_session(window, authorization, &quit_pending, prepare)?;
        let result = read(&prepared);
        self.with_authorization_session(window, authorization, quit_pending, |_| result)
    }

    fn with_workspace_inspection<P, T>(
        &self,
        window: &str,
        authorization: &AuthorizationSession,
        quit_pending: impl Fn() -> bool,
        prepare: impl FnOnce(&Location) -> Result<P, String>,
        read: impl FnOnce(&P) -> Result<T, String>,
    ) -> Result<T, String> {
        let prepared = self.with_authorization_lease(
            window,
            authorization,
            &quit_pending,
            true,
            |location, _| prepare(location),
        )?;
        let result = read(&prepared);
        self.with_authorization_lease(window, authorization, quit_pending, true, |_, _| result)
    }

    fn with_close_session<T>(
        &self,
        window: &str,
        id: &str,
        mobile: bool,
        operation: impl FnOnce(Option<&Session>) -> Result<T, String>,
    ) -> Result<T, String> {
        let candidate = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "native.workspace.state.unavailable")?;
            if let Some(error) = &inner.error {
                return Err(error.clone());
            }
            let session = inner.sessions.iter().find(|s| s.location.id == id);
            if !mobile
                && !is_entry_window(&inner, window)
                && !session.is_some_and(|s| s.window == window)
            {
                return Err("native.workspace.close.other".into());
            }
            session.cloned()
        };
        let _lease = candidate
            .as_ref()
            .map(|session| session.operations.lock())
            .transpose()
            .map_err(|_| "native.workspace.operations.unavailable")?;
        {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "native.workspace.state.unavailable")?;
            require_generation(
                inner.sessions.iter().find(|s| s.location.id == id),
                candidate.as_ref(),
            )?;
        }
        operation(candidate.as_ref())
    }

    pub(crate) fn authorization_expired(
        &self,
        window: &str,
        authorization: &AuthorizationSession,
    ) -> Result<bool, String> {
        let candidate = &authorization.0;
        let inner = self
            .inner
            .lock()
            .map_err(|_| "native.workspace.state.unavailable")?;
        let current = inner.sessions.iter().find(|session| {
            session.location.id == candidate.location.id && session.window == window
        });
        Ok(candidate.window != window || require_generation(current, Some(candidate)).is_err())
    }

    pub(crate) fn with_authorized_control<T>(
        &self,
        window: &str,
        authorization: &AuthorizationSession,
        quit_pending: impl FnOnce() -> bool,
        control: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let candidate = &authorization.0;
        let inner = self
            .inner
            .lock()
            .map_err(|_| "native.workspace.state.unavailable")?;
        if candidate.window != window {
            return Err("native.workspace.session.inactive".into());
        }
        let current = inner
            .sessions
            .iter()
            .find(|session| {
                session.location.id == candidate.location.id && session.window == window
            })
            .ok_or("native.workspace.session.inactive")?;
        require_generation(Some(current), Some(candidate))?;
        if self.quitting.load(Ordering::SeqCst) || quit_pending() {
            return Err("native.workspace.quitting".into());
        }
        // Order workspace closure with control without waiting for I/O; control must not re-enter the registry.
        control()
    }

    fn with_close_control<T>(
        &self,
        window: &str,
        scope: &str,
        mobile: bool,
        blocked: impl FnOnce() -> bool,
        control: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| "native.workspace.state.unavailable")?;
        // The chooser can close a different session in the same mobile window.
        // Keep the registry locked through control so a reopen cannot replace it.
        storage_session(&inner.sessions, window, scope, mobile)?;
        if mobile && (self.quitting.load(Ordering::SeqCst) || blocked()) {
            return Err("native.workspace.close.quitting".into());
        }
        control()
    }

    fn with_quit_sessions<T>(&self, operation: impl FnOnce(&Inner) -> T) -> T {
        loop {
            let mut sessions = self.inner.lock().unwrap().sessions.clone();
            sessions.sort_by(|a, b| a.location.id.cmp(&b.location.id));
            let _leases: Vec<_> = sessions
                .iter()
                .map(|session| session.operations.lock().unwrap())
                .collect();
            let inner = self.inner.lock().unwrap();
            if inner.sessions.len() != sessions.len()
                || sessions.iter().any(|candidate| {
                    require_generation(
                        inner
                            .sessions
                            .iter()
                            .find(|s| s.location.id == candidate.location.id),
                        Some(candidate),
                    )
                    .is_err()
                })
            {
                continue;
            }
            // The registry and all session leases stay held until quit admission is published.
            return operation(&inner);
        }
    }
}

fn require_generation(
    current: Option<&Session>,
    candidate: Option<&Session>,
) -> Result<(), String> {
    match (current, candidate) {
        (None, None) => Ok(()),
        (Some(current), Some(candidate))
            if Arc::ptr_eq(&current.operations, &candidate.operations) =>
        {
            Ok(())
        }
        _ => Err(
            "This workspace session has changed. Retry the action in its current window.".into(),
        ),
    }
}

fn emit(app: &tauri::AppHandle) {
    let _ = app.emit("workspaces-changed", ());
}
fn native(
    app: &tauri::AppHandle,
    operation: &str,
    location: Option<&Location>,
    name: Option<&str>,
) -> Result<Option<Location>, String> {
    #[cfg(mobile)]
    {
        let payload = serde_json::json!({"operation": operation, "location": location, "name": name.unwrap_or("")});
        #[cfg(target_os = "ios")]
        let payload = if operation == "createForOnboarding" {
            let mut payload = payload;
            payload["initialOnboarding"] = situate_core::onboarding::initial_record_json()?.into();
            payload["initialFirstDay"] = situate_core::first_day::initial_record_json()?.into();
            payload
        } else {
            payload
        };
        let response = app
            .state::<tauri_plugin_workspace_access::Access>()
            .request(payload)?;
        serde_json::from_value(
            response
                .get("location")
                .cloned()
                .unwrap_or(serde_json::Value::Null),
        )
        .map_err(|_| "native.workspace.provider.invalidResponse".into())
    }
    #[cfg(desktop)]
    {
        use situate_core::workspaces as fs;
        let path = || -> Result<&Path, String> {
            let loc = location.ok_or("native.workspace.folder.choose")?;
            if loc.kind != "path" {
                return Err("native.workspace.handle.unsupportedOnDevice".into());
            }
            Ok(Path::new(&loc.handle))
        };
        match operation {
            "default" => Ok(app
                .path()
                .document_dir()
                .ok()
                .and_then(|p| fs::location(&p).ok())),
            "pick" => rfd::FileDialog::new()
                .set_title(situate_core::messages::text(
                    super::device_locale::preferences(app).language,
                    "native.workspace.dialog.chooseFolder",
                ))
                .pick_folder()
                .map(|p| fs::location(&p))
                .transpose(),
            "inspect" => fs::inspect(path()?).map(Some),
            "create" => {
                fs::create_for_first_day(path()?, name.ok_or("native.workspace.name.required")?)
                    .map(Some)
            }
            _ => Err("native.workspace.operation.unknownFolder".into()),
        }
    }
}
fn inspect(app: &tauri::AppHandle, l: &Location) -> Result<Location, String> {
    native(app, "inspect", Some(l), None)?.ok_or("native.workspace.provider.noLocation".into())
}
fn admit_diagnostic_identity(app: &tauri::AppHandle, location: &Location) -> Option<String> {
    #[cfg(desktop)]
    {
        let _ = app;
        (location.kind == "path")
            .then(|| situate_core::workspace_identity::admit(Path::new(&location.handle)))
            .flatten()
    }
    #[cfg(mobile)]
    {
        let response = app
            .state::<tauri_plugin_workspace_access::Access>()
            .request(serde_json::json!({"operation": "identity", "location": location}))
            .ok()?;
        let id = response.get("workspaceId")?.as_str()?;
        let document = serde_json::to_vec(&serde_json::json!({"version": 1, "id": id})).ok()?;
        situate_core::workspace_identity::validate(&document)
    }
}

pub fn diagnostic_session(
    app: &tauri::AppHandle,
    window: &str,
    runtime_scope: &str,
) -> Option<(String, Arc<super::files::Session>)> {
    app.try_state::<Workspaces>()?
        .diagnostic_session(window, runtime_scope, cfg!(mobile))
}

pub async fn diagnostic_registration(
    app: tauri::AppHandle,
    window: String,
    runtime_scope: String,
) -> Option<(String, Arc<super::files::Session>)> {
    // Registration may wait for workspace admission, but never on the event/UI path.
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.try_state::<Workspaces>()?;
        let inner = state.inner.lock().ok()?;
        state.diagnostic_binding(&inner, &window, &runtime_scope, cfg!(mobile))
    })
    .await
    .ok()
    .flatten()
}

fn persist(inner: &mut Inner, next: Registry) -> Result<(), String> {
    next.save(&inner.path)?;
    inner.registry = next;
    Ok(())
}
#[cfg(desktop)]
fn entry_window(inner: &mut Inner, app: &tauri::AppHandle) -> Result<(), String> {
    let main = app
        .webview_windows()
        .into_values()
        .find(|window| is_entry_window(inner, window.label()));
    let main = if let Some(main) = main {
        main
    } else {
        inner.next += 1;
        let mut config = app
            .config()
            .app
            .windows
            .iter()
            .find(|config| config.label == "main")
            .cloned()
            .ok_or("native.workspace.window.entryUnavailable")?;
        config.label = format!("workspace-{}", inner.next);
        crate::windows::build(app, config).map_err(|_| "native.workspace.window.openFailed")?
    };
    crate::updates::activity(app);
    main.set_title(&app.package_info().name)
        .and_then(|_| main.show())
        .map_err(|_| "native.workspace.window.entryShowFailed")?;
    main.set_focus()
        .map_err(|_| "native.workspace.window.entryFocusFailed".into())
}
fn is_entry_window(inner: &Inner, window: &str) -> bool {
    (window == "main" || window.starts_with("workspace-"))
        && !inner
            .sessions
            .iter()
            .any(|session| session.window == window)
}
#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn is_sync_chooser(app: &tauri::AppHandle, window: &str) -> bool {
    app.state::<Workspaces>().inner.lock().is_ok_and(|inner| {
        // On iOS the chooser shares the main webview with all open workspaces.
        inner.error.is_none()
            && if cfg!(target_os = "ios") {
                window == "main"
            } else {
                is_entry_window(&inner, window)
            }
    })
}

#[cfg(mobile)]
fn entry_window(_inner: &mut Inner, app: &tauri::AppHandle) -> Result<(), String> {
    let main = app
        .get_webview_window("main")
        .ok_or("native.workspace.window.entryUnavailable")?;
    main.show()
        .and_then(|_| main.set_focus())
        .map_err(|_| "native.workspace.window.entryShowFailed".into())
}
fn prepare_session(
    sessions: &[Session],
    location: &Location,
    prepare: impl FnOnce() -> Result<Arc<crate::workspace_preparation::PreparedWorkspace>, String>,
) -> Result<Option<Arc<crate::workspace_preparation::PreparedWorkspace>>, String> {
    if let Some(session) = sessions.iter().find(|s| s.location.id == location.id) {
        // Acquire the refreshed picker grant before checking the pinned directories.
        // Reusing the expired grant would make reauthorization impossible.
        #[cfg(target_os = "ios")]
        if location.kind == "ios-bookmark" {
            let refreshed = prepare()?;
            if let Some(previous) = &session.preparation {
                previous.validate()?;
            }
            return Ok(Some(refreshed));
        }
        if let Some(preparation) = &session.preparation {
            preparation.validate()?;
        }
        return Ok(session.preparation.clone());
    }
    prepare().map(Some)
}

fn open(
    inner: &mut Inner,
    app: &tauri::AppHandle,
    location: Location,
    remember: bool,
    origin: Option<&str>,
) -> Result<(), String> {
    open_selected(
        inner,
        app,
        location,
        remember,
        origin,
        OpenMode::Local {
            creation_window: None,
            accent: None,
        },
    )
}

#[derive(Clone, Copy)]
enum OpenMode<'a> {
    Local {
        creation_window: Option<&'a str>,
        accent: Option<situate_core::appearance::Accent>,
    },
    #[cfg(any(target_vendor = "apple", windows))]
    Restored(&'a situate_core::sync_portable_inventory::InstalledAdmission<'a>),
}

fn open_selected(
    inner: &mut Inner,
    app: &tauri::AppHandle,
    location: Location,
    remember: bool,
    origin: Option<&str>,
    mode: OpenMode<'_>,
) -> Result<(), String> {
    #[cfg_attr(mobile, allow(unused_variables))]
    let (creation_window, accent) = match mode {
        OpenMode::Local {
            creation_window,
            accent,
        } => (creation_window, accent),
        #[cfg(any(target_vendor = "apple", windows))]
        OpenMode::Restored(_) => (None, None),
    };
    if crate::lifecycle::quit_pending(app)
        || crate::recovery::admission_held(app, Some(&location.id))
    {
        return Err("native.workspace.open.quitting".into());
    }
    let existing = inner
        .sessions
        .iter()
        .position(|s| s.location.id == location.id);
    let known_local = inner
        .registry
        .known
        .iter()
        .chain(&inner.registry.restore)
        .any(|old| {
            old.id == location.id && old.kind == location.kind && old.handle == location.handle
        });
    let preparation = prepare_session(&inner.sessions, &location, || match mode {
        OpenMode::Local { .. } => {
            crate::workspace_preparation::prepare(app, &location, known_local, origin).map(Arc::new)
        }
        #[cfg(target_os = "ios")]
        OpenMode::Restored(installed) => crate::workspace_preparation::prepare_ios_installation(
            app, &location, installed, origin,
        )
        .map(Arc::new),
        #[cfg(any(target_os = "macos", windows))]
        OpenMode::Restored(installed) => crate::workspace_preparation::prepare_installation(
            &crate::workspace_preparation::device_profile(app)?,
            installed,
            origin.map(|label| (app, label)),
        )?
        .with_device_activation(app, installed.path())
        .map(Arc::new),
    })?;
    #[cfg(any(target_vendor = "apple", windows))]
    let restored_identity = match mode {
        OpenMode::Restored(installed) => Some(
            installed
                .workspace_identity()
                .map_err(|_| "syncRestore.destinationChanged")?,
        ),
        OpenMode::Local { .. } => None,
    };
    if let Some(accent) = accent {
        let root = super::files::local_root(app, &location)?.ok_or("native.appearance.readOnly")?;
        situate_core::appearance::Storage::open(&root)?.update(accent, None)?;
    }
    let onboarding = onboarding_incomplete(app, &location)?;
    let device_setup = if let Some(index) = existing {
        inner.sessions[index].device_setup
    } else if !onboarding
        && cfg!(any(desktop, target_os = "ios"))
        && let Some(root) = crate::files::local_root(app, &location)?
    {
        situate_core::plugins::device_setup::begin_workspace_setup(
            &root,
            known_local && matches!(mode, OpenMode::Local { .. }),
        )?
    } else {
        false
    };
    #[cfg(desktop)]
    let title = format!("{} — {}", location.name, app.package_info().name);
    #[cfg(desktop)]
    let window = if let Some(index) = existing {
        app.get_webview_window(&inner.sessions[index].window)
            .ok_or("native.workspace.window.unavailable")?
    } else if let Some(label) = creation_window {
        if inner.sessions.iter().any(|session| session.window == label) {
            return Err("native.workspace.window.unavailable".into());
        }
        app.get_webview_window(label)
            .ok_or("native.workspace.window.unavailable")?
    } else {
        inner.next += 1;
        let label = format!("workspace-{}", inner.next);
        crate::windows::build(
            app,
            tauri::utils::config::WindowConfig {
                label,
                title: title.clone(),
                url: tauri::WebviewUrl::App("index.html".into()),
                width: if cfg!(feature = "native-smoke") {
                    768.
                } else {
                    1280.
                },
                height: 800.,
                min_width: Some(320.),
                min_height: Some(360.),
                visible: false,
                drag_drop_enabled: false,
                ..Default::default()
            },
        )
        .map_err(|_| "native.workspace.window.openFailed")?
    };
    let mut next = inner.registry.clone();
    next.opened(location.clone(), remember);
    let register = || -> Result<(), String> {
        #[cfg(any(target_vendor = "apple", windows))]
        if let OpenMode::Restored(installed) = mode {
            preparation
                .as_ref()
                .ok_or("syncRestore.destinationChanged")?
                .matches_installation(installed)?;
            installed
                .verify()
                .map_err(|_| "syncRestore.destinationChanged")?;
        }
        persist(inner, next)
    };
    if let Err(e) = register() {
        #[cfg(desktop)]
        if existing.is_none() && creation_window.is_none() {
            let _ = window.destroy();
        }
        return Err(situate_core::messages::error(
            "native.workspace.open.rememberFailed",
            serde_json::json!({"error": e}),
        ));
    }
    #[cfg(desktop)]
    window
        .set_title(&title)
        .map_err(|_| "native.workspace.window.presentFailed")?;
    #[cfg(any(target_vendor = "apple", windows))]
    let local_changes = existing
        .map(|index| inner.sessions[index].local_changes.clone())
        .unwrap_or_default();
    #[cfg(any(target_vendor = "apple", windows))]
    let chat_trees = existing
        .map(|index| inner.sessions[index].chat_trees.clone())
        .unwrap_or_default();
    let navigation = existing
        .map(|index| inner.sessions[index].navigation.clone())
        .unwrap_or_default();
    let (files, operations, model_check, diagnostic_identity, opened_at) =
        if let Some(index) = existing {
            let session = inner.sessions.remove(index);
            (
                session.files,
                session.operations,
                session.model_check,
                session.diagnostic_identity,
                session.opened_at,
            )
        } else {
            (
                Arc::new(super::files::Session::default()),
                Arc::new(Mutex::new(0)),
                Default::default(),
                match mode {
                    OpenMode::Local { .. } => {
                        #[cfg(target_os = "ios")]
                        if location.kind == "ios-bookmark" {
                            preparation
                                .as_ref()
                                .and_then(|p| p.provider_identity.get().cloned())
                        } else {
                            admit_diagnostic_identity(app, &location)
                        }
                        #[cfg(not(target_os = "ios"))]
                        admit_diagnostic_identity(app, &location)
                    }
                    #[cfg(any(target_vendor = "apple", windows))]
                    OpenMode::Restored(_) => restored_identity,
                },
                crate::plugin_scheduling::now(),
            )
        };
    super::localization::initialize(app, &location);
    inner.sessions.push(Session {
        diagnostic_identity,
        #[cfg(any(target_vendor = "apple", windows))]
        local_changes,
        #[cfg(any(target_vendor = "apple", windows))]
        chat_trees,
        files,
        operations,
        model_check,
        plugin_catalog: Default::default(),
        navigation,
        preparation,
        location,
        opened_at,
        ai_setup: onboarding,
        device_setup,
        #[cfg(desktop)]
        window: window.label().to_owned(),
        #[cfg(mobile)]
        window: "main".into(),
    });
    #[cfg(desktop)]
    {
        crate::updates::activity(app);
        if creation_window.is_none()
            && window
                .show()
                .and_then(|_| window.unminimize())
                .and_then(|_| window.set_focus())
                .is_err()
        {
            if existing.is_none() {
                inner.sessions.pop();
                let _ = window.destroy();
            }
            return Err("native.workspace.window.presentFailed".into());
        }
        for entry in app.webview_windows().into_values() {
            if is_entry_window(inner, entry.label()) {
                let _ = entry.hide();
            }
        }
    }
    if existing.is_none() {
        #[cfg(any(desktop, target_os = "ios"))]
        if let Some(session) = inner.sessions.last() {
            local_history::start(app, session);
        }
        crate::diagnostics::workspace_event(
            app,
            inner
                .sessions
                .last()
                .and_then(|s| s.diagnostic_identity.as_deref()),
            true,
        );
    }
    #[cfg(any(target_vendor = "apple", windows))]
    if let Some(session) = inner.sessions.last() {
        crate::sync_account::setup::exchange::runtime::start(
            app,
            &session.window,
            &session.location.id,
        );
    }
    Ok(())
}
fn close_session(app: &tauri::AppHandle, window: &str, id: &str) -> Result<bool, String> {
    close_session_with_sync(app, window, id, false)
}

fn close_session_with_sync(
    app: &tauri::AppHandle,
    window: &str,
    id: &str,
    close_with_pending_sync: bool,
) -> Result<bool, String> {
    let state = app.state::<Workspaces>();
    let process_window = {
        let inner = state
            .inner
            .lock()
            .map_err(|_| "native.workspace.state.unavailable")?;
        let session = inner
            .sessions
            .iter()
            .find(|session| session.location.id == id);
        if !cfg!(mobile)
            && !is_entry_window(&inner, window)
            && !session.is_some_and(|session| session.window == window)
        {
            return Err("native.workspace.close.other".into());
        }
        if let Some(session) = session {
            let processes = crate::plugin_host::prepare_process_close(app, id)?;
            // File operations can be waiting on the shell's mutation lock. Ask before taking their lease.
            #[cfg(ios_shell_worker)]
            let waiting = processes || crate::ai::hold_active_conversation_close(app, id)?;
            #[cfg(not(ios_shell_worker))]
            let waiting = processes;
            if waiting {
                if !processes {
                    super::files::resume_close(&session.files);
                }
                Some((session.window.clone(), processes))
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some((window, processes)) = process_window {
        let _ = app.emit_to(
            &window,
            "ai-close-requested",
            serde_json::json!({"scope":id,"processes":processes}),
        );
        return Ok(false);
    }
    use crate::lifecycle::CloseOutcome;
    #[cfg(any(target_vendor = "apple", windows))]
    use crate::sync_account::setup::exchange::runtime::close as sync_close;
    #[cfg(any(target_vendor = "apple", windows))]
    let mut blocked = None;
    let result = state.with_close_session(window, id, cfg!(mobile), |participant| {
        if close_with_pending_sync && !participant.is_some_and(|session| session.window == window) {
            return Err("native.workspace.close.other".into());
        }
        let outcome = crate::lifecycle::close_workspace(
            app,
            id,
            participant.map(|session| (session.window.as_str(), session.files.as_ref())),
            || {
                #[cfg(any(target_vendor = "apple", windows))]
                if !close_with_pending_sync
                    && let Some(session) = participant
                    && let Some(reason) = sync_close::check(
                        app,
                        id,
                        &session.window,
                        &AuthorizationSession(session.clone()),
                    )
                {
                    blocked = Some((session.window.clone(), reason));
                    return Ok(CloseOutcome::AwaitingSync);
                }
                // The entry window may reopen the workspace as soon as the
                // session disappears. Finish using its store before that point.
                #[cfg(any(desktop, target_os = "ios"))]
                if let Some(session) = participant
                    && let Ok(data) = app.path().app_local_data_dir()
                {
                    let _ = local_history::closing(&AuthorizationSession(session.clone()), &data);
                }
                let mut inner = state
                    .inner
                    .lock()
                    .map_err(|_| "native.workspace.state.unavailable")?;
                require_generation(
                    inner.sessions.iter().find(|s| s.location.id == id),
                    participant,
                )?;
                if crate::lifecycle::quit_pending(app)
                    || crate::recovery::admission_held(app, Some(id))
                {
                    return Err("native.workspace.close.quitting".into());
                }
                commit_close(&mut inner, app, id)?;
                Ok(CloseOutcome::Closed)
            },
        )?;
        Ok(outcome == CloseOutcome::Closed && participant.is_some())
    });
    #[cfg(any(target_vendor = "apple", windows))]
    if let Some((window, reason)) = blocked {
        reason.report(app, &window, id)?;
    }
    if result.is_err() {
        crate::ai::cancel_close(app, id);
    }
    result
}

fn commit_close(inner: &mut Inner, app: &tauri::AppHandle, id: &str) -> Result<(), String> {
    // Show the entry before committing; presentation failure must leave the session open.
    if inner
        .sessions
        .iter()
        .all(|session| session.location.id == id)
    {
        entry_window(inner, app)?;
    }
    if let Some(session) = close_record(inner, id)? {
        #[cfg(any(target_vendor = "apple", windows))]
        if let Some(setup) = app.try_state::<crate::sync_account::setup::product::Sessions>() {
            setup.close(id);
        }
        #[cfg(any(target_vendor = "apple", windows))]
        if let Some(sync) =
            app.try_state::<crate::sync_account::setup::exchange::runtime::Sessions>()
        {
            sync.close(id);
        }
        app.state::<crate::ai_conversations::Conversations>()
            .invalidate_scope(id);
        crate::plugin_changes::invalidate_scope(app, id);
        crate::plugin_host::invalidate_scope(app, id);
        crate::plugin_disable::invalidate_scope(app, id);
        crate::plugin_actions::invalidate_scope(app, id);
        crate::plugin_recovery::forget_scope(app, id);
        crate::diagnostics::workspace_event(app, session.diagnostic_identity.as_deref(), false);
        super::files::complete_close(&session.files);
        #[cfg(desktop)]
        if let Some(window) = app.get_webview_window(&session.window)
            && window.destroy().is_err()
        {
            let _ = app.emit_to(
                &session.window,
                "workspace-close-failed",
                "native.workspace.window.dismissFailed",
            );
        }
    }
    Ok(())
}

fn close_record(inner: &mut Inner, id: &str) -> Result<Option<Session>, String> {
    let mut next = inner.registry.clone();
    next.close(id);
    persist(inner, next)?;
    Ok(inner
        .sessions
        .iter()
        .position(|session| session.location.id == id)
        .map(|index| inner.sessions.remove(index)))
}

pub fn setup(app: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    crate::windows::setup(app)?;
    let path = app.path().app_data_dir()?.join("workspaces-v1.json");
    let loaded = Registry::load(&path);
    let (registry, error) = match loaded {
        Ok(r) => (r, None),
        Err(e) => (Registry::default(), Some(e)),
    };
    app.manage(crate::lifecycle::Quit::default());
    app.manage(Workspaces {
        #[cfg(any(target_vendor = "apple", windows))]
        turns: app.state::<crate::ai::Ai>().turn_activity(),
        inner: Mutex::new(Inner {
            registry,
            path,
            sessions: vec![],
            parents: HashMap::new(),
            ready: false,
            error,
            restore_report: RestoreReport::default(),
            #[cfg(desktop)]
            next: 0,
        }),
        quitting: AtomicBool::new(false),
    });
    super::localization::watch(app.clone());
    super::appearance::watch(app.clone());
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<Workspaces>();
        let mut inner = state.inner.lock().unwrap();
        if inner.error.is_none() {
            inner.error = setup_edit::recover(&app, &mut inner).err();
        }
        if inner.error.is_none() {
            restore(&mut inner, &app, None);
        }
        if inner.sessions.is_empty() || cfg!(mobile) {
            let _ = entry_window(&mut inner, &app);
        }
        #[cfg(any(target_os = "macos", windows))]
        {
            let label = inner
                .sessions
                .last()
                .map_or("main", |session| &session.window);
            if let Some(window) = app.get_webview_window(label) {
                crate::window_placement::restore(&window);
            }
        }
        inner.ready = true;
        drop(inner);
        emit(&app);
    });
    Ok(())
}
fn stored_onboarding_flow(root: &Path, scope: &str) -> Result<Option<OnboardingFlow>, String> {
    use situate_core::{
        ai_storage::Storage,
        first_day::{FirstDay, Stage},
        onboarding,
    };
    let storage = Storage::open(root, scope).map_err(|_| "native.onboarding.storage.failed")?;
    if cfg!(any(desktop, target_os = "ios"))
        && let Some(stage) = FirstDay(&storage).stage()?
    {
        return Ok((stage != Stage::Complete).then_some(OnboardingFlow::FirstDay));
    }
    Ok(onboarding::OnboardingStorage::from_storage(storage)
        .load()?
        .record
        .filter(|record| !record.entered && record.step != onboarding::Step::Complete)
        .map(|_| OnboardingFlow::Legacy))
}

#[cfg(test)]
fn stored_onboarding_incomplete(root: &Path, scope: &str) -> Result<bool, String> {
    stored_onboarding_flow(root, scope).map(|flow| flow.is_some())
}

fn onboarding_flow(
    app: &tauri::AppHandle,
    location: &Location,
) -> Result<Option<OnboardingFlow>, String> {
    match crate::files::local_root(app, location)? {
        Some(root) => stored_onboarding_flow(&root, &location.id),
        None => Ok(None),
    }
}

fn snapshot_onboarding(
    flow: Result<Option<OnboardingFlow>, String>,
) -> (bool, Option<OnboardingFlow>) {
    (
        flow.as_ref().map_or(true, Option::is_some),
        flow.ok().flatten(),
    )
}

fn onboarding_incomplete(app: &tauri::AppHandle, location: &Location) -> Result<bool, String> {
    onboarding_flow(app, location).map(|flow| flow.is_some())
}

fn restore(inner: &mut Inner, app: &tauri::AppHandle, origin: Option<&str>) {
    for location in inner.registry.restore.clone() {
        let visible = inner.sessions.last().map(|session| session.window.clone());
        let result = inspect(app, &location)
            .and_then(|l| open(inner, app, l, false, visible.as_deref().or(origin)));
        if let Err(message) = result {
            inner.restore_report.failures.push(Failure {
                location: (&location).into(),
                message,
            });
        }
    }
    finish_restore(inner);
}

fn finish_restore(inner: &mut Inner) {
    if inner.restore_report.failures.is_empty() {
        return;
    }
    for failure in &inner.restore_report.failures {
        inner.registry.close(&failure.location.id);
    }
    inner.restore_report.restore_save_error = inner.registry.save(&inner.path).err();
}

fn take_restore_report(inner: &mut Inner, window: &str) -> RestoreReport {
    let owner = inner
        .sessions
        .last()
        .map_or("main", |session| &session.window);
    if window == owner {
        std::mem::take(&mut inner.restore_report)
    } else {
        RestoreReport::default()
    }
}

#[tauri::command]
pub async fn workspace_snapshot(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    take_failures: Option<bool>,
) -> Result<Snapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<Workspaces>();
        let mut inner = state
            .inner
            .lock()
            .map_err(|_| "native.workspace.state.unavailable")?;
        let restore_report = if take_failures == Some(true) {
            take_restore_report(&mut inner, window.label())
        } else {
            RestoreReport::default()
        };
        let current = if cfg!(mobile) {
            inner.sessions.last()
        } else {
            inner.sessions.iter().find(|s| s.window == window.label())
        };
        let flow = current.map_or(Ok(None), |session| onboarding_flow(&app, &session.location));
        let (onboarding, onboarding_flow) = snapshot_onboarding(flow);
        #[cfg(all(feature = "native-smoke", desktop))]
        let onboarding_flow = onboarding_flow.filter(|flow| {
            *flow != OnboardingFlow::Legacy
                || !current.is_some_and(|session| {
                    crate::agent_e2e::uses_legacy_onboarding_fixture(&session.location)
                })
        });
        Ok(Snapshot {
            ready: inner.ready,
            mobile: cfg!(mobile),
            first_day_creation: cfg!(any(desktop, target_os = "ios")),
            workspace_context_path: current
                .filter(|s| {
                    cfg!(desktop)
                        || matches!(s.location.kind.as_str(), "ios-documents" | "ios-bookmark")
                })
                .and_then(|s| s.diagnostic_identity.as_deref())
                .map(situate_core::content::workspace_context_filename),
            known: inner.registry.known.iter().map(Entry::from).collect(),
            open: inner
                .sessions
                .iter()
                .rev()
                .map(|s| Entry::from(&s.location))
                .collect(),
            current: current.map(|s| Entry::from(&s.location)),
            ai_setup: current.is_some_and(|s| s.ai_setup),
            device_setup: current.is_some_and(|s| s.device_setup && !s.ai_setup)
                && !crate::plugin_recovery::plugin_recovery_mode(app.state()),
            onboarding,
            onboarding_flow,
            restore_report,
            error: inner.error.clone(),
        })
    })
    .await
    .map_err(|_| "native.workspace.state.unavailable".to_owned())?
}

#[tauri::command]
pub async fn workspace_parent(app: tauri::AppHandle, pick: bool) -> Result<Option<Entry>, String> {
    #[cfg(feature = "native-smoke")]
    if !pick && std::env::var_os("SITUATE_ONBOARDING_HANDOFF_PHASE").is_some() {
        return smoke::smoke_parent(app).await.map(Some);
    }
    #[cfg(sync_smoke)]
    if crate::native_smoke::sync::active() {
        return smoke::smoke_parent(app).await.map(Some);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let operation = match (pick, cfg!(target_os = "ios")) {
            (false, _) => "default",
            (true, true) => "pickLocalParent",
            (true, false) => "pick",
        };
        let location = native(&app, operation, None, None)?;
        let state = app.state::<Workspaces>();
        let mut inner = state
            .inner
            .lock()
            .map_err(|_| "native.workspace.state.unavailable")?;
        Ok(location.map(|l| {
            let entry = Entry::from(&l);
            inner.parents.insert(l.id.clone(), l);
            entry
        }))
    })
    .await
    .map_err(|_| "native.workspace.picker.unavailable".to_owned())?
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn sync_restore_parent(
    app: &tauri::AppHandle,
    id: &str,
) -> Result<std::path::PathBuf, String> {
    let state = app.state::<Workspaces>();
    let inner = state
        .inner
        .lock()
        .map_err(|_| "native.workspace.state.unavailable")?;
    inner
        .parents
        .get(id)
        .and_then(|location| location.sync_root().ok())
        .ok_or_else(|| "native.workspace.parent.chooseAgain".into())
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn open_sync_restore(
    app: &tauri::AppHandle,
    window: &str,
    installed: &situate_core::sync_portable_inventory::InstalledAdmission<'_>,
) -> Result<(), String> {
    installed
        .verify()
        .map_err(|_| "syncRestore.destinationChanged")?;
    let location = installed.location()?;
    let state = app.state::<Workspaces>();
    let mut inner = state
        .inner
        .lock()
        .map_err(|_| "native.workspace.state.unavailable")?;
    if let Some(error) = &inner.error {
        return Err(error.clone());
    }
    open_selected(
        &mut inner,
        app,
        location,
        true,
        Some(window),
        OpenMode::Restored(installed),
    )?;
    drop(inner);
    emit(app);
    Ok(())
}

#[tauri::command]
pub async fn workspace_preflight(
    app: tauri::AppHandle,
    parent: String,
    name: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        situate_core::workspaces::validate_name(&name)?;
        let state = app.state::<Workspaces>();
        let inner = state
            .inner
            .lock()
            .map_err(|_| "native.workspace.state.unavailable")?;
        let location = inner
            .parents
            .get(&parent)
            .ok_or("native.workspace.parent.chooseAgain")?;
        #[cfg(desktop)]
        {
            if location.kind != "path" {
                return Err("native.workspace.handle.unsupportedOnDevice".into());
            }
            let path = situate_core::workspaces::preflight(Path::new(&location.handle), &name)?;
            Ok(workspace_display_path(&path))
        }
        #[cfg(mobile)]
        {
            native(&app, "preflight", Some(location), Some(&name))?;
            if location.display.starts_with("native.") || location.display.starts_with('{') {
                Ok(situate_core::messages::error(
                    "native.workspace.location.child",
                    serde_json::json!({"parent": location.display, "name":name}),
                ))
            } else {
                Ok(format!(
                    "{}/{}",
                    location.display.trim_end_matches('/'),
                    name
                ))
            }
        }
    })
    .await
    .map_err(|_| "native.workspace.create.checkFailed".to_owned())?
}

fn listed_workspace(inner: &Inner, id: &str) -> Result<Location, String> {
    inner
        .sessions
        .iter()
        .map(|s| &s.location)
        .chain(&inner.registry.known)
        .chain(&inner.registry.restore)
        .find(|l| l.id == id)
        .cloned()
        .ok_or("native.workspace.notListed".into())
}

#[cfg(desktop)]
fn recovery_folder(location: &Location) -> Result<PathBuf, String> {
    let path = Path::new(&location.handle);
    if location.kind != "path" || !path.is_absolute() {
        return Err("native.workspace.folder.unavailable".into());
    }
    // Access to local files must not depend on writable, readable workspace metadata.
    let current = situate_core::workspaces::location(path)?;
    if current.id != location.id || current.handle != location.handle {
        return Err("native.workspace.location.mismatch".into());
    }
    Ok(current.handle.into())
}

#[tauri::command]
pub async fn workspace_action(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    action: String,
    id: Option<String>,
    name: Option<String>,
    accent: Option<situate_core::appearance::Accent>,
    close_with_pending_sync: Option<bool>,
) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(desktop)]
        if action == "showFolder" {
            crate::recovery::local_window(&window)?;
            let location = {
                let state = app.state::<Workspaces>();
                let inner = state
                    .inner
                    .lock()
                    .map_err(|_| "native.workspace.state.unavailable")?;
                listed_workspace(&inner, id.as_deref().ok_or("native.workspace.choose")?)?
            };
            situate_host::external::reveal(&recovery_folder(&location)?)
                .map_err(|_| "native.workspace.open.showFolderFailed")?;
            return Ok(true);
        }
        if action == "quit" {
            {
                let state = app.state::<Workspaces>();
                let inner = state
                    .inner
                    .lock()
                    .map_err(|_| "native.workspace.state.unavailable")?;
                if let Some(error) = &inner.error {
                    return Err(error.clone());
                }
            }
            crate::ai::ensure_quit(&app)?;
            let quitting_app = app.clone();
            std::thread::spawn(move || crate::lifecycle::request_quit(&quitting_app));
            return Ok(true);
        }
        if action == "close" {
            let result = close_session_with_sync(
                &app,
                window.label(),
                id.as_deref().ok_or("native.workspace.choose")?,
                close_with_pending_sync.unwrap_or(false),
            );
            emit(&app);
            return result;
        }
        if matches!(action.as_str(), "pick" | "regrant") {
            let Some(selected) = native(&app, "pick", None, None)? else {
                return Ok(false);
            };
            let selected = inspect(&app, &selected)?;
            if action == "regrant" && Some(selected.id.as_str()) != id.as_deref() {
                return Err("native.workspace.location.mismatch".into());
            }
            let state = app.state::<Workspaces>();
            let mut inner = state
                .inner
                .lock()
                .map_err(|_| "native.workspace.state.unavailable")?;
            if let Some(error) = &inner.error {
                return Err(error.clone());
            }
            open(
                &mut inner,
                &app,
                selected,
                action == "pick",
                Some(window.label()),
            )?;
            drop(inner);
            emit(&app);
            return Ok(true);
        }
        let state = app.state::<Workspaces>();
        let mut inner = state
            .inner
            .lock()
            .map_err(|_| "native.workspace.state.unavailable")?;
        let result = act(
            &mut inner,
            &app,
            window.label(),
            &action,
            id.as_deref(),
            name.as_deref(),
            accent,
        );
        drop(inner);
        emit(&app);
        result
    })
    .await
    .map_err(|_| "native.workspace.operation.failed".to_owned())?
}
fn act(
    inner: &mut Inner,
    app: &tauri::AppHandle,
    window: &str,
    action: &str,
    id: Option<&str>,
    name: Option<&str>,
    accent: Option<situate_core::appearance::Accent>,
) -> Result<bool, String> {
    if action == "reload" && inner.error.is_some() {
        inner.registry = Registry::load(&inner.path)?;
        setup_edit::recover(app, inner)?;
        inner.error = None;
        restore(inner, app, Some(window));
        return Ok(true);
    }
    if let Some(error) = &inner.error {
        return Err(error.clone());
    }
    let result = match action {
        "entry" => entry_window(inner, app),
        "ai-setup-done" => {
            let session = if cfg!(mobile) {
                inner.sessions.last_mut()
            } else {
                inner.sessions.iter_mut().find(|s| s.window == window)
            };
            let session = session.ok_or("native.workspace.open.required")?;
            if onboarding_incomplete(app, &session.location)? {
                return Err("native.onboarding.storage.incomplete".into());
            }
            if session.device_setup {
                if id != Some(session.location.id.as_str()) {
                    return Err("native.workspace.open.required".into());
                }
                let root = crate::files::local_root(app, &session.location)?
                    .ok_or("native.workspace.open.required")?;
                situate_core::plugins::device_setup::finish_workspace_setup(&root)?;
                session.device_setup = false;
            }
            session.ai_setup = false;
            Ok(())
        }
        "background" => {
            #[cfg(target_os = "android")]
            native(app, "background", None, None)?;
            Ok(())
        }
        "create" => {
            let name = name.ok_or("native.workspace.name.required")?;
            situate_core::workspaces::validate_name(name)?;
            let parent = inner
                .parents
                .get(id.ok_or("native.workspace.parent.choose")?)
                .ok_or("native.workspace.parent.chooseAgain")?;
            let operation = if cfg!(target_os = "ios") && parent.kind == "ios-documents" {
                "createForOnboarding"
            } else {
                "create"
            };
            let created = native(app, operation, Some(parent), Some(name))?
                .ok_or("native.workspace.create.none")?;
            let display = created.display.clone();
            let creation_window = is_entry_window(inner, window).then_some(window);
            open_selected(
                inner,
                app,
                created,
                true,
                Some(window),
                OpenMode::Local {
                    creation_window,
                    accent,
                },
            )
            .map_err(|e| {
                situate_core::messages::error(
                    "native.workspace.create.openFailed",
                    serde_json::json!({"display":display, "error":e}),
                )
            })?;
            if let Some(session) = inner.sessions.last_mut() {
                session.ai_setup = true;
            }
            Ok(())
        }
        "open" => {
            let id = id.ok_or("native.workspace.choose")?;
            let location = listed_workspace(inner, id)?;
            let checked = inspect(app, &location)?;
            open(inner, app, checked, false, Some(window))
        }
        "remove" => {
            let mut next = inner.registry.clone();
            next.remove(id.ok_or("native.workspace.choose")?);
            persist(inner, next)
        }
        _ => Err("native.workspace.operation.unknown".into()),
    };
    result.map(|_| true)
}

pub fn window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    #[cfg(desktop)]
    if matches!(event, tauri::WindowEvent::Focused(true))
        && let Some(state) = window.app_handle().try_state::<Workspaces>()
        && let Ok(inner) = state.inner.try_lock()
        && let Some(session) = inner.sessions.iter().find(|s| s.window == window.label())
    {
        session.files.foreground.notify_one();
    }
    #[cfg(desktop)]
    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
        let app = window.app_handle();
        crate::updates::activity(app);
        let Some(state) = app.try_state::<Workspaces>() else {
            return;
        };
        if state.quitting.load(Ordering::SeqCst) {
            return;
        }
        api.prevent_close();
        let app = app.clone();
        let label = window.label().to_owned();
        const CLOSE_PROGRESS: &str = "workspace-window-close-progress";
        let _ = app.emit_to(&label, CLOSE_PROGRESS, "started");
        std::thread::spawn(move || {
            close_window(&app, &label);
            let _ = app.emit_to(&label, CLOSE_PROGRESS, "settled");
            emit(&app);
        });
    }
    #[cfg(mobile)]
    let _ = (window, event);
}

#[cfg(desktop)]
fn close_window(app: &tauri::AppHandle, label: &str) {
    let state = app.state::<Workspaces>();
    let Ok(inner) = state.inner.lock() else {
        return;
    };
    let id = inner
        .sessions
        .iter()
        .find(|session| session.window == label)
        .map(|session| session.location.id.clone());
    let has_sessions = !inner.sessions.is_empty();
    drop(inner);
    if let Some(id) = id {
        if let Err(message) = close_session(app, label, &id) {
            let _ = app.emit_to(label, "workspace-close-failed", message);
        }
    } else if has_sessions {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.hide();
        }
    } else {
        crate::lifecycle::request_quit(app);
    }
}
pub(crate) fn authorization_expired(
    app: &tauri::AppHandle,
    window: &str,
    authorization: &AuthorizationSession,
) -> Result<bool, String> {
    app.state::<Workspaces>()
        .authorization_expired(window, authorization)
}

// Control callbacks must not acquire operation leases or perform file I/O.
pub(crate) fn with_authorized_control<R: tauri::Runtime, T>(
    app: &tauri::AppHandle<R>,
    window: &str,
    authorization: &AuthorizationSession,
    control: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    app.state::<Workspaces>().with_authorized_control(
        window,
        authorization,
        || crate::lifecycle::quit_pending(app),
        control,
    )
}

#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn authorize_sync_setup<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    window: &str,
    authorization: &AuthorizationSession,
) -> Result<(), String> {
    let session = &authorization.0;
    app.state::<Workspaces>().with_authorized_control(
        window,
        authorization,
        || {
            crate::lifecycle::quit_pending(app)
                || crate::recovery::admission_held(app, Some(&session.location.id))
        },
        || {
            if session.files.close_ready.load(Ordering::Acquire) {
                return Err("syncSetup.workspaceBusy".into());
            }
            Ok(())
        },
    )
}

pub(crate) fn with_close_control<T>(
    app: &tauri::AppHandle,
    window: &str,
    scope: &str,
    control: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    app.state::<Workspaces>().with_close_control(
        window,
        scope,
        cfg!(mobile),
        || crate::lifecycle::quit_pending(app) || crate::recovery::admission_held(app, Some(scope)),
        control,
    )
}

pub fn file_session(
    app: &tauri::AppHandle,
    window: &str,
    id: &str,
) -> Result<(Location, Arc<super::files::Session>), String> {
    let state = app.state::<Workspaces>();
    let inner = state
        .inner
        .lock()
        .map_err(|_| "native.workspace.state.unavailable")?;
    let session = inner
        .sessions
        .iter()
        .find(|s| s.window == window && s.location.id == id)
        .ok_or("native.workspace.session.notOwned")?;
    Ok((session.location.clone(), session.files.clone()))
}
#[cfg(feature = "native-smoke")]
pub fn file_participants(
    app: &tauri::AppHandle,
) -> HashMap<String, Vec<Arc<super::files::Session>>> {
    with_file_participants(app, |participants| participants)
}
#[cfg(feature = "native-smoke")]
pub fn with_file_participants<T>(
    app: &tauri::AppHandle,
    operation: impl FnOnce(HashMap<String, Vec<Arc<super::files::Session>>>) -> T,
) -> T {
    with_lifecycle_participants(app, |participants, _| operation(participants))
}
#[cfg(any(target_os = "macos", windows))]
pub(crate) fn with_idle_update_sessions(app: &tauri::AppHandle, seal: impl FnOnce()) -> bool {
    let state = app.state::<Workspaces>();
    let Ok(inner) = state.inner.try_lock() else {
        return false;
    };
    if inner.error.is_some() || !inner.ready || !inner.restore_report.failures.is_empty() {
        return false;
    }
    // Do not wait for workspace operations to finish for an automatic update.
    let Ok(_leases) = inner
        .sessions
        .iter()
        .map(|session| session.operations.try_lock())
        .collect::<Result<Vec<_>, _>>()
    else {
        return false;
    };
    if inner
        .sessions
        .iter()
        .any(|session| !session.files.idle_for_update())
        || crate::ai::has_running_actions(app).unwrap_or(true)
        || !crate::plugin_host::idle_for_update(app)
        || !crate::plugin_scheduling::idle(app)
    {
        return false;
    }
    #[cfg(any(target_os = "macos", windows))]
    for session in &inner.sessions {
        if !crate::sync_account::setup::exchange::runtime::ready_for_update(
            app,
            &session.location.id,
            &session.window,
            &AuthorizationSession(session.clone()),
        ) {
            return false;
        }
    }
    seal();
    true
}
#[cfg(any(target_os = "macos", windows))]
pub(crate) fn restorable_windows_visible(app: &tauri::AppHandle) -> bool {
    let state = app.state::<Workspaces>();
    let Ok(inner) = state.inner.try_lock() else {
        return false;
    };
    let labels: Vec<_> = inner
        .sessions
        .iter()
        .map(|session| session.window.clone())
        .collect();
    drop(inner);
    labels.iter().all(|label| {
        app.get_webview_window(label).is_some_and(|window| {
            matches!(window.is_visible(), Ok(true)) && matches!(window.is_minimized(), Ok(false))
        })
    })
}
pub(crate) fn with_lifecycle_participants<R: tauri::Runtime, T>(
    app: &tauri::AppHandle<R>,
    operation: impl FnOnce(
        HashMap<String, Vec<Arc<super::files::Session>>>,
        HashMap<String, Vec<String>>,
    ) -> T,
) -> T {
    let state = app.state::<Workspaces>();
    state.with_quit_sessions(|inner| {
        let mut participants: HashMap<String, Vec<Arc<super::files::Session>>> = HashMap::new();
        let mut workspace_ids: HashMap<String, Vec<String>> = HashMap::new();
        for session in &inner.sessions {
            participants
                .entry(session.window.clone())
                .or_default()
                .push(session.files.clone());
            workspace_ids
                .entry(session.window.clone())
                .or_default()
                .push(session.location.id.clone());
        }
        operation(participants, workspace_ids)
    })
}
pub(crate) fn reopen_recovery(
    app: &tauri::AppHandle,
    window: &str,
    scope: &str,
    expected: &Arc<super::files::Session>,
) -> Result<(), String> {
    let state = app.state::<Workspaces>();
    let candidate = {
        let inner = state.inner.lock().map_err(|_| "native.recovery.failed")?;
        inner
            .sessions
            .iter()
            .find(|s| {
                s.window == window && s.location.id == scope && Arc::ptr_eq(&s.files, expected)
            })
            .cloned()
            .ok_or("native.recovery.failed")?
    };
    let _lease = candidate
        .operations
        .lock()
        .map_err(|_| "native.recovery.failed")?;
    let mut inner = state.inner.lock().map_err(|_| "native.recovery.failed")?;
    let session = inner
        .sessions
        .iter_mut()
        .find(|s| s.window == window && s.location.id == scope && Arc::ptr_eq(&s.files, expected))
        .ok_or("native.recovery.failed")?;
    if let Some(preparation) = &session.preparation {
        preparation.validate()?;
    }
    let location = session.location.clone();
    let onboarding = onboarding_incomplete(app, &location)?;
    super::files::commit_quit(std::slice::from_ref(expected), false)?;
    app.state::<crate::ai_conversations::Conversations>()
        .invalidate_scope(scope);
    crate::plugin_changes::invalidate_scope(app, scope);
    crate::plugin_host::invalidate_scope(app, scope);
    crate::plugin_disable::invalidate_scope(app, scope);
    crate::plugin_actions::invalidate_scope(app, scope);
    session.restart_storage(app);
    session.ai_setup = onboarding;
    super::localization::initialize(app, &location);
    Ok(())
}

pub(crate) struct RetainedLocation {
    location: Location,
    _preparation: Option<Arc<crate::workspace_preparation::PreparedWorkspace>>,
}

impl std::ops::Deref for RetainedLocation {
    type Target = Location;

    fn deref(&self) -> &Location {
        &self.location
    }
}

fn retained_locations(sessions: &[Session]) -> Vec<RetainedLocation> {
    sessions
        .iter()
        .map(|session| RetainedLocation {
            location: session.location.clone(),
            _preparation: session.preparation.clone(),
        })
        .collect()
}

pub(crate) fn observed_locations(app: &tauri::AppHandle) -> Option<Vec<RetainedLocation>> {
    let state = app.state::<Workspaces>();
    let inner = state.inner.try_lock().ok()?;
    Some(retained_locations(&inner.sessions))
}

pub(crate) fn plugin_recovery_locations(app: &tauri::AppHandle) -> Option<Vec<RetainedLocation>> {
    let state = app.state::<Workspaces>();
    let inner = state.inner.try_lock().ok()?;
    recovery_locations(&inner)
}

fn recovery_locations(inner: &Inner) -> Option<Vec<RetainedLocation>> {
    if inner.registry.restore.iter().any(|location| {
        !inner
            .sessions
            .iter()
            .any(|session| session.location.id == location.id)
    }) {
        return None;
    }
    Some(retained_locations(&inner.sessions))
}
pub fn file_locations(app: &tauri::AppHandle) -> Vec<Location> {
    app.state::<Workspaces>()
        .inner
        .lock()
        .unwrap()
        .sessions
        .iter()
        .map(|s| s.location.clone())
        .collect()
}
pub(crate) fn scheduling_sessions(
    app: &tauri::AppHandle,
) -> Vec<(String, String, AuthorizationSession)> {
    app.state::<Workspaces>()
        .inner
        .lock()
        .map(|inner| {
            inner
                .sessions
                .iter()
                .map(|session| {
                    (
                        session.location.id.clone(),
                        session.window.clone(),
                        AuthorizationSession(session.clone()),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn with_current<T>(
    app: &tauri::AppHandle,
    window: &str,
    expected: &str,
    f: impl FnOnce(&Location) -> Result<T, String>,
) -> Result<T, String> {
    let state = app.state::<Workspaces>();
    state.with_operation(
        window,
        expected,
        cfg!(mobile),
        || {
            crate::lifecycle::quit_pending(app)
                || crate::recovery::admission_held(app, Some(expected))
        },
        f,
    )
}
/// Persistence may settle during close/quit decisions. Use `with_current` for execution admission.
pub(crate) fn with_open_storage<R: tauri::Runtime, T>(
    app: &tauri::AppHandle<R>,
    window: &str,
    expected: &str,
    operation: impl FnOnce(&Location) -> Result<T, String>,
) -> Result<T, String> {
    app.state::<Workspaces>()
        .with_open_storage_operation(window, expected, cfg!(mobile), operation)
}

pub(crate) fn with_open_storage_root<T>(
    app: &tauri::AppHandle,
    window: &str,
    workspace_id: &str,
    operation: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    with_open_storage(app, window, workspace_id, |location| {
        let _access = crate::files::CoordinatedAccess::begin(app, location)?;
        let root =
            crate::files::local_root(app, location)?.ok_or("native.files.documents.unavailable")?;
        operation(&root)
    })
}

pub(crate) fn with_open_storage_without_sync_write<T>(
    app: &tauri::AppHandle,
    window: &str,
    workspace_id: &str,
    operation: impl FnOnce(&Location) -> Result<T, String>,
) -> Result<T, String> {
    app.state::<Workspaces>().with_open_storage_access(
        window,
        workspace_id,
        cfg!(mobile),
        |location, _| operation(location),
    )
}

pub(crate) fn with_navigation_storage<T>(
    app: &tauri::AppHandle,
    window: &str,
    scope: &str,
    operation: impl FnOnce(&Location, situate_core::ai_storage::ConversationCache) -> Result<T, String>,
) -> Result<T, String> {
    let state = app.state::<Workspaces>();
    let candidate = state.storage_candidate(window, scope, cfg!(mobile))?;
    let mut cache = (*candidate.navigation).clone();
    state.with_storage_candidate(window, scope, cfg!(mobile), candidate, |location, _| {
        if let Ok(base) = app.path().app_cache_dir() {
            cache = cache.with_navigation_directory(base);
        }
        operation(location, cache)
    })
}

pub(crate) fn with_open_storage_root_without_sync_write<T>(
    app: &tauri::AppHandle,
    window: &str,
    workspace_id: &str,
    operation: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    with_open_storage_without_sync_write(app, window, workspace_id, |location| {
        let _access = crate::files::CoordinatedAccess::begin(app, location)?;
        let root =
            crate::files::local_root(app, location)?.ok_or("native.files.documents.unavailable")?;
        operation(&root)
    })
}

fn storage_session<'a>(
    sessions: &'a [Session],
    window: &str,
    expected: &str,
    mobile: bool,
) -> Result<&'a Session, String> {
    if !mobile {
        return scoped_session(sessions, window, expected, false);
    }
    sessions
        .iter()
        .find(|session| session.window == window && session.location.id == expected)
        .ok_or("native.workspace.session.inactive".into())
}
pub(crate) fn control_authorization_session<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    window: &str,
    scope: &str,
) -> Result<AuthorizationSession, String> {
    let state = app.state::<Workspaces>();
    let inner = state
        .inner
        .lock()
        .map_err(|_| "native.workspace.state.unavailable")?;
    let session = storage_session(&inner.sessions, window, scope, cfg!(mobile))?;
    if state.quitting.load(Ordering::SeqCst) || session.window != window {
        return Err("native.workspace.session.inactive".into());
    }
    Ok(AuthorizationSession(session.clone()))
}

pub(crate) fn storage_authorization_session<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    window: &str,
    scope: &str,
) -> Result<AuthorizationSession, String> {
    let state = app.state::<Workspaces>();
    let candidate = state.storage_candidate(window, scope, cfg!(mobile))?;
    if candidate.window != window {
        return Err("native.workspace.session.inactive".into());
    }
    state.with_storage_candidate(window, scope, cfg!(mobile), candidate.clone(), |_, _| {
        Ok(AuthorizationSession(candidate))
    })
}

#[cfg(target_os = "macos")]
pub(crate) fn file_drop_session(
    app: &tauri::AppHandle,
    window: &str,
) -> Option<AuthorizationSession> {
    let state = app.try_state::<Workspaces>()?;
    // Window creation can be waiting for the main thread with the registry locked.
    let inner = state.inner.try_lock().ok()?;
    let session = inner
        .sessions
        .iter()
        .find(|session| session.window == window)?;
    Some(AuthorizationSession(session.clone()))
}

pub(crate) fn authorization_session<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    window: &str,
    scope: &str,
) -> Result<AuthorizationSession, String> {
    app.state::<Workspaces>()
        .authorization_session(window, scope, cfg!(mobile), || {
            crate::lifecycle::quit_pending(app) || crate::recovery::admission_held(app, Some(scope))
        })
}

// Capture the generation before queuing. Waiting for the lease on a runtime worker
// can prevent the running shell from receiving the stop that releases storage.
pub(crate) async fn authorization_session_async<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    window: &str,
    scope: &str,
) -> Result<AuthorizationSession, String> {
    let candidate = app
        .state::<Workspaces>()
        .current_session(window, scope, cfg!(mobile))?;
    let (app, window, scope) = (app.clone(), window.to_owned(), scope.to_owned());
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Workspaces>().authorize_candidate(
            &window,
            &scope,
            cfg!(mobile),
            candidate,
            || {
                crate::lifecycle::quit_pending(&app)
                    || crate::recovery::admission_held(&app, Some(&scope))
            },
        )
    })
    .await
    .map_err(|_| "native.workspace.operations.unavailable".to_owned())?
}

/// Blocking preparation only. Call off the UI thread with an already authorized
/// session and a private application-data directory outside all workspaces.
#[cfg(any(desktop, target_os = "ios"))]
#[cfg(any(target_vendor = "apple", windows))]
pub(crate) fn prepare_sync_revision<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    window: &str,
    authorization: &AuthorizationSession,
    context: SealContext<'_>,
    data: &Path,
    available_ciphertext_bytes: u64,
) -> Result<PreparedRevision, PrepareError> {
    upload::prepare_open_workspace(
        &app.state::<Workspaces>(),
        window,
        authorization,
        || {
            crate::lifecycle::quit_pending(app)
                || crate::recovery::admission_held(app, Some(&authorization.0.location.id))
        },
        context,
        data,
        available_ciphertext_bytes,
    )
}

/// Call the write marker before changing portable state, including writes that may fail partway.
pub(crate) fn with_workspace_activity<R: tauri::Runtime, T>(
    app: &tauri::AppHandle<R>,
    window: &str,
    session: &AuthorizationSession,
    admit: bool,
    operation: impl FnOnce(&Location, &mut dyn FnMut()) -> Result<T, String>,
) -> Result<T, String> {
    app.state::<Workspaces>().with_authorization_lease(
        window,
        session,
        || {
            admit
                && (crate::lifecycle::quit_pending(app)
                    || crate::recovery::admission_held(app, Some(session.workspace_id())))
        },
        true,
        |location, revision| operation(location, &mut || *revision = revision.wrapping_add(1)),
    )
}

/// Continues native-held authorization after a workspace switch, but never after its session closes.
/// The callback holds the originating operation lease and must not acquire another session lease.
pub(crate) fn with_authorization_session<R: tauri::Runtime, T>(
    app: &tauri::AppHandle<R>,
    window: &str,
    session: &AuthorizationSession,
    f: impl FnOnce(&Location) -> Result<T, String>,
) -> Result<T, String> {
    app.state::<Workspaces>().with_authorization_session(
        window,
        session,
        || {
            crate::lifecycle::quit_pending(app)
                || crate::recovery::admission_held(app, Some(&session.0.location.id))
        },
        f,
    )
}

// Admitted work may checkpoint after admission closes, but never after its session is revoked.
pub(crate) fn with_retained_session<R: tauri::Runtime, T>(
    app: &tauri::AppHandle<R>,
    window: &str,
    session: &AuthorizationSession,
    operation: impl FnOnce(&Location) -> Result<T, String>,
) -> Result<T, String> {
    app.state::<Workspaces>()
        .with_authorization_session(window, session, || false, operation)
}

pub(crate) fn with_retained_control<R: tauri::Runtime, T>(
    app: &tauri::AppHandle<R>,
    window: &str,
    session: &AuthorizationSession,
    operation: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    app.state::<Workspaces>()
        .with_authorized_control(window, session, || false, operation)
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "windows"))]
pub(crate) fn with_authorized_read<P, T>(
    app: &tauri::AppHandle,
    window: &str,
    authorization: &AuthorizationSession,
    prepare: impl FnOnce(&Location) -> Result<P, String>,
    read: impl FnOnce(&P) -> Result<T, String>,
) -> Result<T, String> {
    app.state::<Workspaces>().with_authorized_read(
        window,
        authorization,
        || crate::lifecycle::quit_pending(app),
        prepare,
        read,
    )
}

pub(super) fn inspect_workspace_plugins<T>(
    app: &tauri::AppHandle,
    window: &str,
    authorization: &AuthorizationSession,
    admit: bool,
    inspect: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    app.state::<Workspaces>().with_workspace_inspection(
        window,
        authorization,
        || {
            admit
                && (crate::lifecycle::quit_pending(app)
                    || crate::recovery::admission_held(app, Some(authorization.workspace_id())))
        },
        |location| {
            crate::files::local_root(app, location)?.ok_or("native.plugins.unavailable".into())
        },
        |root| inspect(root),
    )
}

pub(crate) fn with_retained_read<P, T>(
    app: &tauri::AppHandle,
    window: &str,
    authorization: &AuthorizationSession,
    prepare: impl FnOnce(&Location) -> Result<P, String>,
    read: impl FnOnce(&P) -> Result<T, String>,
) -> Result<T, String> {
    app.state::<Workspaces>()
        .with_authorized_read(window, authorization, || false, prepare, read)
}

fn scoped_session<'a>(
    sessions: &'a [Session],
    window: &str,
    expected: &str,
    mobile: bool,
) -> Result<&'a Session, String> {
    let session = if mobile {
        sessions.last()
    } else {
        sessions.iter().find(|session| session.window == window)
    };
    session
        .filter(|session| session.location.id == expected)
        .ok_or("native.workspace.session.inactive".into())
}

pub fn exiting(app: &tauri::AppHandle) {
    crate::ai::abort_all(app);
    if let Some(state) = app.try_state::<Workspaces>() {
        if state.quitting.swap(true, Ordering::SeqCst) {
            return;
        }
        #[cfg(desktop)]
        if crate::lifecycle::ordinary_quit_pending(app) {
            let sessions = state
                .inner
                .lock()
                .map(|inner| inner.sessions.clone())
                .unwrap_or_default();
            for session in &sessions {
                let _ = local_history::detached(app, session);
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn with_test_storage_root<T>(
    sessions: &[(&str, Location)],
    window: &str,
    scope: &str,
    operation: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    test_workspaces(sessions).with_open_storage_operation(window, scope, false, |location| {
        operation(Path::new(&location.handle))
    })
}

#[cfg(test)]
pub(crate) fn test_workspaces(sessions: &[(&str, Location)]) -> Workspaces {
    Workspaces {
        #[cfg(any(target_vendor = "apple", windows))]
        turns: Default::default(),
        inner: Mutex::new(Inner {
            registry: Registry::default(),
            path: PathBuf::new(),
            sessions: sessions
                .iter()
                .map(|(window, location)| Session {
                    location: location.clone(),
                    diagnostic_identity: None,
                    window: (*window).to_owned(),
                    files: Arc::new(crate::files::Session::default()),
                    plugin_catalog: Default::default(),
                    operations: Arc::new(Mutex::new(0)),
                    #[cfg(any(target_vendor = "apple", windows))]
                    local_changes: Default::default(),
                    #[cfg(any(target_vendor = "apple", windows))]
                    chat_trees: Default::default(),
                    model_check: Default::default(),
                    navigation: Default::default(),
                    preparation: None,
                    opened_at: 0,
                    ai_setup: false,
                    device_setup: false,
                })
                .collect(),
            parents: HashMap::new(),
            ready: true,
            error: None,
            restore_report: RestoreReport::default(),
            #[cfg(desktop)]
            next: 0,
        }),
        quitting: AtomicBool::new(false),
    }
}

#[cfg(test)]
pub(crate) enum TestSessionChange {
    None,
    Close,
    Reopen,
}

#[cfg(test)]
pub(crate) fn with_test_authorized_root<T>(
    sessions: &[(&str, Location)],
    window: &str,
    scope: &str,
    mutates: bool,
    change: TestSessionChange,
    operation: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<T, String> {
    let state = test_workspaces(sessions);
    let authorization = state.authorization_session(window, scope, false, || false)?;
    if !matches!(change, TestSessionChange::None) {
        state.with_close_session(window, scope, false, |session| {
            let mut inner = state.inner.lock().unwrap();
            inner
                .sessions
                .retain(|session| session.location.id != scope);
            if matches!(change, TestSessionChange::Reopen) {
                let mut reopened = session.unwrap().clone();
                reopened.operations = Arc::new(Mutex::new(0));
                reopened.files = Arc::new(crate::files::Session::default());
                inner.sessions.push(reopened);
            }
            Ok(())
        })?;
    }
    if mutates {
        state.with_authorization_session(
            window,
            &authorization,
            || false,
            |location| operation(Path::new(&location.handle)),
        )
    } else {
        state.with_authorized_read(
            window,
            &authorization,
            || false,
            |location| Ok(PathBuf::from(&location.handle)),
            |root| operation(root),
        )
    }
}

#[cfg(all(test, desktop))]
pub(crate) mod sync_capture_tests;

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn onboarding_entry_does_not_require_import_or_support_completion() {
        use situate_core::onboarding::{OnboardingRecord, OnboardingStorage, Step};
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        std::fs::create_dir(root.join(".situate")).unwrap();
        let storage = OnboardingStorage::open(&root, "scope").unwrap();
        assert!(!stored_onboarding_incomplete(&root, "scope").unwrap());
        let mut saved = storage.initialize().unwrap();
        assert!(stored_onboarding_incomplete(&root, "scope").unwrap());
        for step in [Step::Sources, Step::Review, Step::Support] {
            let record = OnboardingRecord {
                step: step.clone(),
                instruction_revision: Some("a".repeat(40)),
                ..Default::default()
            };
            saved = storage
                .save(saved.revision.as_deref(), record.clone())
                .unwrap();
            assert!(stored_onboarding_incomplete(&root, "scope").unwrap());
            saved = storage
                .save(
                    saved.revision.as_deref(),
                    OnboardingRecord {
                        entered: true,
                        ..record
                    },
                )
                .unwrap();
            assert!(!stored_onboarding_incomplete(&root, "scope").unwrap());
            assert_eq!(saved.record.as_ref().unwrap().step, step);
        }
        saved = storage
            .save(
                saved.revision.as_deref(),
                OnboardingRecord {
                    step: Step::Proposal,
                    entered: true,
                    instruction_revision: Some("a".repeat(40)),
                    proposal: "Review changed instructions".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(!stored_onboarding_incomplete(&root, "scope").unwrap());
        assert_eq!(storage.load().unwrap(), saved);
        saved = storage
            .save(
                saved.revision.as_deref(),
                OnboardingRecord {
                    step: Step::Complete,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(!saved.record.unwrap().entered);
        assert!(!stored_onboarding_incomplete(&root, "scope").unwrap());
        std::fs::write(root.join(".situate/native-onboarding.json"), b"corrupt").unwrap();
        assert_eq!(
            stored_onboarding_incomplete(&root, "scope").unwrap_err(),
            "native.onboarding.storage.invalid"
        );
    }

    fn scoped_location<'a>(
        sessions: &'a [Session],
        window: &str,
        expected: &str,
        mobile: bool,
    ) -> Result<&'a Location, String> {
        scoped_session(sessions, window, expected, mobile).map(|session| &session.location)
    }
    #[cfg(desktop)]
    #[test]
    fn desktop_reports_first_day_only_for_unfinished_new_workspaces() {
        use situate_core::{
            ai_storage::Storage,
            first_day::{Action, FirstDay, Stage},
        };
        let parent = tempfile::tempdir().unwrap();
        let workspace =
            situate_core::workspaces::create_for_first_day(parent.path(), "New").unwrap();
        let root = Path::new(&workspace.handle);
        assert_eq!(
            serde_json::to_value(stored_onboarding_flow(root, &workspace.id).unwrap()).unwrap(),
            "firstDay"
        );
        let storage = Storage::open(root, &workspace.id).unwrap();
        let first_day = FirstDay(&storage);
        let mut snapshot = first_day.load(false).unwrap();
        for action in [
            Action::Verified,
            Action::Navigate {
                stage: Stage::Plugins,
            },
            Action::Navigate {
                stage: Stage::About,
            },
            Action::Complete {
                context: String::new(),
            },
        ] {
            snapshot = first_day.update(snapshot.revision, action, true).unwrap();
        }
        assert!(
            stored_onboarding_flow(root, &workspace.id)
                .unwrap()
                .is_none()
        );
        let legacy = situate_core::workspaces::create_for_onboarding(parent.path(), "Old").unwrap();
        assert_eq!(
            serde_json::to_value(
                stored_onboarding_flow(Path::new(&legacy.handle), &legacy.id).unwrap()
            )
            .unwrap(),
            "legacy"
        );
    }

    #[cfg(any(desktop, target_os = "ios"))]
    #[test]
    fn unfinished_beta_setup_offers_replacement_without_changing_progress() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().canonicalize().unwrap();
        let marker = root.join(".situate");
        std::fs::create_dir(&marker).unwrap();
        let scope = "ios-documents:Garden";
        let snapshot = || {
            let stored = stored_onboarding_flow(&root, scope).unwrap();
            let (required, flow) = snapshot_onboarding(Ok(stored));
            (required, serde_json::to_value(flow).unwrap())
        };
        assert_eq!(snapshot(), (false, serde_json::Value::Null));
        let native = marker.join("native-onboarding.json");
        let initial = situate_core::onboarding::initial_record_json().unwrap();
        let mut beta: serde_json::Value = serde_json::from_str(&initial).unwrap();
        beta["record"]["step"] = serde_json::json!("method");
        beta["record"]["description"] = serde_json::json!("Organize the garden");
        let progress = serde_json::to_vec(&beta).unwrap();
        std::fs::write(&native, &progress).unwrap();
        assert_eq!(snapshot(), (true, serde_json::json!("legacy")));
        assert_eq!(std::fs::read(&native).unwrap(), progress);
        assert!(!marker.join("first-day.json").exists());
        beta["record"]["step"] = serde_json::json!("complete");
        std::fs::write(&native, serde_json::to_vec(&beta).unwrap()).unwrap();
        assert_eq!(snapshot(), (false, serde_json::Value::Null));

        std::fs::write(&native, initial).unwrap();
        let first_day = marker.join("first-day.json");
        std::fs::write(
            &first_day,
            situate_core::first_day::initial_record_json().unwrap(),
        )
        .unwrap();
        assert_eq!(snapshot(), (true, serde_json::json!("firstDay")));
        std::fs::write(first_day, "invalid").unwrap();
        let (required, flow) = snapshot_onboarding(stored_onboarding_flow(&root, scope));
        assert!(required && flow.is_none());
    }

    fn session(id: &str, window: &str) -> Session {
        Session {
            diagnostic_identity: None,
            location: Location {
                id: id.into(),
                name: id.into(),
                display: id.into(),
                kind: "path".into(),
                handle: id.into(),
            },
            window: window.into(),
            ai_setup: false,
            device_setup: false,
            opened_at: 0,
            files: Arc::new(crate::files::Session::default()),
            #[cfg(any(target_vendor = "apple", windows))]
            local_changes: Default::default(),
            #[cfg(any(target_vendor = "apple", windows))]
            chat_trees: Default::default(),
            operations: Arc::new(Mutex::new(0)),
            model_check: Default::default(),
            plugin_catalog: Default::default(),
            navigation: Default::default(),
            preparation: None,
        }
    }
    #[cfg(desktop)]
    #[test]
    fn recovery_uses_only_the_listed_directory_without_initializing_or_repairing_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let location = situate_core::workspaces::location(&path).unwrap();
        let state = test_workspaces(&[]);
        let mut inner = state.inner.lock().unwrap();
        assert!(listed_workspace(&inner, &location.id).is_err());
        inner.registry.known.push(location.clone());
        let mut listed = listed_workspace(&inner, &location.id).unwrap();
        assert_eq!(recovery_folder(&listed).unwrap(), path);
        assert!(!path.join(".situate").exists());

        let marker = path.join(".situate");
        std::fs::write(&marker, b"unreadable metadata").unwrap();
        assert_eq!(recovery_folder(&listed).unwrap(), path);
        assert_eq!(std::fs::read(&marker).unwrap(), b"unreadable metadata");
        listed.handle = marker.to_str().unwrap().into();
        assert!(recovery_folder(&listed).is_err());
        listed.handle = path.parent().unwrap().to_str().unwrap().into();
        assert!(recovery_folder(&listed).is_err());
    }

    #[test]
    fn failed_restore_is_reported_once_and_skipped_until_manually_opened() {
        let (_root, state) = workspaces();
        let mut inner = state.inner.lock().unwrap();
        let failed = inner.sessions.remove(0).location;
        let open = inner.sessions[0].location.clone();
        let unlisted = session("unlisted", "other").location;
        inner.registry.opened(unlisted.clone(), false);
        for location in [&failed, &unlisted] {
            inner.restore_report.failures.push(Failure {
                location: location.into(),
                message: "native.workspace.migration.failed".into(),
            });
        }
        finish_restore(&mut inner);
        let mut saved = Registry::load(&inner.path).unwrap();
        assert_eq!(saved.known, [failed.clone(), open.clone()]);
        assert_eq!(saved.restore, std::slice::from_ref(&open));
        assert!(recovery_locations(&inner).is_some());
        for window in ["main", "workspace-1"] {
            assert!(take_restore_report(&mut inner, window).failures.is_empty());
        }
        let shown = take_restore_report(&mut inner, "workspace-2");
        assert_eq!(shown.failures.len(), 2);
        assert!(shown.restore_save_error.is_none());
        assert!(
            take_restore_report(&mut inner, "workspace-2")
                .failures
                .is_empty()
        );
        saved.opened(failed.clone(), false);
        saved.save(&inner.path).unwrap();
        assert_eq!(Registry::load(&inner.path).unwrap().restore, [open, failed]);
    }

    #[test]
    fn entry_reports_restore_and_registry_write_failures_together() {
        let (root, state) = workspaces();
        let mut inner = state.inner.lock().unwrap();
        inner.sessions.clear();
        inner.path = root.path().to_owned();
        let known = inner.registry.known.clone();
        for location in &known {
            inner.restore_report.failures.push(Failure {
                location: location.into(),
                message: "native.workspace.folder.accessFailed".into(),
            });
        }
        finish_restore(&mut inner);
        assert_eq!(inner.registry.known, known);
        assert!(inner.registry.restore.is_empty());
        let shown = take_restore_report(&mut inner, "main");
        assert_eq!(shown.failures.len(), 2);
        assert_eq!(
            shown.failures[0].message,
            "native.workspace.folder.accessFailed"
        );
        assert_eq!(
            shown.restore_save_error.as_deref(),
            Some("native.workspace.registry.saveFailed")
        );
    }

    #[test]
    fn plugin_recovery_defers_unadmitted_restore_inventory() {
        let (_root, state) = workspaces();
        let mut inner = state.inner.lock().unwrap();
        let admitted = inner.sessions[0].location.clone();
        inner.registry.restore = vec![admitted.clone()];
        assert!(recovery_locations(&inner).is_some());
        inner
            .registry
            .restore
            .push(session("not-admitted", "other").location);
        assert!(recovery_locations(&inner).is_none());
        inner.registry.restore.pop();
        let retained = recovery_locations(&inner).unwrap();
        assert!(retained.iter().any(|location| location.id == admitted.id));
    }

    #[test]
    fn failed_preparation_is_not_replaced_with_an_empty_session() {
        let candidate = session("existing", "main");
        let result = prepare_session(&[], &candidate.location, || {
            Err("native.workspace.migration.updateRequired".into())
        });
        assert!(
            matches!(result, Err(error) if error == "native.workspace.migration.updateRequired")
        );
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn authorization_and_background_reads_retain_prepared_ownership() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let preparation =
            Arc::new(crate::workspace_preparation::prepare_local(root.path()).unwrap());
        let weak = Arc::downgrade(&preparation);
        let mut active = session("active", "workspace-1");
        active.preparation = Some(preparation);
        let reused = prepare_session(std::slice::from_ref(&active), &active.location, || {
            panic!("an active workspace must reuse its prepared ownership")
        })
        .unwrap()
        .unwrap();
        assert!(Arc::ptr_eq(active.preparation.as_ref().unwrap(), &reused));
        drop(reused);
        let authorization = AuthorizationSession(active.clone());
        let (location, files) = authorization.file_context();
        assert_eq!(location, active.location);
        assert!(Arc::ptr_eq(&files, &active.files));
        let observations = retained_locations(&[active]);
        assert!(weak.upgrade().is_some());
        drop(authorization);
        assert!(weak.upgrade().is_some());
        drop(observations);
        assert!(weak.upgrade().is_none());
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn active_admission_prevents_or_rejects_marker_replacement() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let preparation =
            Arc::new(crate::workspace_preparation::prepare_local(root.path()).unwrap());
        let mut active = session("active", "workspace-1");
        active.preparation = Some(preparation);
        let moved = root.path().join(".situate-original");
        let rename = std::fs::rename(root.path().join(".situate"), &moved);
        if cfg!(windows) {
            assert!(matches!(rename.unwrap_err().raw_os_error(), Some(5 | 32)));
            assert!(!moved.exists());
            return;
        }
        rename.unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let bytes = br#"{"minimumAppVersion":"9999.0.0","lastAppliedMigration":1}"#;
        std::fs::write(root.path().join(".situate/migrations.json"), bytes).unwrap();
        let result = prepare_session(std::slice::from_ref(&active), &active.location, || {
            panic!("replacement must not bypass the active session")
        });
        assert!(result.is_err());
        assert_eq!(
            std::fs::read(root.path().join(".situate/migrations.json")).unwrap(),
            bytes
        );
        assert!(!root.path().join(".situate/localization.json").exists());
    }

    #[test]
    fn creation_handoff_changes_entry_ownership_without_changing_its_window_label() {
        let (_root, state) = workspaces();
        let mut inner = state.inner.lock().unwrap();
        assert!(is_entry_window(&inner, "main"));
        assert!(!is_entry_window(&inner, "workspace-1"));
        assert!(!is_entry_window(&inner, "plugin-preview"));
        inner.sessions.push(session("created", "main"));
        assert!(!is_entry_window(&inner, "main"));
        assert!(is_entry_window(&inner, "workspace-3"));
        drop(inner);
        assert!(
            state
                .with_close_session("main", "two", false, |_| Ok(()))
                .is_err()
        );
        assert!(
            state
                .with_close_session("main", "created", false, |_| Ok(()))
                .is_ok()
        );
        assert!(
            state
                .with_close_session("workspace-3", "two", false, |_| Ok(()))
                .is_ok()
        );
    }
    #[test]
    fn mobile_close_control_only_targets_an_owned_open_session() {
        let (_root, state) = workspaces();
        {
            let mut inner = state.inner.lock().unwrap();
            for session in &mut inner.sessions {
                session.window = "main".into();
            }
        }
        let control =
            |window, id, blocked| state.with_close_control(window, id, true, || blocked, || Ok(()));
        assert!(state.current_session("main", "two", true).is_ok());
        assert!(state.current_session("main", "one", true).is_err());
        assert!(control("main", "one", false).is_ok());
        assert!(control("other", "one", false).is_err());
        assert!(control("main", "missing", false).is_err());
        assert!(control("main", "one", true).is_err());
        assert!(state.current_session("main", "two", true).is_ok());
        state.quitting.store(true, Ordering::SeqCst);
        assert!(control("main", "one", false).is_err());
    }

    #[test]
    fn process_controls_validate_ownership_without_waiting_for_workspace_operations() {
        let (_root, state) = workspaces();
        let operations = state.inner.lock().unwrap().sessions[0].operations.clone();
        let held = operations.lock().unwrap();
        let worker = state.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            send.send(worker.with_close_control(
                "workspace-1",
                "one",
                false,
                || false,
                || Ok("controlled"),
            ))
            .unwrap();
        });
        assert_eq!(
            receive
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
                .unwrap(),
            "controlled"
        );
        assert!(
            state
                .with_close_control(
                    "workspace-2",
                    "one",
                    false,
                    || false,
                    || -> Result<(), String> { panic!("foreign control") }
                )
                .is_err()
        );
        assert!(
            state
                .with_close_control(
                    "workspace-1",
                    "missing",
                    false,
                    || false,
                    || -> Result<(), String> { panic!("closed control") }
                )
                .is_err()
        );
        drop(held);
        thread.join().unwrap();
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn generation_identifies_only_the_original_open_session() {
        let first = AuthorizationSession(session("one", "main"));
        let generation = first.generation();
        assert!(first.clone().generation() == generation);
        drop(first);
        assert!(AuthorizationSession(session("one", "main")).generation() != generation);
    }

    #[test]
    fn retained_controls_do_not_wait_for_running_io_but_reject_foreign_closed_and_reopened_sessions()
     {
        let (_root, state) = workspaces();
        let authorization = state
            .authorization_session("workspace-1", "one", false, || false)
            .unwrap();
        let held = authorization.0.operations.lock().unwrap();
        let worker = state.clone();
        let retained = authorization.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            send.send(worker.with_authorized_control(
                "workspace-1",
                &retained,
                || false,
                || Ok("controlled"),
            ))
            .unwrap();
        });
        let result = receive.recv_timeout(std::time::Duration::from_secs(5));
        drop(held);
        thread.join().unwrap();
        assert_eq!(result.unwrap().unwrap(), "controlled");
        assert!(
            state
                .with_authorized_control(
                    "workspace-2",
                    &authorization,
                    || false,
                    || -> Result<(), String> { panic!("foreign control") }
                )
                .is_err()
        );
        assert!(
            state
                .with_authorized_control(
                    "workspace-1",
                    &authorization,
                    || true,
                    || -> Result<(), String> { panic!("quit control") }
                )
                .is_err()
        );
        let original = state.inner.lock().unwrap().sessions.remove(0);
        assert!(
            state
                .with_authorized_control(
                    "workspace-1",
                    &authorization,
                    || false,
                    || -> Result<(), String> { panic!("closed control") }
                )
                .is_err()
        );
        let mut reopened = original;
        reopened.operations = Arc::new(Mutex::new(0));
        state.inner.lock().unwrap().sessions.insert(0, reopened);
        assert!(
            state
                .with_authorized_control(
                    "workspace-1",
                    &authorization,
                    || false,
                    || -> Result<(), String> { panic!("reopened control") }
                )
                .is_err()
        );
        let current = state
            .authorization_session("workspace-1", "one", false, || false)
            .unwrap();
        assert!(
            state
                .with_authorized_control("workspace-1", &current, || false, || Ok(()))
                .is_ok()
        );
    }

    #[test]
    fn quit_admission_rejection_does_not_prove_retained_authorization_expired() {
        let (_root, state) = workspaces();
        let authorization = state
            .authorization_session("workspace-1", "one", false, || false)
            .unwrap();
        for quit_pending in [false, true] {
            state.quitting.store(!quit_pending, Ordering::SeqCst);
            assert_eq!(
                state.with_authorized_control(
                    "workspace-1",
                    &authorization,
                    || quit_pending,
                    || -> Result<(), String> { panic!("quit admitted control") }
                ),
                Err("native.workspace.quitting".into())
            );
            assert!(
                !state
                    .authorization_expired("workspace-1", &authorization)
                    .unwrap()
            );
        }
        state.quitting.store(false, Ordering::SeqCst);
        assert!(
            state
                .with_authorized_control("workspace-1", &authorization, || false, || Ok(()))
                .is_ok()
        );
        assert!(
            state
                .authorization_expired("workspace-2", &authorization)
                .unwrap()
        );
        let mut closed = state.inner.lock().unwrap().sessions.remove(0);
        assert!(
            state
                .authorization_expired("workspace-1", &authorization)
                .unwrap()
        );
        closed.operations = Arc::new(Mutex::new(0));
        state.inner.lock().unwrap().sessions.insert(0, closed);
        assert!(
            state
                .authorization_expired("workspace-1", &authorization)
                .unwrap()
        );
        let reopened = state
            .authorization_session("workspace-1", "one", false, || false)
            .unwrap();
        assert!(
            !state
                .authorization_expired("workspace-1", &reopened)
                .unwrap()
        );
    }

    fn workspaces() -> (tempfile::TempDir, Arc<Workspaces>) {
        let root = tempfile::tempdir().unwrap();
        let mut sessions = vec![session("one", "workspace-1"), session("two", "workspace-2")];
        let mut registry = Registry::default();
        for session in &mut sessions {
            let path = root.path().join(&session.location.id);
            std::fs::create_dir_all(path.join(".situate")).unwrap();
            session.location.handle = path.canonicalize().unwrap().to_string_lossy().into_owned();
            registry.opened(session.location.clone(), true);
        }
        let path = root.path().join("registry.json");
        registry.save(&path).unwrap();
        let state = Workspaces {
            #[cfg(any(target_vendor = "apple", windows))]
            turns: Default::default(),
            inner: Mutex::new(Inner {
                registry,
                path,
                sessions,
                parents: HashMap::new(),
                ready: true,
                error: None,
                restore_report: RestoreReport::default(),
                #[cfg(desktop)]
                next: 2,
            }),
            quitting: AtomicBool::new(false),
        };
        (root, Arc::new(state))
    }
    #[test]
    fn plugin_inspection_releases_the_lease_and_rejects_cancelled_or_stale_results() {
        use std::{sync::mpsc, time::Duration};
        use tokio_util::sync::CancellationToken;

        for outcome in ["cancel", "close", "reopen"] {
            let (_root, state) = workspaces();
            let authorization = state
                .authorization_session("workspace-1", "one", false, || false)
                .unwrap();
            let root = PathBuf::from(&authorization.0.location.handle);
            let code = root.join(".situate/plugins/sample/code");
            std::fs::create_dir_all(&code).unwrap();
            std::fs::write(code.join("source.js"), "retained source").unwrap();
            let token = CancellationToken::new();
            let (started_tx, started_rx) = mpsc::channel();
            let (resume_tx, resume_rx) = mpsc::channel();
            let timeout = Duration::from_secs(5);
            std::thread::scope(|threads| {
                let read_state = &state;
                let read_authorization = &authorization;
                let read_token = &token;
                let read = threads.spawn(move || {
                    read_state.with_authorized_read(
                        "workspace-1",
                        read_authorization,
                        || false,
                        |location| Ok(PathBuf::from(&location.handle)),
                        |root| {
                            started_tx.send(()).unwrap();
                            resume_rx.recv_timeout(timeout).unwrap();
                            crate::plugins::inspect_cancellable(
                                root,
                                crate::plugins::Request::Read {
                                    plugin_id: "sample".into(),
                                    path: "source.js".into(),
                                },
                                read_token,
                            )
                        },
                    )
                });
                started_rx.recv_timeout(timeout).unwrap();
                state
                    .with_authorization_session(
                        "workspace-1",
                        &authorization,
                        || false,
                        |_| {
                            if outcome == "cancel" {
                                token.cancel();
                            } else {
                                let mut inner = state.inner.lock().unwrap();
                                let index = inner
                                    .sessions
                                    .iter()
                                    .position(|s| s.location.id == "one")
                                    .unwrap();
                                let mut closed = inner.sessions.remove(index);
                                if outcome == "reopen" {
                                    closed.operations = Arc::new(Mutex::new(0));
                                    closed.files = Arc::new(crate::files::Session::default());
                                    inner.sessions.push(closed);
                                }
                            }
                            Ok(())
                        },
                    )
                    .unwrap();
                resume_tx.send(()).unwrap();
                let error = read.join().unwrap().unwrap_err();
                assert_eq!(
                    error,
                    if outcome == "cancel" {
                        "native.ai.response.stopped"
                    } else if outcome == "close" {
                        "native.workspace.session.inactive"
                    } else {
                        "This workspace session has changed. Retry the action in its current window."
                    }
                );
            });
        }
    }

    #[test]
    fn stored_references_bind_to_the_authorized_copy_without_cross_window_access() {
        use situate_core::{ai_storage::Storage, layout_storage::LayoutStorage};
        let (_root, state) = workspaces();
        let locations = {
            let mut inner = state.inner.lock().unwrap();
            let mut registry = Registry::default();
            for session in &mut inner.sessions {
                session.location =
                    situate_core::workspaces::location(Path::new(&session.location.handle))
                        .unwrap();
                session.diagnostic_identity = Some("1d44dd21-3194-42cc-bb00-a2a8e77456ca".into());
                registry.opened(session.location.clone(), true);
            }
            inner.registry = registry;
            inner.registry.save(&inner.path).unwrap();
            inner
                .sessions
                .iter()
                .map(|session| session.location.clone())
                .collect::<Vec<_>>()
        };
        let (source, copy) = (&locations[0], &locations[1]);
        assert_ne!(source.id, copy.id);
        let (original, original_layout) = state.with_open_storage_operation(
            "workspace-1", &source.id, false, |location| {
                let root = Path::new(&location.handle);
                let storage = Storage::open(root, &location.id)?;
                let mut record = storage.create_conversation("reference-copy", "References")?;
                let reference = serde_json::json!({"kind":"live","workspaceId":location.id,"path":"document.txt","anchorRevision":"b".repeat(40)});
                record.runtime = Some(serde_json::from_value(serde_json::json!({"draftReferences":[reference.clone()]})).unwrap());
                let saved = storage.save_fixture_conversation(&record, 0)?;
                let layout = LayoutStorage::open(root, &location.id)?.save(None, serde_json::json!({
                    "version":1,"pinnedViews":["files"],
                    "layout":{"activeTabId":"tab","closedTabs":[],"tabs":[{
                        "id":"tab","name":"Files","layout":{"kind":"pane","id":"pane"},
                        "panes":[{"id":"pane","navigation":{"cursor":0,"entries":[{
                            "id":"entry","target":{"kind":"view","viewId":"files","contentId":"document.txt"},
                            "presentation":{"reference":reference}
                        }]}}],"activePaneId":"pane","maximizedPaneId":null,"conversationIds":[]
                    }]}
                }))?;
                Ok((saved, layout))
            },
        ).unwrap();
        std::fs::create_dir_all(
            Path::new(&copy.handle).join(".situate/conversations/reference-copy"),
        )
        .unwrap();
        for file in [
            "conversations/reference-copy/metadata.json",
            "conversations/reference-copy/history.jsonl",
            "layout.json",
        ] {
            std::fs::copy(
                Path::new(&source.handle).join(".situate").join(file),
                Path::new(&copy.handle).join(".situate").join(file),
            )
            .unwrap();
        }
        let original_bytes = std::fs::read(
            Path::new(&source.handle).join(".situate/conversations/reference-copy/metadata.json"),
        )
        .unwrap();
        state.with_open_storage_operation("workspace-2", &copy.id, false, |location| {
            let root = Path::new(&location.handle);
            let storage = Storage::open(root, &location.id)?;
            let mut loaded = storage.read_conversation("reference-copy")?.unwrap();
            assert_eq!(loaded.revision, original.revision);
            assert_eq!(loaded.runtime.as_ref().unwrap().draft_references[0].workspace_id(), copy.id);
            assert_eq!(std::fs::read(root.join(".situate/conversations/reference-copy/metadata.json")).unwrap(), original_bytes);
            let layout = LayoutStorage::open(root, &location.id)?;
            let loaded_layout = layout.load()?;
            assert_eq!(loaded_layout.revision, original_layout.revision);
            assert_eq!(loaded_layout.data.as_ref().unwrap()["layout"]["tabs"][0]["panes"][0]["navigation"]["entries"][0]["presentation"]["reference"]["workspaceId"], copy.id);
            let layout_bytes = std::fs::read(root.join(".situate/layout.json")).unwrap();
            assert_eq!(layout.save(loaded_layout.revision.as_deref(), original_layout.data.clone().unwrap()).unwrap_err(), "native.layout.storage.invalid");
            assert_eq!(std::fs::read(root.join(".situate/layout.json")).unwrap(), layout_bytes);
            loaded.draft = "Only the copy changes".into();
            let saved = storage.save_fixture_conversation(&loaded, loaded.revision)?;
            let bytes = std::fs::read(root.join(".situate/conversations/reference-copy/metadata.json")).unwrap();
            let mut foreign = original.clone();
            foreign.revision = saved.revision;
            assert_eq!(storage.save_fixture_conversation(&foreign, saved.revision).unwrap_err(), "native.ai.conversation.versionInvalid");
            assert_eq!(std::fs::read(root.join(".situate/conversations/reference-copy/metadata.json")).unwrap(), bytes);
            Ok(())
        }).unwrap();
        assert_eq!(
            std::fs::read(
                Path::new(&source.handle)
                    .join(".situate/conversations/reference-copy/metadata.json")
            )
            .unwrap(),
            original_bytes
        );
        assert_eq!(
            state
                .with_open_storage_operation(
                    "workspace-1",
                    &copy.id,
                    false,
                    |_| -> Result<(), String> {
                        panic!("another window's copied workspace was admitted")
                    }
                )
                .unwrap_err(),
            "native.workspace.session.inactive"
        );
        assert_eq!(
            state
                .with_open_storage_operation(
                    "workspace-2",
                    &source.id,
                    false,
                    |_| -> Result<(), String> {
                        panic!("the copied workspace admitted the original window's storage")
                    }
                )
                .unwrap_err(),
            "native.workspace.session.inactive"
        );
    }

    #[test]
    fn diagnostic_identity_is_cached_scoped_and_generation_bound_without_waiting() {
        let (_root, state) = workspaces();
        let id = "1d44dd21-3194-42cc-bb00-a2a8e77456ca";
        {
            let mut inner = state.inner.lock().unwrap();
            for session in &mut inner.sessions {
                session.diagnostic_identity = Some(id.into());
            }
            assert!(
                state
                    .diagnostic_session("workspace-1", "one", false)
                    .is_none()
            );
        }
        let (identity, first) = state
            .diagnostic_session("workspace-1", "one", false)
            .unwrap();
        let (_, second) = state
            .diagnostic_session("workspace-2", "two", false)
            .unwrap();
        assert_eq!(identity, id);
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(
            state
                .diagnostic_session("workspace-2", "one", false)
                .is_none()
        );
        let mut reopened = session("one", "workspace-1");
        reopened.diagnostic_identity = Some(id.into());
        state.inner.lock().unwrap().sessions[0] = reopened;
        let (_, next) = state
            .diagnostic_session("workspace-1", "one", false)
            .unwrap();
        assert!(!Arc::ptr_eq(&first, &next));
        state.quitting.store(true, Ordering::Relaxed);
        assert!(
            state
                .diagnostic_session("workspace-1", "one", false)
                .is_none()
        );
    }

    #[test]
    fn mobile_diagnostics_follow_owned_open_sessions_across_selection_changes() {
        let (_root, state) = workspaces();
        {
            let mut inner = state.inner.lock().unwrap();
            for session in &mut inner.sessions {
                session.window = "main".into();
                session.diagnostic_identity = Some("1d44dd21-3194-42cc-bb00-a2a8e77456ca".into());
            }
        }
        let (_, original) = state.diagnostic_session("main", "one", true).unwrap();
        assert!(state.diagnostic_session("main", "two", true).is_some());
        assert!(state.diagnostic_session("other", "one", true).is_none());
        state.inner.lock().unwrap().sessions.reverse();
        let (_, selected) = state.diagnostic_session("main", "one", true).unwrap();
        assert!(Arc::ptr_eq(&original, &selected));
        state.inner.lock().unwrap().sessions.pop();
        assert!(state.diagnostic_session("main", "one", true).is_none());
        let mut reopened = session("one", "main");
        reopened.diagnostic_identity = Some("1d44dd21-3194-42cc-bb00-a2a8e77456ca".into());
        state.inner.lock().unwrap().sessions.push(reopened);
        let (_, next) = state.diagnostic_session("main", "one", true).unwrap();
        assert!(!Arc::ptr_eq(&original, &next));
        state
            .inner
            .lock()
            .unwrap()
            .sessions
            .last_mut()
            .unwrap()
            .diagnostic_identity = None;
        assert!(state.diagnostic_session("main", "one", true).is_none());
    }

    #[test]
    fn mobile_continuation_scope_survives_selection_but_not_close_and_reopen() {
        let (_root, state) = workspaces();
        let original = {
            let mut inner = state.inner.lock().unwrap();
            for session in &mut inner.sessions {
                session.window = "main".into();
            }
            inner.sessions.reverse();
            inner.sessions.last().unwrap().clone()
        };
        state
            .with_operation("main", "one", true, || false, |_| Ok(()))
            .unwrap();
        state.inner.lock().unwrap().sessions.reverse();
        assert!(
            state
                .with_operation("main", "one", true, || false, |_| Ok(()))
                .is_err()
        );
        state
            .with_operation("main", "two", true, || false, |_| Ok(()))
            .unwrap();
        state
            .with_open_storage_operation("main", "one", true, |location| {
                assert_eq!(location.id, "one");
                std::fs::write(
                    Path::new(&location.handle).join("continuation.txt"),
                    b"saved",
                )
                .map_err(|error| error.to_string())
            })
            .unwrap();
        assert_eq!(
            std::fs::read(Path::new(&original.location.handle).join("continuation.txt")).unwrap(),
            b"saved"
        );
        let other = state
            .inner
            .lock()
            .unwrap()
            .sessions
            .last()
            .unwrap()
            .location
            .clone();
        assert!(!Path::new(&other.handle).join("continuation.txt").exists());
        for (window, scope) in [("other-window", "one"), ("main", "unknown")] {
            assert!(
                state
                    .with_open_storage_operation(window, scope, true, |_| -> Result<(), String> {
                        panic!("unowned continuation ran")
                    })
                    .is_err()
            );
        }
        state
            .with_close_session("main", "one", true, |_| {
                let removed = close_record(&mut state.inner.lock().unwrap(), "one")?.unwrap();
                crate::files::complete_close(&removed.files);
                Ok(())
            })
            .unwrap();
        let mut reopened = session("one", "main");
        reopened.location = original.location.clone();
        assert!(!Arc::ptr_eq(&original.files, &reopened.files));
        assert!(original.files.detached.load(Ordering::Acquire));
        assert!(!reopened.files.detached.load(Ordering::Acquire));
        state.inner.lock().unwrap().sessions.push(reopened);
        assert!(
            state
                .with_storage_candidate(
                    "main",
                    "one",
                    true,
                    original,
                    |_, _| -> Result<(), String> { panic!("stale continuation ran") }
                )
                .is_err()
        );
    }

    #[test]
    fn mobile_storage_accepts_only_owned_open_sessions_and_preserves_current_scope() {
        let sessions = vec![session("one", "main"), session("two", "main")];
        assert!(storage_session(&sessions, "main", "one", true).is_ok());
        assert!(storage_session(&sessions, "main", "two", true).is_ok());
        assert!(scoped_session(&sessions, "main", "one", true).is_err());
        assert!(storage_session(&sessions, "other", "one", true).is_err());
        assert!(storage_session(&sessions, "main", "closed", true).is_err());
        let desktop = vec![session("one", "workspace-1"), session("two", "workspace-2")];
        assert!(storage_session(&desktop, "workspace-1", "two", false).is_err());
        assert!(storage_session(&desktop, "main", "one", false).is_err());
    }

    #[test]
    fn mobile_storage_revalidates_generation_and_quit_before_writing() {
        let (_root, state) = workspaces();
        for session in &mut state.inner.lock().unwrap().sessions {
            session.window = "main".into();
        }
        let stale = state.inner.lock().unwrap().sessions[0].clone();
        state.inner.lock().unwrap().sessions[0].operations = Arc::new(Mutex::new(0));
        assert!(
            state
                .with_storage_candidate("main", "one", true, stale, |_, _| -> Result<(), String> {
                    panic!("stale operation ran")
                })
                .is_err()
        );
        assert!(
            state
                .with_operation(
                    "main",
                    "two",
                    true,
                    || true,
                    |_| -> Result<(), String> {
                        panic!("new execution ran during quit preparation")
                    }
                )
                .is_err()
        );
        state
            .with_open_storage_operation("main", "one", true, |location| {
                let store = situate_core::layout_storage::LayoutStorage::open(
                    std::path::Path::new(&location.handle),
                    &location.id,
                )?;
                store.save(
                    None,
                    serde_json::json!({"version":1,"layout":{},"pinnedViews":[]}),
                )?;
                Ok(())
            })
            .unwrap();
        state.quitting.store(true, Ordering::SeqCst);
        assert!(
            state
                .with_open_storage_operation("main", "one", true, |_| -> Result<(), String> {
                    panic!("storage ran after quit approval")
                })
                .is_err()
        );
        state.quitting.store(false, Ordering::SeqCst);
        state.inner.lock().unwrap().sessions.remove(0);
        assert!(
            state
                .with_open_storage_operation("main", "one", true, |_| -> Result<(), String> {
                    panic!("closed operation ran")
                })
                .is_err()
        );
    }

    fn storage(location: &Location) -> Result<situate_core::ai_storage::Storage, String> {
        situate_core::ai_storage::Storage::open(
            std::path::Path::new(&location.handle),
            &location.id,
        )
    }

    fn save_messages(
        storage: &situate_core::ai_storage::Storage,
        messages: serde_json::Value,
    ) -> Result<(), String> {
        let mut record = match storage.read_conversation("chat")? {
            Some(record) => record,
            None => storage.create_conversation("chat", "")?,
        };
        record.messages = messages;
        storage.save_fixture_conversation(&record, record.revision)?;
        Ok(())
    }

    #[test]
    fn close_drains_ai_storage_without_blocking_other_workspace_io_or_registry_snapshots() {
        use std::{sync::mpsc, time::Duration};
        let (_root, state) = workspaces();
        let (admitted, admission) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let writing = state.clone();
        let writer = std::thread::spawn(move || {
            writing.with_operation(
                "workspace-1",
                "one",
                false,
                || false,
                |location| {
                    let storage = storage(location)?;
                    admitted.send(()).unwrap();
                    resume.recv().unwrap();
                    save_messages(&storage, serde_json::json!([{"role":"user","content":"first conversation","timestamp":1}]))
                },
            )
        });
        admission.recv_timeout(Duration::from_secs(5)).unwrap();
        let (started, start) = mpsc::channel();
        let closing = state.clone();
        let closer = std::thread::spawn(move || {
            started.send(()).unwrap();
            closing.with_close_session("workspace-1", "one", false, |session| {
                assert_eq!(storage(&session.unwrap().location)?.read_conversation("chat")?.unwrap().messages,
                    serde_json::json!([{"role":"user","content":"first conversation","timestamp":1}]));
                let mut inner = closing.inner.lock().unwrap();
                close_record(&mut inner, "one")?;
                Ok(())
            })
        });
        start.recv_timeout(Duration::from_secs(5)).unwrap();
        let (inspected, inspection) = mpsc::channel();
        let other = state.clone();
        let inspector = std::thread::spawn(move || {
            assert_eq!(other.inner.lock().unwrap().sessions.len(), 2);
            other.with_operation("workspace-2", "two", false, || false, |location| {
                let storage = storage(location)?;
                save_messages(&storage, serde_json::json!([{"role":"user","content":"second conversation","timestamp":1}]))?;
                assert_eq!(storage.read_conversation("chat")?.unwrap().messages,
                    serde_json::json!([{"role":"user","content":"second conversation","timestamp":1}]));
                Ok(())
            }).unwrap();
            inspected.send(()).unwrap();
        });
        inspection.recv_timeout(Duration::from_secs(5)).unwrap();
        release.send(()).unwrap();
        writer.join().unwrap().unwrap();
        closer.join().unwrap().unwrap();
        inspector.join().unwrap();
        assert!(
            state
                .with_operation("workspace-1", "one", false, || false, |_| Ok(()))
                .is_err()
        );
        let inner = state.inner.lock().unwrap();
        assert_eq!(inner.sessions.len(), 1);
        let persisted = Registry::load(&inner.path).unwrap();
        assert_eq!(
            persisted
                .restore
                .iter()
                .map(|location| location.id.as_str())
                .collect::<Vec<_>>(),
            ["two"]
        );
    }

    #[tokio::test]
    async fn queued_admission_yields_to_control_and_rejects_a_reopened_session() {
        let (_root, state) = workspaces();
        let app = tauri::test::mock_builder()
            .manage(Arc::into_inner(state).unwrap())
            .manage(crate::lifecycle::Quit::default())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let state = app.state::<Workspaces>();
        let operations = state.inner.lock().unwrap().sessions[0].operations.clone();
        let (ready, held) = std::sync::mpsc::channel();
        let (release, stop) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _lease = operations.lock().unwrap();
            ready.send(()).unwrap();
            stop.recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
        });
        held.recv().unwrap();
        let admission = authorization_session_async(app.handle(), "workspace-1", "one");
        tokio::pin!(admission);
        tokio::select! {
            biased;
            _ = &mut admission => panic!("admission must wait for the lease"),
            _ = std::future::ready(()) => {}
        }
        control_authorization_session(app.handle(), "workspace-1", "one").unwrap();
        state.inner.lock().unwrap().sessions[0].operations = Arc::new(Mutex::new(0));
        release.send(()).unwrap();
        worker.join().unwrap();
        assert!(admission.await.is_err());
        authorization_session_async(app.handle(), "workspace-1", "one")
            .await
            .unwrap();
    }

    #[test]
    fn queued_authorization_cannot_write_to_a_reopened_session_with_the_same_id() {
        let (_root, state) = workspaces();
        let candidate = state.current_session("workspace-1", "one", false).unwrap();
        state
            .with_close_session("workspace-1", "one", false, |_| {
                close_record(&mut state.inner.lock().unwrap(), "one")?;
                Ok(())
            })
            .unwrap();
        let mut reopened = candidate.clone();
        reopened.operations = Arc::new(Mutex::new(0));
        state.inner.lock().unwrap().sessions.push(reopened);
        let stale = state.with_operation_candidate(
            "workspace-1",
            "one",
            false,
            candidate,
            || false,
            |location, _| {
                save_messages(&storage(location)?, serde_json::json!([{"role":"user","content":"stale conversation","timestamp":1}]))
            },
        );
        assert!(stale.is_err());
        state
            .with_operation(
                "workspace-1",
                "one",
                false,
                || false,
                |location| {
                    assert!(storage(location)?.read_conversation("chat")?.is_none());
                    save_messages(&storage(location)?, serde_json::json!([{"role":"user","content":"new conversation","timestamp":1}]))
                },
            )
            .unwrap();
    }

    #[test]
    fn failed_close_persistence_releases_the_lease_and_preserves_the_session() {
        let (_root, state) = workspaces();
        let candidate = state.current_session("workspace-1", "one", false).unwrap();
        let path = state.inner.lock().unwrap().path.clone();
        state.inner.lock().unwrap().path = path.join("missing-parent/registry.json");
        assert!(
            state
                .with_close_session("workspace-1", "one", false, |_| {
                    close_record(&mut state.inner.lock().unwrap(), "one").map(|_| ())
                })
                .is_err()
        );
        state.inner.lock().unwrap().path = path;
        state
            .with_operation_candidate(
                "workspace-1",
                "one",
                false,
                candidate,
                || false,
                |location, _| {
                    save_messages(&storage(location)?, serde_json::json!([{"role":"user","content":"saved after cancellation","timestamp":1}]))
                },
            )
            .unwrap();
        assert_eq!(state.inner.lock().unwrap().sessions.len(), 2);
    }

    #[test]
    fn quit_admission_drains_storage_then_blocks_all_workspaces_until_cancelled() {
        use std::{sync::mpsc, time::Duration};
        let (_root, state) = workspaces();
        let pending = Arc::new(AtomicBool::new(false));
        let (admitted, admission) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let writing = state.clone();
        let writer = std::thread::spawn(move || {
            writing.with_operation(
                "workspace-1",
                "one",
                false,
                || false,
                |location| {
                    admitted.send(()).unwrap();
                    resume.recv().unwrap();
                    save_messages(&storage(location)?, serde_json::json!([{"role":"user","content":"saved before quit","timestamp":1}]))
                },
            )
        });
        admission.recv_timeout(Duration::from_secs(5)).unwrap();
        let quitting = state.clone();
        let quit_pending = pending.clone();
        let quitter = std::thread::spawn(move || {
            quitting.with_quit_sessions(|inner| {
                assert_eq!(
                    storage(&inner.sessions[0].location)
                        .unwrap()
                        .read_conversation("chat")
                        .unwrap()
                        .unwrap()
                        .messages,
                    serde_json::json!([{"role":"user","content":"saved before quit","timestamp":1}])
                );
                quit_pending.store(true, Ordering::Release);
            })
        });
        release.send(()).unwrap();
        writer.join().unwrap().unwrap();
        quitter.join().unwrap();
        for (window, id) in [("workspace-1", "one"), ("workspace-2", "two")] {
            assert!(
                state
                    .with_operation(
                        window,
                        id,
                        false,
                        || pending.load(Ordering::Acquire),
                        |_| Ok(())
                    )
                    .is_err()
            );
        }
        pending.store(false, Ordering::Release);
        state.with_operation("workspace-2", "two", false, || pending.load(Ordering::Acquire),
            |location| save_messages(&storage(location)?, serde_json::json!([{"role":"user","content":"saved after quit cancellation","timestamp":1}]))).unwrap();
        assert_eq!(state.inner.lock().unwrap().registry.restore.len(), 2);
    }

    #[test]
    fn mobile_switch_revalidates_queued_work_but_keeps_inactive_sessions_open() {
        let (_root, state) = workspaces();
        for session in &mut state.inner.lock().unwrap().sessions {
            session.window = "main".into();
        }
        let candidate = state.current_session("main", "two", true).unwrap();
        state.inner.lock().unwrap().sessions.swap(0, 1);
        assert!(
            state
                .with_operation_candidate(
                    "main",
                    "two",
                    true,
                    candidate,
                    || false,
                    |location, _| save_messages(&storage(location)?, serde_json::json!([{"role":"user","content":"stale mobile write","timestamp":1}]))
                )
                .is_err()
        );
        state
            .with_close_session("main", "two", true, |_| {
                close_record(&mut state.inner.lock().unwrap(), "two").map(|_| ())
            })
            .unwrap();
        state
            .with_operation(
                "main",
                "one",
                true,
                || false,
                |location| {
                    save_messages(&storage(location)?, serde_json::json!([{"role":"user","content":"active workspace","timestamp":1}]))
                },
            )
            .unwrap();
        assert_eq!(state.inner.lock().unwrap().sessions.len(), 1);
    }

    #[test]
    fn mobile_authorization_keeps_its_origin_without_authorizing_new_background_actions() {
        let (_root, state) = workspaces();
        {
            let mut inner = state.inner.lock().unwrap();
            for session in &mut inner.sessions {
                session.window = "main".into();
            }
            inner.sessions.swap(0, 1);
        }
        let authorization = state
            .authorization_session("main", "one", true, || false)
            .unwrap();
        state.inner.lock().unwrap().sessions.swap(0, 1);
        assert!(
            state
                .authorization_session("main", "one", true, || false)
                .is_err()
        );
        assert!(
            state
                .with_operation("main", "one", true, || false, |_| Ok(()))
                .is_err()
        );
        state
            .with_authorization_session(
                "main",
                &authorization,
                || false,
                |location| {
                    assert_eq!(location.id, "one");
                    save_messages(&storage(location)?, serde_json::json!([{"role":"user","content":"authorized in one","timestamp":1}]))
                },
            )
            .unwrap();
        state
            .with_operation(
                "main",
                "two",
                true,
                || false,
                |location| {
                    assert!(storage(location)?.read_conversation("chat")?.is_none());
                    Ok(())
                },
            )
            .unwrap();
    }

    #[test]
    fn authorization_tokens_are_window_owned_even_on_mobile() {
        let (_root, state) = workspaces();
        let authorization = state
            .authorization_session("workspace-1", "one", false, || false)
            .unwrap();
        assert!(
            state
                .with_authorization_session(
                    "workspace-2",
                    &authorization,
                    || false,
                    |_| -> Result<(), String> { panic!("wrong window admitted") }
                )
                .is_err()
        );
        assert!(
            state
                .authorization_session("workspace-1", "two", true, || false)
                .is_err()
        );
        assert!(
            state
                .with_authorization_session(
                    "main",
                    &AuthorizationSession::for_test(),
                    || false,
                    |_| -> Result<(), String> { panic!("unregistered session admitted") }
                )
                .is_err()
        );
    }

    #[test]
    fn authorization_waiting_on_close_rejects_the_reopened_generation() {
        use std::{sync::mpsc, time::Duration};
        let (_root, state) = workspaces();
        let authorization = state
            .authorization_session("workspace-1", "one", false, || false)
            .unwrap();
        let cloned = authorization.clone();
        let mut queued = None;
        state
            .with_close_session("workspace-1", "one", false, |current| {
                let current = current.unwrap();
                let (started, waiting) = mpsc::channel();
                let completing = state.clone();
                queued = Some(std::thread::spawn(move || {
                    started.send(()).unwrap();
                    completing.with_authorization_session(
                        "workspace-1",
                        &cloned,
                        || false,
                        |_| -> Result<(), String> { panic!("closed generation admitted") },
                    )
                }));
                waiting.recv_timeout(Duration::from_secs(5)).unwrap();
                let mut reopened = current.clone();
                reopened.operations = Arc::new(Mutex::new(0));
                let mut inner = state.inner.lock().unwrap();
                close_record(&mut inner, "one")?;
                inner.sessions.push(reopened);
                Ok(())
            })
            .unwrap();
        assert!(queued.unwrap().join().unwrap().is_err());
        assert!(
            state
                .with_authorization_session(
                    "workspace-1",
                    &authorization,
                    || false,
                    |_| -> Result<(), String> { panic!("stale token admitted") }
                )
                .is_err()
        );
        let replacement = state
            .authorization_session("workspace-1", "one", false, || false)
            .unwrap();
        state
            .with_authorization_session("workspace-1", &replacement, || false, |_| Ok(()))
            .unwrap();
    }

    #[test]
    fn authorization_lease_drains_before_quit_and_rechecks_both_quit_guards() {
        use std::{sync::mpsc, time::Duration};
        let (_root, state) = workspaces();
        let authorization = state
            .authorization_session("workspace-1", "one", false, || false)
            .unwrap();
        let pending = Arc::new(AtomicBool::new(false));
        let (admitted, admission) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let writing = state.clone();
        let token = authorization.clone();
        let writer = std::thread::spawn(move || {
            writing.with_authorization_session(
                "workspace-1",
                &token,
                || false,
                |location| {
                    admitted.send(()).unwrap();
                    resume.recv_timeout(Duration::from_secs(5)).unwrap();
                    save_messages(&storage(location)?, serde_json::json!([{"role":"user","content":"authorization complete","timestamp":1}]))
                },
            )
        });
        admission.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(authorization.0.operations.try_lock().is_err());
        let quitting = state.clone();
        let quit_pending = pending.clone();
        let quitter = std::thread::spawn(move || {
            quitting.with_quit_sessions(|inner| {
                let origin = inner
                    .sessions
                    .iter()
                    .find(|session| session.location.id == "one")
                    .unwrap();
                assert!(
                    storage(&origin.location)
                        .unwrap()
                        .read_conversation("chat")
                        .unwrap()
                        .is_some()
                );
                quit_pending.store(true, Ordering::SeqCst);
            });
        });
        state
            .with_operation(
                "workspace-2",
                "two",
                false,
                || false,
                |location| {
                    assert!(storage(location)?.read_conversation("chat")?.is_none());
                    Ok(())
                },
            )
            .unwrap();
        release.send(()).unwrap();
        writer.join().unwrap().unwrap();
        quitter.join().unwrap();
        assert!(
            state
                .with_authorization_session(
                    "workspace-1",
                    &authorization,
                    || pending.load(Ordering::SeqCst),
                    |_| -> Result<(), String> { panic!("quit admitted authorization") }
                )
                .is_err()
        );
        assert!(
            state
                .authorization_session("workspace-1", "one", false, || true)
                .is_err()
        );
        pending.store(false, Ordering::SeqCst);
        state
            .with_authorization_session("workspace-1", &authorization, || false, |_| Ok(()))
            .unwrap();
        state.quitting.store(true, Ordering::SeqCst);
        assert!(
            state
                .with_authorization_session(
                    "workspace-1",
                    &authorization,
                    || false,
                    |_| -> Result<(), String> { panic!("exiting admitted authorization") }
                )
                .is_err()
        );
        assert!(
            state
                .authorization_session("workspace-1", "one", false, || false)
                .is_err()
        );
    }

    #[test]
    fn incoming_window_cannot_choose_another_workspace_or_a_path() {
        let sessions = [session("one", "workspace-1"), session("two", "workspace-2")];
        assert_eq!(
            scoped_location(&sessions, "workspace-1", "one", false)
                .unwrap()
                .id,
            "one"
        );
        for (window, scope) in [
            ("workspace-1", "two"),
            ("main", "one"),
            ("workspace-1", "/tmp/arbitrary"),
            ("closed-window", "one"),
        ] {
            assert!(scoped_location(&sessions, window, scope, false).is_err());
        }
        assert!(scoped_location(&[], "workspace-1", "one", false).is_err());
    }
    #[test]
    fn a_late_mobile_command_cannot_mutate_the_new_active_workspace() {
        let sessions = [session("one", "main"), session("two", "main")];
        assert!(scoped_location(&sessions, "main", "one", true).is_err());
        assert_eq!(
            scoped_location(&sessions, "main", "two", true).unwrap().id,
            "two"
        );
    }
}
