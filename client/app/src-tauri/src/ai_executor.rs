#[path = "ai_executor_connections.rs"]
mod connections;
#[path = "ai_executor_failures.rs"]
mod failures;
use failures::{DEPENDENCY_FAILED, HostFailure};
#[path = "protocols/mod.rs"]
mod protocols;

use crate::document_original::{Original, OriginalSlot};
use crate::plugin_host::network;
use serde::Deserialize;
use serde_json::{Value, json};
use situate_agent::{Progress, ProgressSink, ToolOutcome, ToolRequest, ToolResult};
use situate_core::plugins::action_store::{Record as ActionRecord, Status as ActionStatus, Store};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::Manager;
use tauri_plugin_executor_platform::{
    BACKGROUNDED, DocumentKind, Executor, ExecutorEvent, ExecutorHandle, LossReason, OpenRequest,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const UNAVAILABLE: &str = "native.plugins.unavailable";
const CANCELLED: &str = "native.plugins.hostCancelled";
const INVALID: &str = "native.plugins.checkInvalid";
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct Context {
    pub app: tauri::AppHandle,
    pub window: String,
    pub scope: String,
    pub authorization: crate::workspaces::AuthorizationSession,
}

#[derive(Default)]
pub struct Executors {
    workspaces: Mutex<HashMap<String, Arc<Workspace>>>,
    gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    closing: Mutex<HashSet<String>>,
    dispatched: Mutex<HashSet<(String, String, String)>>,
    unavailable: Mutex<HashMap<String, HashMap<String, Unavailable>>>,
    reads: Mutex<HashMap<String, DocumentRead>>,
}
struct DocumentRead {
    window: String,
    scope: String,
    reserved_until: Option<Instant>,
    limit: u64,
    cancel: CancellationToken,
    published: Option<PublishedOriginal>,
}
struct PublishedOriginal {
    expires: Instant,
    generation: Weak<Generation>,
    file: Arc<Original>,
    #[cfg(desktop)]
    mime_type: String,
}
struct DocumentAccess {
    expires: Instant,
    cancel: CancellationToken,
    generation: Arc<Generation>,
    file: Arc<Original>,
    #[cfg(desktop)]
    mime_type: Option<String>,
}
struct ReadLease<'a> {
    reads: &'a Mutex<HashMap<String, DocumentRead>>,
    id: &'a str,
    keep: bool,
}
impl Drop for ReadLease<'_> {
    fn drop(&mut self) {
        if !self.keep
            && let Ok(mut reads) = self.reads.lock()
        {
            reads.remove(self.id);
        }
    }
}
#[derive(Clone)]
struct Unavailable {
    fingerprint: String,
    metadata: Value,
    required: HashSet<String>,
}
struct ManualLedger {
    store: Arc<Store>,
    record: ActionRecord,
    staged: Option<ActionRecord>,
    error: Option<String>,
}
struct Workspace {
    context: Context,
    platform: Mutex<Option<Arc<ExecutorHandle>>>,
    generations: Mutex<HashMap<u64, Arc<Generation>>>,
    closed: AtomicBool,
    stopped: AtomicBool,
    closing: AtomicBool,
    backgrounded: AtomicBool,
}
struct Generation {
    connections: connections::Connections,
    id: u64,
    plugin_id: String,
    revision: Option<String>,
    incarnation: String,
    source: Value,
    revisions: crate::plugin_actions::Revisions,
    incarnations: crate::plugin_actions::Incarnations,
    test_id: Option<String>,
    ready: Mutex<Option<Result<Definitions, String>>>,
    load_sent: AtomicBool,
    changed: Notify,
    revoked: AtomicBool,
    ui_cancel: CancellationToken,
    terminated: AtomicBool,
    invocations: Mutex<HashMap<String, Arc<Invocation>>>,
}
#[derive(Clone, Default, Deserialize)]
struct Definitions {
    tools: Vec<Value>,
    exports: Vec<String>,
    #[serde(default, rename = "errorCodes")]
    error_codes: Vec<String>,
    #[serde(default)]
    schedules: Vec<situate_core::plugins::scheduling::Definition>,
}
struct Invocation {
    id: String,
    run_id: String,
    cancel: CancellationToken,
    original: Option<Arc<OriginalSlot>>,
    progress: Option<ProgressSink>,
    caller: Option<(String, String)>,
    interactive: bool,
    check_owner: String,
    connections: connections::Connections,
    connection_lost: Arc<Mutex<Option<&'static str>>>,
    origin: InvocationOrigin,
    network: network::Network,
    protocols: protocols::Protocols,
    host: Arc<tokio::sync::OnceCell<crate::plugin_host::NativeHost>>,
    operation_gate: tokio::sync::Mutex<()>,
    ledger: tokio::sync::Mutex<Option<ManualLedger>>,
    action: Mutex<Option<crate::plugin_actions::ActionLease>>,
    images: Mutex<Vec<Value>>,
    require_view_icons: bool,
    state: Mutex<InvocationState>,
    changed: Notify,
}
impl Invocation {
    fn stop_transports(&self, state: &mut InvocationState) {
        self.network.stop();
        let interrupted = self.protocols.stop();
        if let Some(error) = self.finish_connections(state).or(interrupted) {
            state.observe(json!({"operation":"protocol","uncertain":true,"error":error}));
        }
    }

    async fn operation_permit(&self, request: &Value) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        // A peer may wait for a write before replying. Socket readers synchronize
        // on their transport, not on the gate that would also block that write.
        if request["operation"] == "socketRead"
            || (request["operation"] == "protocol"
                && request["protocol"] == "websocket"
                && request["request"]["action"] == "receive")
        {
            return None;
        }
        Some(self.operation_gate.lock().await)
    }

    fn admit_host(&self, request_id: &str, request: &Value) -> Result<(), String> {
        lock(&self.state)?.admit(request_id, self.cancel.is_cancelled())?;
        // Signal a pending read before the close itself queues behind the operation gate.
        if request["operation"] == "connection" {
            self.interrupt_release(&request["request"]);
        } else if let Some(id) = request["connectionId"].as_str() {
            self.interrupt_connection(id, request);
        } else if request["operation"] == "socketClose"
            && let Ok(network::Request::Close { socket_id }) =
                serde_json::from_value(request.clone())
        {
            self.network.interrupt(&socket_id);
        } else if request["operation"] == "protocol" {
            self.protocols.interrupt(request);
        }
        Ok(())
    }
}
struct PendingDispatch(Arc<Invocation>);
impl PendingDispatch {
    fn begin(invocation: Arc<Invocation>) -> Result<Self, String> {
        lock(&invocation.state)?.pending += 1;
        Ok(Self(invocation))
    }
}
impl Drop for PendingDispatch {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.state.lock() {
            state.pending -= 1;
        }
        self.0.changed.notify_waiters();
    }
}

#[derive(Default)]
struct InvocationState {
    terminal: Option<Terminal>,
    plugin_code: Option<String>,
    failed_request_id: Option<u64>,
    requests: BTreeSet<u64>,
    retired_through: u64,
    pending: usize,
    observations: Vec<Value>,
}
impl InvocationState {
    fn admit(&mut self, request_id: &str, cancelled: bool) -> Result<(), String> {
        // Worker IDs increase across all invocations. Native callbacks can arrive
        // out of order, so retain a window rather than just the highest ID.
        const WINDOW: usize = 128;
        let id = request_id.parse::<u64>().map_err(|_| INVALID)?;
        if self.terminal.is_some()
            || cancelled
            || self.pending >= WINDOW
            || id <= self.retired_through
            || request_id != id.to_string()
            || !self.requests.insert(id)
        {
            return Err(INVALID.into());
        }
        if self.requests.len() > WINDOW {
            self.retired_through = self.requests.pop_first().ok_or(INVALID)?;
        }
        self.pending += 1;
        Ok(())
    }
    fn disconnect(&mut self) {
        if self.terminal.is_none() || self.pending > 0 {
            match self.terminal.take() {
                Some(Terminal::Result(value)) => self
                    .observations
                    .push(json!({"operation":"toolResult","observedResult":value})),
                Some(Terminal::Error(error)) => self
                    .observations
                    .push(json!({"operation":"toolResult","observedError":error})),
                _ => {}
            }
            self.terminal = Some(Terminal::Disconnected);
        }
    }
    fn observe(&mut self, receipt: Value) {
        // Keep the first evidence used by each failure rule and the recent
        // history. A long tail of successful reads cannot clear a failed write.
        if self.observations.len() >= 128 {
            let mut retained = HashSet::new();
            let mut prefix = Vec::new();
            for item in self.observations.drain(..64) {
                let op = item["operation"].as_str();
                let error = &item["error"];
                if op == Some("toolResult")
                    || (!error.is_null()
                        && retained.insert((
                            item["uncertain"] == true,
                            error == "native.plugins.smtpUncertain",
                            effectful(op),
                            matches!(op, Some("gmailInvoke" | "dependenciesInvoke"))
                                && gmail_error(error).is_some(),
                            matches!(op, Some("protocol" | "dependenciesInvoke"))
                                && protocol_error(error).is_some(),
                            error == DEPENDENCY_FAILED,
                        )))
                {
                    prefix.push(item);
                }
            }
            prefix.insert(0, json!({"operation":"earlierObservationsOmitted"}));
            self.observations.splice(..0, prefix);
        }
        self.observations.push(receipt);
    }

    fn observed_gmail_error(&self) -> Option<String> {
        self.observations
            .iter()
            .find_map(|receipt| match receipt["operation"].as_str() {
                Some("gmailInvoke" | "dependenciesInvoke") => gmail_error(&receipt["error"]),
                _ => None,
            })
    }
    fn observed_failure(&self) -> Option<String> {
        // A later rejection says nothing about an earlier unconfirmed write.
        let mut fallback = None;
        let mut uncertain = None;
        for receipt in &self.observations {
            let error = &receipt["error"];
            if error == "native.plugins.smtpUncertain" {
                return Some("native.plugins.smtpUncertain".into());
            }
            if receipt["uncertain"] == true {
                uncertain.get_or_insert_with(|| {
                    protocol_error(error)
                        .or_else(|| gmail_error(error))
                        .or_else(|| failures::dependency_error(receipt))
                        .unwrap_or_else(|| UNAVAILABLE.into())
                });
            } else if fallback.is_none()
                && matches!(
                    receipt["operation"].as_str(),
                    Some("protocol" | "dependenciesInvoke")
                )
            {
                fallback = protocol_error(error);
            }
        }
        uncertain
            .or_else(|| self.observed_gmail_error())
            .or(fallback)
            .or_else(|| {
                self.observations
                    .iter()
                    .find_map(failures::dependency_error)
            })
    }
    fn successful_result(&self) -> bool {
        matches!(&self.terminal, Some(Terminal::Result(value)) if value["isError"] != true)
            && !self.has_failed_host_effect()
    }

    fn has_failed_host_effect(&self) -> bool {
        self.observations
            .iter()
            .any(|receipt| !receipt["error"].is_null() && effectful(receipt["operation"].as_str()))
    }
    fn host_error_preventing_result(&self, test_id: Option<&str>) -> Option<String> {
        if test_id.is_some() || !self.has_failed_host_effect() {
            return None;
        }
        Some(
            self.observed_failure()
                .unwrap_or_else(|| UNAVAILABLE.into()),
        )
    }
    fn failed_result(&self, error: &str) -> ToolResult {
        let mut details = json!({"error":error,"observations":self.observations,"isError":true});
        if let Some(code) = &self.plugin_code {
            details["pluginCode"] = json!(code);
        }
        if let Some(id) = self.failed_request_id {
            details["failedRequestId"] = json!(id.to_string());
        }
        let mut result = ToolResult::json(details);
        if gmail_error(&json!(error)).is_some()
            && !self
                .observations
                .iter()
                .any(|r| r["dependencyChain"].is_array())
        {
            result.content = vec![json!({"type":"text","text":error})];
        }
        result
    }
    fn complete(&mut self, terminal: Terminal) -> Result<(), String> {
        if self.terminal.is_some() {
            return Err(INVALID.into());
        }
        self.terminal = Some(terminal);
        Ok(())
    }
}
#[derive(Clone)]
enum Terminal {
    Result(Value),
    Error(String),
    Disconnected,
}
struct CapturedSource {
    source: Value,
    revision: Option<String>,
    incarnation: String,
    revisions: crate::plugin_actions::Revisions,
    incarnations: crate::plugin_actions::Incarnations,
}
struct InvocationRequest<'a> {
    run_id: &'a str,
    kind: &'a str,
    name: &'a str,
    args: Value,
    script: Option<CheckScript<'a>>,
    document_read: Option<(CancellationToken, Arc<OriginalSlot>)>,
    admission: Option<crate::plugin_actions::ActionLease>,
}
struct CheckScript<'a> {
    source: &'a str,
    require_view_icons: bool,
}
type ManualInvocationOwners = (Arc<Workspace>, Arc<Generation>, Arc<Invocation>);

#[derive(Clone)]
struct CapturedPlugin {
    workspace: Arc<Workspace>,
    generation: Arc<Generation>,
    definitions: Definitions,
}
#[derive(Clone, Default)]
pub struct CapturedTools {
    plugins: Vec<CapturedPlugin>,
    skills: Vec<Value>,
    unavailable: Vec<Value>,
}

pub(crate) struct CapturedSchedules<'a> {
    pub plugin: &'a str,
    pub incarnation: &'a str,
    pub revision: Option<&'a str>,
    pub definitions: &'a [situate_core::plugins::scheduling::Definition],
    pub admission_version: String,
}

impl CapturedTools {
    pub(crate) fn schedule_definitions(&self) -> impl Iterator<Item = CapturedSchedules<'_>> {
        self.plugins.iter().map(|plugin| {
            let generation = &plugin.generation;
            CapturedSchedules {
                plugin: &generation.plugin_id,
                incarnation: &generation.incarnation,
                revision: generation.revision.as_deref(),
                definitions: &plugin.definitions.schedules,
                admission_version: source_fingerprint(
                    &Value::Null,
                    &generation.revisions,
                    &generation.incarnations,
                ),
            }
        })
    }

    pub(crate) fn admit_schedule(
        &self,
        context: &Context,
        root: &std::path::Path,
        plugin_id: &str,
        incarnation: &str,
    ) -> Result<ScheduledAction, String> {
        let plugin = self
            .plugins
            .iter()
            .find(|plugin| {
                plugin.generation.plugin_id == plugin_id
                    && plugin.generation.incarnation == incarnation
                    && !plugin.generation.revoked.load(Ordering::Acquire)
            })
            .ok_or(UNAVAILABLE)?;
        let lease = crate::plugin_actions::begin_native_at_root(
            &context.app,
            &context.window,
            root,
            context.authorization.clone(),
            plugin_id,
            &plugin.generation.revisions,
            &plugin.generation.incarnations,
        )?;
        Ok(ScheduledAction {
            plugin: plugin.clone(),
            lease,
        })
    }
}

pub(crate) struct ScheduledAction {
    plugin: CapturedPlugin,
    lease: crate::plugin_actions::ActionLease,
}

impl ScheduledAction {
    pub(crate) async fn execute(
        self,
        context: &Context,
        definition: &situate_core::plugins::scheduling::Definition,
        conversation: Option<&str>,
        cancel: CancellationToken,
    ) -> situate_core::plugins::scheduling::store::Status {
        use situate_core::plugins::scheduling::{Action, store::Status};
        let Self { plugin, lease } = self;
        match &definition.action {
            Action::Export { name, args } => {
                let run = uuid::Uuid::new_v4().to_string();
                match plugin
                    .execute_for(
                        InvocationRequest {
                            run_id: &run,
                            kind: "export",
                            name,
                            args: args.clone(),
                            script: None,
                            document_read: None,
                            admission: Some(lease),
                        },
                        None,
                        cancel,
                        None,
                        InvocationOrigin::Scheduled,
                        &plugin.generation.plugin_id,
                    )
                    .await
                {
                    Ok(_) => Status::Completed,
                    #[cfg(feature = "native-smoke")]
                    Err(ToolOutcome::Completed(result)) => {
                        report_schedule_smoke_failure(
                            context,
                            &plugin.generation.plugin_id,
                            &result.details,
                        );
                        Status::Failed
                    }
                    #[cfg(not(feature = "native-smoke"))]
                    Err(ToolOutcome::Completed(_)) => Status::Failed,
                    Err(_) => Status::Unknown,
                }
            }
            Action::Agent { prompt } => {
                let Some(conversation) = conversation else {
                    return Status::Failed;
                };
                let _lease = lease;
                let result = crate::ai::conversations::run_scheduled(
                    context,
                    conversation,
                    &definition.title,
                    prompt,
                    cancel.clone(),
                )
                .await;
                result.map_or(Status::Unknown, |snapshot| {
                    scheduled_agent_status(
                        snapshot.phase,
                        snapshot.error.is_some(),
                        cancel.is_cancelled(),
                    )
                })
            }
        }
    }
}

#[cfg(feature = "native-smoke")]
fn report_schedule_smoke_failure(context: &Context, plugin: &str, details: &Value) {
    if plugin != "native-schedule" || crate::ai::plugin_checks_smoke::owned(&context.app).is_err() {
        return;
    }
    let failed_requests: Vec<_> = details["observations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|receipt| {
            let operation = receipt["operation"].as_str()?;
            if receipt["error"].is_null()
                || !matches!(operation, "read" | "write" | "dependenciesInvoke")
            {
                return None;
            }
            Some(json!({"operation": operation, "code": worker_error(&receipt["error"])}))
        })
        .take(8)
        .collect();
    crate::native_smoke::progress(
        &context.window,
        "plugin-schedule-export-failed",
        json!({"code": worker_error(&details["error"]), "failedRequests": failed_requests}),
    );
}

fn scheduled_agent_status(
    phase: situate_agent::Phase,
    failed: bool,
    cancelled: bool,
) -> situate_core::plugins::scheduling::store::Status {
    use situate_agent::Phase;
    use situate_core::plugins::scheduling::store::Status;
    match (phase, failed, cancelled) {
        (Phase::Idle, false, false) => Status::Completed,
        (Phase::Idle | Phase::Interrupted, true, false) => Status::Failed,
        _ => Status::Unknown,
    }
}

impl Context {
    fn validate(&self) -> Result<(), String> {
        // Validation checks ownership only. Storage operations take their own lease.
        crate::workspaces::with_retained_control(
            &self.app,
            &self.window,
            &self.authorization,
            || Ok(()),
        )
    }
}

fn lock<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    mutex.lock().map_err(|_| UNAVAILABLE.into())
}
fn next_generation() -> Result<u64, String> {
    NEXT_GENERATION
        .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1))
        .map_err(|_| UNAVAILABLE.into())
}
fn tool_prefix(plugin: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(plugin.as_bytes());
    let encoded: String = hash[..8].iter().map(|byte| format!("{byte:02x}")).collect();
    format!("plugin_{encoded}_")
}
impl Generation {
    fn register(&self, invocation: Arc<Invocation>) -> Result<bool, String> {
        let mut invocations = lock(&self.invocations)?;
        if self.revoked.load(Ordering::Acquire) {
            return Ok(false);
        }
        invocations.insert(invocation.id.clone(), invocation);
        Ok(true)
    }
    fn revoke(&self) -> bool {
        let first = !self.revoked.swap(true, Ordering::AcqRel);
        self.ui_cancel.cancel();
        let _ = self.fail_initialization(&json!(UNAVAILABLE));
        self.changed.notify_waiters();
        if let Ok(invocations) = self.invocations.lock() {
            for invocation in invocations.values() {
                invocation.cancel.cancel();
                let mut state = invocation.state.lock().unwrap_or_else(|e| e.into_inner());
                invocation.stop_transports(&mut state);
                state.disconnect();
                invocation.changed.notify_waiters();
            }
        }
        self.connections.clear();
        first
    }
    fn fail_initialization(&self, error: &Value) -> Result<(), String> {
        let mut ready = lock(&self.ready)?;
        if ready.is_none() {
            *ready = Some(Err(if self.test_id.is_some() {
                check_error(error)
            } else {
                worker_error(error)
            }));
        }
        Ok(())
    }
    fn snapshot(&self, definitions: &Definitions) -> Value {
        json!({"pluginId":self.plugin_id,"revision":self.revision,"incarnation":self.incarnation,"generation":self.id,"source":self.source,"tools":self.descriptors(definitions),"exports":definitions.exports})
    }
    fn descriptors(&self, definitions: &Definitions) -> Vec<Value> {
        definitions.tools.iter().map(|tool| json!({
            "name":format!("{}{}",tool_prefix(&self.plugin_id),tool["name"].as_str().unwrap_or_default()),
            "description":tool["description"],"parameters":tool["parameters"],
            "pluginId":self.plugin_id,"pluginName":self.source["manifest"]["name"],
            "revision":self.revision,"incarnation":self.incarnation,"generation":self.id
        })).collect()
    }
}

impl Workspace {
    async fn open(context: Context) -> Result<Arc<Self>, String> {
        context.validate()?;
        let workspace = Arc::new(Self {
            context: context.clone(),
            platform: Mutex::new(None),
            generations: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            backgrounded: AtomicBool::new(false),
        });
        let weak = Arc::downgrade(&workspace);
        let callback = Arc::new(move |event| {
            if let Some(workspace) = weak.upgrade() {
                match event {
                    ExecutorEvent::Message { payload, .. } => {
                        let workspace = workspace.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = workspace.message(payload).await;
                        });
                    }
                    ExecutorEvent::Lost { reason, .. } => {
                        if reason == LossReason::Backgrounded {
                            workspace.backgrounded.store(true, Ordering::Release);
                        }
                        workspace.lose();
                    }
                    ExecutorEvent::Stopped { .. } => {
                        workspace.stopped();
                    }
                }
            }
        });
        let platform = Executor::new(context.app.clone());
        let handle = platform
            .open(
                OpenRequest {
                    workspace_generation: uuid::Uuid::new_v4().to_string(),
                    supervisor_source: supervisor_source(&context.app)?,
                    document_kind: DocumentKind::Supervisor,
                },
                callback,
            )
            .await?;
        *lock(&workspace.platform)? = Some(Arc::new(handle));
        Ok(workspace)
    }
    async fn send(&self, message: Value) -> Result<(), String> {
        if self.closed.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        let handle = lock(&self.platform)?.clone().ok_or(UNAVAILABLE)?;
        handle.send(message).await
    }
    fn lose(&self) {
        self.closed.store(true, Ordering::Release);
        if let Ok(generations) = self.generations.lock() {
            for generation in generations.values() {
                self.revoke(generation);
                generation.changed.notify_waiters();
            }
        }
    }
    fn prune_generations(&self) {
        if let Ok(mut generations) = self.generations.lock() {
            generations.retain(|_, generation| {
                !generation.revoked.load(Ordering::Acquire)
                    || !generation.terminated.load(Ordering::Acquire)
                    || generation
                        .invocations
                        .lock()
                        .map_or(true, |invocations| !invocations.is_empty())
            });
        }
    }
    fn stopped(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Ok(generations) = self.generations.lock() {
            for generation in generations.values() {
                generation.revoke();
                generation.terminated.store(true, Ordering::Release);
                generation.changed.notify_waiters();
            }
        }
    }
    fn revoke(&self, generation: &Generation) {
        if !generation.revoke() {
            return;
        }
        if let Some(executors) = self.context.app.try_state::<Executors>()
            && let Ok(mut reads) = executors.reads.lock()
        {
            reads.retain(|_, read| {
                if read
                    .published
                    .as_ref()
                    .and_then(|original| original.generation.upgrade())
                    .is_some_and(|owner| owner.id == generation.id)
                {
                    read.cancel.cancel();
                    return false;
                }
                true
            });
        }
        if let Ok(platform) = self.platform.lock()
            && let Some(handle) = platform.clone()
        {
            let id = generation.id;
            tauri::async_runtime::spawn(async move {
                let _ = handle
                    .send(json!({"type":"terminate","generation":id}))
                    .await;
            });
        }
    }
    async fn load(
        self: &Arc<Self>,
        captured: CapturedSource,
        test_id: Option<String>,
        cancel: &CancellationToken,
    ) -> Result<CapturedPlugin, String> {
        let CapturedSource {
            source,
            revision,
            incarnation,
            revisions,
            incarnations,
        } = captured;
        if cancel.is_cancelled() {
            return Err(CANCELLED.into());
        }
        let plugin_id = source["manifest"]["id"].as_str().ok_or(INVALID)?.to_owned();
        let generation = {
            let executors = self.context.app.state::<Executors>();
            let closing = lock(&executors.closing)?;
            if closing.contains(&self.context.scope) {
                return Err(UNAVAILABLE.into());
            }
            let mut generations = lock(&self.generations)?;
            if let Some(existing) = generations.values().find(|g| {
                g.plugin_id == plugin_id
                    && g.revision == revision
                    && g.incarnation == incarnation
                    && g.revisions == revisions
                    && g.incarnations == incarnations
                    && g.source == source
                    && g.test_id == test_id
                    && !g.revoked.load(Ordering::Acquire)
            }) {
                existing.clone()
            } else {
                let generation = Arc::new(Generation {
                    connections: Default::default(),
                    id: next_generation()?,
                    plugin_id,
                    revision,
                    incarnation,
                    source,
                    revisions,
                    incarnations,
                    test_id,
                    ready: Mutex::new(None),
                    load_sent: AtomicBool::new(false),
                    changed: Notify::new(),
                    revoked: AtomicBool::new(false),
                    ui_cancel: CancellationToken::new(),
                    terminated: AtomicBool::new(false),
                    invocations: Mutex::new(HashMap::new()),
                });
                generations.insert(generation.id, generation.clone());
                generation
            }
        };
        if !generation.load_sent.swap(true, Ordering::AcqRel)
            && let Err(error)=self.send(json!({"type":"load","generation":generation.id,"pluginId":generation.plugin_id,"source":generation.source,"scheduling":crate::plugin_scheduling::SUPPORTED})).await {
                self.revoke(&generation);
                self.wait_stopped(&generation).await?;
                self.prune_generations();
                return Err(error);
            }
        loop {
            let changed = generation.changed.notified();
            let ready = lock(&generation.ready)?.clone();
            if let Some(ready) = ready {
                match ready {
                    Ok(definitions) => {
                        return Ok(CapturedPlugin {
                            workspace: self.clone(),
                            generation: generation.clone(),
                            definitions,
                        });
                    }
                    Err(error) => {
                        self.wait_stopped(&generation).await?;
                        self.prune_generations();
                        return Err(error);
                    }
                }
            }
            tokio::select! {
                _ = changed => {},
                _ = cancel.cancelled() => { {let mut ready=lock(&generation.ready)?;if ready.is_none(){*ready=Some(Err(CANCELLED.into()));}} self.revoke(&generation); self.wait_stopped(&generation).await?;self.prune_generations();return Err(CANCELLED.into()); },
                _ = tokio::time::sleep(Duration::from_secs(30)) => { self.revoke(&generation);self.wait_stopped(&generation).await?;self.prune_generations();return Err(UNAVAILABLE.into()); }
            }
        }
    }
    async fn message(self: Arc<Self>, message: Value) -> Result<(), String> {
        if message.to_string().len() > 2 * 1024 * 1024 {
            self.lose();
            return Err(INVALID.into());
        }
        let id = message["generation"].as_u64().ok_or(INVALID)?;
        let generation = lock(&self.generations)?
            .get(&id)
            .cloned()
            .ok_or(UNAVAILABLE)?;
        let kind = message["type"].as_str().ok_or(INVALID)?;
        if kind == "terminated" {
            if !generation.revoked.load(Ordering::Acquire)
                || generation.terminated.swap(true, Ordering::AcqRel)
            {
                return Err(INVALID.into());
            }
            generation.changed.notify_waiters();
            self.prune_generations();
            return Ok(());
        }
        if generation.revoked.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        if kind == "ready" {
            let definitions: Definitions =
                serde_json::from_value(message.clone()).map_err(|_| INVALID)?;
            if validate_definitions(&definitions).is_err() {
                self.revoke(&generation);
                return Err(INVALID.into());
            }
            if let Err(error) =
                validate_provider_tools(&generation.source["manifest"], &definitions)
            {
                generation.fail_initialization(&json!(error))?;
                self.revoke(&generation);
                return Ok(());
            }
            let declared = generation.source["manifest"]["exports"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect::<HashSet<_>>();
            if definitions.exports.iter().cloned().collect::<HashSet<_>>() != declared {
                self.revoke(&generation);
                return Err(INVALID.into());
            }
            let mut ready = lock(&generation.ready)?;
            if ready.is_some() {
                return Err(INVALID.into());
            }
            *ready = Some(Ok(definitions));
            generation.changed.notify_waiters();
            return Ok(());
        }
        if kind == "error" && message["invocationId"].is_null() {
            generation.fail_initialization(&message["error"])?;
            self.revoke(&generation);
            return Ok(());
        }
        let invocation_id = message["invocationId"].as_str().ok_or(INVALID)?;
        let invocation = lock(&generation.invocations)?
            .get(invocation_id)
            .cloned()
            .ok_or(UNAVAILABLE)?;
        match kind {
            "result" | "error" => {
                let plugin_code = if kind == "error" && message["pluginCode"].is_string() {
                    lock(&generation.ready)?
                        .as_ref()
                        .and_then(|ready| ready.as_ref().ok())
                        .and_then(|definitions| definitions.declared_error(&message))
                } else {
                    None
                };
                let mut state = lock(&invocation.state)?;
                state.complete(if kind == "result" {
                    Terminal::Result(message["result"].clone())
                } else {
                    Terminal::Error(if generation.test_id.is_some() {
                        check_error(&message["error"])
                    } else {
                        worker_error(&message["error"])
                    })
                })?;
                state.plugin_code = plugin_code;
                if kind == "error" {
                    state.failed_request_id = message["failedRequestId"]
                        .as_str()
                        .and_then(|id| id.parse().ok());
                }
                invocation.stop_transports(&mut state);
                invocation.changed.notify_waiters();
            }
            "host" => {
                let request_id = message["requestId"].as_str().ok_or(INVALID)?.to_owned();
                crate::plugin_host::identifier(&request_id)?;
                if let Err(error) = invocation.admit_host(&request_id, &message["request"]) {
                    // A stale or duplicated ID cannot safely receive a reply:
                    // another request may own it. Never leave a worker waiting.
                    {
                        let mut state = lock(&invocation.state)?;
                        if state.terminal.is_some() || invocation.cancel.is_cancelled() {
                            return Err(error);
                        }
                        invocation.cancel.cancel();
                        invocation.stop_transports(&mut state);
                        state.disconnect();
                    }
                    invocation.changed.notify_waiters();
                    let _ = self.send(json!({"type":"abort","generation":generation.id,"invocationId":invocation.id})).await;
                    return Err(error);
                }
                let workspace = self.clone();
                tauri::async_runtime::spawn(async move {
                    let request = message["request"].clone();
                    let _operation_gate = invocation.operation_permit(&request).await;
                    use futures_util::FutureExt;
                    let response = std::panic::AssertUnwindSafe(workspace.host_request(
                        &generation,
                        &invocation,
                        request.clone(),
                    ))
                    .catch_unwind()
                    .await
                    .unwrap_or_else(|_| {
                        workspace.revoke(&generation);
                        Err(UNAVAILABLE.into())
                    });
                    let (result, mut dependency) = match response {
                        Ok(value) => (Ok(value), None),
                        Err(failure) => (Err(failure.error), failure.dependency),
                    };
                    let mut outcome = normalize_host_outcome(&request, result);
                    let mut receipt = ledger_receipt(&request, &outcome);
                    if let Some(failure) = &dependency {
                        receipt["uncertain"] = json!(failure.uncertain());
                    }
                    if let Err(error) = observe_manual(&invocation, &request, receipt).await {
                        workspace.revoke(&generation);
                        outcome = Err(error);
                        dependency = None;
                    }
                    let mut observed = observation(&request_id, &request, &outcome);
                    let mut reply_outcome = outcome
                        .as_ref()
                        .err()
                        .and_then(|error| service_failure(&request, error));
                    if let Some(failure) = &dependency {
                        failure.record(&mut observed);
                        reply_outcome = Some(failure.outcome);
                    }
                    if let Ok(mut state) = invocation.state.lock() {
                        state.observe(observed);
                        state.pending -= 1;
                    }
                    invocation.changed.notify_waiters();
                    let _ = workspace.send(match outcome {
                        Ok(result) => json!({"type":"hostReply","generation":generation.id,"invocationId":invocation.id,"requestId":request_id,"result":result}),
                        Err(error) => json!({"type":"hostReply","generation":generation.id,"invocationId":invocation.id,"requestId":request_id,"error":error,"outcome":reply_outcome,"dependencyChain":dependency.map(|d| d.chain)}),
                    }).await;
                });
            }
            "progress" => {
                if lock(&invocation.state)?.terminal.is_some() {
                    return Err(INVALID.into());
                }
                if let Some(progress) = &invocation.progress {
                    progress
                        .send(Progress::PartialMessage(message["value"].clone()))
                        .await?;
                }
            }
            _ => return Err(INVALID.into()),
        }
        Ok(())
    }
    async fn host_request(
        self: &Arc<Self>,
        generation: &Arc<Generation>,
        invocation: &Arc<Invocation>,
        request: Value,
    ) -> Result<Value, HostFailure> {
        if generation.revoked.load(Ordering::Acquire) || invocation.cancel.is_cancelled() {
            return Err(CANCELLED.into());
        }
        self.context.validate()?;
        let operation = request["operation"].as_str().ok_or(INVALID)?;
        if operation == "dependenciesInvoke" {
            let target = request["pluginId"].as_str().ok_or(INVALID)?;
            if !declares_dependency(generation, target) {
                return Err(INVALID.into());
            }
            let target_generation = lock(&self.generations)?
                .values()
                .find(|g| {
                    g.plugin_id == target
                        && if generation.test_id.is_some() {
                            g.test_id == generation.test_id && !g.revoked.load(Ordering::Acquire)
                        } else {
                            ready_generation(g, generation)
                        }
                })
                .cloned()
                .ok_or(UNAVAILABLE)?;
            let definitions = lock(&target_generation.ready)?
                .clone()
                .ok_or(UNAVAILABLE)??;
            let export = request["exportName"].as_str().ok_or(INVALID)?;
            if !definitions.exports.iter().any(|name| name == export) {
                return Err(INVALID.into());
            }
            let plugin = CapturedPlugin {
                workspace: self.clone(),
                generation: target_generation,
                definitions,
            };
            return Box::pin(plugin.execute_for(
                InvocationRequest {
                    run_id: &invocation.run_id,
                    kind: "export",
                    name: export,
                    args: request["args"].clone(),
                    script: None,
                    document_read: None,
                    admission: None,
                },
                invocation.progress.clone(),
                invocation.cancel.child_token(),
                Some((&generation.plugin_id, &generation.incarnation)),
                InvocationOrigin::Background,
                &invocation.check_owner,
            ))
            .await
            .map_err(|outcome| HostFailure::dependency(&request, outcome));
        }
        self.host_operation(generation, invocation, request)
            .await
            .map_err(Into::into)
    }
    async fn host_operation(
        self: &Arc<Self>,
        generation: &Arc<Generation>,
        invocation: &Arc<Invocation>,
        request: Value,
    ) -> Result<Value, String> {
        let operation = request["operation"].as_str().ok_or(INVALID)?;
        if operation == "gmailInvoke" {
            use crate::gmail::{Connection, google_error};
            let connection = Connection::for_plugin(&generation.plugin_id).ok_or(INVALID)?;
            let map_error = |error| match connection {
                Connection::Gmail => error,
                Connection::Google => google_error(error),
            };
            let name = request["name"].as_str().ok_or(INVALID)?;
            if !generation.source["manifest"]["exports"]
                .as_array()
                .is_some_and(|exports| exports.iter().any(|export| export.as_str() == Some(name)))
            {
                return Err(INVALID.into());
            }
            if let Some(id) = generation.test_id.as_deref() {
                return crate::gmail::fixture(
                    &self.context,
                    id,
                    &invocation.check_owner,
                    connection,
                    name,
                    request["args"].clone(),
                )
                .map_err(map_error);
            }
            if !crate::gmail::installation::bundled_for(connection, &generation.source) {
                return Err(if connection == Connection::Google
                    && crate::gmail::installation::outdated_google_settings(&generation.source)
                {
                    "native.google.settingsUpdateRequired"
                } else {
                    UNAVAILABLE
                }
                .into());
            }
            return Box::pin(crate::gmail::invoke(
                &self.context,
                (connection, &generation.incarnation),
                invocation
                    .caller
                    .as_ref()
                    .map(|(id, incarnation)| (id.as_str(), incarnation.as_str())),
                name,
                request["args"].clone(),
                invocation.interactive,
                invocation.cancel.child_token(),
            ))
            .await
            .map_err(map_error);
        }
        if operation.starts_with("preview") {
            return preview_request(self, generation, invocation, request).await;
        }
        if matches!(
            operation,
            "socketConnect"
                | "socketStartTls"
                | "socketRead"
                | "socketWrite"
                | "socketClose"
                | "protocol"
                | "connection"
        ) {
            let is_protocol = operation == "protocol";
            let context = self.context.clone();
            let owner = generation.clone();
            let admission = tauri::async_runtime::spawn_blocking(move || {
                network::admit(
                    &context,
                    &owner.plugin_id,
                    owner.test_id.as_deref(),
                    &owner.revisions,
                    &owner.incarnations,
                )
            })
            .await
            .map_err(|_| UNAVAILABLE)??;
            if operation == "connection" {
                return invocation.connection_control(request["request"].clone());
            }
            let mut request = request;
            let id = request
                .as_object_mut()
                .and_then(|object| object.remove("connectionId"));
            let id = id
                .as_ref()
                .map(|value| value.as_str().ok_or(INVALID))
                .transpose()?;
            if id.is_some()
                && is_protocol
                && !matches!(
                    request["protocol"].as_str(),
                    Some("imap" | "http" | "websocket" | "pop3" | "outbox")
                )
            {
                return Err(INVALID.into());
            }
            let socket = if is_protocol {
                None
            } else {
                Some(serde_json::from_value(request.take()).map_err(|_| INVALID)?)
            };
            let managed = match id.map(|id| invocation.connection(id)).transpose() {
                Err(error) if connections::already_closed(&request, &error) => {
                    return Ok(Value::Null);
                }
                result => result?,
            };
            let result = if let Some(socket) = socket {
                managed
                    .as_ref()
                    .map_or(&invocation.network, |t| &t.network)
                    .execute_with_credentials(
                        socket,
                        admission.responses.as_ref(),
                        &invocation.cancel,
                        |name| {
                            native_host_request(
                                &invocation.host,
                                &self.context,
                                generation,
                                crate::plugin_host::Request::CredentialGet { name },
                                invocation.cancel.clone(),
                                None,
                            )
                        },
                    )
                    .await
            } else {
                managed
                    .as_ref()
                    .map_or(&invocation.protocols, |t| &t.protocols)
                    .execute(
                        &self.context,
                        generation,
                        request,
                        admission.responses.as_ref(),
                        invocation,
                    )
                    .await
            };
            let valid = self.context.validate();
            if let Some(id) = id {
                invocation.connection_done(id, valid.is_ok() && connections::reusable(&result));
            }
            valid?;
            if result.as_ref().err().map(String::as_str) == Some(CANCELLED)
                && managed.as_ref().is_some_and(|t| t.expired())
                && !invocation.cancel.is_cancelled()
            {
                return Err("native.plugins.protocolTimeout".into());
            }
            return result;
        }
        let parsed: crate::plugin_host::Request =
            serde_json::from_value(request).map_err(|_| INVALID)?;
        use crate::plugin_host::{AiRequest, Request};
        match &parsed {
            Request::Ai {
                request: AiRequest::OpenDraft { .. },
            } => return Err(UNAVAILABLE.into()),
            Request::Ai {
                request: AiRequest::StartChat { .. },
            } if crate::ai_conversations::is_prepared_run(&invocation.run_id) => {
                return Err("native.ai.tool.unavailable".into());
            }
            _ => {}
        }
        native_host_request(
            &invocation.host,
            &self.context,
            generation,
            parsed,
            invocation.cancel.clone(),
            invocation.original.clone(),
        )
        .await
    }
    async fn wait_stopped(&self, generation: &Generation) -> Result<(), String> {
        let stopped = async {
            loop {
                let changed = generation.changed.notified();
                if generation.terminated.load(Ordering::Acquire) {
                    return;
                }
                changed.await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(2), stopped)
            .await
            .is_err()
        {
            let handle = lock(&self.platform)?.clone().ok_or(UNAVAILABLE)?;
            handle.close().await?;
            self.lose();
        }
        Ok(())
    }
}

fn declares_dependency(generation: &Generation, target: &str) -> bool {
    generation.source["manifest"]["dependencies"]
        .as_array()
        .is_some_and(|deps| deps.iter().any(|dep| dep.as_str() == Some(target)))
}

fn invocation_error(outcome: ToolOutcome) -> String {
    match outcome {
        ToolOutcome::Failed(error) => error,
        ToolOutcome::Completed(result) if result.is_error => gmail_error(&result.details["error"])
            .or_else(|| protocol_error(&result.details["error"]))
            .or_else(|| {
                (result.details["error"] == DEPENDENCY_FAILED).then(|| DEPENDENCY_FAILED.to_owned())
            })
            .unwrap_or_else(|| UNAVAILABLE.into()),
        _ => UNAVAILABLE.into(),
    }
}

fn protocol_error(value: &Value) -> Option<String> {
    let code = value.as_str()?;
    matches!(
        code,
        "native.plugins.smtpUncertain"
            | "native.plugins.spoolUnavailable"
            | "native.plugins.httpUncertain"
            | "native.plugins.smtpFailed"
            | "native.plugins.oauthInvalid"
            | "native.plugins.oauthFailed"
            | "native.plugins.oauthInteractive"
            | "native.plugins.oauthConflict"
            | "native.plugins.oauthDeviceRequired"
            | "native.plugins.oauthExpired"
            | "native.plugins.imapFailed"
            | "native.plugins.imapAuthFailed"
            | "native.plugins.imapIdentityChanged"
            | "native.plugins.imapUncertain"
            | "native.plugins.pop3AuthFailed"
            | "native.plugins.pop3Failed"
            | "native.plugins.pop3Rejected"
            | "native.plugins.pop3Uncertain"
            | "native.plugins.mimeInvalid"
            | "native.plugins.formatLimit"
            | "native.plugins.formatInvalid"
            | "native.plugins.protocolTimeout"
            | "native.plugins.oauthRefreshUncertain"
            | "native.plugins.oauthRevokeUncertain"
            | "native.plugins.networkLimit"
            | "native.plugins.networkFailed"
            | "native.plugins.tlsFailed"
            | "native.plugins.credentialMissing"
    )
    .then(|| code.to_owned())
}

fn gmail_error(value: &Value) -> Option<String> {
    let error = value.as_str()?;
    if crate::gmail::failure::Failure::decode(error).is_some() {
        return Some(error.into());
    }
    if error.starts_with("native.gmail.") || error.starts_with("native.google.") {
        let key = worker_error(value);
        return (key != UNAVAILABLE).then_some(key);
    }
    None
}

fn worker_error(value: &Value) -> String {
    let Some(key) = value.as_str().filter(|key| key.len() <= 128) else {
        return UNAVAILABLE.into();
    };
    if matches!(
        key,
        "plugins.checkSyntaxError"
            | "plugins.checkFailed"
            | "plugins.checkAssertionFailed"
            | "plugins.checkAssertionsRequired"
            | "plugins.checkTypeError"
            | "plugins.checkReferenceError"
            | "plugins.invalidContributions"
            | "plugins.providerContributions"
            | "plugins.viewIconRequired"
            | "plugins.moduleImportInvalid"
            | "plugins.moduleImportUnsupported"
            | "plugins.moduleCycle"
            | "plugins.moduleNotFound"
            | "plugins.previewUnavailable"
            | "plugins.previewViewNotFound"
            | "plugins.previewInvalidArguments"
            | "plugins.previewElementNotFound"
            | "plugins.executionCancelled"
    ) || (key.starts_with("native.")
        && situate_core::messages::text(situate_core::localization::Language::En, key)
            != situate_core::messages::text(
                situate_core::localization::Language::En,
                "native.unavailable",
            ))
    {
        key.into()
    } else {
        UNAVAILABLE.into()
    }
}
fn check_error(value: &Value) -> String {
    let code = worker_error(value);
    if code == UNAVAILABLE && value.as_str() != Some(UNAVAILABLE) {
        "plugins.checkFailed".into()
    } else {
        code
    }
}

fn fingerprint(value: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(value)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn persistence_error(error: String) -> String {
    if error == "native.plugins.actionOutcomeUnknown" {
        "native.plugins.stateOutcomeUnknown".into()
    } else {
        "native.plugins.stateSaveFailed".into()
    }
}
async fn persist_manual_intent(
    invocation: Arc<Invocation>,
    store: Arc<Store>,
    create: impl FnOnce() -> Result<ActionRecord, String> + Send + 'static,
) -> Result<(), String> {
    let pending = PendingDispatch::begin(invocation.clone())?;
    tauri::async_runtime::spawn_blocking(move || {
        // The writer retains admission even if its awaiting future is dropped.
        let _pending = pending;
        let record = create()?;
        *invocation.ledger.blocking_lock() = Some(ManualLedger {
            store,
            record,
            staged: None,
            error: None,
        });
        Ok(())
    })
    .await
    .map_err(|_| "native.plugins.stateSaveFailed")?
}

async fn begin_manual(
    context: &Context,
    generation: &Generation,
    invocation: &Arc<Invocation>,
    name: &str,
) -> Result<(), String> {
    let root = context
        .app
        .path()
        .app_local_data_dir()
        .map_err(|_| UNAVAILABLE)?;
    let store = Arc::new(Store::new(root.join("plugin-actions")));
    let writer = store.clone();
    let id = invocation.id.clone();
    let scope = fingerprint(format!("{}\0{}", context.scope, context.window).as_bytes());
    let plugin = generation.plugin_id.clone();
    let generation = generation.id;
    let name = name.to_owned();
    persist_manual_intent(invocation.clone(), store, move || {
        std::fs::create_dir_all(root).map_err(|_| "native.plugins.stateSaveFailed".to_owned())?;
        writer
            .create(&id, &scope, &plugin, generation, &name)
            .map_err(persistence_error)
    })
    .await
}
async fn observe_manual(
    invocation: &Invocation,
    request: &Value,
    receipt: Value,
) -> Result<(), String> {
    let local_read = match request["operation"].as_str() {
        Some("filesList" | "filesSearch" | "filesReadMany") => true,
        Some("read") => request["area"] == "files",
        _ => false,
    };
    if local_read && receipt["success"] == true && receipt["uncertain"] == false {
        let mut guard = invocation.ledger.lock().await;
        let Some(ledger) = guard.as_mut() else {
            return Ok(());
        };
        if ledger.staged.is_some() {
            return Err(ledger
                .error
                .clone()
                .unwrap_or_else(|| "native.plugins.stateSaveFailed".into()));
        }
        return ledger
            .record
            .buffer_local_read(receipt)
            .map_err(persistence_error);
    }
    save_manual(invocation, move |record| record.observe_host(receipt)).await
}

async fn save_manual(
    invocation: &Invocation,
    change: impl FnOnce(&ActionRecord) -> Result<ActionRecord, String> + Send,
) -> Result<(), String> {
    let mut ledger = invocation.ledger.lock().await;
    save_manual_locked(&mut ledger, change).await
}
async fn save_manual_locked(
    ledger: &mut Option<ManualLedger>,
    change: impl FnOnce(&ActionRecord) -> Result<ActionRecord, String> + Send,
) -> Result<(), String> {
    let Some(ledger) = ledger.as_mut() else {
        return Ok(());
    };
    if ledger.staged.is_some() {
        return Err(ledger
            .error
            .clone()
            .unwrap_or_else(|| "native.plugins.stateSaveFailed".into()));
    }
    let next = change(&ledger.record).map_err(persistence_error)?;
    ledger.staged = Some(next);
    persist_manual_staged(ledger).await
}
async fn persist_manual_staged(ledger: &mut ManualLedger) -> Result<(), String> {
    let Some(next) = ledger.staged.clone() else {
        return Ok(());
    };
    let store = ledger.store.clone();
    let saved = tauri::async_runtime::spawn_blocking(move || store.save(&next))
        .await
        .map_err(|_| "native.plugins.actionSaveFailed".to_owned())
        .and_then(|result| result)
        .map_err(persistence_error);
    match saved {
        Ok(()) => {
            ledger.record = ledger.staged.take().ok_or(INVALID)?;
            ledger.error = None;
            Ok(())
        }
        Err(error) => {
            ledger.error = Some(error.clone());
            Err(error)
        }
    }
}
async fn finalize_manual(invocation: &Invocation) -> Result<(), String> {
    // Execute, Stop, and workspace abort can finalize the same invocation concurrently.
    let mut ledger = invocation.ledger.lock().await;
    if ledger
        .as_ref()
        .is_none_or(|ledger| ledger.record.status().is_terminal() && ledger.staged.is_none())
    {
        return Ok(());
    }
    let (status, uncertain) = {
        let state = lock(&invocation.state)?;
        let status = match state.terminal.as_ref().ok_or(INVALID)? {
            Terminal::Result(_) if state.successful_result() => ActionStatus::Completed,
            Terminal::Disconnected => ActionStatus::Disconnected,
            _ => ActionStatus::Failed,
        };
        (
            status,
            matches!(state.terminal, Some(Terminal::Disconnected))
                || state
                    .observations
                    .iter()
                    .any(|receipt| receipt["uncertain"] == true),
        )
    };
    save_manual_locked(&mut ledger, move |record| {
        record.terminal(
            if uncertain && status == ActionStatus::Completed {
                ActionStatus::Failed
            } else {
                status
            },
            uncertain,
        )
    })
    .await
}
fn normalize_host_outcome(
    request: &Value,
    outcome: Result<Value, String>,
) -> Result<Value, String> {
    if outcome.is_err()
        && request["operation"] == "connection"
        && request["request"]["action"] == "ready"
        && request["httpWrite"] == true
    {
        return Err("native.plugins.httpUncertain".into());
    }
    outcome
}

fn ledger_receipt(request: &Value, outcome: &Result<Value, String>) -> Value {
    let mut receipt = json!({"success":outcome.is_ok(),"uncertain":uncertain(request, outcome)});
    match outcome {
        Ok(value) => {
            if let Some(value) = value.get("revision").filter(|v| v.is_string()) {
                receipt["revision"] = value.clone();
            }
            if let Some(value) = value.get("status").filter(|v| v.is_u64()) {
                receipt["statusCode"] = value.clone();
            }
            if let Some(value) = value
                .pointer("/commandResult/Ok/exitCode")
                .filter(|v| v.is_i64())
            {
                receipt["exitCode"] = value.clone();
            }
        }
        Err(error) => {
            if let Some(failure) = crate::gmail::failure::Failure::decode(error) {
                receipt["code"] = json!(failure.code());
                if let Some(status) = failure.status() {
                    receipt["statusCode"] = json!(status);
                }
                return receipt;
            }
            receipt["code"] = json!(if error.starts_with("native.")
                && error.len() <= 128
                && error
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            {
                error.as_str()
            } else {
                UNAVAILABLE
            });
        }
    }
    receipt
}
fn observation(request_id: &str, request: &Value, outcome: &Result<Value, String>) -> Value {
    let observed = outcome.as_ref().ok().map(|value| {
        let mut summary = json!({"completed":true});
        if let Some(status) = value.get("status").filter(|v| v.is_u64()) {
            summary["status"] = status.clone();
        }
        for field in [
            "revision",
            "isError",
            "commandResult",
            "beforeHistoryRevision",
            "afterHistoryRevision",
            "reconciliationError",
            "attribution",
        ] {
            if let Some(value) = value.get(field) {
                summary[field] = value.clone();
            }
        }
        if let Some(result) = summary
            .get_mut("commandResult")
            .and_then(|v| v.get_mut("Ok"))
            && let Some(map) = result.as_object_mut()
        {
            map.remove("stdout");
            map.remove("stderr");
        }
        summary
    });
    json!({"requestId":request_id,"operation":observed_operation(request,outcome),"result":observed,"error":outcome.as_ref().err(),"uncertain":uncertain(request, outcome)})
}
// The host, not plugin code, decides whether a failed call could have committed
// an effect. In particular a read may have rotated a credential.
#[derive(Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum FailureOutcome {
    None,
    Failed,
    Unknown,
}

fn service_failure(request: &Value, error: &str) -> Option<FailureOutcome> {
    let operation = request["operation"].as_str()?;
    match operation {
        "dependenciesInvoke" if protocol_error(&json!(error)).is_some() => {
            return Some(
                if matches!(
                    error,
                    "native.plugins.smtpFailed" | "native.plugins.pop3Rejected"
                ) {
                    FailureOutcome::Failed
                } else {
                    FailureOutcome::Unknown
                },
            );
        }
        "connection" if error == "native.plugins.httpUncertain" => {
            return Some(FailureOutcome::Unknown);
        }
        "connection" | "socketRead" | "socketConnect" | "socketStartTls" | "socketClose" => {
            return Some(FailureOutcome::None);
        }
        "socketWrite" => {
            return Some(match error {
                "ipc_invalid_arguments" | "native.plugins.networkLimit" => FailureOutcome::None,
                _ => FailureOutcome::Unknown,
            });
        }
        "protocol" => {}
        _ => return None,
    }
    let call = &request["request"];
    let protocol = request["protocol"].as_str();
    let action = call["action"].as_str();
    Some(match error {
        "native.plugins.oauthRefreshUncertain"
        | "native.plugins.oauthRevokeUncertain"
        | "native.plugins.httpUncertain"
        | "native.plugins.imapUncertain"
        | "native.plugins.pop3Uncertain"
        | "native.plugins.smtpUncertain" => FailureOutcome::Unknown,
        "native.plugins.pop3Rejected"
            if matches!(
                action,
                Some("capabilities" | "stat" | "list" | "uidl" | "top" | "retr" | "noop")
            ) =>
        {
            FailureOutcome::None
        }
        "native.plugins.smtpFailed" | "native.plugins.pop3Rejected" => FailureOutcome::Failed,
        "ipc_invalid_arguments"
        | "native.plugins.checkInvalid"
        | "native.plugins.mimeInvalid"
        | "native.plugins.spoolUnavailable"
        | "native.plugins.credentialMissing"
        | "native.plugins.oauthInvalid"
        | "native.plugins.oauthInteractive"
        | "native.plugins.oauthConflict"
        | "native.plugins.oauthExpired"
        | "native.plugins.oauthDeviceRequired"
        | "native.plugins.networkLimit"
        | "native.plugins.testNetworkBlocked" => FailureOutcome::None,
        _ => match (protocol, action) {
            (Some("imap"), Some("command")) if call["input"]["command"]["write"] == false => {
                FailureOutcome::None
            }
            (Some("imap"), Some("command")) | (Some("pop3"), Some("quit" | "extension"))
                if matches!(
                    error,
                    CANCELLED | UNAVAILABLE | "native.plugins.protocolTimeout"
                ) =>
            {
                FailureOutcome::Unknown
            }
            (Some("formats" | "imap" | "pop3"), _) => FailureOutcome::None,
            (Some("websocket"), Some("send")) => FailureOutcome::Unknown,
            (Some("websocket"), _) => FailureOutcome::None,
            (Some("outbox"), Some("finishSendStream" | "command")) => FailureOutcome::Unknown,
            (Some("outbox"), _) => FailureOutcome::None,
            (Some("http"), Some("openDownload"))
                if matches!(
                    call["input"]["method"].as_str(),
                    None | Some("GET" | "HEAD" | "OPTIONS" | "PROPFIND" | "REPORT" | "SEARCH")
                ) =>
            {
                FailureOutcome::None
            }
            (Some("http"), Some("abort" | "read" | "openUpload" | "write")) => FailureOutcome::None,
            (Some("http"), _)
                if matches!(
                    error,
                    "native.plugins.networkFailed"
                        | "native.plugins.tlsFailed"
                        | "native.plugins.oauthFailed"
                ) =>
            {
                FailureOutcome::None
            }
            (Some("oauth"), Some("revoke")) if error == "native.plugins.oauthFailed" => {
                FailureOutcome::Failed
            }
            (Some("oauth"), Some("beginDevice" | "cancelDevice" | "discover" | "introspect")) => {
                FailureOutcome::None
            }
            _ => FailureOutcome::Unknown,
        },
    })
}

fn observed_operation<'a>(request: &'a Value, outcome: &Result<Value, String>) -> Option<&'a str> {
    match outcome {
        Err(error) if service_failure(request, error) == Some(FailureOutcome::None) => {
            Some("protocolRead")
        }
        _ => request["operation"].as_str(),
    }
}

fn uncertain(request: &Value, outcome: &Result<Value, String>) -> bool {
    if request["operation"] == "gmailInvoke"
        || (request["operation"] == "dependenciesInvoke"
            && request["pluginId"]
                .as_str()
                .and_then(crate::gmail::Connection::for_plugin)
                .is_some())
    {
        use crate::gmail::failure::{Failure, Kind};
        return matches!(outcome, Err(error) if matches!(error.as_str(), "native.gmail.outcomeUnknown" | "native.google.outcomeUnknown")
            || Failure::decode(error).is_some_and(|failure| matches!(failure.key, Kind::ApiOutcomeUnknown | Kind::GoogleApiOutcomeUnknown)));
    }
    outcome.as_ref().is_err_and(|error| {
        service_failure(request, error).map_or_else(
            || effectful(request["operation"].as_str()),
            |effect| effect == FailureOutcome::Unknown,
        )
    })
}

fn effectful(operation: Option<&str>) -> bool {
    !matches!(
        operation,
        Some(
            "read"
                | "filesList"
                | "filesSearch"
                | "filesReadMany"
                | "credentialGet"
                | "documentFromHttp"
                | "documentFromFile"
                | "processCapability"
                | "protocolRead"
        )
    )
}
fn validate_provider_tools(
    manifest: &Value,
    definitions: &Definitions,
) -> Result<(), &'static str> {
    if matches!(manifest["kind"].as_str(), Some("connection" | "source"))
        && !definitions.tools.is_empty()
    {
        return Err("plugins.providerContributions");
    }
    Ok(())
}

impl Definitions {
    fn declared_error(&self, message: &Value) -> Option<String> {
        let code = message["pluginCode"].as_str()?;
        self.error_codes
            .iter()
            .find(|c| c.as_str() == code)
            .cloned()
    }
}

fn validate_definitions(definitions: &Definitions) -> Result<(), String> {
    let mut codes = HashSet::new();
    if definitions.error_codes.len() > 64
        || definitions.error_codes.iter().any(|code| {
            code.len() > 64
                || !code.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                || !code
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                || !codes.insert(code)
        })
    {
        return Err(INVALID.into());
    }
    let mut schedule_ids = HashSet::new();
    if definitions.schedules.len() > 128
        || definitions.schedules.iter().any(|schedule| {
            !schedule.valid(&definitions.exports) || !schedule_ids.insert(&schedule.id)
        })
    {
        return Err(INVALID.into());
    }
    let mut names = HashSet::new();
    if definitions.tools.len() > 128 || definitions.exports.len() > 128 {
        return Err(INVALID.into());
    }
    for tool in &definitions.tools {
        let name = tool["name"].as_str().ok_or(INVALID)?;
        crate::plugin_host::identifier(name)?;
        if !names.insert(name)
            || tool["description"]
                .as_str()
                .is_none_or(|s| s.len() > 16_384)
            || !tool["parameters"].is_object()
            || tool["parameters"]["type"] != "object"
        {
            return Err(INVALID.into());
        }
    }
    names.clear();
    for name in &definitions.exports {
        if name.is_empty()
            || name.len() > 128
            || !name.bytes().enumerate().all(|(i, b)| {
                b.is_ascii_alphabetic() || matches!(b, b'_' | b'$') || (i > 0 && b.is_ascii_digit())
            })
        {
            return Err(INVALID.into());
        }
        if !names.insert(name) {
            return Err(INVALID.into());
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InvocationOrigin {
    Background,
    Scheduled,
    View { user_activated: bool },
}

impl CapturedPlugin {
    async fn execute(
        &self,
        request: InvocationRequest<'_>,
        progress: Option<ProgressSink>,
        cancel: CancellationToken,
    ) -> Result<Value, ToolOutcome> {
        self.execute_for(
            request,
            progress,
            cancel,
            None,
            InvocationOrigin::Background,
            &self.generation.plugin_id,
        )
        .await
    }

    async fn execute_for(
        &self,
        request: InvocationRequest<'_>,
        progress: Option<ProgressSink>,
        cancel: CancellationToken,
        caller: Option<(&str, &str)>,
        origin: InvocationOrigin,
        check_owner: &str,
    ) -> Result<Value, ToolOutcome> {
        let InvocationRequest {
            run_id,
            kind,
            name,
            args,
            script,
            document_read,
            admission,
        } = request;
        let generation = &self.generation;
        let (read_cancel, slot) = document_read.unzip();
        if cancel.is_cancelled()
            || read_cancel
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(ToolOutcome::Failed(CANCELLED.into()));
        }
        if generation.revoked.load(Ordering::Acquire) {
            return Err(unavailable_before_dispatch());
        }
        self.workspace
            .context
            .validate()
            .map_err(ToolOutcome::Failed)?;
        if self.workspace.closing.load(Ordering::Acquire) {
            return Err(ToolOutcome::Failed(UNAVAILABLE.into()));
        }
        let invocation = Arc::new(Invocation {
            id: uuid::Uuid::new_v4().to_string(),
            run_id: run_id.into(),
            cancel: cancel.child_token(),
            interactive: !matches!(origin, InvocationOrigin::Background),
            caller: caller.map(|(id, incarnation)| (id.into(), incarnation.into())),
            check_owner: check_owner.into(),
            original: slot.or_else(|| {
                (kind == "check" && generation.test_id.is_some()).then(|| {
                    Arc::new(OriginalSlot::new(
                        uuid::Uuid::new_v4().to_string(),
                        crate::document_original::MAX_BYTES,
                    ))
                })
            }),
            progress,
            origin,
            connections: generation.connections.clone(),
            connection_lost: Arc::default(),
            network: network::Network::default(),
            protocols: protocols::Protocols::new(
                matches!(
                    origin,
                    InvocationOrigin::View {
                        user_activated: true
                    }
                ) && caller.is_none()
                    && read_cancel.is_none(),
            ),
            host: Default::default(),
            operation_gate: tokio::sync::Mutex::new(()),
            ledger: tokio::sync::Mutex::new(None),
            action: Mutex::new(None),
            images: Mutex::new(Vec::new()),
            require_view_icons: script
                .as_ref()
                .is_some_and(|script| script.require_view_icons),
            state: Mutex::new(InvocationState::default()),
            changed: Notify::new(),
        });
        let dispatch = PendingDispatch::begin(invocation.clone()).map_err(ToolOutcome::Failed)?;
        {
            let executors = self.workspace.context.app.state::<Executors>();
            let closing = lock(&executors.closing).map_err(ToolOutcome::Failed)?;
            if closing.contains(&self.workspace.context.scope) {
                return Err(ToolOutcome::Failed(UNAVAILABLE.into()));
            }
            if !generation
                .register(invocation.clone())
                .map_err(ToolOutcome::Failed)?
            {
                return Err(unavailable_before_dispatch());
            }
        }
        let action = if admission.is_some() {
            admission
        } else if generation.test_id.is_none() {
            match crate::plugin_actions::begin_native(
                &self.workspace.context.app,
                &self.workspace.context.window,
                &self.workspace.context.scope,
                self.workspace.context.authorization.clone(),
                &generation.plugin_id,
                &generation.revisions,
                &generation.incarnations,
            ) {
                Ok(action) => Some(action),
                Err(error) => {
                    lock(&generation.invocations)
                        .map_err(ToolOutcome::Failed)?
                        .remove(&invocation.id);
                    return Err(ToolOutcome::Failed(error));
                }
            }
        } else {
            None
        };
        *lock(&invocation.action).map_err(ToolOutcome::Failed)? = action;
        if invocation.progress.is_none()
            && generation.test_id.is_none()
            && let Err(error) =
                begin_manual(&self.workspace.context, generation, &invocation, name).await
        {
            retire_invocation(&self.workspace, generation, &invocation)
                .await
                .map_err(ToolOutcome::Failed)?;
            return Err(ToolOutcome::Failed(error));
        }
        let validation = if invocation.require_view_icons && !generation.source["uiEntry"].is_null()
        {
            preview_request(
                &self.workspace,
                generation,
                &invocation,
                json!({"operation":"previewValidate"}),
            )
            .await
            .and_then(|result| {
                if result == true {
                    Ok(())
                } else {
                    Err(INVALID.into())
                }
            })
        } else {
            Ok(())
        };
        if let Err(error) = validation {
            let mut state = lock(&invocation.state).map_err(ToolOutcome::Failed)?;
            if state.terminal.is_none() {
                state.terminal = Some(Terminal::Result(
                    json!({"passed":false,"assertions":0,"error":error}),
                ));
            }
        } else if invocation.cancel.is_cancelled()
            || generation.revoked.load(Ordering::Acquire)
            || self.workspace.send(json!({"type":"invoke","generation":generation.id,"invocationId":invocation.id,"kind":kind,"name":name,"args":args,"script":script.map(|script| script.source)})).await.is_err()
        {
            self.workspace.revoke(generation);
        }
        drop(dispatch);
        let result = loop {
            let changed = invocation.changed.notified();
            {
                let state = lock(&invocation.state).map_err(ToolOutcome::Failed)?;
                if state.pending == 0
                    && let Some(terminal) = &state.terminal
                {
                    break match terminal {
                        Terminal::Result(result) => {
                            if let Some(error) =
                                state.host_error_preventing_result(generation.test_id.as_deref())
                            {
                                Err(ToolOutcome::Completed(state.failed_result(&error)))
                            } else {
                                let mut result = result.clone();
                                let images = lock(&invocation.images)
                                    .map_err(ToolOutcome::Failed)?
                                    .clone();
                                if kind == "check" && result.is_object() {
                                    result["images"] = Value::Array(images);
                                    result["observations"] = json!(
                                        &state.observations
                                            [state.observations.len().saturating_sub(32)..]
                                    );
                                    result["observationsTruncated"] =
                                        json!(state.observations.len() > 32);
                                }
                                Ok(result)
                            }
                        }
                        Terminal::Error(error) => {
                            let error = state.observed_failure().unwrap_or_else(|| error.clone());
                            Err(ToolOutcome::Completed(state.failed_result(&error)))
                        }
                        Terminal::Disconnected => {
                            Err(disconnected(generation.id, state.observations.clone()))
                        }
                    };
                }
            }
            tokio::select! {
                _ = changed => {},
                _ = cancel.cancelled(), if !generation.revoked.load(Ordering::Acquire) => { self.workspace.revoke(generation); }
                _ = async { if let Some(token) = &read_cancel { token.cancelled().await; } }, if read_cancel.is_some() && !invocation.cancel.is_cancelled() => {
                    invocation.cancel.cancel();
                    invocation.stop_transports(&mut invocation.state.lock().unwrap_or_else(|e| e.into_inner()));
                    let _ = self.workspace.send(json!({"type":"abort","generation":generation.id,"invocationId":invocation.id})).await;
                }
            }
        };
        if generation.revoked.load(Ordering::Acquire) {
            self.workspace
                .wait_stopped(generation)
                .await
                .map_err(ToolOutcome::Failed)?;
        }
        finalize_manual(&invocation)
            .await
            .map_err(ToolOutcome::Failed)?;
        retire_invocation(&self.workspace, generation, &invocation)
            .await
            .map_err(ToolOutcome::Failed)?;
        if read_cancel
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(ToolOutcome::Failed(CANCELLED.into()));
        }
        result
    }
}
fn plugin_tool_result(value: Value) -> Result<ToolResult, String> {
    let object = value.as_object().ok_or(INVALID)?;
    if object.keys().any(|key| {
        !matches!(
            key.as_str(),
            "content" | "details" | "isError" | "structuredContent"
        )
    }) {
        return Err(INVALID.into());
    }
    let content = object
        .get("content")
        .and_then(Value::as_array)
        .ok_or(INVALID)?;
    if content.len() > 128
        || content.iter().any(|item| match item["type"].as_str() {
            Some("text") => !item["text"].is_string(),
            Some("image") => !item["data"].is_string() || !item["mimeType"].is_string(),
            _ => true,
        })
    {
        return Err(INVALID.into());
    }
    let is_error = match object.get("isError") {
        None => false,
        Some(Value::Bool(value)) => *value,
        _ => return Err(INVALID.into()),
    };
    let mut result = ToolResult::json(Value::Null);
    result.content = content.clone();
    result.details = object.get("details").cloned().unwrap_or(Value::Null);
    result.structured_content = object.get("structuredContent").cloned();
    result.is_error = is_error;
    Ok(result)
}
fn unavailable_before_dispatch() -> ToolOutcome {
    ToolOutcome::Failed(UNAVAILABLE.into())
}
fn disconnected(generation: u64, observations: Vec<Value>) -> ToolOutcome {
    ToolOutcome::Disconnected {
        generation,
        observations,
    }
}

impl CapturedTools {
    pub fn skill_catalog(&self) -> Vec<Value> {
        self.skills.iter().map(|skill| {
            json!({"id":skill["id"],"name":skill["name"],"description":skill["description"],"pluginId":skill["pluginId"],"pluginName":skill["pluginName"]})
        }).collect()
    }
    fn skill(&self, id: &str) -> Option<&Value> {
        self.skills.iter().find(|skill| skill["id"] == id)
    }
    pub fn load_skill(&self, run_id: &str, arguments: &Value) -> Result<ToolResult, String> {
        let id = arguments["id"]
            .as_str()
            .ok_or("native.ai.tool.unavailable")?;
        if arguments.as_object().is_none_or(|object| object.len() != 1) {
            return Err("native.ai.tool.unavailable".into());
        }
        let skill = self.skill(id).ok_or("native.ai.tool.unavailable")?;
        Ok(ToolResult::json(json!({
            "skillId": id,
            "runId": run_id,
            "digest": skill_digest(skill),
            "skillName": skill["name"],
            "pluginName": skill["pluginName"],
        })))
    }
    pub fn resolve_skill_result(&self, run_id: &str, message: &mut Value) {
        if message["role"] != "toolResult"
            || message["toolName"] != crate::ai_builtin_tools::LOAD_PLUGIN_SKILL
            || message["isError"] != false
        {
            return;
        }
        // The host recaptures plugins between model requests; a receipt must not load changed guidance.
        let receipt = &message["details"];
        let skill = receipt["skillId"]
            .as_str()
            .filter(|_| receipt["runId"] == run_id)
            .and_then(|id| self.skill(id))
            .filter(|skill| receipt["digest"] == skill_digest(skill));
        let text = skill.map_or_else(
            || "Skill instructions are not loaded for this run. Use the current catalog to load a skill.".to_owned(),
            |skill| skill.to_string(),
        );
        message["content"] = json!([{"type":"text","text":text}]);
    }
    pub fn unavailable(&self) -> Vec<Value> {
        self.unavailable.clone()
    }
    pub fn definitions(&self) -> Vec<Value> {
        self.plugins
            .iter()
            .flat_map(|p| p.generation.descriptors(&p.definitions))
            .chain(
                (!self.skills.is_empty())
                    .then(crate::ai_builtin_tools::load_plugin_skill_definition),
            )
            .collect()
    }
    pub async fn invoke(
        &self,
        request: ToolRequest,
        progress: ProgressSink,
        cancel: CancellationToken,
    ) -> ToolOutcome {
        for plugin in &self.plugins {
            let prefix = tool_prefix(&plugin.generation.plugin_id);
            if let Some(name) = request.definition.name.strip_prefix(&prefix)
                && plugin.definitions.tools.iter().any(|tool| {
                    tool["name"].as_str() == Some(name)
                        && tool["parameters"] == request.definition.parameters
                })
            {
                let admitted = lock(&plugin.workspace.context.app.state::<Executors>().dispatched)
                    .map(|mut dispatched| {
                        dispatched.insert((
                            plugin.workspace.context.scope.clone(),
                            request.run_id.clone(),
                            request.id.clone(),
                        ))
                    })
                    .unwrap_or(false);
                if !admitted {
                    return ToolOutcome::Failed("native.plugins.stateConflict".into());
                }
                return match plugin
                    .execute(
                        InvocationRequest {
                            run_id: &request.run_id,
                            kind: "tool",
                            name,
                            args: request.arguments,
                            script: None,
                            document_read: None,
                            admission: None,
                        },
                        Some(progress),
                        cancel,
                    )
                    .await
                {
                    Ok(result) => match plugin_tool_result(result) {
                        Ok(result) => ToolOutcome::Completed(result),
                        Err(error) => ToolOutcome::Failed(error),
                    },
                    Err(outcome) => outcome,
                };
            }
        }
        ToolOutcome::Failed(UNAVAILABLE.into())
    }
    pub async fn drain(&self, run_id: &str) -> Result<(), String> {
        for plugin in &self.plugins {
            let invocations: Vec<_> = lock(&plugin.generation.invocations)?
                .values()
                .filter(|i| i.run_id == run_id)
                .cloned()
                .collect();
            if !invocations.is_empty() {
                plugin.workspace.revoke(&plugin.generation);
            }
            for invocation in &invocations {
                wait_drained(invocation).await?;
            }
            if plugin.generation.revoked.load(Ordering::Acquire) {
                plugin.workspace.wait_stopped(&plugin.generation).await?;
            }
            for invocation in invocations {
                retire_invocation(&plugin.workspace, &plugin.generation, &invocation).await?;
            }
        }
        Ok(())
    }
}
async fn retire_invocation(
    workspace: &Workspace,
    generation: &Generation,
    invocation: &Invocation,
) -> Result<(), String> {
    crate::plugin_preview::finish_invocation(&workspace.context.app, generation.id, &invocation.id)
        .await?;
    lock(&invocation.action)?.take();
    lock(&generation.invocations)?.remove(&invocation.id);
    workspace.prune_generations();
    Ok(())
}
async fn wait_drained(invocation: &Invocation) -> Result<(), String> {
    loop {
        let changed = invocation.changed.notified();
        if lock(&invocation.state)?.pending == 0 {
            return Ok(());
        }
        changed.await;
    }
}

async fn workspace(context: &Context) -> Result<Arc<Workspace>, String> {
    context.validate()?;
    let gate = lock(&context.app.state::<Executors>().gates)?
        .entry(context.scope.clone())
        .or_default()
        .clone();
    let _opening = gate.lock().await;
    if lock(&context.app.state::<Executors>().closing)?.contains(&context.scope) {
        return Err(UNAVAILABLE.into());
    }
    if let Some(workspace) = lock(&context.app.state::<Executors>().workspaces)?
        .get(&context.scope)
        .filter(|w| !w.closed.load(Ordering::Acquire) && w.context.validate().is_ok())
        .cloned()
    {
        return Ok(workspace);
    }
    let previous = lock(&context.app.state::<Executors>().workspaces)?
        .get(&context.scope)
        .cloned();
    if let Some(previous) = previous {
        let handle = lock(&previous.platform)?.clone();
        if let Some(handle) = handle {
            handle.close().await?;
        }
    }
    let opened = Workspace::open(context.clone()).await?;
    let state = context.app.state::<Executors>();
    if lock(&state.closing)?.contains(&context.scope) {
        let handle = lock(&opened.platform)?.clone().ok_or(UNAVAILABLE)?;
        handle.close().await?;
        return Err(UNAVAILABLE.into());
    }
    lock(&state.workspaces)?.insert(context.scope.clone(), opened.clone());
    Ok(opened)
}

fn supports_current_platform(
    manifest: &situate_core::plugins::PluginManifest,
    verified_connection: bool,
) -> bool {
    // The host can qualify a bundled connection without rewriting its versioned manifest.
    if verified_connection {
        return true;
    }
    use situate_core::plugins::PluginPlatform;
    manifest.platforms.as_ref().is_none_or(|platforms| {
        let platform = match std::env::consts::OS {
            "macos" => PluginPlatform::Macos,
            "ios" => PluginPlatform::Ios,
            _ => return false,
        };
        platforms.contains(&platform)
    })
}

fn supported_plugins(
    listing: &situate_core::plugins::runtime::Listing,
    verified_connection: impl Fn(&str) -> bool,
) -> HashSet<String> {
    let candidates = listing
        .plugins
        .iter()
        .filter(|plugin| {
            plugin.enabled
                && plugin.error.is_none()
                && plugin.manifest.as_ref().is_some_and(|manifest| {
                    supports_current_platform(manifest, verified_connection(&manifest.id))
                })
        })
        .map(|plugin| plugin.id.clone())
        .collect::<HashSet<_>>();
    let mut supported = HashSet::new();
    loop {
        let ready = listing
            .plugins
            .iter()
            .filter(|plugin| {
                candidates.contains(&plugin.id)
                    && !supported.contains(&plugin.id)
                    && plugin.manifest.as_ref().is_some_and(|manifest| {
                        manifest
                            .dependencies
                            .iter()
                            .flatten()
                            .all(|id| supported.contains(id))
                    })
            })
            .map(|plugin| plugin.id.clone())
            .collect::<Vec<_>>();
        if ready.is_empty() {
            return supported;
        }
        supported.extend(ready);
    }
}

fn source_fingerprint(
    source: &Value,
    revisions: &crate::plugin_actions::Revisions,
    incarnations: &crate::plugin_actions::Incarnations,
) -> String {
    let revisions = revisions
        .iter()
        .collect::<std::collections::BTreeMap<_, _>>();
    let incarnations = incarnations
        .iter()
        .collect::<std::collections::BTreeMap<_, _>>();
    fingerprint(
        json!({"source":source,"revisions":revisions,"incarnations":incarnations})
            .to_string()
            .as_bytes(),
    )
}
fn source_metadata(source: &Value, revision: &Option<String>, incarnation: &str) -> Value {
    let mut metadata = json!({"pluginId":source["manifest"]["id"],"pluginName":source["manifest"]["name"],"incarnation":incarnation});
    if let Some(revision) = revision {
        metadata["revision"] = json!(revision);
    }
    metadata
}
fn skill_digest(skill: &Value) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(skill.to_string()))
}

fn source_skills(source: &Value, revision: &Option<String>, incarnation: &str) -> Vec<Value> {
    source["skills"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|skill| {
            let path = skill["path"].as_str()?;
            let text = skill["text"].as_str()?;
            let plugin_id = source["manifest"]["id"].as_str()?;
            let (name, description) = situate_core::plugins::runtime::skill_frontmatter(text);
            let mut metadata = source_metadata(source, revision, incarnation);
            metadata["id"] = json!(format!("{plugin_id}/{path}"));
            metadata["name"] = name.map(Value::from).unwrap_or_else(|| json!(path));
            metadata["description"] = description
                .map(Value::from)
                .unwrap_or_else(|| source["manifest"]["description"].clone());
            metadata["path"] = json!(path);
            metadata["text"] = json!(text);
            Some(metadata)
        })
        .collect()
}
fn cached_unavailable<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &str,
    plugin_id: &str,
    signature: &str,
) -> Result<Option<Value>, String> {
    Ok(lock(&app.state::<Executors>().unavailable)?
        .get(scope)
        .and_then(|entries| entries.get(plugin_id))
        .filter(|entry| entry.fingerprint == signature)
        .map(|entry| entry.metadata.clone()))
}
fn remember_unavailable<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &str,
    plugin_id: String,
    signature: String,
    metadata: Value,
    required: HashSet<String>,
) -> Result<(), String> {
    lock(&app.state::<Executors>().unavailable)?
        .entry(scope.into())
        .or_default()
        .insert(
            plugin_id,
            Unavailable {
                fingerprint: signature,
                metadata,
                required,
            },
        );
    Ok(())
}
pub(crate) fn clear_unavailable<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &str,
    plugin_id: Option<&str>,
) {
    if let Some(executors) = app.try_state::<Executors>()
        && let Ok(mut unavailable) = executors.unavailable.lock()
    {
        if let Some(plugin_id) = plugin_id {
            if let Some(entries) = unavailable.get_mut(scope) {
                entries.retain(|id, entry| {
                    !id.is_empty() && id != plugin_id && !entry.required.contains(plugin_id)
                });
            }
        } else {
            unavailable.remove(scope);
        }
    }
}

pub(crate) fn ensure_capture_available<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &str,
) -> Result<(), String> {
    if lock(&app.state::<Executors>().closing)?.contains(scope) {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

fn capture_catalog(
    context: &Context,
    root: &std::path::Path,
) -> Result<(Vec<CapturedSource>, Vec<Value>), String> {
    use situate_core::plugins::{runtime, sources};

    let listing = crate::plugin_runtime::workspace_listing(
        &context.app,
        &context.window,
        &context.authorization,
        root,
        false,
    )?;
    let verified = |id: &str| {
        crate::gmail::Connection::for_plugin(id).is_some_and(|connection| {
            crate::gmail::installation::bundled_platform_override(connection, root, &listing)
                == Some(true)
        })
    };
    let supported = supported_plugins(&listing, verified);
    let mut captured_sources = Vec::new();
    let mut unavailable = Vec::new();
    for plugin in listing.plugins.iter().filter(|plugin| plugin.enabled) {
        let warning = |reason, error| {
            json!({
                "pluginId": plugin.id,
                "pluginName": plugin.manifest.as_ref().map(|manifest| &manifest.name),
                "reason": reason,
                "error": error,
            })
        };
        if !supported.contains(&plugin.id) {
            unavailable.push(warning(
                "dependencyOrPlatformUnavailable",
                json!(UNAVAILABLE),
            ));
            continue;
        }
        let captured = (|| -> Result<CapturedSource, String> {
            let (revisions, incarnations) = crate::plugin_actions::capture_revisions(
                &context.app,
                &context.scope,
                &listing,
                &plugin.id,
            )?;
            let incarnation = incarnations.get(&plugin.id).cloned().ok_or(UNAVAILABLE)?;
            let revision = revisions
                .get(&plugin.id)
                .cloned()
                .flatten()
                .ok_or(UNAVAILABLE)?;
            let package = sources::PackageRevision {
                plugin_id: plugin.id.clone(),
                revision: revision.clone(),
                incarnation: Some(incarnation.clone()),
            };
            let cached = context.authorization.plugin_catalog()?.source(&package);
            let source = match cached {
                Some(source) => source,
                None => Arc::new(crate::plugin_runtime::read_pinned_source(|| {
                    sources::at_revision(root, &package)
                })?),
            };
            source.manifest.require_compatible_app()?;
            let platform_supported = supports_current_platform(&source.manifest, false);
            let source = serde_json::to_value(source.as_ref()).map_err(|_| UNAVAILABLE)?;
            if !platform_supported {
                let connection =
                    crate::gmail::Connection::for_plugin(&plugin.id).ok_or(UNAVAILABLE)?;
                if !verified(&plugin.id)
                    || !crate::gmail::installation::bundled_for(connection, &source)
                {
                    return Err(UNAVAILABLE.into());
                }
            }
            Ok(CapturedSource {
                source,
                revision: Some(revision),
                incarnation,
                revisions,
                incarnations,
            })
        })();
        match captured {
            Ok(source) => captured_sources.push(source),
            Err(error) => unavailable.push(warning(
                "sourceUnavailable",
                json!(worker_error(&json!(error))),
            )),
        }
    }
    if !captured_sources.is_empty() && runtime::inspect_revision(root)? != listing.revision {
        return Err("native.plugins.stateConflict".into());
    }
    Ok((captured_sources, unavailable))
}

pub async fn capture(
    context: &Context,
    cancel: CancellationToken,
) -> Result<CapturedTools, String> {
    context.validate()?;
    if cancel.is_cancelled() {
        return Err(CANCELLED.into());
    }
    let capturing = context.clone();
    ensure_capture_available(&context.app, &context.scope)?;
    let captured = tauri::async_runtime::spawn_blocking(move || {
        crate::workspaces::inspect_workspace_plugins(
            &capturing.app,
            &capturing.window,
            &capturing.authorization,
            false,
            |root| capture_catalog(&capturing, root),
        )
    })
    .await
    .map_err(|_| UNAVAILABLE.to_owned())
    .and_then(|result| result);
    context.validate()?;
    if cancel.is_cancelled() {
        return Err(CANCELLED.into());
    }
    let (sources, mut unavailable) = match captured {
        Ok(captured) => captured,
        Err(error) => {
            return Ok(CapturedTools {
                unavailable: vec![
                    json!({"pluginId":null,"pluginName":null,"reason":"catalogUnavailable","error":worker_error(&json!(error))}),
                ],
                ..Default::default()
            });
        }
    };
    let skills = sources
        .iter()
        .flat_map(|entry| source_skills(&entry.source, &entry.revision, &entry.incarnation))
        .collect();
    if sources.is_empty() {
        return Ok(CapturedTools {
            plugins: Vec::new(),
            skills,
            unavailable,
        });
    }
    let signatures = sources
        .iter()
        .map(|entry| source_fingerprint(&entry.source, &entry.revisions, &entry.incarnations))
        .collect::<Vec<_>>();
    let mut sorted = signatures.iter().map(String::as_str).collect::<Vec<_>>();
    sorted.sort_unstable();
    let executor_signature = fingerprint(sorted.join("\0").as_bytes());
    if let Some(warning) =
        cached_unavailable(&context.app, &context.scope, "", &executor_signature)?
    {
        unavailable.push(warning);
        return Ok(CapturedTools {
            plugins: Vec::new(),
            skills,
            unavailable,
        });
    }
    let workspace = match workspace(context).await {
        Ok(workspace) => workspace,
        Err(error) => {
            context.validate()?;
            if cancel.is_cancelled() {
                return Err(CANCELLED.into());
            }
            let warning = json!({"pluginId":null,"pluginName":null,"reason":"executorUnavailable","error":worker_error(&json!(error))});
            if error != BACKGROUNDED {
                remember_unavailable(
                    &context.app,
                    &context.scope,
                    String::new(),
                    executor_signature,
                    warning.clone(),
                    HashSet::new(),
                )?;
            }
            unavailable.push(warning);
            return Ok(CapturedTools {
                plugins: Vec::new(),
                skills,
                unavailable,
            });
        }
    };
    let signed_sources = sources.into_iter().zip(signatures);
    let attempts = signed_sources.map(|(entry, signature)| {
        let workspace = workspace.clone();
        let context = context.clone();
        let cancel = cancel.clone();
        async move {
            let id = entry.source["manifest"]["id"]
                .as_str()
                .ok_or(INVALID)?
                .to_owned();
            let metadata = source_metadata(&entry.source, &entry.revision, &entry.incarnation);
            let required = entry.revisions.keys().cloned().collect::<HashSet<_>>();
            if let Some(warning) =
                cached_unavailable(&context.app, &context.scope, &id, &signature)?
            {
                return Ok((id, signature, metadata, required, None, Some(warning)));
            }
            let loaded = workspace.load(entry, None, &cancel).await;
            match loaded {
                Ok(plugin) => Ok((id, signature, metadata, required, Some(plugin), None)),
                Err(error) => {
                    if cancel.is_cancelled() {
                        return Err(CANCELLED.into());
                    }
                    context.validate()?;
                    let unsettled = lock(&workspace.generations)?.values().any(|generation| {
                        generation.plugin_id == id
                            && generation.revoked.load(Ordering::Acquire)
                            && !generation.terminated.load(Ordering::Acquire)
                    });
                    if unsettled {
                        return Err(error);
                    }
                    let mut warning = metadata.clone();
                    warning["reason"] = json!("initializationUnavailable");
                    warning["error"] = json!(worker_error(&json!(error)));
                    if error != CANCELLED
                        && error != BACKGROUNDED
                        && !workspace.backgrounded.load(Ordering::Acquire)
                    {
                        remember_unavailable(
                            &context.app,
                            &context.scope,
                            id.clone(),
                            signature.clone(),
                            warning.clone(),
                            required.clone(),
                        )?;
                    }
                    Ok((id, signature, metadata, required, None, Some(warning)))
                }
            }
        }
    });
    let results = futures_util::future::join_all(attempts)
        .await
        .into_iter()
        .collect::<Result<Vec<_>, String>>()?;
    context.validate()?;
    if cancel.is_cancelled() {
        return Err(CANCELLED.into());
    }
    if workspace.backgrounded.load(Ordering::Acquire) {
        return Err(UNAVAILABLE.into());
    }
    let initialized = results
        .iter()
        .filter_map(|(id, _, _, _, plugin, _)| plugin.as_ref().map(|_| id.clone()))
        .collect::<HashSet<_>>();
    let mut plugins = Vec::new();
    for (id, signature, metadata, required, plugin, warning) in results {
        if let Some(warning) = warning {
            unavailable.push(warning);
        }
        if let Some(plugin) = plugin {
            if required
                .iter()
                .any(|dependency| !initialized.contains(dependency))
            {
                workspace.revoke(&plugin.generation);
                workspace.wait_stopped(&plugin.generation).await?;
                workspace.prune_generations();
                let mut warning = metadata;
                warning["reason"] = json!("dependencyUnavailable");
                warning["error"] = json!(UNAVAILABLE);
                remember_unavailable(
                    &context.app,
                    &context.scope,
                    id,
                    signature,
                    warning.clone(),
                    required,
                )?;
                unavailable.push(warning);
            } else {
                if let Some(entries) =
                    lock(&context.app.state::<Executors>().unavailable)?.get_mut(&context.scope)
                {
                    entries.remove(&id);
                }
                plugins.push(plugin);
            }
        }
    }
    Ok(CapturedTools {
        plugins,
        skills,
        unavailable,
    })
}

pub async fn check(
    context: &Context,
    source: Value,
    test_id: String,
    script: String,
    timeout_ms: u64,
    progress: ProgressSink,
    cancel: CancellationToken,
) -> Result<Value, String> {
    check_inner(
        context,
        source,
        test_id,
        script,
        timeout_ms,
        Some(progress),
        cancel,
    )
    .await
}
fn check_result(outcome: Result<Value, ToolOutcome>) -> Result<Value, String> {
    match outcome {
        Ok(mut value) => {
            if value["passed"] == true {
                crate::plugin_checks::worker_evidence(&value)?;
            } else if value["passed"] == false
                && value["assertions"]
                    .as_u64()
                    .is_some_and(|n| u32::try_from(n).is_ok())
            {
                value["error"] = json!(check_error(&value["error"]));
                if let Some(failure) = value.get("failure")
                    && (!failure["assertion"]
                        .as_u64()
                        .is_some_and(|n| n > 0 && u32::try_from(n).is_ok())
                        || !matches!(failure["operator"].as_str(), Some("ok" | "equal"))
                        || ["actual", "expected"].iter().any(|key| {
                            !failure[key].as_str().is_some_and(|text| text.len() <= 4096)
                        })
                        || !failure.as_object().is_some_and(|fields| fields.len() == 4))
                {
                    return Err(INVALID.into());
                }
            } else {
                return Err(INVALID.into());
            }
            Ok(value)
        }
        Err(ToolOutcome::Completed(result)) => {
            let error = check_error(&result.details["error"]);
            check_diagnostic("script-failed", &error);
            let mut value =
                json!({"passed":false,"assertions":0,"assertionsKnown":false,"error":error});
            if let Some(observations) = result.details["observations"].as_array() {
                value["observations"] =
                    json!(&observations[observations.len().saturating_sub(32)..]);
                value["observationsTruncated"] = json!(observations.len() > 32);
            }
            Ok(value)
        }
        Err(ToolOutcome::Disconnected { observations, .. }) => {
            check_diagnostic("script-disconnected", UNAVAILABLE);
            Ok(
                json!({"passed":false,"assertions":0,"assertionsKnown":false,"error":UNAVAILABLE,
                "observations":&observations[observations.len().saturating_sub(32)..],
                "observationsTruncated":observations.len() > 32}),
            )
        }
        Err(ToolOutcome::Failed(error)) => Err(error),
        Err(ToolOutcome::EnterPluginDevelopment) => Err(UNAVAILABLE.into()),
    }
}
pub(crate) fn check_diagnostic(stage: &'static str, error: &str) {
    #[cfg(feature = "native-smoke")]
    eprintln!(
        "SITUATE_PLUGIN_CHECK_STAGE {}",
        json!({"stage":stage,"code":worker_error(&json!(error))})
    );
    #[cfg(not(feature = "native-smoke"))]
    let _ = (stage, error);
}

pub(crate) async fn check_inner(
    context: &Context,
    source: Value,
    test_id: String,
    script: String,
    timeout_ms: u64,
    progress: Option<ProgressSink>,
    cancel: CancellationToken,
) -> Result<Value, String> {
    let workspace = workspace(context)
        .await
        .inspect_err(|error| check_diagnostic("workspace", error))?;
    let require_view_icons = source["requireViewIcons"] == true;
    let (target, sources) = if source.get("source").is_some() {
        (
            source["source"].clone(),
            source["sources"].as_array().cloned().unwrap_or_default(),
        )
    } else {
        (source.clone(), vec![source])
    };
    let check_cancel = cancel.child_token();
    let execute = async {
        let mut target_plugin = None;
        for source in sources {
            #[cfg(target_os = "windows")]
            if !source["manifest"]["platforms"].is_null() {
                return Err(UNAVAILABLE.into());
            }
            let plugin = workspace
                .load(
                    CapturedSource {
                        source: source.clone(),
                        revision: None,
                        incarnation: test_id.clone(),
                        revisions: HashMap::new(),
                        incarnations: HashMap::new(),
                    },
                    Some(test_id.clone()),
                    &check_cancel,
                )
                .await
                .inspect_err(|error| check_diagnostic("load", error))?;
            if source["manifest"]["id"] == target["manifest"]["id"] {
                target_plugin = Some(plugin);
            }
        }
        let plugin = target_plugin.ok_or(INVALID)?;
        let outcome = plugin
            .execute(
                InvocationRequest {
                    run_id: &test_id,
                    kind: "check",
                    name: "",
                    args: Value::Null,
                    script: Some(CheckScript {
                        source: &script,
                        require_view_icons,
                    }),
                    document_read: None,
                    admission: None,
                },
                progress,
                check_cancel.clone(),
            )
            .await;
        if cancel.is_cancelled() {
            return Err(CANCELLED.into());
        }
        check_result(outcome)
    };
    tokio::pin!(execute);
    let outcome = tokio::select! {
        result=&mut execute=>result,
        _=tokio::time::sleep(Duration::from_millis(timeout_ms.clamp(100,60_000)))=>{check_cancel.cancel();execute.await}
    };
    let generations = lock(&workspace.generations)?
        .values()
        .filter(|g| g.test_id.as_deref() == Some(&test_id))
        .cloned()
        .collect::<Vec<_>>();
    for generation in &generations {
        workspace.revoke(generation);
    }
    for generation in &generations {
        let invocations = lock(&generation.invocations)?
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for invocation in invocations {
            wait_drained(&invocation).await?;
        }
        workspace.wait_stopped(generation).await?;
    }
    if cancel.is_cancelled() {
        return Err(CANCELLED.into());
    }
    outcome
}

fn ready_generation(generation: &Generation, origin: &Generation) -> bool {
    generation.test_id.is_none()
        && !generation.revoked.load(Ordering::Acquire)
        && origin.revisions.get(&generation.plugin_id) == Some(&generation.revision)
        && origin.incarnations.get(&generation.plugin_id) == Some(&generation.incarnation)
        && generation
            .revisions
            .iter()
            .all(|(id, revision)| origin.revisions.get(id) == Some(revision))
        && generation
            .incarnations
            .iter()
            .all(|(id, incarnation)| origin.incarnations.get(id) == Some(incarnation))
}

// View calls name a generation already published by a snapshot. Admission still
// checks the installed revisions under the publication gate before dispatch.
fn view_plugins(context: &Context, id: &str, generation: u64) -> Result<CapturedTools, String> {
    context.validate()?;
    ensure_capture_available(&context.app, &context.scope)?;
    let workspace = lock(&context.app.state::<Executors>().workspaces)?
        .get(&context.scope)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    if workspace.context.window != context.window
        || workspace.context.authorization.identity() != context.authorization.identity()
        || workspace.closed.load(Ordering::Acquire)
        || workspace.closing.load(Ordering::Acquire)
        || workspace.backgrounded.load(Ordering::Acquire)
    {
        return Err(UNAVAILABLE.into());
    }
    let generations = lock(&workspace.generations)?;
    let origin = generations
        .get(&generation)
        .filter(|g| g.plugin_id == id && ready_generation(g, g))
        .ok_or(UNAVAILABLE)?;
    let mut plugins = Vec::new();
    for required in origin.revisions.keys() {
        let selected = if required == id {
            origin
        } else {
            generations
                .values()
                .find(|g| g.plugin_id == *required && ready_generation(g, origin))
                .ok_or(UNAVAILABLE)?
        };
        let definitions = lock(&selected.ready)?.clone().ok_or(UNAVAILABLE)??;
        plugins.push(CapturedPlugin {
            workspace: workspace.clone(),
            generation: selected.clone(),
            definitions,
        });
    }
    Ok(CapturedTools {
        plugins,
        ..Default::default()
    })
}
async fn native_host_request(
    host: &tokio::sync::OnceCell<crate::plugin_host::NativeHost>,
    context: &Context,
    generation: &Generation,
    request: crate::plugin_host::Request,
    cancel: CancellationToken,
    original: Option<Arc<OriginalSlot>>,
) -> Result<Value, String> {
    if generation.revoked.load(Ordering::Acquire) || cancel.is_cancelled() {
        return Err(CANCELLED.into());
    }
    let host = host
        .get_or_try_init(|| {
            crate::plugin_host::open_native(
                context,
                generation.plugin_id.clone(),
                generation.test_id.clone(),
                generation.revisions.clone(),
                generation.incarnations.clone(),
            )
        })
        .await?;
    crate::plugin_host::request_native(
        context.app.clone(),
        &context.window,
        &host.id,
        uuid::Uuid::new_v4().to_string(),
        request,
        cancel,
        original,
    )
    .await
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Snapshot,
    Ai {
        #[serde(rename = "pluginId")]
        plugin_id: String,
        generation: u64,
        request: crate::plugin_host::AiRequest,
    },
    Stop,
    Activity,
    PendingPersistences,
    ReserveDocumentRead {
        #[serde(default)]
        thumbnail: bool,
    },
    CancelDocumentRead {
        #[serde(rename = "readId")]
        read_id: String,
    },
    RetryPersistence {
        #[serde(rename = "invocationId")]
        invocation_id: String,
    },
    Invoke {
        #[serde(rename = "pluginId")]
        plugin_id: String,
        #[serde(rename = "exportName")]
        export_name: String,
        args: Value,
        generation: u64,
        dependency: Option<String>,
        #[serde(default, rename = "userActivated")]
        user_activated: bool,
        #[serde(rename = "readId")]
        read_id: Option<String>,
    },
}
impl Request {
    fn is_control(&self) -> bool {
        matches!(self, Self::Activity | Self::Stop)
    }

    fn authorization<R: tauri::Runtime>(
        &self,
        app: &tauri::AppHandle<R>,
        window: &str,
        scope: &str,
    ) -> Result<crate::workspaces::AuthorizationSession, String> {
        if self.is_control() {
            crate::workspaces::control_authorization_session(app, window, scope)
        } else {
            crate::workspaces::authorization_session(app, window, scope)
        }
    }
}

#[tauri::command]
pub async fn plugin_executor(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    request: Request,
) -> Result<Value, String> {
    let window = window.label().to_owned();
    let fresh = matches!(
        request,
        Request::Snapshot
            | Request::Invoke { .. }
            | Request::Ai { .. }
            | Request::ReserveDocumentRead { .. }
            | Request::CancelDocumentRead { .. }
    );
    let existing = if fresh {
        None
    } else {
        lock(&app.state::<Executors>().workspaces)?
            .get(&scope)
            .map(|workspace| workspace.context.clone())
    };
    let context = if let Some(context) = existing {
        if context.window != window {
            return Err(UNAVAILABLE.into());
        }
        context.validate()?;
        context
    } else {
        if matches!(request, Request::RetryPersistence { .. }) {
            return Err(UNAVAILABLE.into());
        }
        let authorization = request.authorization(&app, &window, &scope)?;
        Context {
            app,
            window,
            scope,
            authorization,
        }
    };
    if let Request::Ai {
        plugin_id,
        generation,
        request,
    } = request
    {
        let tools = view_plugins(&context, &plugin_id, generation)?;
        let plugin = tools
            .plugins
            .iter()
            .find(|plugin| {
                plugin.generation.plugin_id == plugin_id && plugin.generation.id == generation
            })
            .ok_or(UNAVAILABLE)?;
        let generation = &plugin.generation;
        let _action = crate::plugin_actions::begin_native(
            &context.app,
            &context.window,
            &context.scope,
            context.authorization.clone(),
            &generation.plugin_id,
            &generation.revisions,
            &generation.incarnations,
        )?;
        return native_host_request(
            &Default::default(),
            &context,
            generation,
            crate::plugin_host::Request::Ai { request },
            generation.ui_cancel.child_token(),
            None,
        )
        .await;
    }
    let executors = context.app.state::<Executors>();
    let mut read_lease = None;
    let mut document_read = None;
    match &request {
        Request::ReserveDocumentRead { thumbnail } => {
            let mut reads = lock(&executors.reads)?;
            let now = Instant::now();
            reads.retain(|_, read| read.reserved_until.is_none_or(|deadline| deadline > now));
            if reads.len() >= 16
                || (*thumbnail
                    && reads
                        .values()
                        .filter(|read| read.limit == crate::document_original::THUMBNAIL_READ_BYTES)
                        .count()
                        >= 2)
            {
                return Err("native.plugins.stateBusy".into());
            }
            let id = uuid::Uuid::new_v4().to_string();
            reads.insert(
                id.clone(),
                DocumentRead {
                    scope: context.scope.clone(),
                    window: context.window.clone(),
                    reserved_until: Some(now + Duration::from_secs(30)),
                    limit: if *thumbnail {
                        crate::document_original::THUMBNAIL_READ_BYTES
                    } else {
                        crate::document_original::MAX_BYTES
                    },
                    cancel: CancellationToken::new(),
                    published: None,
                },
            );
            return Ok(json!(id));
        }
        Request::CancelDocumentRead { read_id } => {
            let mut reads = lock(&executors.reads)?;
            if reads
                .get(read_id)
                .is_some_and(|read| read.scope == context.scope && read.window == context.window)
                && let Some(read) = reads.remove(read_id)
            {
                read.cancel.cancel();
            }
            return Ok(Value::Null);
        }
        Request::Invoke {
            export_name,
            dependency,
            read_id: Some(read_id),
            ..
        } => {
            if export_name != "documentLibraryReadOriginal" || dependency.is_some() {
                return Err(INVALID.into());
            }
            let mut reads = lock(&executors.reads)?;
            let entry = reads
                .get_mut(read_id)
                .filter(|read| {
                    read.scope == context.scope
                        && read.window == context.window
                        && read
                            .reserved_until
                            .is_some_and(|deadline| deadline > Instant::now())
                })
                .ok_or(CANCELLED)?;
            entry.reserved_until = None;
            document_read = Some((
                entry.cancel.clone(),
                Arc::new(OriginalSlot::new(read_id.clone(), entry.limit)),
            ));
            read_lease = Some(ReadLease {
                reads: &executors.reads,
                id: read_id,
                keep: false,
            });
        }
        Request::PendingPersistences => return pending_persistences(&context).await,
        Request::RetryPersistence { invocation_id } => {
            return retry_persistence(&context, invocation_id).await;
        }
        _ => {}
    }
    if request.is_control() {
        let workspace = lock(&context.app.state::<Executors>().workspaces)?
            .get(&context.scope)
            .cloned();
        let mut running = 0;
        if let Some(workspace) = workspace {
            let generations = lock(&workspace.generations)?
                .values()
                .cloned()
                .collect::<Vec<_>>();
            for generation in generations {
                if matches!(request, Request::Stop) {
                    workspace.revoke(&generation);
                }
                let invocations = lock(&generation.invocations)?
                    .values()
                    .cloned()
                    .collect::<Vec<_>>();
                running += invocations.len();
                if matches!(request, Request::Stop) {
                    for invocation in &invocations {
                        wait_drained(invocation).await?;
                    }
                    workspace.wait_stopped(&generation).await?;
                    for invocation in invocations {
                        finalize_manual(&invocation).await?;
                        retire_invocation(&workspace, &generation, &invocation).await?;
                    }
                }
            }
        }
        return Ok(json!({"runningActions":if matches!(request,Request::Stop){0}else{running}}));
    }
    let tools = match &request {
        Request::Invoke {
            plugin_id,
            generation,
            ..
        } => view_plugins(&context, plugin_id, *generation)?,
        Request::Snapshot => capture(&context, CancellationToken::new()).await?,
        _ => unreachable!(),
    };
    match &request {
        Request::Ai { .. }
        | Request::Stop
        | Request::Activity
        | Request::PendingPersistences
        | Request::RetryPersistence { .. }
        | Request::ReserveDocumentRead { .. }
        | Request::CancelDocumentRead { .. } => unreachable!(),
        Request::Snapshot => Ok(
            json!({"plugins":tools.plugins.iter().map(|p|p.generation.snapshot(&p.definitions)).collect::<Vec<_>>(),"unavailable":tools.unavailable()}),
        ),
        Request::Invoke {
            plugin_id,
            export_name,
            args,
            generation,
            dependency,
            user_activated,
            ..
        } => {
            let origin = tools
                .plugins
                .iter()
                .find(|p| p.generation.plugin_id == *plugin_id && p.generation.id == *generation)
                .ok_or(UNAVAILABLE)?;
            let plugin = if let Some(id) = dependency {
                if !declares_dependency(&origin.generation, id) {
                    return Err(INVALID.into());
                }
                tools
                    .plugins
                    .iter()
                    .find(|p| {
                        p.generation.plugin_id == *id
                            && origin.generation.revisions.get(id) == Some(&p.generation.revision)
                            && origin.generation.incarnations.get(id)
                                == Some(&p.generation.incarnation)
                    })
                    .ok_or(UNAVAILABLE)?
            } else {
                origin
            };
            if !plugin.definitions.exports.contains(export_name)
                || (document_read.is_some()
                    && plugin.generation.source["manifest"]["kind"] != "source")
            {
                return Err(UNAVAILABLE.into());
            }
            let _origin_action = if dependency.is_some() {
                Some(crate::plugin_actions::begin_native(
                    &context.app,
                    &context.window,
                    &context.scope,
                    context.authorization.clone(),
                    &origin.generation.plugin_id,
                    &origin.generation.revisions,
                    &origin.generation.incarnations,
                )?)
            } else {
                None
            };
            let run_id = uuid::Uuid::new_v4().to_string();
            let result = plugin
                .execute_for(
                    InvocationRequest {
                        run_id: &run_id,
                        kind: "export",
                        name: export_name,
                        args: args.clone(),
                        script: None,
                        document_read: document_read.clone(),
                        admission: None,
                    },
                    None,
                    CancellationToken::new(),
                    dependency.as_ref().map(|_| {
                        (
                            origin.generation.plugin_id.as_str(),
                            origin.generation.incarnation.as_str(),
                        )
                    }),
                    InvocationOrigin::View {
                        user_activated: *user_activated,
                    },
                    &origin.generation.plugin_id,
                )
                .await;
            match result {
                Ok(value) => {
                    if let (Some(lease), Some((_, slot))) = (read_lease.as_mut(), document_read)
                        && value["status"] == "ok"
                    {
                        let original = lock(&slot.file)?.take().ok_or(INVALID)?;
                        if value["original"] != original.descriptor(&slot.id) {
                            return Err(INVALID.into());
                        }
                        let expires = Instant::now() + Duration::from_secs(30);
                        {
                            let mut reads = lock(&executors.reads)?;
                            if plugin.generation.revoked.load(Ordering::Acquire) {
                                return Err(CANCELLED.into());
                            }
                            reads.get_mut(lease.id).ok_or(CANCELLED)?.published =
                                Some(PublishedOriginal {
                                    expires,
                                    generation: Arc::downgrade(&plugin.generation),
                                    file: Arc::new(original),
                                    #[cfg(desktop)]
                                    mime_type: value["document"]["mimeType"]
                                        .as_str()
                                        .unwrap_or_default()
                                        .to_owned(),
                                });
                        }
                        lease.keep = true;
                        expire_original(context.app.clone(), slot.id.clone(), expires);
                    }
                    Ok(json!({"outcome":"completed","value":value}))
                }
                Err(outcome) => {
                    let invocation = lock(&plugin.generation.invocations)?
                        .values()
                        .find(|i| i.run_id == run_id)
                        .cloned();
                    if let Some(invocation) = invocation
                        && let Some(ledger) = invocation.ledger.lock().await.as_ref()
                        && let Some(error) = ledger.error.as_ref()
                    {
                        return Ok(
                            json!({"outcome":"pendingPersistence","invocationId":invocation.id,"error":error}),
                        );
                    }
                    if let Some(target) = dependency {
                        let request = json!({"operation":"dependenciesInvoke","pluginId":target,"exportName":export_name});
                        return HostFailure::dependency(&request, outcome).view_reply();
                    }
                    Err(invocation_error(outcome))
                }
            }
        }
    }
}

fn expire_original(app: tauri::AppHandle, id: String, expires: Instant) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep_until(expires.into()).await;
        if let Ok(mut reads) = app.state::<Executors>().reads.lock()
            && let Some(read) = reads.remove(&id)
        {
            read.cancel.cancel();
        }
    });
}

fn document_access(
    app: tauri::AppHandle,
    window: &str,
    scope: String,
    id: &str,
) -> Result<(Context, DocumentAccess), String> {
    let authorization = crate::workspaces::authorization_session(&app, window, &scope)?;
    let context = Context {
        app,
        window: window.into(),
        scope,
        authorization,
    };
    let access = {
        let state = context.app.state::<Executors>();
        let reads = lock(&state.reads)?;
        let read = reads
            .get(id)
            .filter(|read| read.window == context.window && read.scope == context.scope)
            .ok_or(UNAVAILABLE)?;
        let original = read
            .published
            .as_ref()
            .filter(|original| original.expires > Instant::now())
            .ok_or(UNAVAILABLE)?;
        DocumentAccess {
            expires: original.expires,
            cancel: read.cancel.clone(),
            generation: original.generation.upgrade().ok_or(UNAVAILABLE)?,
            file: original.file.clone(),
            #[cfg(desktop)]
            mime_type: (read.limit == crate::document_original::MAX_BYTES)
                .then(|| original.mime_type.clone()),
        }
    };
    access.validate(&context)?;
    Ok((context, access))
}

impl DocumentAccess {
    fn validate(&self, context: &Context) -> Result<(), String> {
        context.validate()?;
        if self.expires <= Instant::now()
            || self.cancel.is_cancelled()
            || self.generation.revoked.load(Ordering::Acquire)
            || crate::plugin_recovery::blocked(
                &context.app,
                &context.scope,
                &self.generation.plugin_id,
            )
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
}

#[tauri::command]
pub async fn plugin_document_chunk(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    id: String,
    offset: u64,
) -> Result<tauri::ipc::Response, String> {
    let (context, access) = document_access(app, window.label(), scope, &id)?;
    let file = access.file.clone();
    let cancel = access.cancel.clone();
    let bytes = tauri::async_runtime::spawn_blocking(move || file.chunk(offset, &cancel))
        .await
        .map_err(|_| UNAVAILABLE)??;
    access.validate(&context)?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn plugin_document_open(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
    id: String,
) -> Result<(), String> {
    #[cfg(desktop)]
    {
        let (context, access) = document_access(app.clone(), window.label(), scope, &id)?;
        let expires = tauri::async_runtime::spawn_blocking(move || {
            let copies = context.app.state::<crate::document_original::Copies>();
            copies.open(
                &access.file,
                access.mime_type.as_deref().ok_or(UNAVAILABLE)?,
                || access.validate(&context),
                |path| situate_host::external::open(path.as_os_str()),
            )
        })
        .await
        .map_err(|_| UNAVAILABLE)??;
        crate::document_original::expire_copy_at(app, expires);
        Ok(())
    }
    #[cfg(mobile)]
    {
        let _ = (app, window, scope, id);
        Err("documents.openUnsupported".into())
    }
}

fn manual_invocations(context: &Context) -> Result<Vec<ManualInvocationOwners>, String> {
    context.validate()?;
    let workspace = lock(&context.app.state::<Executors>().workspaces)?
        .get(&context.scope)
        .cloned();
    let mut result = Vec::new();
    if let Some(workspace) = workspace {
        if workspace.context.window != context.window {
            return Err(UNAVAILABLE.into());
        }
        workspace.context.validate()?;
        for generation in lock(&workspace.generations)?.values() {
            for invocation in lock(&generation.invocations)?.values() {
                result.push((workspace.clone(), generation.clone(), invocation.clone()));
            }
        }
    }
    Ok(result)
}
async fn pending_persistences(context: &Context) -> Result<Value, String> {
    let mut pending = Vec::new();
    for (_, generation, invocation) in manual_invocations(context)? {
        if let Some(ledger) = invocation.ledger.lock().await.as_ref()
            && let Some(error) = ledger.error.as_ref()
        {
            pending.push(
                json!({"invocationId":invocation.id,"pluginId":generation.plugin_id,"error":error}),
            );
        }
    }
    Ok(Value::Array(pending))
}
async fn retry_persistence(context: &Context, id: &str) -> Result<Value, String> {
    let (workspace, generation, invocation) = manual_invocations(context)?
        .into_iter()
        .find(|(_, _, i)| i.id == id)
        .ok_or(UNAVAILABLE)?;
    if lock(&invocation.state)?.pending != 0 {
        return Err("native.plugins.stateBusy".into());
    }
    {
        let mut ledger = invocation.ledger.lock().await;
        let ledger = ledger.as_mut().ok_or(UNAVAILABLE)?;
        if let Err(error) = persist_manual_staged(ledger).await {
            return Ok(json!({"outcome":"pendingPersistence","invocationId":id,"error":error}));
        }
    }
    let terminal = invocation
        .ledger
        .lock()
        .await
        .as_ref()
        .is_some_and(|ledger| ledger.record.status().is_terminal());
    if !terminal && let Err(error) = finalize_manual(&invocation).await {
        return Ok(json!({"outcome":"pendingPersistence","invocationId":id,"error":error}));
    }
    let result = lock(&invocation.state)?.terminal.clone().ok_or(INVALID)?;
    retire_invocation(&workspace, &generation, &invocation).await?;
    match result {
        Terminal::Result(value) => Ok(json!({"outcome":"completed","value":value})),
        Terminal::Error(error) => Err(error),
        Terminal::Disconnected => Err(UNAVAILABLE.into()),
    }
}

pub(crate) fn scopes(app: &tauri::AppHandle) -> Result<Vec<String>, String> {
    let Some(executors) = app.try_state::<Executors>() else {
        return Ok(Vec::new());
    };
    let mut scopes = lock(&executors.workspaces)?
        .keys()
        .cloned()
        .collect::<HashSet<_>>();
    scopes.extend(lock(&executors.gates)?.keys().cloned());
    let mut scopes = scopes.into_iter().collect::<Vec<_>>();
    scopes.sort();
    Ok(scopes)
}
pub(crate) fn has_any_active<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<bool, String> {
    let Some(executors) = app.try_state::<Executors>() else {
        return Ok(false);
    };
    if lock(&executors.gates)?
        .values()
        .any(|gate| gate.try_lock().is_err())
    {
        return Ok(true);
    }
    for workspace in lock(&executors.workspaces)?.values() {
        for generation in lock(&workspace.generations)?.values() {
            if !lock(&generation.invocations)?.is_empty()
                || (generation.revoked.load(Ordering::Acquire)
                    && !generation.terminated.load(Ordering::Acquire))
                || (generation.load_sent.load(Ordering::Acquire)
                    && lock(&generation.ready)?.is_none())
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(crate) fn has_active(app: &tauri::AppHandle, scope: &str) -> Result<bool, String> {
    if let Some(executors) = app.try_state::<Executors>() {
        if lock(&executors.gates)?
            .get(scope)
            .is_some_and(|gate| gate.try_lock().is_err())
        {
            return Ok(true);
        }
        if let Some(workspace) = lock(&executors.workspaces)?.get(scope).cloned() {
            for generation in lock(&workspace.generations)?.values() {
                if !lock(&generation.invocations)?.is_empty()
                    || (generation.revoked.load(Ordering::Acquire)
                        && !generation.terminated.load(Ordering::Acquire))
                    || (generation.load_sent.load(Ordering::Acquire)
                        && lock(&generation.ready)?.is_none())
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}
pub(crate) fn prepare_close<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    scope: &str,
) -> Result<(), String> {
    if let Some(executors) = app.try_state::<Executors>() {
        lock(&executors.closing)?.insert(scope.into());
        if let Some(workspace) = lock(&executors.workspaces)?.get(scope) {
            workspace.closing.store(true, Ordering::Release);
        }
    }
    Ok(())
}
pub(crate) fn cancel_close<R: tauri::Runtime>(app: &tauri::AppHandle<R>, scope: &str) {
    if let Some(executors) = app.try_state::<Executors>() {
        if let Ok(mut closing) = executors.closing.lock() {
            closing.remove(scope);
        }
        if let Ok(workspaces) = executors.workspaces.lock()
            && let Some(workspace) = workspaces.get(scope)
        {
            workspace.closing.store(false, Ordering::Release);
        }
    }
}
pub(crate) async fn abort_all(app: &tauri::AppHandle, scope: &str) -> Result<(), String> {
    prepare_close(app, scope)?;
    let gate = match app.try_state::<Executors>() {
        Some(executors) => lock(&executors.gates)?.get(scope).cloned(),
        None => None,
    };
    let _opening = if let Some(gate) = gate.as_ref() {
        Some(gate.lock().await)
    } else {
        None
    };
    let workspace = match app.try_state::<Executors>() {
        Some(executors) => lock(&executors.workspaces)?.get(scope).cloned(),
        None => None,
    };
    if let Some(workspace) = workspace {
        workspace.closing.store(true, Ordering::Release);
        let generations = lock(&workspace.generations)?
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for generation in &generations {
            workspace.revoke(generation);
        }
        for generation in &generations {
            let invocations = lock(&generation.invocations)?
                .values()
                .cloned()
                .collect::<Vec<_>>();
            for invocation in &invocations {
                wait_drained(invocation).await?;
            }
            workspace.wait_stopped(generation).await?;
            for invocation in invocations {
                finalize_manual(&invocation).await?;
                retire_invocation(&workspace, generation, &invocation).await?;
            }
        }
        let handle = lock(&workspace.platform)?.clone();
        if let Some(handle) = handle {
            handle.close().await?;
        }
        if !workspace.stopped.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
    }
    Ok(())
}

pub(crate) fn invalidate_scope<R: tauri::Runtime>(app: &tauri::AppHandle<R>, scope: &str) {
    protocols::invalidate_scope(scope);
    if let Some(executors) = app.try_state::<Executors>()
        && let Ok(mut reads) = executors.reads.lock()
    {
        reads.retain(|_, read| {
            if read.scope != scope {
                return true;
            }
            read.cancel.cancel();
            false
        });
    }
    if let Some(executors) = app.try_state::<Executors>()
        && let Ok(mut workspaces) = executors.workspaces.lock()
        && workspaces
            .get(scope)
            .is_none_or(|workspace| workspace.stopped.load(Ordering::Acquire))
    {
        workspaces.remove(scope);
        if let Ok(mut gates) = executors.gates.lock() {
            gates.remove(scope);
        }
        if let Ok(mut closing) = executors.closing.lock() {
            closing.remove(scope);
        }
        if let Ok(mut dispatched) = executors.dispatched.lock() {
            dispatched.retain(|(owner, _, _)| owner != scope);
        }
        clear_unavailable(app, scope, None);
    }
}

fn supervisor_source(app: &tauri::AppHandle) -> Result<String, String> {
    if let Some(asset) = app.asset_resolver().get("executor-supervisor.js".into()) {
        return String::from_utf8(asset.bytes).map_err(|_| UNAVAILABLE.into());
    }
    #[cfg(debug_assertions)]
    {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../dist/executor-supervisor.js");
        std::fs::read_to_string(path).map_err(|_| UNAVAILABLE.into())
    }
    #[cfg(not(debug_assertions))]
    Err(UNAVAILABLE.into())
}

async fn preview_request(
    workspace: &Workspace,
    generation: &Generation,
    invocation: &Invocation,
    mut request: Value,
) -> Result<Value, String> {
    let context = &workspace.context;
    let operation = request["operation"].as_str().ok_or(INVALID)?.to_owned();
    let mut args = request
        .get_mut("request")
        .map(Value::take)
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err(INVALID.into());
    }
    if matches!(operation.as_str(), "previewValidate" | "previewOpen") {
        args["source"] = generation.source.clone();
        args["requireViewIcons"] = json!(invocation.require_view_icons);
        args["sources"] = Value::Array(
            lock(&workspace.generations)?
                .values()
                .filter(|g| {
                    g.id != generation.id
                        && g.test_id == generation.test_id
                        && !g.revoked.load(Ordering::Acquire)
                })
                .map(|g| g.source.clone())
                .collect(),
        );
    }
    let capture = operation == "previewStep" && args["action"] == "capture";
    if capture && lock(&invocation.images)?.len() >= 4 {
        return Err("native.plugins.checkLimit".into());
    }
    let result = crate::plugin_preview::executor_request(
        &context.app,
        &context.window,
        &context.scope,
        generation.id,
        &invocation.id,
        json!({"operation":operation,"args":args}),
        invocation.cancel.clone(),
    )
    .await?;
    if capture {
        let data = result["data"].as_str().ok_or(INVALID)?;
        if data.len() > 24 * 1024 * 1024 {
            return Err("native.plugins.checkLimit".into());
        }
        let mut images = lock(&invocation.images)?;
        if images.len() >= 4 {
            return Err("native.plugins.checkLimit".into());
        }
        images.push(result.clone());
        return Ok(json!({"captured":true,"mimeType":result["mimeType"]}));
    }
    Ok(result)
}

pub(crate) async fn preview_service(
    app: &tauri::AppHandle,
    window: &str,
    generation: u64,
    invocation_id: &str,
    plugin_id: &str,
    export_name: &str,
    args: Value,
) -> Result<Value, String> {
    let workspaces = lock(&app.state::<Executors>().workspaces)?
        .values()
        .cloned()
        .collect::<Vec<_>>();
    for workspace in workspaces {
        if workspace.context.window != window {
            continue;
        }
        let origin = lock(&workspace.generations)?.get(&generation).cloned();
        if let Some(origin) = origin {
            let invocation = lock(&origin.invocations)?
                .get(invocation_id)
                .cloned()
                .ok_or(UNAVAILABLE)?;
            if lock(&invocation.state)?.terminal.is_some() || origin.revoked.load(Ordering::Acquire)
            {
                return Err(UNAVAILABLE.into());
            }
            let request = json!({"operation":"dependenciesInvoke","pluginId":plugin_id,"exportName":export_name,"args":args});
            if plugin_id != origin.plugin_id {
                return workspace
                    .host_request(&origin, &invocation, request)
                    .await
                    .map_err(|failure| failure.error);
            }
            let definitions = lock(&origin.ready)?.clone().ok_or(UNAVAILABLE)??;
            if !definitions.exports.iter().any(|name| name == export_name) {
                return Err(INVALID.into());
            }
            return CapturedPlugin {
                workspace,
                generation: origin,
                definitions,
            }
            .execute(
                InvocationRequest {
                    run_id: &invocation.run_id,
                    kind: "export",
                    name: export_name,
                    args,
                    script: None,
                    document_read: None,
                    admission: None,
                },
                invocation.progress.clone(),
                invocation.cancel.child_token(),
            )
            .await
            .map_err(|_| UNAVAILABLE.into());
        }
    }
    Err(UNAVAILABLE.into())
}

pub(crate) async fn retire_plugins(
    app: &tauri::AppHandle,
    scope: &str,
    plugin_ids: &[String],
) -> Result<(), String> {
    let workspace = match app.try_state::<Executors>() {
        Some(executors) => lock(&executors.workspaces)?.get(scope).cloned(),
        None => None,
    };
    if let Some(workspace) = workspace {
        let generations = lock(&workspace.generations)?
            .values()
            .filter(|g| {
                g.test_id.is_none()
                    && (plugin_ids.contains(&g.plugin_id)
                        || g.revisions.keys().any(|id| plugin_ids.contains(id)))
            })
            .cloned()
            .collect::<Vec<_>>();
        for generation in &generations {
            workspace.revoke(generation);
        }
        for generation in &generations {
            let invocations = lock(&generation.invocations)?
                .values()
                .cloned()
                .collect::<Vec<_>>();
            for invocation in &invocations {
                wait_drained(invocation).await?;
            }
            workspace.wait_stopped(generation).await?;
            for invocation in invocations {
                finalize_manual(&invocation).await?;
                retire_invocation(&workspace, generation, &invocation).await?;
            }
        }
    }
    Ok(())
}
pub(crate) async fn retire_affected(
    app: &tauri::AppHandle,
    scope: &str,
    incarnations: &crate::plugin_actions::Incarnations,
) -> Result<(), String> {
    let workspace = match app.try_state::<Executors>() {
        Some(executors) => lock(&executors.workspaces)?.get(scope).cloned(),
        None => None,
    };
    if let Some(workspace) = workspace {
        let generations = lock(&workspace.generations)?
            .values()
            .filter(|g| {
                g.test_id.is_none()
                    && incarnations
                        .iter()
                        .any(|(id, inc)| g.incarnations.get(id) == Some(inc))
            })
            .cloned()
            .collect::<Vec<_>>();
        for generation in &generations {
            workspace.revoke(generation);
        }
        for generation in generations {
            let invocations = lock(&generation.invocations)?
                .values()
                .cloned()
                .collect::<Vec<_>>();
            for invocation in &invocations {
                wait_drained(invocation).await?;
            }
            workspace.wait_stopped(&generation).await?;
            for invocation in invocations {
                finalize_manual(&invocation).await?;
                retire_invocation(&workspace, &generation, &invocation).await?;
            }
        }
    }
    Ok(())
}
pub(crate) async fn refresh(
    context: &Context,
    plugin_ids: &[String],
    cancel: CancellationToken,
) -> Result<(), String> {
    context.validate()?;
    retire_plugins(&context.app, &context.scope, plugin_ids).await?;
    for plugin_id in plugin_ids {
        clear_unavailable(&context.app, &context.scope, Some(plugin_id));
    }
    let captured = capture(context, cancel).await?;
    let direct = captured.unavailable.iter().any(|warning| {
        warning["pluginId"].is_null()
            || warning["pluginId"]
                .as_str()
                .is_some_and(|id| plugin_ids.iter().any(|plugin| plugin == id))
    });
    let dependent = lock(&context.app.state::<Executors>().unavailable)?
        .get(&context.scope)
        .is_some_and(|entries| {
            entries
                .values()
                .any(|entry| entry.required.iter().any(|id| plugin_ids.contains(id)))
        });
    if direct || dependent {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

pub(crate) fn stop_affected(
    app: &tauri::AppHandle,
    scope: &str,
    incarnations: &crate::plugin_actions::Incarnations,
) -> Result<(), String> {
    if let Some(executors) = app.try_state::<Executors>()
        && let Some(workspace) = lock(&executors.workspaces)?.get(scope).cloned()
    {
        let generations = lock(&workspace.generations)?
            .values()
            .filter(|g| {
                incarnations
                    .iter()
                    .any(|(id, inc)| g.incarnations.get(id) == Some(inc))
            })
            .cloned()
            .collect::<Vec<_>>();
        for generation in generations {
            workspace.revoke(&generation);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "ai_executor_tests.rs"]
mod tests;
