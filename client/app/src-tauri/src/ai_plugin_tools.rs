use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use situate_agent::{ProgressSink, ToolDefinition, ToolOutcome, ToolRequest, ToolResult};
use situate_core::conversation_store::Development;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct Context {
    pub(crate) app: tauri::AppHandle,
    pub(crate) window: String,
    pub(crate) scope: String,
    pub(crate) conversation: String,
    pub(crate) authorization: crate::workspaces::AuthorizationSession,
    pub(crate) development: Option<Development>,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(crate) struct PendingKey {
    window: String,
    scope: String,
    conversation: String,
    run: String,
    tool: String,
}
impl PendingKey {
    pub(crate) fn for_context(
        context: &Context,
        run: String,
        tool: String,
    ) -> Result<Self, String> {
        if run.is_empty() || run.len() > 128 || tool.is_empty() || tool.len() > 128 {
            return Err("native.plugins.checkInvalid".into());
        }
        Ok(Self {
            window: context.window.clone(),
            scope: context.scope.clone(),
            conversation: context.conversation.clone(),
            run,
            tool,
        })
    }
}
struct PendingEntry {
    identity: std::sync::Arc<()>,
    token: CancellationToken,
}
#[derive(Clone, Default)]
pub(crate) struct PendingChecks(
    std::sync::Arc<std::sync::Mutex<std::collections::HashMap<PendingKey, PendingEntry>>>,
);
pub(crate) struct ManualCheck {
    pending: PendingChecks,
    key: PendingKey,
    identity: std::sync::Arc<()>,
    pub(crate) token: CancellationToken,
    finished: bool,
}
impl ManualCheck {
    pub(crate) fn finish(mut self) {
        self.finished = true;
    }
}
impl PendingChecks {
    pub(crate) fn admit(&self, key: PendingKey) -> Result<ManualCheck, String> {
        let mut pending = self.0.lock().map_err(|_| "native.plugins.checkInvalid")?;
        if let Some(entry) = pending.get(&key) {
            return Err(if entry.token.is_cancelled() {
                "native.ai.response.stopped"
            } else {
                "native.plugins.stateBusy"
            }
            .into());
        }
        if pending.len() >= 256 {
            return Err("native.plugins.checkLimit".into());
        }
        let token = CancellationToken::new();
        let identity = std::sync::Arc::new(());
        pending.insert(
            key.clone(),
            PendingEntry {
                identity: identity.clone(),
                token: token.clone(),
            },
        );
        Ok(ManualCheck {
            pending: self.clone(),
            key,
            identity,
            token,
            finished: false,
        })
    }
    pub(crate) fn cancel(&self, key: PendingKey) -> Result<Value, String> {
        let mut pending = self.0.lock().map_err(|_| "native.plugins.checkInvalid")?;
        if let Some(entry) = pending.get(&key) {
            entry.token.cancel();
        } else {
            if pending.len() >= 256 {
                return Err("native.plugins.checkLimit".into());
            }
            let token = CancellationToken::new();
            token.cancel();
            pending.insert(
                key,
                PendingEntry {
                    identity: std::sync::Arc::new(()),
                    token,
                },
            );
        }
        Ok(json!({"cancellationRequested":true}))
    }
    pub(crate) fn invalidate_scope(&self, scope: &str) {
        if let Ok(mut pending) = self.0.lock() {
            pending.retain(|key, entry| {
                if key.scope == scope {
                    entry.token.cancel();
                    false
                } else {
                    true
                }
            });
        }
    }
}
impl Drop for ManualCheck {
    fn drop(&mut self) {
        if !self.finished {
            self.token.cancel();
        }
        if let Ok(mut pending) = self.pending.0.lock() {
            if !pending
                .get(&self.key)
                .is_some_and(|entry| std::sync::Arc::ptr_eq(&entry.identity, &self.identity))
            {
                return;
            }
            // A delayed request must not outlive its cancellation.
            if !self.token.is_cancelled() {
                pending.remove(&self.key);
            }
        }
    }
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn text(max: usize) -> Value {
    json!({"type":"string","minLength":1,"maxLength":max})
}
#[derive(Clone, Copy)]
enum AuthoringTool {
    Inspect,
    Design,
    Reference,
    Enter,
    Start,
    Check,
    Activate,
    Status,
}

impl AuthoringTool {
    fn name(self) -> &'static str {
        match self {
            Self::Inspect => "inspect_plugin",
            Self::Design => "read_plugin_design",
            Self::Reference => "read_plugin_development",
            Self::Enter => "enter_plugin_development",
            Self::Start => "start_plugin_development",
            Self::Check => "check_plugin_changes",
            Self::Activate => "activate_plugin_changes",
            Self::Status => "inspect_plugin_changes",
        }
    }
}

struct Registration {
    tool: AuthoringTool,
    definition: ToolDefinition,
}

fn definition(tool: AuthoringTool, description: &str, parameters: Value) -> Registration {
    assert!(!description.trim().is_empty());
    Registration {
        tool,
        definition: ToolDefinition::new(
            tool.name()
                .try_into()
                .expect("registered tool name is nonempty"),
            description,
            parameters,
        ),
    }
}

// OpenAI rejects top-level unions in tool parameters. The tagged request types
// still enforce which fields each operation requires and accepts.
fn inspect_parameters(development: bool) -> Value {
    let mut operations = vec!["list", "files", "read", "validate"];
    let mut properties = json!({
        "pluginId": {
            "type":"string","minLength":1,"maxLength":64,
            "pattern":"^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$",
            "description":"Required for every operation except list."
        },
        "path": text(512)
    });
    if development {
        operations.extend([
            "create",
            "mkdir",
            "remove",
            "rename",
            "capture",
            "configureDevice",
        ]);
        properties["settings"] = json!({"type":"object","maxProperties":64,"propertyNames":text(128),"additionalProperties":{"type":"string","maxLength":32768}});
        properties["incarnation"] = text(128);
        properties["revision"] = json!({"type":"string","pattern":"^[a-f0-9]{40}$"});
        properties["destination"] = text(512);
        #[cfg(target_os = "macos")]
        {
            operations.push("restoreSource");
            properties["expectedRevision"] = properties["revision"].clone();
        }
    }
    properties["operation"] = json!({"type":"string","enum":operations});
    object(properties, &["operation"])
}

fn is_source_operation(args: &Value) -> bool {
    matches!(
        args["operation"].as_str(),
        Some("create" | "mkdir" | "remove" | "rename" | "capture" | "configureDevice")
    ) || (cfg!(target_os = "macos") && args["operation"] == "restoreSource")
}

fn check_properties() -> Value {
    let fixture = json!({"type":"object","maxProperties":64,"propertyNames":text(512),"additionalProperties":{"type":"string","maxLength":262144}});
    json!({
        "script":text(65536),
        "timeoutMs":{"type":"integer","minimum":100,"maximum":60000},
        "fixtures":object(json!({"files":fixture,"config":fixture,"data":fixture,"credentials":fixture}), &[]),
        "responses":{"type":"object","maxProperties":128,"propertyNames":{"type":"string","maxLength":8192},"additionalProperties":object(json!({"status":{"type":"integer","minimum":100,"maximum":599},"body":{"type":"string","maxLength":262144}}), &["status","body"])},
        "processes":{"type":"array","maxItems":128,"items":object(json!({"executable":{"type":"string","minLength":1,"maxLength":4096,"pattern":"^/"},"args":{"type":"array","maxItems":256,"items":{"type":"string","maxLength":65536}},"exitCode":{"type":"integer","minimum":-2147483648_i64,"maximum":2147483647},"stdout":{"type":"string","maxLength":32768},"stderr":{"type":"string","maxLength":32768}}), &["executable","exitCode","stdout","stderr"])}
    })
}

pub fn instructions(development: &Development) -> String {
    let context = if development.plugin_id.is_empty() {
        "No starting plugin is selected.".to_owned()
    } else {
        format!("Starting context: {}.", development.plugin_id)
    };
    include_str!("../../src/ai/plugin-development-instructions.md").replacen(
        "{{starting_context}}",
        &context,
        1,
    )
}

pub fn definitions(
    development: Option<&Development>,
    conversation: &str,
    layout_available: bool,
) -> Vec<Value> {
    registrations(development, conversation, layout_available)
        .into_iter()
        .map(|entry| json!(entry.definition))
        .collect()
}

const RESOURCES: &[(&str, &str)] = &[
    (
        "index",
        include_str!("../../src/plugins/reference/index.md"),
    ),
    (
        "package",
        include_str!("../../src/ai/plugin-authoring/package.md"),
    ),
    (
        "service-host",
        include_str!("../../src/plugins/host-api.md"),
    ),
    (
        "checks",
        include_str!("../../src/ai/plugin-authoring/checks.md"),
    ),
    (
        "document-sources",
        include_str!("../../src/ai/document-sources/reference.md"),
    ),
    (
        "document-source-contract",
        include_str!("../../src/ai/document-sources/contract.js"),
    ),
    (
        "sdk-view",
        include_str!("../../src/plugins/reference/view.md"),
    ),
    (
        "sdk-service",
        include_str!("../../src/plugins/reference/service.md"),
    ),
    (
        "sdk-check",
        include_str!("../../src/plugins/reference/check.md"),
    ),
];

fn registrations(
    development: Option<&Development>,
    conversation: &str,
    layout_available: bool,
) -> Vec<Registration> {
    let mut tools = vec![
        definition(
            AuthoringTool::Inspect,
            "Inspect plugin source as data without running it. Use list for the catalog, files or validate with pluginId, read with pluginId and a code-relative path. Validation covers the manifest and declared files. Credentials and runtime data stay private.",
            inspect_parameters(development.is_some()),
        ),
        definition(
            AuthoringTool::Design,
            "Read offline Situate design references without workspace effects. Choose overview, visual-direction, voice, components, accessibility, platform-context, or themes for workspace theme registration and supported CSS variables.",
            object(
                json!({"resource":{"type":"string","enum":["overview","visual-direction","voice","components","accessibility","platform-context","themes"]}}),
                &["resource"],
            ),
        ),
    ];
    tools.push(definition(
        AuthoringTool::Reference,
        "Read plugin references. Use index for SDK groups and methods; sdk-view, sdk-service or sdk-check with topic for a contract. Other resources cover package structure, agent-tools, service-host examples, checks and document sources.",
        object(
            json!({"resource":{"type":"string","enum":RESOURCES.iter().map(|(name, _)| *name).chain(["agent-tools"]).collect::<Vec<_>>()},"topic":text(128)}),
            &["resource"],
        ),
    ));
    if development.is_none() && Development::supports_conversation_id(conversation) {
        tools.push(definition(
            AuthoringTool::Enter,
            "Switch this chat to persistent development mode to investigate a reported plugin defect or fulfill an explicit request to build or change a plugin, function or reusable workflow. Keep one-time tasks, discussion and personal working instructions in ordinary chat. For a requested separate assignment use start_plugin_development.",
            object(json!({}), &[]),
        ));
    }
    let mut properties = json!({"pluginId":text(64),"assignment":text(16384),"context":{"type":"string","maxLength":65536}});
    let mut description = "Start a requested plugin assignment in a separate chat when the user asks for one, during guided setup or when this chat cannot enter development. Otherwise keep the work in this chat. Pass only needed context, excluding credentials and unrelated personal content. On handoff failure inspect conversation.id rather than creating another chat.".to_owned();
    if layout_available {
        properties["placement"] = crate::ai_chat_placement::schema();
        description.push_str(" Use placement to open the new chat, or omit it to keep the current view. With placement, opened and started are reported separately; a placementError does not undo submission.");
    }
    tools.push(definition(
        AuthoringTool::Start,
        &description,
        object(properties, &["assignment"]),
    ));
    if development.is_some() {
        let inspect = &mut tools[0].definition;
        inspect.description = "Inspect local plugins: list, files, read (path) or validate. Validation is structural only. Development also supports create (new pluginId), mkdir/remove (path), rename (path and destination), and capture (record external source changes as uncertain observations). Paths are relative to the plugin's code folder. Use ordinary read/write/edit and history tools at .situate/plugins/<pluginId>/code/ for file contents. Source changes do not activate code. After verifying deviceSetup, configureDevice saves non-secret string settings on this device only. Supply pluginId, incarnation and revision from capture and the full settings object. This does not activate code. Credentials and runtime data are not exposed.".into();
        #[cfg(target_os = "macos")]
        inspect.description.push_str(" Only when the user explicitly selects an earlier revision of an inactive plugin, restoreSource records its source as a new change. Supply pluginId, incarnation and expectedRevision from capture, and the selected history revision. Never resolve a synchronization conflict with this operation.");
        let mut checks = check_properties();
        checks["pluginId"] = text(64);
        let parameters = object(
            json!({"changes":{"type":"array","minItems":1,"maxItems":128,"items":object(json!({"pluginId":text(64),"revision":{"type":"string","pattern":"^[a-f0-9]{40}$"},"probePlatform":{"type":"boolean","description":"Test this selected plugin on the current platform without authorizing activation. Omit revision."}}), &["pluginId"])},"checks":{"type":"array","minItems":1,"maxItems":128,"items":object(checks, &["pluginId","script"])}}),
            &["changes", "checks"],
        );
        tools.push(definition(AuthoringTool::Check, "Check captured code and view icons without activation. platformMismatch lists packages that exclude this platform. For requested compatibility tests set probePlatform on the affected changes only. A platformProbe result never grants a checkId; after success add the verified platform within scope and recheck normally. For needsManifest, fix each listed plugin.json: declare nonempty platforms and deviceSetup (false or a versioned setup object). Run an async JavaScript script with plugin, host, preview and assert in a supervised Worker. Include a passing assertion; caught failures still fail. HTTP and processes use synthetic fixtures only. Results include bounded observations and the first comparison failure. assertionsKnown:false means the count is unavailable. See the checks reference for fixtures, preview limits, timeouts and diagnostics.", parameters));
        tools.push(definition(AuthoringTool::Activate, "Activate the exact passed checkId. Source changes require rechecking. Wait for running actions. Fixtures are discarded. activated:true confirms activation even with followUpError.", object(json!({"checkId":text(128)}), &["checkId"])));
        tools.push(definition(AuthoringTool::Status, "Read retained publication status. Omit attempt for the current attempt. An unknown outcome does not prove no effect occurred.", object(json!({"attempt":text(128)}), &[])));
    }
    tools
}

pub(crate) fn manual_context(
    app: tauri::AppHandle,
    window: String,
    scope: String,
    conversation: String,
) -> Result<Context, String> {
    let authorization = crate::workspaces::authorization_session(&app, &window, &scope)?;
    let development =
        crate::workspaces::with_retained_session(&app, &window, &authorization, |location| {
            let root =
                crate::files::local_root(&app, location)?.ok_or("native.plugins.unavailable")?;
            let record = situate_core::ai_storage::Storage::open(&root, &scope)?
                .read_conversation(&conversation)?
                .ok_or("native.ai.conversation.conflict")?;
            record
                .development
                .ok_or("native.plugins.developmentToolDenied".into())
        })?;
    Ok(Context {
        app,
        window,
        scope,
        conversation,
        authorization,
        development: Some(development),
    })
}

pub(crate) fn broker_context(context: &Context) -> crate::ai_executor::Context {
    crate::ai_executor::Context {
        app: context.app.clone(),
        window: context.window.clone(),
        scope: context.scope.clone(),
        authorization: context.authorization.clone(),
    }
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|_| "native.plugins.invalidPath".into())
}
fn encode(value: impl serde::Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|_| "native.plugins.hostFailed".into())
}
fn theme_design_reference() -> Result<String, String> {
    let contract: Value = serde_json::from_str(include_str!(
        "../../src/ai/plugin-design/theme-variables.json"
    ))
    .map_err(|_| "native.plugins.hostFailed")?;
    let brand: std::collections::BTreeMap<String, Value> =
        serde_json::from_str(include_str!("../../../../design/brand/tokens.json"))
            .map_err(|_| "native.plugins.hostFailed")?;
    let mut defaults = serde_json::Map::new();
    for group in contract["groups"]
        .as_object()
        .ok_or("native.plugins.hostFailed")?
        .values()
    {
        for name in group["names"]
            .as_array()
            .ok_or("native.plugins.hostFailed")?
        {
            let name = name.as_str().ok_or("native.plugins.hostFailed")?;
            if let Some(value) = brand.values().find_map(|group| group.get(name)) {
                defaults.insert(name.into(), value.clone());
            }
        }
    }
    let catalog = json!({"contract":contract,"brandDefaults":defaults});
    Ok(format!(
        "{}\n\n```json\n{catalog}\n```",
        include_str!("../../src/ai/plugin-design/themes.md").trim_end()
    ))
}

fn design(args: Value) -> Result<ToolResult, String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        resource: String,
    }
    let args: Args = decode(args)?;
    let generated;
    let content = match args.resource.as_str() {
        "overview" => include_str!("../../src/ai/plugin-design/overview.md"),
        "visual-direction" => include_str!("../../src/ai/plugin-design/visual-direction.md"),
        "voice" => include_str!("../../src/ai/plugin-design/voice.md"),
        "components" => include_str!("../../src/ai/plugin-design/components.json"),
        "accessibility" => include_str!("../../src/ai/plugin-design/accessibility.md"),
        "platform-context" => include_str!("../../src/ai/plugin-design/platform-context.md"),
        "themes" => {
            generated = theme_design_reference()?;
            &generated
        }
        _ => return Err("native.plugins.invalidPath".into()),
    };
    Ok(ToolResult {
        content: vec![json!({"type":"text","text":content})],
        details: json!({"resource":args.resource}),
        structured_content: None,
        is_error: false,
    })
}

fn development_reference(args: Value, native_tools: &[Value]) -> Result<ToolResult, String> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        resource: String,
        topic: Option<String>,
    }
    let args: Args = decode(args)?;
    let mut details = json!({"resource":args.resource});
    let generated;
    let content = if let Some(topic) = args.topic {
        let topics: Value =
            serde_json::from_str(include_str!("../../src/plugins/reference/topics.json"))
                .map_err(|_| "native.plugins.hostFailed")?;
        generated = topics
            .get(&args.resource)
            .and_then(|resource| resource.get(&topic))
            .and_then(Value::as_str)
            .ok_or("native.plugins.invalidPath")?
            .to_owned();
        details["topic"] = json!(topic);
        &generated
    } else if args.resource == "agent-tools" {
        generated =
            serde_json::to_string_pretty(native_tools).map_err(|_| "native.plugins.hostFailed")?;
        &generated
    } else {
        RESOURCES
            .iter()
            .find_map(|(name, content)| (*name == args.resource).then_some(*content))
            .ok_or("native.plugins.invalidPath")?
    };
    Ok(ToolResult {
        content: vec![json!({"type":"text","text":content})],
        details,
        structured_content: None,
        is_error: false,
    })
}

pub async fn tool(
    context: &Context,
    request: ToolRequest,
    progress: ProgressSink,
    cancel: CancellationToken,
    native_tools: &[Value],
) -> ToolOutcome {
    if cancel.is_cancelled() {
        return ToolOutcome::Failed("native.ai.response.stopped".into());
    }
    let Some(registration) =
        registrations(context.development.as_ref(), &context.conversation, true)
            .into_iter()
            .find(|entry| entry.tool.name() == request.definition.name.as_str())
    else {
        return ToolOutcome::Failed("native.plugins.developmentToolDenied".into());
    };
    match registration.tool {
        AuthoringTool::Enter => {
            if request.arguments != json!({}) {
                return ToolOutcome::Failed("native.ai.tool.unavailable".into());
            }
            ToolOutcome::EnterPluginDevelopment
        }
        AuthoringTool::Design => match design(request.arguments) {
            Ok(result) => ToolOutcome::Completed(result),
            Err(error) => ToolOutcome::Failed(error),
        },
        AuthoringTool::Reference => match development_reference(request.arguments, native_tools) {
            Ok(result) => ToolOutcome::Completed(result),
            Err(error) => ToolOutcome::Failed(error),
        },
        AuthoringTool::Check | AuthoringTool::Activate | AuthoringTool::Status => {
            crate::plugin_checks::execute_tool(context, request, progress, cancel).await
        }
        AuthoringTool::Start => {
            match start_development_chat(context, request.arguments, cancel).await {
                Ok(result) => ToolOutcome::Completed(ToolResult::json(result)),
                Err(error) => ToolOutcome::Failed(error),
            }
        }
        AuthoringTool::Inspect => {
            let context = context.clone();
            match tauri::async_runtime::spawn_blocking(move || {
                crate::workspaces::with_retained_session(
                    &context.app,
                    &context.window,
                    &context.authorization,
                    |location| {
                        if cancel.is_cancelled() {
                            return Err("native.ai.response.stopped".into());
                        }
                        let root = crate::files::local_root(&context.app, location)?
                            .ok_or("native.plugins.unavailable")?;
                        if is_source_operation(&request.arguments) {
                            if context.development.is_none() {
                                return Err("native.plugins.developmentToolDenied".into());
                            }
                            crate::plugin_sources::dispatch(&root, decode(request.arguments)?)
                        } else {
                            encode(crate::plugins::inspect_cancellable(
                                &root,
                                decode(request.arguments)?,
                                &cancel,
                            )?)
                        }
                    },
                )
            })
            .await
            {
                Ok(Ok(value)) => ToolOutcome::Completed(ToolResult::json(value)),
                Ok(Err(error)) => ToolOutcome::Failed(error),
                Err(_) => ToolOutcome::Failed("native.plugins.developmentOutcomeUnknown".into()),
            }
        }
    }
}

async fn start_development_chat(
    context: &Context,
    arguments: Value,
    cancel: CancellationToken,
) -> Result<Value, String> {
    use crate::ai_chat_placement::{self, ChatPlacement, ChatPresentation};
    use crate::ai_conversations;

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Start {
        plugin_id: Option<String>,
        assignment: String,
        #[serde(default)]
        context: String,
        placement: Option<ChatPlacement>,
    }
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Handoff {
        #[serde(flatten)]
        status: crate::plugin_development::Status,
        started: bool,
        #[serde(flatten, skip_serializing_if = "Option::is_none")]
        presentation: Option<ChatPresentation>,
        is_error: bool,
    }
    let args: Start = decode(arguments)?;
    ai_chat_placement::validate(args.placement.as_ref())?;
    let start = decode(json!({
        "developmentId":uuid::Uuid::new_v4().to_string(), "pluginId":args.plugin_id,
        "assignment":args.assignment, "context":args.context
    }))?;
    let source = context.clone();
    let token = cancel.clone();
    let mut status = tauri::async_runtime::spawn_blocking(move || {
        crate::workspaces::with_retained_session(
            &source.app,
            &source.window,
            &source.authorization,
            |location| {
                if token.is_cancelled() {
                    return Err("native.ai.response.stopped".into());
                }
                let root = crate::files::local_root(&source.app, location)?
                    .ok_or("native.plugins.unavailable")?;
                crate::plugin_development::start(
                    &root,
                    &source.scope,
                    &source.conversation,
                    start,
                    &token,
                )
            },
        )
    })
    .await
    .map_err(|_| "native.plugins.developmentOutcomeUnknown")??;
    let context = ai_conversations::Context::new(
        context.app.clone(),
        context.window.clone(),
        context.scope.clone(),
        context.authorization.clone(),
    );
    let mut started = false;
    if status.ready {
        match ai_conversations::start_prepared(&context, &status.conversation.id, &cancel).await {
            Ok(()) => started = true,
            Err(error) => {
                status.ready = false;
                status.error = Some(error);
            }
        }
    } else {
        context.conversations_changed();
    }
    let presentation = if let Some(placement) = args.placement {
        let result =
            ai_conversations::place_chat(&context, &status.conversation.id, placement, cancel)
                .await;
        if !result.opened && status.error.is_none() {
            status.error = Some("native.ai.chat.openFailed".into());
        }
        Some(result)
    } else {
        None
    };
    encode(Handoff {
        is_error: status.error.is_some(),
        status,
        started,
        presentation,
    })
}

#[cfg(test)]
#[path = "ai_plugin_tools_tests.rs"]
mod tests;
