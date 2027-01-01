use super::*;
use situate_core::ai_storage::Storage;
use situate_core::conversation_history::HistoryPage;
#[path = "fixture_persistence.rs"]
mod fixture_persistence;
use fixture_persistence::save_record;
#[path = "auxiliary_tests.rs"]
mod auxiliary_tests;
#[path = "history_tests.rs"]
mod history_tests;
#[path = "owner_tests.rs"]
mod owner_tests;
#[path = "update_quiescence_tests.rs"]
mod update_quiescence_tests;
use rig_core::message::ToolName;
use std::{
    collections::VecDeque,
    sync::{
        Mutex as StdMutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use tokio::sync::Semaphore;

type PrepareModel =
    dyn Fn(&Fixture, &mut RunConfig, CancellationToken) -> Result<(), String> + Send + Sync;

struct Fixture {
    root: tempfile::TempDir,
    storage: Storage,
    conversation: String,
    live: AtomicBool,
    models: AtomicUsize,
    effects: AtomicUsize,
    turns: StdMutex<VecDeque<Value>>,
    fail: StdMutex<Option<(&'static str, bool)>>,
    gate: Semaphore,
    entered: Notify,
    disconnected: AtomicBool,
    finished: Notify,
    lose_readback: AtomicBool,
    tool_gate: Semaphore,
    cleanup_gate: Semaphore,
    tool_entered: Notify,
    draining: Notify,
    input_save_gate: Semaphore,
    input_save_entered: Notify,
    model_inputs: StdMutex<Vec<Vec<Value>>>,
    tool_output: StdMutex<Option<ToolResult>>,
    saved_questions: StdMutex<Vec<(usize, usize)>>,
    checkpoint_bytes: StdMutex<Vec<(String, u64)>>,
    panic_at: StdMutex<Option<&'static str>>,
    definitions: StdMutex<Vec<ToolDefinition>>,
    definition_reads: AtomicUsize,
    provenance: StdMutex<Value>,
    preparations: StdMutex<Vec<RunConfig>>,
    prepare_model: StdMutex<Option<Box<PrepareModel>>>,
    resume_instructions: StdMutex<Result<Vec<Value>, String>>,
    tool_configs: StdMutex<Vec<RunConfig>>,
    model_definitions: StdMutex<Vec<Vec<ToolDefinition>>>,
    dispatched_definitions: StdMutex<Vec<ToolDefinition>>,
    config: StdMutex<RunConfig>,
    requests: StdMutex<Vec<ModelRequest>>,
    partials: StdMutex<Vec<Progress>>,
    activity_changes: AtomicUsize,
    model_error: StdMutex<Option<String>>,
    drain_gate: Semaphore,
    drain_entered: Notify,
    drains: AtomicUsize,
    drain_error: AtomicBool,
    question_outcome: StdMutex<Option<Result<QuestionOutcome, String>>>,
    question_actions: AtomicUsize,
    retired_questions: StdMutex<Vec<String>>,
    inputs: StdMutex<Vec<Input>>,
    input_validations: AtomicUsize,
    input_validation_error: StdMutex<Option<String>>,
    context_prefix: StdMutex<Vec<Value>>,
    compaction_response: StdMutex<Value>,
    input_gate: Semaphore,
    input_entered: Notify,
    aux_gate: Semaphore,
    aux_entered: Notify,
    aux_ignore_cancel: AtomicBool,
    aux_response: StdMutex<Result<Value, String>>,
}
impl Fixture {
    fn new() -> Arc<Self> {
        Self::in_conversation("chat")
    }
    fn in_conversation(conversation: &str) -> Arc<Self> {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let fixture = Self::at_root(root, conversation);
        fixture
            .storage
            .create_conversation(conversation, "Chat")
            .unwrap();
        fixture
    }
    fn at_root(root: tempfile::TempDir, conversation: &str) -> Arc<Self> {
        let storage = Storage::open(&root.path().canonicalize().unwrap(), "workspace").unwrap();
        Arc::new(Self {
            root,
            storage,
            conversation: conversation.into(),
            live: AtomicBool::new(true),
            models: AtomicUsize::new(0),
            effects: AtomicUsize::new(0),
            turns: StdMutex::new(VecDeque::from([turn(true), turn(false)])),
            fail: StdMutex::new(None),
            gate: Semaphore::new(20),
            entered: Notify::new(),
            disconnected: AtomicBool::new(false),
            finished: Notify::new(),
            lose_readback: AtomicBool::new(false),
            tool_gate: Semaphore::new(20),
            cleanup_gate: Semaphore::new(20),
            tool_entered: Notify::new(),
            draining: Notify::new(),
            input_save_gate: Semaphore::new(20),
            input_save_entered: Notify::new(),
            model_inputs: StdMutex::new(vec![]),
            tool_output: StdMutex::new(None),
            saved_questions: StdMutex::new(vec![]),
            checkpoint_bytes: StdMutex::new(vec![]),
            panic_at: StdMutex::new(None),
            definitions: StdMutex::new(vec![ToolDefinition::new(
                ToolName::new("write").unwrap(),
                "Write a fixture",
                json!({"type":"object","properties":{}}),
            )]),
            definition_reads: AtomicUsize::new(0),
            provenance: StdMutex::new(json!({"pluginId":"fixture","pluginName":"Fixture"})),
            preparations: StdMutex::new(vec![]),
            prepare_model: StdMutex::new(None),
            resume_instructions: StdMutex::new(Ok(vec![])),
            tool_configs: StdMutex::new(vec![]),
            model_definitions: StdMutex::new(vec![]),
            dispatched_definitions: StdMutex::new(vec![]),
            config: StdMutex::new(RunConfig {
                settings: Value::Null,
                instructions: vec![],
                context_window: 200000,
                max_tokens: 8192,
                generate_title: false,
                generate_comments: false,
            }),
            requests: StdMutex::new(vec![]),
            partials: StdMutex::new(vec![]),
            activity_changes: AtomicUsize::new(0),
            model_error: StdMutex::new(None),
            drain_gate: Semaphore::new(100),
            drain_entered: Notify::new(),
            drains: AtomicUsize::new(0),
            drain_error: AtomicBool::new(false),
            question_outcome: StdMutex::new(None),
            question_actions: AtomicUsize::new(0),
            retired_questions: StdMutex::new(vec![]),
            inputs: StdMutex::new(vec![]),
            input_validations: AtomicUsize::new(0),
            input_validation_error: StdMutex::new(None),
            context_prefix: StdMutex::new(vec![]),
            compaction_response: StdMutex::new(turn(false)),
            input_gate: Semaphore::new(100),
            input_entered: Notify::new(),
            aux_gate: Semaphore::new(100),
            aux_entered: Notify::new(),
            aux_ignore_cancel: AtomicBool::new(false),
            aux_response: StdMutex::new(Ok(turn(false))),
        })
    }
    fn durable(&self) -> ConversationRecord {
        self.storage
            .read_conversation(&self.conversation)
            .unwrap()
            .unwrap()
    }
    fn fail_at(&self, point: &'static str, published: bool) {
        *self.fail.lock().unwrap() = Some((point, published));
    }
    fn take_failure(&self, point: &str) -> Option<bool> {
        self.fail
            .lock()
            .unwrap()
            .take_if(|(name, _)| *name == point)
            .map(|(_, published)| published)
    }
    fn panic_if(&self, point: &str) {
        let panics = {
            let mut expected = self.panic_at.lock().unwrap();
            if *expected == Some(point) {
                expected.take();
                true
            } else {
                false
            }
        };
        assert!(!panics, "fixture worker failure");
    }
}
impl Host for Fixture {
    fn activity_changed(&self) {
        self.activity_changes.fetch_add(1, Ordering::SeqCst);
    }
    fn now_ms(&self) -> u64 {
        20
    }
    fn validate_session(&self) -> Result<(), String> {
        if self.live.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err("session-inactive".into())
        }
    }
    async fn load(&self) -> Result<ConversationContext, String> {
        self.validate_session()?;
        self.storage
            .read_conversation_context(&self.conversation)?
            .ok_or("missing-chat".into())
    }
    async fn append(
        &self,
        expected_revision: u64,
        entries: Vec<HistoryEntry>,
        selected_entry_id: Option<String>,
        clear_draft: bool,
    ) -> Result<ConversationMetadata, SaveFailure> {
        self.validate_session()?;
        let events: Vec<Value> = entries
            .iter()
            .filter(|entry| entry.kind == "event")
            .map(|entry| entry.data.clone())
            .collect();
        let previous = self.durable();
        let runtime = previous.runtime.unwrap_or_default();
        self.saved_questions.lock().unwrap().push((
            runtime
                .events
                .iter()
                .filter(|event| event.kind == "tool_execution_end")
                .count()
                + events
                    .iter()
                    .filter(|event| event["type"] == "tool_execution_end")
                    .count(),
            runtime
                .events
                .iter()
                .filter(|event| event.kind == "question_presented")
                .count()
                + events
                    .iter()
                    .filter(|event| event["type"] == "question_presented")
                    .count(),
        ));
        let point = if entries
            .iter()
            .any(|entry| entry.kind == "run" && entry.data["state"] != "running")
        {
            "final"
        } else if events
            .iter()
            .any(|event| event["type"] == "tool_execution_end")
        {
            "result"
        } else if events.iter().any(|event| event["type"] == "input_accepted") {
            "input"
        } else if events.iter().any(|event| event["type"] == "tool_intent") {
            "intent"
        } else {
            "other"
        };
        if point == "input" {
            self.input_save_entered.notify_one();
            self.input_save_gate.acquire().await.unwrap().forget();
        }
        if let Some(published) = self.take_failure(point) {
            if published {
                self.storage.append_conversation_batch(
                    &self.conversation,
                    expected_revision,
                    &entries,
                    selected_entry_id.as_deref(),
                    clear_draft,
                )?;
                let error = if self.lose_readback.swap(false, Ordering::SeqCst) {
                    "readback-failed-after-publication"
                } else {
                    "durability-failed"
                };
                return Err(error.to_owned().into());
            }
            let code = if point == "final" {
                situate_core::ai_storage::CONVERSATION_STORAGE_UNAVAILABLE
            } else {
                "save-failed"
            };
            return Err(code.to_owned().into());
        }
        self.panic_if(point);
        let saved = self.storage.append_conversation_batch(
            &self.conversation,
            expected_revision,
            &entries,
            selected_entry_id.as_deref(),
            clear_draft,
        )?;
        let checkpoint = events
            .last()
            .and_then(|event| event["type"].as_str())
            .unwrap_or("empty");
        let bytes = std::fs::metadata(
            self.root
                .path()
                .join(".situate/conversations")
                .join(&self.conversation)
                .join("history.jsonl"),
        )
        .unwrap()
        .len();
        self.checkpoint_bytes
            .lock()
            .unwrap()
            .push((checkpoint.into(), bytes));
        if point == "final" {
            self.checkpoint_bytes
                .lock()
                .unwrap()
                .push(("final".into(), bytes));
            self.finished.notify_one();
        }
        Ok(saved)
    }
    async fn preserve_draft(&self, draft: serde_json::Value) -> Result<(), String> {
        let failure = self.take_failure("copy");
        if failure != Some(false) {
            self.storage
                .preserve_conversation_draft(&self.conversation, draft)?;
        }
        if failure.is_some() {
            return Err("save-failed".into());
        }
        Ok(())
    }
    async fn check_draft_size(&self, metadata: ConversationMetadata) -> Result<(), String> {
        self.storage.check_conversation_draft_size(metadata)
    }
    async fn update_metadata(
        &self,
        metadata: ConversationMetadata,
        expected_revision: u64,
    ) -> Result<ConversationMetadata, SaveFailure> {
        let failure = self.take_failure("draft");
        if failure == Some(false) {
            return Err("save-failed".to_owned().into());
        }
        let saved = self
            .storage
            .update_conversation_metadata(&metadata, expected_revision)?;
        if failure == Some(true) {
            return Err("durability-failed".to_owned().into());
        }
        Ok(saved)
    }
    async fn entry(&self, entry_id: String) -> Result<Option<HistoryEntry>, String> {
        self.storage
            .find_conversation_entry(&self.conversation, &entry_id)
    }
    async fn action(&self, action_id: String) -> Result<Option<HistoryEntry>, String> {
        self.storage
            .find_conversation_action(&self.conversation, &action_id)
    }
    async fn input_state(&self, input_id: String) -> Result<Option<String>, String> {
        self.storage
            .find_conversation_input_state(&self.conversation, &input_id)
    }
    async fn history(&self, before: Option<String>, limit: usize) -> Result<HistoryPage, String> {
        self.storage
            .read_conversation_history(&self.conversation, before.as_deref(), limit)
    }
    fn definitions(&self) -> Vec<ToolDefinition> {
        self.definition_reads.fetch_add(1, Ordering::SeqCst);
        self.definitions.lock().unwrap().clone()
    }
    async fn plugin_available(&self, plugin_id: String) -> Result<Value, String> {
        Ok(json!({"pluginId":plugin_id,"pluginName":"Active fixture"}))
    }
    async fn validate_input(&self, input: &Input) -> Result<(), String> {
        self.input_validations.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = self.input_validation_error.lock().unwrap().clone() {
            return Err(error);
        }
        if input
            .references
            .iter()
            .any(|reference| reference.workspace_id() != "workspace")
        {
            return Err("native.ai.conversation.versionInvalid".into());
        }
        for attachment in &input.attachments {
            let (stored, _) = self.storage.read_attachment(&attachment.id)?;
            if stored != *attachment {
                return Err("native.ai.conversation.versionInvalid".into());
            }
        }
        Ok(())
    }
    fn tool_provenance(&self, _definition: &ToolDefinition) -> Value {
        self.provenance.lock().unwrap().clone()
    }
    async fn prepare_model(
        &self,
        config: &mut RunConfig,
        development: Option<situate_core::conversation_store::Development>,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        if development.is_some() {
            assert_eq!(development, self.durable().development);
            config.instructions = vec![json!({"role":"system","content":"Development mode"})];
        }
        self.preparations.lock().unwrap().push(config.clone());
        if let Some(prepare) = self.prepare_model.lock().unwrap().as_ref() {
            prepare(self, config, cancel)?;
        }
        Ok(())
    }
    async fn response_instructions(
        &self,
        _development: Option<&situate_core::conversation_store::Development>,
    ) -> Result<Vec<Value>, String> {
        self.resume_instructions.lock().unwrap().clone()
    }
    async fn capture(
        &self,
        _id: String,
        _metadata: ConversationMetadata,
        _cancel: CancellationToken,
    ) -> Result<RunConfig, String> {
        Ok(self.config.lock().unwrap().clone())
    }
    async fn input(
        &self,
        input: Input,
        timestamp: u64,
        _cancel: CancellationToken,
    ) -> Result<Value, String> {
        self.inputs.lock().unwrap().push(input.clone());
        self.input_entered.notify_one();
        self.input_gate.acquire().await.unwrap().forget();
        if input.attachments.is_empty() {
            return Ok(json!({"role":"user","content":input.text,"timestamp":timestamp}));
        }
        let mut content = vec![];
        if !input.text.is_empty() {
            content.push(json!({"type":"text","text":input.text}));
        }
        for attachment in input.attachments {
            let (stored, bytes) = self.storage.read_attachment(&attachment.id)?;
            if stored != attachment {
                return Err("native.ai.conversation.versionInvalid".into());
            }
            if attachment.mime_type == "text/plain" {
                content.push(json!({"type":"text","text":String::from_utf8(bytes).map_err(|_| "chat.attachmentEncoding")?}));
            } else {
                content.push(json!({"type":"image","data":format!("attachment:{}",attachment.id),"mimeType":attachment.mime_type}));
            }
        }
        Ok(json!({"role":"user","content":content,"timestamp":timestamp}))
    }
    async fn context(
        &self,
        _run_id: &str,
        messages: Vec<Value>,
        _config: RunConfig,
        _cancel: CancellationToken,
    ) -> Result<Vec<Value>, String> {
        let mut context = self.context_prefix.lock().unwrap().clone();
        context.extend(messages);
        Ok(context)
    }
    async fn question_retired(&self, question: Value) -> Result<bool, String> {
        Ok(self
            .retired_questions
            .lock()
            .unwrap()
            .iter()
            .any(|id| question["id"] == *id))
    }
    async fn question_action(
        &self,
        _question: Value,
        _response: Value,
        _cancel: CancellationToken,
    ) -> Result<QuestionOutcome, String> {
        self.question_actions.fetch_add(1, Ordering::SeqCst);
        self.question_outcome
            .lock()
            .unwrap()
            .take()
            .unwrap_or(Ok(QuestionOutcome::default()))
    }
    async fn drain(&self, _id: String, _cancel: CancellationToken) -> Result<(), String> {
        self.drains.fetch_add(1, Ordering::SeqCst);
        self.drain_entered.notify_one();
        self.drain_gate.acquire().await.unwrap().forget();
        if self.drain_error.load(Ordering::SeqCst) {
            Err("drain-failed".into())
        } else {
            Ok(())
        }
    }
    async fn model(
        &self,
        request: ModelRequest,
        progress: ProgressSink,
        cancel: CancellationToken,
    ) -> Result<Value, String> {
        self.validate_session()?;
        self.requests.lock().unwrap().push(request.clone());
        if matches!(request.kind, RequestKind::Title | RequestKind::Comment) {
            progress.send(Progress::PartialMessage(json!({"role":"assistant","content":[{"type":"text","text":"Auxiliary partial"}]}))).await?;
            self.aux_entered.notify_one();
            if self.aux_ignore_cancel.load(Ordering::SeqCst) {
                self.aux_gate.acquire().await.unwrap().forget();
            } else {
                tokio::select! {permit=self.aux_gate.acquire()=>permit.unwrap().forget(),_=cancel.cancelled()=>return Err("aux-cancelled".into())}
            }
            return self.aux_response.lock().unwrap().clone();
        }
        if request.kind == RequestKind::Compaction {
            return Ok(self.compaction_response.lock().unwrap().clone());
        }
        self.model_definitions
            .lock()
            .unwrap()
            .push(request.definitions);
        self.models.fetch_add(1, Ordering::SeqCst);
        self.model_inputs.lock().unwrap().push(request.context);
        let updates = std::mem::take(&mut *self.partials.lock().unwrap());
        for update in updates {
            progress.send(update).await?;
        }
        self.entered.notify_one();
        self.panic_if("model");
        tokio::select! {
            permit = self.gate.acquire() => permit.unwrap().forget(),
            _ = cancel.cancelled() => {
                self.draining.notify_one();
                self.cleanup_gate.acquire().await.unwrap().forget();
                return Err(self.model_error.lock().unwrap().take().unwrap_or_else(|| "native.ai.response.stopped".into()));
            }
        }
        self.validate_session()?;
        if let Some(error) = self.model_error.lock().unwrap().take() {
            return Err(error);
        }
        self.turns
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| "unexpected-model-call".into())
    }
    async fn tool(
        &self,
        request: ToolRequest,
        _progress: ProgressSink,
        cancel: CancellationToken,
    ) -> ToolOutcome {
        if let Err(error) = self.validate_session() {
            return ToolOutcome::Failed(error);
        }
        if request.definition.name.as_str() == "enter_plugin_development" {
            return ToolOutcome::EnterPluginDevelopment;
        }
        self.tool_configs.lock().unwrap().push(request.config);
        self.dispatched_definitions
            .lock()
            .unwrap()
            .push(request.definition);
        self.effects.fetch_add(1, Ordering::SeqCst);
        std::fs::write(self.root.path().join("effect.txt"), "acknowledged effect").unwrap();
        self.tool_entered.notify_one();
        self.panic_if("tool");
        tokio::select! {
            permit = self.tool_gate.acquire() => permit.unwrap().forget(),
            _ = cancel.cancelled() => {
                self.draining.notify_one();
                self.cleanup_gate.acquire().await.unwrap().forget();
            }
        }
        if let Some(output) = self.tool_output.lock().unwrap().take() {
            return ToolOutcome::Completed(output);
        }
        if self.disconnected.load(Ordering::SeqCst) {
            ToolOutcome::Disconnected {
                generation: 7,
                observations: vec![],
            }
        } else {
            ToolOutcome::Completed(ToolResult::json(json!({"path":"effect.txt","saved":true})))
        }
    }
}
fn plugin_development_fixture() -> Arc<Fixture> {
    let host = Fixture::in_conversation("00000000-0000-4000-8000-000000000001");
    *host.definitions.lock().unwrap() = vec![ToolDefinition::new(
        ToolName::new("enter_plugin_development").unwrap(),
        "Enter development",
        json!({"type":"object","properties":{}}),
    )];
    let mut response = turn(true);
    response["content"][0]["name"] = json!("enter_plugin_development");
    *host.turns.lock().unwrap() = VecDeque::from([response, turn(false)]);
    host
}

#[tokio::test]
async fn development_mode_applies_to_the_next_request_and_survives_reopen() {
    let host = plugin_development_fixture();
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Build a garden plugin".into(), 10)
        .await
        .unwrap();
    owner.settled().await.unwrap();
    let saved = host.durable();
    assert_eq!(saved.id, "00000000-0000-4000-8000-000000000001");
    assert_eq!(
        serde_json::to_value(&saved.development).unwrap(),
        json!({"version":2})
    );
    let messages = saved.messages.as_array().unwrap();
    assert_eq!(messages[0]["content"], "Build a garden plugin");
    assert_eq!(messages[2]["details"]["mode"], "pluginDevelopment");
    let requests = host.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].config.instructions.is_empty());
    assert_eq!(
        requests[1].config.instructions[0]["content"],
        "Development mode"
    );
    assert_eq!(host.storage.list_conversations().unwrap().len(), 1);
    let reopened = Owner::open(host.clone()).await.unwrap();
    assert_eq!(
        reopened.snapshot().await.unwrap().record.development,
        saved.development
    );
    assert_eq!(host.models.load(Ordering::SeqCst), 2);
    host.turns.lock().unwrap().push_back(turn(false));
    reopened
        .submit("follow-up".into(), "Add a watering reminder".into(), 30)
        .await
        .unwrap();
    reopened.settled().await.unwrap();
    let requests = host.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(
        requests[2].config.instructions[0]["content"],
        "Development mode"
    );
    assert!(
        requests[2]
            .context
            .iter()
            .any(|message| message["content"] == "Build a garden plugin")
    );
}

#[cfg(any(target_vendor = "apple", windows))]
#[tokio::test]
async fn a_ui_rename_receipt_survives_receiving_a_concurrent_message() {
    use situate_core::sync_portable_conversations::{
        ChatTrees, capture_stream, reconstruct_stream,
    };
    let local = plugin_development_fixture();
    let remote = plugin_development_fixture();
    let id = local.conversation.as_str();
    let owner = Owner::open(local.clone()).await.unwrap();
    owner
        .apply(
            "rename".into(),
            json!({"version":1,"type":"renameTitle","expected":"Chat","title":"My title"}),
        )
        .await
        .unwrap();
    drop(owner);
    let receipt = local
        .storage
        .find_conversation_action(id, "rename")
        .unwrap()
        .unwrap();
    let message = HistoryEntry::new(
        "new",
        None,
        "message",
        json!({"message":{"role":"user","timestamp":1,"content":"Continue"}}),
    );
    remote
        .storage
        .append_conversation_entries(id, 0, &[message], Some("new"))
        .unwrap();
    let mut metadata = remote
        .storage
        .append_conversation_entries(id, 1, std::slice::from_ref(&receipt), Some("new"))
        .unwrap();
    metadata.title = "My title".into();
    remote
        .storage
        .update_conversation_metadata(&metadata, metadata.revision)
        .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    const LIMIT: u64 = 64 << 10;
    let stage = |host: &Fixture| {
        let mut bytes = vec![];
        capture_stream(&host.storage, &mut bytes, LIMIT).unwrap();
        let digest = ChatTrees::default()
            .git_snapshot(&host.storage, LIMIT)
            .unwrap()
            .stream_digest()
            .unwrap();
        (
            reconstruct_stream(bytes.as_slice(), scratch.path(), LIMIT).unwrap(),
            digest,
        )
    };
    let (here, before) = stage(&local);
    let (there, after) = stage(&remote);
    there
        .plan_live_change(&here, before, after, LIMIT)
        .unwrap()
        .expect("retain the action and message")
        .install(&local.storage)
        .unwrap();
    let reopened = Owner::open(local.clone()).await.unwrap();
    let state = reopened.snapshot().await.unwrap();
    assert_eq!(state.record.title, "My title");
    assert_eq!(state.selected_entry_id.as_deref(), Some("new"));
    assert_eq!(
        local
            .storage
            .read_conversation_entry(id, &receipt.id)
            .unwrap(),
        Some(receipt)
    );
}

#[cfg(any(target_vendor = "apple", windows))]
#[tokio::test]
async fn a_rename_and_development_action_preserve_both_durable_branches() {
    use situate_core::sync_portable_conversations::{
        ChatTrees, capture_stream, reconstruct_stream,
    };
    let local = plugin_development_fixture();
    let remote = plugin_development_fixture();
    let left = Owner::open(local.clone()).await.unwrap();
    let right = Owner::open(remote.clone()).await.unwrap();
    left.apply(
        "rename".into(),
        json!({"version":1,"type":"renameTitle","expected":"Chat","title":"My title"}),
    )
    .await
    .unwrap();
    right
        .apply(
            "mode".into(),
            json!({"version":1,"type":"setDevelopmentMode","enabled":true}),
        )
        .await
        .unwrap();
    drop((left, right));
    let scratch = tempfile::tempdir().unwrap();
    const LIMIT: u64 = 64 << 10;
    let stage = |host: &Fixture| {
        let mut bytes = vec![];
        capture_stream(&host.storage, &mut bytes, LIMIT).unwrap();
        let digest = ChatTrees::default()
            .git_snapshot(&host.storage, LIMIT)
            .unwrap()
            .stream_digest()
            .unwrap();
        (
            reconstruct_stream(bytes.as_slice(), scratch.path(), LIMIT).unwrap(),
            digest,
        )
    };
    let (here, before) = stage(&local);
    let (there, after) = stage(&remote);
    let fork = there
        .plan_fork(here, before, after, LIMIT)
        .unwrap()
        .expect("retain both actions");
    let copy = fork.copy_details().0.to_owned();
    fork.install(&local.storage).unwrap();
    assert_eq!(
        local
            .storage
            .read_conversation_metadata(&local.conversation)
            .unwrap()
            .unwrap()
            .title,
        "My title"
    );
    assert!(
        local
            .storage
            .read_conversation_metadata(&copy)
            .unwrap()
            .unwrap()
            .active_development()
            .is_some()
    );
    assert_eq!(local.models.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn manual_development_mode_preserves_the_draft_and_resumes_automatically_after_reopen() {
    let host = plugin_development_fixture();
    let owner = Owner::open(host.clone()).await.unwrap();
    let enable = json!({"version":1,"type":"setDevelopmentMode","enabled":true});
    let disable = json!({"version":1,"type":"setDevelopmentMode","enabled":false});
    owner.apply("draft-edit".into(), json!({"version":1,"type":"draft","expected":{"text":"","attachments":[],"references":[]},"input":{"text":"Keep this draft","attachments":[],"references":[]}})).await.unwrap();
    let entered = owner.apply("enable".into(), enable.clone()).await.unwrap();
    assert!(entered.record.development.is_some());
    assert_eq!(entered.record.draft, "Keep this draft");
    let paused = owner.apply("disable".into(), disable).await.unwrap();
    assert!(paused.record.development.is_none());
    assert_eq!(paused.record.draft, "Keep this draft");
    assert!(host.durable().development.is_some());
    assert_eq!(host.models.load(Ordering::SeqCst), 0);

    let mut legacy = host
        .storage
        .read_conversation_metadata(&host.conversation)
        .unwrap()
        .unwrap();
    legacy.title = "Renamed by another client".into();
    host.storage
        .update_conversation_metadata(&legacy, legacy.revision)
        .unwrap();
    let reopened = Owner::open(host.clone()).await.unwrap();
    let snapshot = reopened.snapshot().await.unwrap();
    assert_eq!(snapshot.record.title, "Renamed by another client");
    assert!(snapshot.record.development.is_none());
    let hold = host.gate.acquire_many(20).await.unwrap();
    reopened
        .submit("resume".into(), "Build a garden plugin".into(), 10)
        .await
        .unwrap();
    host.entered.notified().await;
    assert_eq!(
        reopened
            .apply("busy-switch".into(), enable)
            .await
            .unwrap_err(),
        "pluginDevelopment.modeBusy"
    );
    drop(hold);
    reopened.settled().await.unwrap();
    assert!(
        reopened
            .snapshot()
            .await
            .unwrap()
            .record
            .development
            .is_some()
    );
    let requests = host.requests.lock().unwrap();
    assert!(requests[0].config.instructions.is_empty());
    assert_eq!(
        requests[1].config.instructions[0]["content"],
        "Development mode"
    );
}

#[tokio::test]
async fn interrupted_result_write_retains_the_mode_without_replaying_the_tool() {
    let host = plugin_development_fixture();
    host.fail_at("result", false);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Build a garden plugin".into(), 10)
        .await
        .unwrap();
    owner.settled().await.unwrap();
    assert!(host.durable().development.is_some());
    assert!(
        !host
            .durable()
            .messages
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["role"] == "toolResult")
    );
    let reopened = Owner::open(host.clone()).await.unwrap();
    assert!(
        reopened
            .snapshot()
            .await
            .unwrap()
            .record
            .development
            .is_some()
    );
    assert_eq!(host.models.load(Ordering::SeqCst), 1);
}

fn onboarding_result(question: Value) -> (Arc<Fixture>, Value) {
    let host = Fixture::new();
    *host.provenance.lock().unwrap() = Value::Null;
    *host.definitions.lock().unwrap() = vec![ToolDefinition::new(
        ToolName::new("show_imported_files").unwrap(),
        "Review imported files",
        json!({"type":"object","properties":{}}),
    )];
    let mut response = turn(true);
    response["content"][0]["name"] = json!("show_imported_files");
    *host.turns.lock().unwrap() = VecDeque::from([response, turn(false)]);
    let files = (0..7).map(|i| json!({"kind":"live","workspaceId":"workspace","path":format!("Imported/{i}.md"),"anchorRevision":"a".repeat(40)})).collect::<Vec<_>>();
    let data = json!({"files":files,"missing":["Unavailable attachment"],"complete":false,"receipt":{"extra":"preserved"}});
    let mut output = ToolResult::json(data.clone());
    output.details["question"] = question;
    *host.tool_output.lock().unwrap() = Some(output);
    (host, data)
}

fn import_question() -> Value {
    json!({"id":"import-question","prompt":"Continue without missing files?","suggestions":[{"id":"support","label":"Continue"}],"context":{"kind":"onboarding","action":"import","conversation":"chat","record":situate_core::onboarding::OnboardingRecord { conversation_id:Some("chat".into()), step:situate_core::onboarding::Step::Sources, ..Default::default() }}})
}

#[tokio::test]
async fn onboarding_question_and_outcome_share_one_checkpoint_and_reopen() {
    let question = import_question();
    let (host, data) = onboarding_result(question.clone());
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Review imports".into(), 10)
        .await
        .unwrap();
    owner.settled().await.unwrap();
    assert!(!owner.is_working());
    assert_eq!(host.activity_changes.load(Ordering::SeqCst), 2);
    let saved = host.durable();
    let result = saved.messages.as_array().unwrap().last().unwrap();
    assert_eq!(result["details"], data);
    assert_eq!(
        serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap()).unwrap(),
        data
    );
    let events = &saved.runtime.as_ref().unwrap().events;
    let end = events
        .iter()
        .position(|e| e.kind == "tool_execution_end")
        .unwrap();
    assert_eq!(events[end].data["result"]["details"], data);
    assert_eq!(events[end + 1].kind, "question_presented");
    assert_eq!(events[end + 1].data["context"], question["context"]);
    assert_eq!(events[end + 1].sequence, events[end].sequence + 1);
    assert!(!host.saved_questions.lock().unwrap().contains(&(1, 0)));
    assert_eq!(
        questions::pending(&saved).unwrap()["context"],
        question["context"]
    );
    let reopened = Owner::open(host.clone()).await.unwrap();
    assert_eq!(
        questions::pending(&reopened.snapshot().await.unwrap().record),
        questions::pending(&saved)
    );
    assert_eq!(host.models.load(Ordering::SeqCst), 1);
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn rejected_onboarding_questions_retain_the_original_observed_payload() {
    for duplicate in [false, true] {
        let mut question = import_question();
        if !duplicate {
            question["prompt"] = json!("");
        }
        question["unknown"] = json!({"retain":"rejected payload"});
        let (host, _) = onboarding_result(question.clone());
        if duplicate {
            let mut record = host.durable();
            questions::present(&mut record, "previous", question.clone(), 1).unwrap();
            append_event(
                &mut record,
                "previous",
                "question_superseded",
                json!({"questionId":question["id"]}),
            );
            save_record(&host.storage, &record).unwrap();
        }
        let observed = host.tool_output.lock().unwrap().as_ref().unwrap().clone();
        let owner = Owner::open(host.clone()).await.unwrap();
        owner
            .submit("action".into(), "Review imports".into(), 10)
            .await
            .unwrap();
        let state = owner.settled().await.unwrap();
        assert_eq!(
            state.error.as_deref(),
            Some(if duplicate {
                "chatQuestion.stale"
            } else {
                "chatQuestion.invalid"
            })
        );
        let saved = host.durable();
        assert_eq!(
            saved.messages.as_array().unwrap().last().unwrap()["details"],
            observed.details
        );
        let events = &saved.runtime.as_ref().unwrap().events;
        assert_eq!(
            events
                .iter()
                .filter(|e| e.kind == "question_presented")
                .count(),
            usize::from(duplicate)
        );
        assert_eq!(
            events
                .iter()
                .find(|e| e.kind == "tool_execution_end")
                .unwrap()
                .data["result"],
            serde_json::to_value(observed).unwrap()
        );
    }
}

#[tokio::test]
async fn onboarding_combined_checkpoint_retry_preserves_question_without_replaying_effects() {
    for (point, published, lose_readback) in [
        ("result", false, false),
        ("result", true, false),
        ("result", true, true),
        ("final", false, false),
        ("final", true, true),
    ] {
        let (host, _) = onboarding_result(import_question());
        host.fail_at(point, published);
        host.lose_readback.store(lose_readback, Ordering::SeqCst);
        let owner = Owner::open(host.clone()).await.unwrap();
        owner
            .submit("action".into(), "Review imports".into(), 10)
            .await
            .unwrap();
        assert_eq!(
            owner.settled().await.unwrap().phase,
            Phase::PersistenceFailed
        );
        let exact = owner.state.lock().await.pending.clone().unwrap();
        assert!(questions::pending(&exact).is_some());
        assert!(
            exact.messages.as_array().unwrap().last().unwrap()["details"]
                .get("question")
                .is_none()
        );
        assert_eq!(
            questions::pending(&host.durable()).is_some(),
            published || point == "final"
        );
        owner.retry_persistence().await.unwrap();
        let saved = host.durable();
        assert_eq!(saved.messages, exact.messages);
        let without_storage_refs = |record: &ConversationRecord| {
            let mut events = record.runtime.as_ref().unwrap().events.clone();
            for event in &mut events {
                event.data.as_object_mut().unwrap().remove("resultEntryId");
            }
            events
        };
        assert_eq!(without_storage_refs(&saved), without_storage_refs(&exact));
        assert_eq!(host.models.load(Ordering::SeqCst), 1);
        assert_eq!(host.effects.load(Ordering::SeqCst), 1);
        assert!(questions::pending(&saved).is_some());
    }
}

#[tokio::test]
async fn cancelled_onboarding_tool_retains_its_observed_result_and_question() {
    let (host, data) = onboarding_result(import_question());
    host.tool_gate.forget_permits(20);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Review imports".into(), 10)
        .await
        .unwrap();
    host.tool_entered.notified().await;
    owner.cancel_retained();
    let stopped = owner.settled().await.unwrap();
    assert_eq!(stopped.phase, Phase::Interrupted);
    assert_eq!(
        stopped
            .record
            .runtime
            .as_ref()
            .unwrap()
            .runs
            .last()
            .unwrap()
            .state,
        "interrupted"
    );
    assert_eq!(
        stopped.record.messages.as_array().unwrap().last().unwrap()["details"],
        data
    );
    assert!(questions::pending(&host.durable()).is_some());
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn large_actual_import_results_are_lossless_and_overflow_retains_the_exact_checkpoint() {
    for existing_history in [false, true] {
        let mut question = import_question();
        let files = (0..5000).map(|i| json!({"kind":"live","workspaceId":"workspace","path":format!("Imported/{i:04}-{}.md", "x".repeat(100)),"anchorRevision":"a".repeat(40)})).collect::<Vec<_>>();
        question["context"]["record"]["imported"] = json!(files);
        let (host, _) = onboarding_result(question.clone());
        host.config.lock().unwrap().context_window = 20_000_000;
        let data = json!({"files":files,"missing":["Attachment pending"],"complete":false,"receipt":{"opaque":["keep",7]}});
        let mut output = ToolResult::json(data.clone());
        output.details["question"] = question.clone();
        *host.tool_output.lock().unwrap() = Some(output);
        if existing_history {
            let mut record = host.durable();
            record.messages =
                json!([{"role":"user","content":"x".repeat(13_791_890),"timestamp":1}]);
            save_record(&host.storage, &record).unwrap();
        }
        let owner = Owner::open(host.clone()).await.unwrap();
        owner
            .submit("action".into(), "Review imports".into(), 10)
            .await
            .unwrap();
        let state = owner.settled().await.unwrap();
        {
            assert_eq!(state.phase, Phase::Idle);
            assert_eq!(state.error, None);
            let saved = host.durable();
            let result = saved.messages.as_array().unwrap().last().unwrap();
            assert_eq!(result["details"], data);
            assert_eq!(
                serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap())
                    .unwrap(),
                data
            );
            let end = saved
                .runtime
                .as_ref()
                .unwrap()
                .events
                .iter()
                .find(|e| e.kind == "tool_execution_end")
                .unwrap();
            assert_eq!(end.data["result"]["details"], data);
            assert_eq!(
                questions::pending(&saved).unwrap()["context"],
                question["context"]
            );
        }
        assert_eq!(host.effects.load(Ordering::SeqCst), 1);
        assert_eq!(host.models.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn plugin_question_payloads_are_not_sanitized_by_builtin_name() {
    let (host, _) = onboarding_result(import_question());
    *host.provenance.lock().unwrap() = json!({"pluginId":"fixture","pluginName":"Fixture"});
    let original = host
        .tool_output
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .details
        .clone();
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Review imports".into(), 10)
        .await
        .unwrap();
    owner.settled().await.unwrap();
    assert_eq!(
        host.durable().messages.as_array().unwrap().last().unwrap()["details"],
        original
    );
}

#[tokio::test]
async fn large_import_question_preserves_legacy_history_through_answer_checkpoints() {
    let mut question = import_question();
    question["context"]["record"]["imported"] = Value::Array((0..4421).map(|i| json!({"kind":"live","workspaceId":"workspace","path":format!("Imported/{i:04}-{}.md", "x".repeat(100)),"anchorRevision":"a".repeat(40)})).collect());
    let (host, _) = onboarding_result(question.clone());
    host.config.lock().unwrap().context_window = 20_000_000;
    let mut record = host.durable();
    let old_question = import_question();
    let old_details = json!({"question":old_question,"unknown":{"receipt":"retained"}});
    record.messages = json!([
        {"role":"assistant","content":[{"type":"toolCall","id":"old-call","name":"show_imported_files","arguments":{}}],"timestamp":1,"stopReason":"toolUse","usage":null},
        {"role":"toolResult","toolCallId":"old-call","toolName":"show_imported_files","content":[{"type":"text","text":old_details.to_string()}],"details":old_details,"isError":false,"timestamp":2}
    ]);
    let old_result = json!({"toolCallId":"old-call","result":{"content":record.messages[1]["content"],"details":old_details}});
    append_event(&mut record, "old-run", "tool_execution_end", old_result);
    let padding = 13_791_890 - serde_json::to_vec(&record).unwrap().len();
    record.messages[1]["content"][0]["text"] =
        json!(format!("{}{}", old_details, " ".repeat(padding)));
    record = save_record(&host.storage, &record).unwrap();
    let old_messages = record.messages.as_array().unwrap().clone();
    let old_events = record.runtime.as_ref().unwrap().events.clone();
    let before = std::fs::read(
        host.root
            .path()
            .join(".situate/conversations/chat/history.jsonl"),
    )
    .unwrap();
    assert!(before.len() > 13_000_000);
    assert!(before.len() + 4 * serde_json::to_vec(&question).unwrap().len() > 16 * 1024 * 1024);
    let owner = Owner::open(host.clone()).await.unwrap();
    assert_eq!(
        std::fs::read(
            host.root
                .path()
                .join(".situate/conversations/chat/history.jsonl")
        )
        .unwrap(),
        before
    );
    owner
        .submit("action".into(), "Review imports".into(), 10)
        .await
        .unwrap();
    let state = owner.settled().await.unwrap();
    assert_eq!(state.phase, Phase::Idle);
    assert_eq!(state.error, None);
    assert_eq!(
        state
            .record
            .runtime
            .as_ref()
            .unwrap()
            .runs
            .last()
            .unwrap()
            .state,
        "completed"
    );
    assert_eq!(
        state.record.messages.as_array().unwrap().last().unwrap()["details"]["files"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
    assert_eq!(
        questions::pending(&state.record).unwrap()["context"],
        question["context"]
    );
    *host.question_outcome.lock().unwrap() = Some(Ok(QuestionOutcome {
        question: None,
        continue_run: true,
    }));
    owner.apply("answer".into(), json!({"version":1,"type":"answerQuestion","response":{"questionId":"import-question","choiceId":"support"},"input":{"text":"","attachments":[],"references":[]},"timestamp":30})).await.unwrap();
    let completed = owner.settled().await.unwrap();
    assert_eq!(completed.phase, Phase::Idle);
    assert_eq!(completed.error, None);
    assert_eq!(
        completed
            .record
            .runtime
            .as_ref()
            .unwrap()
            .runs
            .last()
            .unwrap()
            .state,
        "completed"
    );
    assert_eq!(host.models.load(Ordering::SeqCst), 2);
    {
        let sizes = host.checkpoint_bytes.lock().unwrap();
        for label in [
            "question_presented",
            "question_answered",
            "question_action_completed",
            "work_block_start",
            "final",
        ] {
            assert!(
                sizes
                    .iter()
                    .any(|(kind, bytes)| kind == label && *bytes > before.len() as u64),
                "{label}"
            );
        }
        assert!(sizes.iter().all(|(_, bytes)| *bytes >= before.len() as u64));
    }
    let saved = host.durable();
    assert_eq!(
        &saved.messages.as_array().unwrap()[..old_messages.len()],
        old_messages
    );
    assert_eq!(
        &saved.runtime.as_ref().unwrap().events[..old_events.len()],
        old_events
    );
    assert!(questions::pending(&saved).is_none());
    assert!(
        saved
            .runtime
            .as_ref()
            .unwrap()
            .events
            .iter()
            .any(|e| e.kind == "question_answered" && e.data["questionId"] == "import-question")
    );
    assert!(saved.runtime.as_ref().unwrap().events.iter().any(|e| e.kind
        == "question_action_completed"
        && e.data["questionId"] == "import-question"));
    assert_eq!(host.question_actions.load(Ordering::SeqCst), 1);
    let history = std::fs::read(
        host.root
            .path()
            .join(".situate/conversations/chat/history.jsonl"),
    )
    .unwrap();
    assert!(history.starts_with(&before));
    let reopened = Owner::open(host.clone()).await.unwrap();
    assert_eq!(reopened.snapshot().await.unwrap().record, saved);
}

async fn failing_title_checkpoint(owner: &Arc<Owner<Fixture>>) -> Result<Snapshot, String> {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        owner.edit_draft("", "Next".into()).await.unwrap();
        let expected = owner.snapshot().await.unwrap().record.title;
        owner
            .apply(
                "rename".into(),
                json!({"version":1,"type":"renameTitle","expected":expected,"title":"Next"}),
            )
            .await
    })
    .await
    .expect("title mutation did not settle")
}

fn turn(tool: bool) -> Value {
    json!({"role":"assistant","content":if tool {json!([{"type":"toolCall","id":"call-1","name":"write","arguments":{}}])} else {json!([{"type":"text","text":"Finished"}])},
        "timestamp":20,"stopReason":if tool {"toolUse"} else {"stop"},
        "usage":{"input":3,"output":2,"cacheRead":0,"cacheWrite":0,"totalTokens":5,"cost":{"input":0.1,"output":0.2,"cacheRead":0,"cacheWrite":0,"total":0.3}}})
}

#[tokio::test]
async fn task_finishes_without_observers_and_reopens_durable_completion() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    let accepted = owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    assert_eq!(
        accepted.record.runtime.as_ref().unwrap().pending[0].state,
        "pending"
    );
    assert_eq!(accepted.record.messages.as_array().unwrap().len(), 1);
    // The application task, not a view or snapshot, retains ownership.
    drop(owner);
    host.finished.notified().await;
    assert_eq!(host.durable().runtime.unwrap().runs[0].state, "completed");
    let reopened = Owner::open(host.clone()).await.unwrap();
    assert_eq!(
        reopened.snapshot().await.unwrap().record.messages[3]["content"][0]["text"],
        "Finished"
    );
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn lost_acknowledgement_deduplicates_after_reload_and_rejects_changed_payload() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    owner.settled().await.unwrap();
    let reopened = Owner::open(host.clone()).await.unwrap();
    reopened
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    assert_eq!(host.models.load(Ordering::SeqCst), 2);
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
    assert_eq!(
        reopened
            .submit("action".into(), "Changed".into(), 10)
            .await
            .unwrap_err(),
        "native.ai.conversation.conflict"
    );
}

#[tokio::test]
async fn failed_input_and_tool_intent_saves_prevent_new_effects() {
    for point in ["input", "intent"] {
        let host = Fixture::new();
        host.fail_at(point, false);
        let owner = Owner::open(host.clone()).await.unwrap();
        let submitted = owner.submit("action".into(), "Write it".into(), 10).await;
        if point == "input" {
            assert!(submitted.is_err());
        } else {
            submitted.unwrap();
        }
        assert_eq!(
            owner.settled().await.unwrap().phase,
            Phase::PersistenceFailed
        );
        assert_eq!(host.effects.load(Ordering::SeqCst), 0);
        let models = host.models.load(Ordering::SeqCst);
        owner.retry_persistence().await.unwrap();
        assert_eq!(host.effects.load(Ordering::SeqCst), 0);
        assert_eq!(host.models.load(Ordering::SeqCst), models);
        assert_eq!(host.durable().runtime.unwrap().runs[0].state, "interrupted");
    }
}

#[tokio::test]
async fn result_and_final_save_retries_do_not_repeat_effects_or_generation() {
    for point in ["result", "final"] {
        let host = Fixture::new();
        host.fail_at(point, false);
        let owner = Owner::open(host.clone()).await.unwrap();
        owner
            .submit("action".into(), "Write it".into(), 10)
            .await
            .unwrap();
        assert_eq!(
            owner.settled().await.unwrap().phase,
            Phase::PersistenceFailed
        );
        assert_eq!(host.effects.load(Ordering::SeqCst), 1);
        let models = host.models.load(Ordering::SeqCst);
        let saved = owner.retry_persistence().await.unwrap();
        assert_eq!(host.effects.load(Ordering::SeqCst), 1);
        assert_eq!(host.models.load(Ordering::SeqCst), models);
        assert_eq!(saved.record.messages[2]["details"]["saved"], true);
        let events = saved.record.runtime.unwrap().events;
        let intent = events.iter().find(|e| e.kind == "tool_intent").unwrap();
        let event = events
            .iter()
            .find(|e| e.kind == "tool_execution_end")
            .unwrap();
        assert_eq!(intent.data["toolCallId"], event.data["toolCallId"]);
        assert_eq!(event.data["toolCallId"], "call-1");
        assert_eq!(event.data["result"]["details"]["saved"], true);
        assert_eq!(event.data["result"]["content"][0]["type"], "text");
    }
}

#[tokio::test]
async fn published_write_error_remains_unacknowledged_until_explicit_reflush() {
    let host = Fixture::new();
    host.fail_at("input", true);
    let owner = Owner::open(host.clone()).await.unwrap();
    assert!(
        owner
            .submit("action".into(), "Write it".into(), 10)
            .await
            .is_err()
    );
    let unsaved = owner.snapshot().await.unwrap();
    assert_eq!(unsaved.phase, Phase::PersistenceFailed);
    assert!(unsaved.record.revision < host.durable().revision);
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
    let saved = owner.retry_persistence().await.unwrap();
    assert!(saved.record.revision > unsaved.record.revision);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn terminated_owner_running_state_is_interrupted_without_replay() {
    let host = Fixture::new();
    let mut record = host.durable();
    record.runtime = Some(Default::default());
    record.runtime.as_mut().unwrap().runs.push(Run {
        id: "old".into(),
        state: "running".into(),
        started_at: 1,
        ended_at: None,
        usage: None,
        references: vec![],
    });
    save_record(&host.storage, &record).unwrap();
    let owner = Owner::open(host.clone()).await.unwrap();
    assert_eq!(owner.snapshot().await.unwrap().phase, Phase::Interrupted);
    assert_eq!(host.durable().runtime.unwrap().runs[0].state, "interrupted");
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn an_unfinished_main_request_can_be_continued_after_reopen_but_a_recorded_stop_cannot() {
    for stopped in [false, true] {
        let host = Fixture::new();
        let mut record = host.durable();
        record.messages = json!([{"role":"user","content":"Explain the plan","timestamp":1}]);
        record.runtime.get_or_insert_default().runs.push(Run {
            id: "original".into(),
            state: if stopped { "interrupted" } else { "running" }.into(),
            started_at: 1,
            ended_at: stopped.then_some(2),
            usage: None,
            references: vec![],
        });
        work_started(&mut record, "original", 0, 1, None);
        append_event(
            &mut record,
            "original",
            "model_intent",
            json!({"kind":"main","requestId":"old-request"}),
        );
        if stopped {
            append_event(
                &mut record,
                "original",
                "execution_finished",
                json!({"state":"interrupted","error":null}),
            );
        }
        save_record(&host.storage, &record).unwrap();
        let owner = Owner::open(host.clone()).await.unwrap();
        assert_eq!(owner.snapshot().await.unwrap().phase, Phase::Interrupted);
        assert_eq!(host.models.load(Ordering::SeqCst), 0);
        *host.turns.lock().unwrap() = VecDeque::from([turn(false)]);
        let result = owner
            .apply(
                "continue".into(),
                json!({"version":1,"type":"resumeResponse","runId":"original"}),
            )
            .await;
        if stopped {
            assert_eq!(result.unwrap_err(), "native.ai.turn.inactive");
            assert_eq!(host.models.load(Ordering::SeqCst), 0);
        } else {
            result.unwrap();
            assert_eq!(owner.settled().await.unwrap().phase, Phase::Idle);
            assert_eq!(host.models.load(Ordering::SeqCst), 1);
            assert_eq!(host.durable().messages.as_array().unwrap().len(), 2);
        }
        assert_eq!(host.effects.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn old_session_cannot_publish_model_callback_or_read_snapshot() {
    let host = Fixture::new();
    host.gate.forget_permits(20);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    host.entered.notified().await;
    let before = host.durable();
    host.live.store(false, Ordering::SeqCst);
    host.gate.add_permits(1);
    // Wait for the old application task to finish without authorizing a view.
    loop {
        if owner.state.lock().await.snapshot.phase != Phase::Running {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(owner.snapshot().await.unwrap_err(), "session-inactive");
    assert_eq!(host.durable(), before);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn executor_disconnect_retains_unknown_result_and_never_replays() {
    let host = Fixture::new();
    host.disconnected.store(true, Ordering::SeqCst);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    let finished = owner.settled().await.unwrap();
    assert_eq!(finished.phase, Phase::Interrupted);
    assert_eq!(
        finished.record.messages[2]["details"],
        json!({"outcome":"unknown","executorGeneration":7,"observations":[]})
    );
    assert_eq!(host.models.load(Ordering::SeqCst), 1);
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
    let reopened = Owner::open(host.clone()).await.unwrap();
    reopened
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn draft_edits_are_field_specific_and_do_not_replace_the_transcript() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    owner.settled().await.unwrap();
    let before = host.durable().messages;
    owner.edit_draft("", "Next request".into()).await.unwrap();
    assert!(owner.edit_draft("", "Stale".into()).await.is_err());
    assert_eq!(host.durable().messages, before);
    assert_eq!(owner.snapshot().await.unwrap().record.draft, "Next request");
    assert!(host.durable().draft.is_empty());
}

#[tokio::test]
async fn metadata_save_failure_cannot_release_a_still_draining_tool_or_lose_its_result() {
    let host = Fixture::new();
    host.tool_gate.forget_permits(20);
    host.cleanup_gate.forget_permits(20);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("first".into(), "Write it".into(), 10)
        .await
        .unwrap();
    host.tool_entered.notified().await;
    host.fail_at("other", false);
    assert!(failing_title_checkpoint(&owner).await.is_err());
    host.draining.notified().await;
    assert!(owner.snapshot().await.unwrap().task_active);
    assert!(owner.retry_persistence().await.is_err());
    assert!(
        owner
            .submit("second".into(), "New request".into(), 30)
            .await
            .is_err()
    );
    host.cleanup_gate.add_permits(1);
    let failed = owner.settled().await.unwrap();
    assert!(!failed.task_active);
    assert_eq!(failed.phase, Phase::PersistenceFailed);
    let saved = owner.retry_persistence().await.unwrap();
    assert_eq!(saved.record.messages[2]["details"]["saved"], true);
    assert_eq!(saved.record.draft, "Next");
    assert_eq!(saved.record.runtime.unwrap().runs[0].state, "interrupted");
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
    host.turns.lock().unwrap().push_back(turn(false));
    host.tool_gate.add_permits(20);
    owner
        .submit("second".into(), "New request".into(), 30)
        .await
        .unwrap();
    let second = owner.settled().await.unwrap();
    assert_eq!(second.record.runtime.unwrap().runs[1].state, "completed");
}

#[tokio::test]
async fn retained_stop_does_not_wait_for_admission_and_waits_for_model_drain() {
    let host = Fixture::new();
    host.gate.forget_permits(20);
    host.cleanup_gate.forget_permits(20);
    let owner = Owner::open(host.clone()).await.unwrap();
    assert!(!owner.is_working());
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    host.entered.notified().await;
    assert!(owner.is_working());
    assert_eq!(host.activity_changes.load(Ordering::SeqCst), 1);
    let state = owner.state.lock().await;
    owner.cancel_retained();
    host.draining.notified().await;
    assert!(state.snapshot.task_active);
    drop(state);
    let waiter_owner = owner.clone();
    let waiter = tokio::spawn(async move { waiter_owner.settled().await.unwrap() });
    tokio::task::yield_now().await;
    assert!(!waiter.is_finished());
    host.cleanup_gate.add_permits(1);
    assert_eq!(waiter.await.unwrap().phase, Phase::Interrupted);
    assert!(!owner.is_working());
    assert_eq!(host.activity_changes.load(Ordering::SeqCst), 2);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn every_content_returning_action_rejects_an_invalidated_session_even_when_idle() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    host.live.store(false, Ordering::SeqCst);
    assert!(owner.snapshot().await.is_err());
    assert!(owner.refresh_retained().await.is_err());
    assert!(owner.retry_persistence().await.is_err());
    assert!(owner.edit_draft("", "New".into()).await.is_err());
    assert!(
        owner
            .submit("action".into(), "Write it".into(), 10)
            .await
            .is_err()
    );
    assert!(owner.settled().await.is_err());
    owner.cancel_retained();
    assert!(host.durable().messages.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn unknown_publication_reconciles_exact_running_checkpoint_before_terminal_mutation() {
    let host = Fixture::new();
    host.fail_at("result", true);
    host.lose_readback.store(true, Ordering::SeqCst);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    let failed = owner.settled().await.unwrap();
    assert_eq!(failed.phase, Phase::PersistenceFailed);
    assert!(host.durable().revision > failed.record.revision);
    let saved = owner.retry_persistence().await.unwrap();
    assert_eq!(saved.record.runtime.unwrap().runs[0].state, "interrupted");
    assert_eq!(saved.record.messages[2]["details"]["saved"], true);
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
    assert_eq!(host.models.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn concurrent_completion_waiters_all_observe_terminal_state() {
    let host = Fixture::new();
    host.gate.forget_permits(20);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    host.entered.notified().await;
    let barrier = Arc::new(tokio::sync::Barrier::new(9));
    let mut waiters = Vec::new();
    for _ in 0..8 {
        let owner = owner.clone();
        let barrier = barrier.clone();
        waiters.push(tokio::spawn(async move {
            barrier.wait().await;
            owner.settled().await.unwrap()
        }));
    }
    barrier.wait().await;
    host.gate.add_permits(20);
    for waiter in waiters {
        assert_eq!(waiter.await.unwrap().phase, Phase::Idle);
    }
    let run = host.durable().runtime.unwrap().runs.remove(0);
    assert_eq!(run.started_at, 10);
    assert_eq!(run.ended_at, Some(20));
}

#[tokio::test]
async fn completed_native_text_and_tool_history_can_continue_without_losing_messages() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("first".into(), "Write it".into(), 10)
        .await
        .unwrap();
    owner.settled().await.unwrap();
    host.turns.lock().unwrap().push_back(turn(false));
    let reopened = Owner::open(host.clone()).await.unwrap();
    reopened
        .submit("second".into(), "Explain it".into(), 30)
        .await
        .unwrap();
    reopened.settled().await.unwrap();
    let snapshot = reopened.snapshot().await.unwrap();
    let reply = snapshot.reply_entry_id.unwrap();
    assert_eq!(Some(&reply), snapshot.message_entry_ids.last());
    assert_eq!(snapshot.retained_run_id.as_deref(), Some("first"));
    let first = owner.snapshot().await.unwrap().reply_entry_id.unwrap();
    host.storage
        .mark_reply_read(&host.conversation, &first)
        .unwrap();
    assert!(
        host.storage
            .read_replies(vec![reply.clone()])
            .unwrap()
            .is_empty()
    );
    host.storage
        .mark_reply_read(&host.conversation, &reply)
        .unwrap();
    let restored = Owner::open(host.clone())
        .await
        .unwrap()
        .snapshot()
        .await
        .unwrap();
    assert_eq!(restored.reply_entry_id.as_ref(), Some(&reply));
    assert_eq!(
        host.storage.read_replies(vec![reply.clone()]).unwrap(),
        [reply]
    );
    let durable = host.durable();
    assert_eq!(durable.messages.as_array().unwrap().len(), 6);
    assert_eq!(durable.messages[2]["toolCallId"], "call-1");
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
}

fn install_received_turn(host: &Fixture) -> u64 {
    let chat = host
        .storage
        .read_conversation_metadata(&host.conversation)
        .unwrap()
        .unwrap();
    let entries = [
        HistoryEntry::new(
            "peer-question",
            chat.selected_entry_id,
            "message",
            json!({
                "message":{"role":"user","timestamp":21,"content":"When should I water the seedlings?"}
            }),
        ),
        HistoryEntry::new(
            "peer-answer",
            Some("peer-question".into()),
            "message",
            json!({"message":turn(false)}),
        ),
        HistoryEntry::new(
            "peer-run",
            Some("peer-answer".into()),
            "run",
            json!({
                "id":"peer","state":"running","startedAt":21,"endedAt":null,"references":[]
            }),
        ),
    ];
    host.storage
        .append_conversation_entries(
            &host.conversation,
            chat.revision,
            &entries,
            Some("peer-run"),
        )
        .unwrap()
        .revision
}

#[tokio::test]
async fn an_older_hexadecimal_fork_can_pause_existing_development() {
    let host = Fixture::in_conversation(&"a".repeat(64));
    let file = host
        .root
        .path()
        .join(".situate/conversations")
        .join(&host.conversation)
        .join("metadata.json");
    let mut metadata: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    metadata["development"] = json!({"version":2});
    std::fs::write(&file, serde_json::to_vec(&metadata).unwrap()).unwrap();
    let owner = Owner::open(host.clone()).await.unwrap();
    let paused = owner
        .apply(
            "pause".into(),
            json!({"version":1,"type":"setDevelopmentMode","enabled":false}),
        )
        .await
        .unwrap();
    assert!(paused.record.development.is_none());
    let reopened = Owner::open(host).await.unwrap();
    assert!(
        reopened
            .snapshot()
            .await
            .unwrap()
            .record
            .development
            .is_none()
    );
}

fn full_draft(reserve: usize) -> (Arc<Fixture>, String) {
    let host = Fixture::in_conversation("00000000-0000-4000-8000-000000000001");
    let mut metadata = host
        .storage
        .read_conversation_metadata(&host.conversation)
        .unwrap()
        .unwrap();
    metadata.legacy_draft = Some(json!({"text":"","attachments":[],"references":[]}));
    let input = "a".repeat(65536 - serde_json::to_vec(&metadata).unwrap().len() - reserve);
    metadata.legacy_draft.as_mut().unwrap()["text"] = json!(input);
    host.storage
        .update_conversation_metadata(&metadata, metadata.revision)
        .unwrap();
    (host, input)
}

#[tokio::test]
async fn retrying_an_already_saved_full_draft_leaves_it_editable() {
    let (host, input) = full_draft(0);
    let owner = Owner::open(host.clone()).await.unwrap();
    let before = host.durable();
    let saved = owner
        .apply(
            "retry".into(),
            json!({"version":1,"type":"retryPersistence"}),
        )
        .await
        .unwrap();
    assert_eq!(saved.record.revision, before.revision);
    assert_eq!(saved.record.draft, input);
    owner
        .apply(
            "edit".into(),
            json!({"version":1,"type":"draft","expected":{"text":input},"input":{"text":"Short"}}),
        )
        .await
        .unwrap();
    assert_eq!(host.durable().draft, "Short");
}

#[tokio::test]
async fn a_rejected_rename_leaves_a_full_draft_editable_and_history_unchanged() {
    for reserve in [0, 100] {
        let (host, input) = full_draft(reserve);
        let owner = Owner::open(host.clone()).await.unwrap();
        let rename =
            json!({"version":1,"type":"renameTitle","expected":"Chat","title":"X".repeat(200)});
        let history = host
            .root
            .path()
            .join(".situate/conversations")
            .join(&host.conversation)
            .join("history.jsonl");
        let before = std::fs::read(&history).unwrap();
        assert_eq!(
            owner
                .apply("rename".into(), rename.clone())
                .await
                .err()
                .as_deref(),
            Some("native.ai.conversation.tooLargeToSave")
        );
        assert_eq!(std::fs::read(&history).unwrap(), before);
        let snapshot = owner.snapshot().await.unwrap();
        assert_eq!(snapshot.record.title, "Chat");
        assert_eq!(snapshot.record.draft, input);
        owner.apply("shorten".into(),json!({"version":1,"type":"draft","expected":{"text":input},"input":{"text":"Short"}})).await.unwrap();
        owner.apply("rename".into(), rename).await.unwrap();
        let stored = host.durable();
        assert_eq!(stored.draft, "Short");
        assert_eq!(stored.title, "X".repeat(200));
    }
}

#[tokio::test]
async fn a_full_draft_is_retired_in_the_same_checkpoint_as_its_submission() {
    let (host, input) = full_draft(0);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("send".into(), input.clone(), 10)
        .await
        .unwrap();
    owner.settled().await.unwrap();
    drop(owner);
    let reopened = Owner::open(host).await.unwrap().snapshot().await.unwrap();
    assert!(reopened.record.draft.is_empty());
    assert_eq!(reopened.record.messages[0]["content"], input);
}

#[tokio::test]
async fn a_large_first_input_round_trips_in_history_without_a_metadata_draft() {
    let host = Fixture::new();
    let profile = tempfile::tempdir().unwrap();
    let _device =
        situate_core::ai_storage::ConversationDevice::prepare(host.root.path(), profile.path())
            .unwrap();
    let owner = Owner::open(host.clone()).await.unwrap();
    let text = "a".repeat(70 * 1024);
    owner
        .apply(
            "write".into(),
            json!({"version":1,"type":"draft","expected":{"text":""},"input":{"text":text},"retain":true}),
        )
        .await
        .unwrap();
    assert!(owner.snapshot().await.unwrap().draft_too_large);
    owner.submit("send".into(), text.clone(), 10).await.unwrap();
    assert!(!owner.settled().await.unwrap().draft_too_large);
    drop(owner);
    let reopened = Owner::open(host.clone())
        .await
        .unwrap()
        .snapshot()
        .await
        .unwrap();
    assert!(reopened.record.draft.is_empty());
    assert_eq!(reopened.record.messages[0]["content"], text);
    situate_core::sync_portable_conversations::capture_stream(
        &host.storage,
        std::io::sink(),
        1 << 22,
    )
    .unwrap();
}

#[tokio::test]
async fn oversized_draft_recovery_keeps_the_input_and_a_portable_chat() {
    for text in ["a".repeat(70 * 1024), "\"".repeat(34 * 1024)] {
        let host = Fixture::new();
        let owner = Owner::open(host.clone()).await.unwrap();
        owner.edit_draft("", text.clone()).await.unwrap();
        assert_eq!(
            owner.checkpoint_retained_draft().await.unwrap_err(),
            "native.ai.conversation.tooLargeToSave"
        );
        assert!(owner.snapshot().await.unwrap().draft_too_large);
        assert_eq!(owner.snapshot().await.unwrap().record.draft, text);
        assert!(host.durable().draft.is_empty());
        owner.apply("shorten".into(),json!({"version":1,"type":"draft","expected":{"text":text},"input":{"text":"Short"}})).await.unwrap();
        assert_eq!(host.durable().draft, "Short");
        assert!(!owner.checkpoint_retained_draft().await.unwrap());
    }
}

#[tokio::test]
async fn a_cancelled_first_submission_can_be_shortened_and_reopened() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    let large = "a".repeat(70 * 1024);
    let result=owner.apply("cancel".into(),json!({"version":1,"type":"draft","expected":{"text":""},"input":{"text":large},"retain":true})).await.unwrap();
    assert!(result.draft_too_large);
    let saved = owner
        .apply(
            "shorten".into(),
            json!({"version":1,"type":"draft","expected":{"text":large},"input":{"text":"Short"}}),
        )
        .await
        .unwrap();
    assert!(!saved.draft_too_large);
    drop(owner);
    assert_eq!(host.durable().draft, "Short");
}

#[tokio::test]
async fn repeated_draft_preservation_on_two_devices_produces_one_identity() {
    let mut ids = Vec::new();
    for _ in 0..2 {
        let host = Fixture::new();
        let owner = Owner::open(host.clone()).await.unwrap();
        owner.edit_draft("", "Shared".into()).await.unwrap();
        owner.checkpoint_retained_draft().await.unwrap();
        owner.apply("write".into(),json!({"version":1,"type":"draft","expected":{"text":"Shared"},"input":{"text":"Local"},"preserveExpected":true})).await.unwrap();
        assert_eq!(host.durable().draft, "Local");
        assert_eq!(
            host.storage
                .list_conversations_for_navigation()
                .unwrap()
                .len(),
            2
        );
        for _ in 0..2 {
            host.preserve_draft(json!({"text":"Shared","attachments":[],"references":[]}))
                .await
                .unwrap();
        }
        let copies = host
            .storage
            .list_conversations_for_navigation()
            .unwrap()
            .into_iter()
            .filter(|chat| chat.id != "chat")
            .collect::<Vec<_>>();
        assert_eq!(copies.len(), 1);
        ids.push(copies[0].id.clone());
    }
    assert_eq!(ids[0], ids[1]);
}

#[tokio::test]
async fn a_renamed_draft_copy_does_not_block_the_next_save_or_lose_its_title() {
    let host = Fixture::new();
    let profile = tempfile::tempdir().unwrap();
    let _device =
        situate_core::ai_storage::ConversationDevice::prepare(host.root.path(), profile.path())
            .unwrap();
    let owner = Owner::open(host.clone()).await.unwrap();
    let incoming = json!({"text":"Shared","attachments":[],"references":[]});
    owner.edit_draft("", "Shared".into()).await.unwrap();
    owner.checkpoint_retained_draft().await.unwrap();
    let id = host
        .storage
        .preserve_conversation_draft("chat", incoming.clone())
        .unwrap();
    let mut copy = host
        .storage
        .read_conversation_metadata(&id)
        .unwrap()
        .unwrap();
    copy.title = "Keep this title".into();
    let edited = host
        .storage
        .update_conversation_metadata(&copy, copy.revision)
        .unwrap();
    owner.apply("write".into(),json!({"version":1,"type":"draft","expected":incoming,"input":{"text":"New local edit"},"preserveExpected":true})).await.unwrap();
    assert_eq!(host.durable().draft, "New local edit");
    assert_eq!(
        host.storage
            .read_conversation_metadata(&id)
            .unwrap()
            .unwrap(),
        edited
    );
    assert_eq!(
        host.storage
            .list_conversations_for_navigation()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn a_repeated_draft_survives_an_edit_to_its_previous_copy() {
    let host = Fixture::new();
    let profile = tempfile::tempdir().unwrap();
    let _device =
        situate_core::ai_storage::ConversationDevice::prepare(host.root.path(), profile.path())
            .unwrap();
    let owner = Owner::open(host.clone()).await.unwrap();
    let incoming = json!({"text":"Shared","attachments":[],"references":[]});
    owner.edit_draft("", "Shared".into()).await.unwrap();
    owner.checkpoint_retained_draft().await.unwrap();
    let preserve = || {
        host.storage
            .preserve_conversation_draft("chat", incoming.clone())
            .unwrap()
    };
    let id = preserve();
    let mut copy = host
        .storage
        .read_conversation_metadata(&id)
        .unwrap()
        .unwrap();
    copy.legacy_draft.as_mut().unwrap()["text"] = json!("Edited copy");
    host.storage
        .update_conversation_metadata(&copy, copy.revision)
        .unwrap();
    owner.apply("write".into(), json!({"version":1,"type":"draft","expected":incoming,"input":{"text":"Local"},"preserveExpected":true})).await.unwrap();
    assert_eq!(host.durable().draft, "Local");
    let drafts = || {
        host.storage
            .list_conversations_for_navigation()
            .unwrap()
            .into_iter()
            .map(|chat| {
                host.storage
                    .read_conversation(&chat.id)
                    .unwrap()
                    .unwrap()
                    .draft
            })
            .collect::<Vec<_>>()
    };
    let mut saved = drafts();
    saved.sort();
    assert_eq!(saved, ["Edited copy", "Local", "Shared"]);
    let repeated = preserve();
    assert_eq!(preserve(), repeated);
    assert_eq!(drafts().len(), 3);
    host.storage.delete_conversation(&repeated).unwrap();
    let recovered = preserve();
    assert_ne!(recovered, repeated);
    assert_eq!(preserve(), recovered);
    assert!(host.storage.read_conversation(&repeated).unwrap().is_none());
    assert_eq!(
        host.storage
            .read_conversation(&recovered)
            .unwrap()
            .unwrap()
            .draft,
        "Shared"
    );
    assert_eq!(drafts().len(), 3);
}

#[tokio::test]
async fn both_drafts_reopen_after_an_incoming_save_over_a_local_memory_edit() {
    recover_competing_drafts(None).await;
}

#[tokio::test]
async fn saving_competing_drafts_blocks_close_until_an_explicit_retry_succeeds() {
    for point in ["copy", "draft"] {
        for published in [false, true] {
            recover_competing_drafts(Some((point, published))).await;
        }
    }
}

async fn recover_competing_drafts(failure: Option<(&'static str, bool)>) {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    owner.edit_draft("", "Local edit".into()).await.unwrap();
    assert!(host.durable().draft.is_empty());
    let mut incoming = host
        .storage
        .read_conversation_metadata("chat")
        .unwrap()
        .unwrap();
    incoming.legacy_draft = Some(json!({"text":"Remote edit","attachments":[],"references":[]}));
    host.storage
        .update_conversation_metadata(&incoming, incoming.revision)
        .unwrap();
    if let Some((point, published)) = failure {
        host.fail_at(point, published);
        assert!(owner.refresh_retained().await.is_err());
        assert_eq!(
            owner.quiescence().await.status,
            Quiescence::PersistenceFailed
        );
        assert_eq!(owner.snapshot().await.unwrap().record.draft, "Local edit");
        host.fail_at(point, false);
        assert!(owner.retry_persistence().await.is_err());
        assert_eq!(
            owner.quiescence().await.status,
            Quiescence::PersistenceFailed
        );
        owner
            .apply(
                "retry".into(),
                json!({"version":1,"type":"retryPersistence"}),
            )
            .await
            .unwrap();
        assert_eq!(owner.quiescence().await.status, Quiescence::Idle);
    } else {
        owner.refresh_retained().await.unwrap();
    }
    owner.refresh_retained().await.unwrap();
    drop(owner);
    let reopened = Owner::open(host.clone()).await.unwrap();
    assert_eq!(
        reopened.snapshot().await.unwrap().record.draft,
        "Local edit"
    );
    let chats = host.storage.list_conversations_for_navigation().unwrap();
    assert_eq!(chats.len(), 2);
    let copy = chats.iter().find(|chat| chat.id != "chat").unwrap();
    assert_eq!(
        host.storage
            .read_conversation(&copy.id)
            .unwrap()
            .unwrap()
            .draft,
        "Remote edit"
    );
}

#[tokio::test]
async fn an_incoming_draft_survives_shortening_an_oversized_local_edit() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    owner.edit_draft("", "Shared".into()).await.unwrap();
    assert!(owner.checkpoint_retained_draft().await.unwrap());
    let oversized = "a".repeat(70 * 1024);
    owner.apply("edit".into(),json!({"version":1,"type":"draft","expected":{"text":"Shared"},"input":{"text":oversized}})).await.unwrap();
    let mut incoming = host
        .storage
        .read_conversation_metadata("chat")
        .unwrap()
        .unwrap();
    incoming.legacy_draft.as_mut().unwrap()["text"] = json!("Remote edit");
    host.storage
        .update_conversation_metadata(&incoming, incoming.revision)
        .unwrap();
    owner.refresh_retained().await.unwrap();
    owner.refresh_retained().await.unwrap();
    assert!(owner.snapshot().await.unwrap().draft_too_large);
    owner.apply("shorten".into(),json!({"version":1,"type":"draft","expected":{"text":oversized},"input":{"text":"Local edit"}})).await.unwrap();
    drop(owner);
    assert_eq!(host.durable().draft, "Local edit");
    let other = host
        .storage
        .list_conversations_for_navigation()
        .unwrap()
        .into_iter()
        .filter(|chat| chat.id != "chat")
        .collect::<Vec<_>>();
    assert_eq!(other.len(), 1);
    assert_eq!(
        host.storage
            .read_conversation(&other[0].id)
            .unwrap()
            .unwrap()
            .draft,
        "Remote edit"
    );
}

#[tokio::test]
async fn editing_a_version_three_draft_preserves_unrecognized_fields_on_reopen() {
    let host = Fixture::new();
    let mut metadata = host
        .storage
        .read_conversation_metadata("chat")
        .unwrap()
        .unwrap();
    assert_eq!(metadata.version, 3);
    let additional = json!({"selected":["one","two"],"version":2});
    metadata.legacy_draft = Some(json!({
        "text":"Before", "attachments":[], "references":[], "otherClient": additional
    }));
    host.storage
        .update_conversation_metadata(&metadata, metadata.revision)
        .unwrap();
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .apply(
            "edit".into(),
            json!({
                "version":1,"type":"draft","expected":{"text":"Before"},"input":{"text":"After"}
            }),
        )
        .await
        .unwrap();
    drop(owner);
    let reopened = Owner::open(host.clone()).await.unwrap();
    assert_eq!(reopened.snapshot().await.unwrap().record.draft, "After");
    let stored = host
        .storage
        .read_conversation_metadata("chat")
        .unwrap()
        .unwrap();
    assert_eq!(stored.legacy_draft.unwrap()["otherClient"], additional);
}

#[tokio::test]
async fn a_retained_draft_stays_edited_or_empty_after_reopening() {
    for value in ["Revised", ""] {
        let host = Fixture::new();
        let owner = Owner::open(host.clone()).await.unwrap();
        owner.edit_draft("", "Keep this".into()).await.unwrap();
        owner.checkpoint_retained_draft().await.unwrap();
        owner.apply("edit".into(),json!({"version":1,"type":"draft","expected":{"text":"Keep this"},"input":{"text":value}})).await.unwrap();
        drop(owner);
        let reopened = Owner::open(host).await.unwrap();
        assert_eq!(reopened.snapshot().await.unwrap().record.draft, value);
    }
}

#[tokio::test]
async fn a_retained_draft_reopens_before_preserving_a_deleted_chat() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    owner.edit_draft("", "Keep this".into()).await.unwrap();
    assert!(owner.checkpoint_retained_draft().await.unwrap());
    assert!(!owner.checkpoint_retained_draft().await.unwrap());
    drop(owner);
    let reopened = Fixture::at_root(Arc::try_unwrap(host).ok().unwrap().root, "chat");
    let owner = Owner::open(reopened).await.unwrap();
    assert_eq!(owner.snapshot().await.unwrap().record.draft, "Keep this");
    assert_eq!(owner.has_unsent_input(), Some(false));
}

#[cfg(any(target_vendor = "apple", windows))]
#[tokio::test]
async fn a_recovered_draft_can_sync_before_and_after_submission() {
    use situate_core::sync_portable_conversations::{
        ChatTrees, capture_stream, reconstruct_stream,
    };
    const LIMIT: u64 = 1 << 20;
    let host = Fixture::new();
    let peer = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let stage = |host: &Fixture| {
        let mut bytes = Vec::new();
        capture_stream(&host.storage, &mut bytes, LIMIT).unwrap();
        let digest = ChatTrees::default()
            .git_snapshot(&host.storage, LIMIT)
            .unwrap()
            .stream_digest()
            .unwrap();
        (
            reconstruct_stream(bytes.as_slice(), scratch.path(), LIMIT).unwrap(),
            digest,
        )
    };
    let transfer = |host: &Fixture, peer: &Fixture| {
        let (before, left) = stage(peer);
        let (after, right) = stage(host);
        after
            .plan_live_change(&before, left, right, LIMIT)
            .unwrap()
            .expect("receive the next change")
            .install(&peer.storage)
            .unwrap();
    };
    host.storage
        .create_conversation_with_draft(
            "recovered",
            "",
            "Keep this".into(),
            Default::default(),
            None,
            false,
        )
        .unwrap();
    transfer(&host, &peer);
    assert_eq!(
        peer.storage
            .read_conversation("recovered")
            .unwrap()
            .unwrap()
            .draft,
        "Keep this"
    );
    let host = Fixture::at_root(Arc::try_unwrap(host).ok().unwrap().root, "recovered");
    *host.turns.lock().unwrap() = VecDeque::from([turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner.apply("change".into(),json!({"version":1,"type":"draft","expected":{"text":"Keep this"},"input":{"text":"Edited"}})).await.unwrap();
    owner
        .apply(
            "rename".into(),
            json!({"version":1,"type":"renameTitle","expected":"","title":"Notes"}),
        )
        .await
        .unwrap();
    transfer(&host, &peer);
    let received = peer
        .storage
        .read_conversation("recovered")
        .unwrap()
        .unwrap();
    assert_eq!(received.draft, "Edited");
    assert_eq!(received.title, "Notes");
    let peer = Fixture::at_root(Arc::try_unwrap(peer).ok().unwrap().root, "recovered");
    let editor = Owner::open(peer.clone()).await.unwrap();
    owner
        .submit("submit".into(), "Edited".into(), 1)
        .await
        .unwrap();
    owner.settled().await.unwrap();
    assert!(host.durable().draft.is_empty());
    transfer(&host, &peer);
    let received = peer
        .storage
        .read_conversation("recovered")
        .unwrap()
        .unwrap();
    assert!(received.draft.is_empty());
    assert_eq!(received.messages, host.durable().messages);
    editor.refresh_retained().await.unwrap();
    editor.apply("local-edit".into(), json!({"version":1,"type":"draft","expected":{"text":""},"input":{"text":"Still editing"},"retain":true})).await.unwrap();
    drop(editor);
    let reopened = Owner::open(peer).await.unwrap();
    let state = reopened.snapshot().await.unwrap();
    assert_eq!(state.record.draft, "Still editing");
    assert_eq!(state.record.messages, received.messages);
}

#[tokio::test]
async fn an_unsent_input_needs_the_retained_chat_even_without_a_portable_edit() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    let revision = host.durable().revision;
    assert_eq!(owner.has_unsent_input(), Some(false));
    let empty = json!({"text":"","attachments":[],"references":[]});
    let draft = json!({"text":"Keep this","attachments":[],"references":[]});
    owner
        .apply(
            "write".into(),
            json!({"version":1,"type":"draft","expected":empty,"input":draft}),
        )
        .await
        .unwrap();
    assert_eq!(host.durable().revision, revision);
    assert_eq!(owner.has_unsent_input(), Some(true));
    owner
        .apply(
            "clear".into(),
            json!({"version":1,"type":"draft","expected":draft,"input":empty}),
        )
        .await
        .unwrap();
    assert_eq!(owner.has_unsent_input(), Some(false));
}

#[tokio::test]
async fn retained_history_refresh_follows_an_origin_relink_without_a_new_revision() {
    let host = Fixture::in_conversation("00000000-0000-4000-8000-000000000001");
    let file = host
        .root
        .path()
        .join(".situate/conversations")
        .join(&host.conversation)
        .join("metadata.json");
    let mut metadata: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    metadata["development"] =
        json!({"version":2,"pluginId":"sample","originConversationId":"origin"});
    std::fs::write(&file, serde_json::to_vec(&metadata).unwrap()).unwrap();
    let owner = Owner::open(host.clone()).await.unwrap();
    owner.edit_draft("", "Keep my input".into()).await.unwrap();
    owner
        .apply(
            "rename".into(),
            json!({"version":1,"type":"renameTitle","expected":"Chat","title":"Notes"}),
        )
        .await
        .unwrap();
    metadata = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    metadata["development"]["originConversationId"] = json!("preserved");
    std::fs::write(&file, serde_json::to_vec(&metadata).unwrap()).unwrap();
    owner.refresh_retained().await.unwrap();
    let record = owner.snapshot().await.unwrap().record;
    assert_eq!(record.draft, "Keep my input");
    assert_eq!(record.title, "Notes");
    assert_eq!(
        record
            .development
            .unwrap()
            .origin_conversation_id
            .as_deref(),
        Some("preserved")
    );
    owner
        .apply(
            "pause".into(),
            json!({"version":1,"type":"setDevelopmentMode","enabled":false}),
        )
        .await
        .unwrap();
    let stored = host
        .storage
        .read_conversation_metadata(&host.conversation)
        .unwrap()
        .unwrap();
    assert!(stored.active_development().is_none());
    assert_eq!(
        stored
            .development
            .unwrap()
            .origin_conversation_id
            .as_deref(),
        Some("preserved")
    );
}

#[tokio::test]
async fn retained_history_refresh_updates_the_existing_subscription_and_keeps_the_local_draft() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    owner.edit_draft("", "A local draft".into()).await.unwrap();
    let (old, mut updates) = owner.subscribe().await.unwrap();
    let revision = install_received_turn(&host);
    assert!(old.record.revision < revision);

    owner.refresh_retained().await.unwrap();
    let Update::Snapshot { position, snapshot } =
        tokio::time::timeout(std::time::Duration::from_secs(2), updates.recv())
            .await
            .unwrap()
            .unwrap()
    else {
        panic!("expected a conversation snapshot")
    };
    assert_eq!(position, old.position + 1);
    assert_eq!(snapshot.record.revision, revision);
    assert_eq!(
        snapshot.record.messages[0]["content"],
        "When should I water the seedlings?"
    );
    assert_eq!(
        snapshot.record.messages[1]["content"][0]["text"],
        "Finished"
    );
    assert_eq!(snapshot.record.draft, "A local draft");
    assert_eq!(snapshot.phase, Phase::Interrupted);
    assert!(!snapshot.task_active);
    let stored = host.durable();
    assert_eq!(stored.revision, revision);
    assert!(stored.draft.is_empty());
    assert_eq!(stored.runtime.unwrap().runs[0].state, "running");
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
    owner.refresh_retained().await.unwrap();
    assert_eq!(owner.snapshot().await.unwrap().position, position);

    let completed = HistoryEntry::new(
        "peer-done",
        Some("peer-run".into()),
        "run",
        json!({"id":"peer","state":"completed","startedAt":21,"endedAt":22,"references":[]}),
    );
    host.storage
        .append_conversation_entries(
            &host.conversation,
            revision,
            &[completed],
            Some("peer-done"),
        )
        .unwrap();
    owner.refresh_retained().await.unwrap();
    let snapshot = owner.snapshot().await.unwrap();
    assert_eq!(snapshot.phase, Phase::Idle);
    assert_eq!(snapshot.retained_run_id.as_deref(), Some("peer"));
    assert_eq!(snapshot.record.draft, "A local draft");
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn retained_history_refresh_does_not_discard_a_failed_local_checkpoint() {
    let host = Fixture::new();
    host.fail_at("input", false);
    let owner = Owner::open(host.clone()).await.unwrap();
    assert!(
        owner
            .submit("local".into(), "Retain my message".into(), 10)
            .await
            .is_err()
    );
    let failed = owner.snapshot().await.unwrap();
    assert_eq!(failed.phase, Phase::PersistenceFailed);
    assert!(install_received_turn(&host) > failed.record.revision);

    owner.refresh_retained().await.unwrap();
    let retained = owner.snapshot().await.unwrap();
    assert_eq!(retained.phase, Phase::PersistenceFailed);
    assert_eq!(retained.position, failed.position);
    assert_eq!(retained.record.messages, failed.record.messages);
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn synchronized_tool_history_reopens_without_replay_and_survives_the_next_request() {
    use situate_core::ai_storage::ConversationDevice;
    use situate_core::sync_portable_conversations::{capture_stream, reconstruct_stream};

    let source = Fixture::new();
    let profile = tempfile::tempdir().unwrap();
    let _sender = ConversationDevice::prepare(source.root.path(), profile.path()).unwrap();
    let owner = Owner::open(source.clone()).await.unwrap();
    owner
        .submit("first".into(), "Write it".into(), 10)
        .await
        .unwrap();
    assert_eq!(owner.settled().await.unwrap().phase, Phase::Idle);
    assert_eq!(source.effects.load(Ordering::SeqCst), 1);
    let original = source.durable();
    let mut wire = vec![];
    capture_stream(&source.storage, &mut wire, 64 << 10).unwrap();
    let root = tempfile::tempdir().unwrap();
    let stage = reconstruct_stream(wire.as_slice(), root.path(), 64 << 10).unwrap();
    std::fs::create_dir(root.path().join(".situate")).unwrap();
    std::fs::rename(
        stage.path().join("conversations"),
        root.path().join(".situate/conversations"),
    )
    .unwrap();

    let destination = Fixture::at_root(root, "chat");
    let other_profile = tempfile::tempdir().unwrap();
    let _receiver =
        ConversationDevice::prepare(destination.root.path(), other_profile.path()).unwrap();
    *destination.turns.lock().unwrap() = VecDeque::from([turn(false)]);
    let reopened = Owner::open(destination.clone()).await.unwrap();
    let snapshot = reopened.snapshot().await.unwrap();
    assert_eq!(snapshot.phase, Phase::Idle);
    assert_eq!(destination.models.load(Ordering::SeqCst), 0);
    assert_eq!(destination.effects.load(Ordering::SeqCst), 0);
    assert_eq!(
        snapshot.record.messages[2]["content"],
        original.messages[2]["content"]
    );
    assert_eq!(snapshot.record.messages[2]["toolCallId"], "call-1");
    assert_eq!(
        snapshot.record.messages[1]["content"][0]["arguments"],
        json!({})
    );

    reopened
        .submit("second".into(), "Explain it".into(), 30)
        .await
        .unwrap();
    assert_eq!(reopened.settled().await.unwrap().phase, Phase::Idle);
    assert_eq!(destination.models.load(Ordering::SeqCst), 1);
    assert_eq!(destination.effects.load(Ordering::SeqCst), 0);
    let record = destination.durable();
    assert_eq!(record.messages.as_array().unwrap().len(), 6);
    assert_eq!(record.messages[4]["content"], "Explain it");
    let requests = destination.model_inputs.lock().unwrap();
    assert!(
        requests[0]
            .iter()
            .any(|message| message["role"] == "toolResult"
                && message["toolCallId"] == "call-1"
                && message["content"] == original.messages[2]["content"])
    );
}

#[tokio::test]
async fn consecutive_uncertain_publications_preserve_the_same_append_identity() {
    let host = Fixture::new();
    host.fail_at("input", true);
    let owner = Owner::open(host.clone()).await.unwrap();
    assert!(
        owner
            .submit("action".into(), "Write it".into(), 10)
            .await
            .is_err()
    );
    host.fail_at("input", true);
    host.lose_readback.store(true, Ordering::SeqCst);
    assert!(owner.retry_persistence().await.is_err());
    let published = host.durable();
    assert_eq!(published.revision, 1);
    let recovered = owner.retry_persistence().await.unwrap();
    assert!(recovered.record.revision > published.revision);
    assert_eq!(
        recovered.record.runtime.unwrap().runs[0].state,
        "interrupted"
    );
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn stop_during_input_admission_cancels_the_new_token_before_any_effect() {
    let host = Fixture::new();
    host.input_save_gate.forget_permits(20);
    let owner = Owner::open(host.clone()).await.unwrap();
    let submitting = owner.clone();
    let submission = tokio::spawn(async move {
        submitting
            .submit("action".into(), "Write it".into(), 10)
            .await
    });
    host.input_save_entered.notified().await;
    owner.cancel_retained();
    host.input_save_gate.add_permits(1);
    submission.await.unwrap().unwrap();
    assert_eq!(owner.settled().await.unwrap().phase, Phase::Interrupted);
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn live_tool_context_preserves_empty_content_boundaries_errors_and_structure() {
    for content in [
        vec![],
        vec![
            json!({"type":"text","text":"First"}),
            json!({"type":"text","text":"Second"}),
        ],
    ] {
        for is_error in [false, true] {
            let host = Fixture::new();
            *host.tool_output.lock().unwrap() = Some(ToolResult {
                content: content.clone(),
                details: json!({}),
                is_error,
                structured_content: Some(json!({"value":[1,true]})),
            });
            let owner = Owner::open(host.clone()).await.unwrap();
            owner
                .submit("action".into(), "Write it".into(), 10)
                .await
                .unwrap();
            assert_eq!(owner.settled().await.unwrap().phase, Phase::Idle);
            let retained = host.durable();
            assert_eq!(retained.messages[2]["content"], json!(content));
            assert_eq!(
                retained.messages[2]["structuredContent"],
                json!({"value":[1,true]})
            );
            let inputs = host.model_inputs.lock().unwrap();
            let live = inputs[1]
                .iter()
                .find(|m| m["role"] == "toolResult")
                .unwrap();
            assert_eq!(live, &retained.messages[2]);
            assert_eq!(live["isError"], is_error);
        }
    }
}

#[tokio::test]
async fn image_tool_output_is_retained_and_sent_without_fabricated_text() {
    let host = Fixture::new();
    *host.tool_output.lock().unwrap() = Some(ToolResult {
        content: vec![json!({"type":"image","data":"iVBORw0KGgo=","mimeType":"image/png"})],
        details: json!({"saved":true}),
        structured_content: None,
        is_error: false,
    });
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    let finished = owner.settled().await.unwrap();
    assert_eq!(finished.phase, Phase::Idle);
    assert_eq!(finished.record.messages[2]["content"][0]["type"], "image");
    let inputs = host.model_inputs.lock().unwrap();
    let result = inputs[1]
        .iter()
        .find(|message| message["role"] == "toolResult")
        .unwrap();
    assert_eq!(
        result["content"],
        json!([{"type":"image","data":"iVBORw0KGgo=","mimeType":"image/png"}])
    );
    assert_eq!(host.models.load(Ordering::SeqCst), 2);
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn dropping_submission_acknowledgement_does_not_drop_accepted_work() {
    let host = Fixture::new();
    host.input_save_gate.forget_permits(20);
    let owner = Owner::open(host.clone()).await.unwrap();
    let mut submission = Box::pin(owner.submit("action".into(), "Write it".into(), 10));
    std::future::poll_fn(|context| {
        assert!(submission.as_mut().poll(context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    host.input_save_entered.notified().await;
    drop(submission);
    host.input_save_gate.add_permits(1);
    tokio::time::timeout(std::time::Duration::from_secs(5), host.finished.notified())
        .await
        .expect("accepted work must finish without its caller");
    let settled = owner.settled().await.unwrap();
    assert_eq!(settled.phase, Phase::Idle);
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    assert_eq!(host.models.load(Ordering::SeqCst), 2);
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
    assert_eq!(host.durable().runtime.unwrap().runs.len(), 1);
}

#[tokio::test]
async fn stop_while_submission_waits_for_mutation_lock_prevents_dispatch() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    let state = owner.state.lock().await;
    let mut submission = Box::pin(owner.submit("action".into(), "Write it".into(), 10));
    std::future::poll_fn(|context| {
        assert!(submission.as_mut().poll(context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    owner.cancel_retained();
    drop(state);
    submission.await.unwrap();
    assert_eq!(owner.settled().await.unwrap().phase, Phase::Interrupted);
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn panic_retrying_an_older_checkpoint_preserves_later_observed_results() {
    let host = Fixture::new();
    host.tool_gate.forget_permits(20);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    host.tool_entered.notified().await;
    host.fail_at("other", false);
    assert!(failing_title_checkpoint(&owner).await.is_err());
    owner.settled().await.unwrap();
    *host.panic_at.lock().unwrap() = Some("other");
    assert!(owner.retry_persistence().await.is_err());
    let failed = owner.snapshot().await.unwrap();
    assert_eq!(failed.record.messages[2]["details"]["saved"], true);
    let saved = owner.retry_persistence().await.unwrap();
    assert_eq!(saved.record.messages[2]["details"]["saved"], true);
    assert_eq!(saved.record.draft, "Next");
    assert_eq!(host.durable().messages[2]["details"]["saved"], true);
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
    assert_eq!(host.models.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn queued_admission_remains_active_after_its_observer_detaches() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    let gate = owner.actions.lock().await;
    let mut submission = Box::pin(owner.submit("action".into(), "Write it".into(), 10));
    std::future::poll_fn(|context| {
        assert!(submission.as_mut().poll(context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    assert!(owner.snapshot().await.unwrap().task_active);
    drop(submission);
    let mut settlement = Box::pin(owner.settled());
    std::future::poll_fn(|context| {
        assert!(settlement.as_mut().poll(context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    drop(gate);
    let finished = settlement.await.unwrap();
    assert_eq!(finished.phase, Phase::Idle);
    assert!(!finished.task_active);
    assert_eq!(host.durable().runtime.unwrap().runs[0].state, "completed");
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn mutation_panic_does_not_release_a_still_draining_effect() {
    let host = Fixture::new();
    host.tool_gate.forget_permits(20);
    host.cleanup_gate.forget_permits(20);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    host.tool_entered.notified().await;
    *host.panic_at.lock().unwrap() = Some("other");
    assert!(failing_title_checkpoint(&owner).await.is_err());
    host.draining.notified().await;
    assert!(owner.snapshot().await.unwrap().task_active);
    assert!(owner.retry_persistence().await.is_err());
    host.cleanup_gate.add_permits(1);
    let failed = owner.settled().await.unwrap();
    assert_eq!(failed.phase, Phase::PersistenceFailed);
    assert_eq!(failed.record.messages[2]["details"]["saved"], true);
    let saved = owner.retry_persistence().await.unwrap();
    assert_eq!(saved.record.draft, "Next");
    assert_eq!(saved.record.messages[2]["details"]["saved"], true);
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn failed_workers_settle_and_retain_checkpoints_without_replaying_effects() {
    for point in ["input", "model", "tool", "result", "final"] {
        let host = Fixture::new();
        *host.panic_at.lock().unwrap() = Some(point);
        let owner = Owner::open(host.clone()).await.unwrap();
        let submitted = owner.submit("action".into(), "Write it".into(), 10).await;
        if point == "input" {
            assert!(submitted.is_err());
        } else {
            submitted.unwrap();
        }
        let failed = tokio::time::timeout(std::time::Duration::from_secs(5), owner.settled())
            .await
            .expect("worker failure must release completion waiters")
            .unwrap();
        assert!(!failed.task_active);
        assert_eq!(failed.phase, Phase::PersistenceFailed, "{point}");
        assert_eq!(failed.error.as_deref(), Some("native.ai.request.failed"));
        assert!(
            owner
                .submit("other".into(), "Next".into(), 30)
                .await
                .is_err()
        );
        let models = host.models.load(Ordering::SeqCst);
        let effects = host.effects.load(Ordering::SeqCst);
        let saved = owner.retry_persistence().await.unwrap();
        assert_ne!(saved.phase, Phase::PersistenceFailed);
        assert_eq!(host.models.load(Ordering::SeqCst), models);
        assert_eq!(host.effects.load(Ordering::SeqCst), effects);
        assert_ne!(host.durable().runtime.unwrap().runs[0].state, "running");
        if matches!(point, "result" | "final") {
            assert_eq!(saved.record.messages[2]["details"]["saved"], true);
        }
    }
}

#[tokio::test]
async fn dispatched_tools_use_the_definition_captured_for_the_model_request() {
    let host = Fixture::new();
    host.gate.forget_permits(20);
    let owner = Owner::open(host.clone()).await.unwrap();
    let captured = host.definitions();
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    host.entered.notified().await;
    host.definitions.lock().unwrap()[0].description = "Changed tool".into();
    host.gate.add_permits(20);
    owner.settled().await.unwrap();
    assert_eq!(host.model_definitions.lock().unwrap()[0], captured);
    assert_eq!(*host.dispatched_definitions.lock().unwrap(), captured);
    let events = host.durable().runtime.unwrap().events;
    let intent = events
        .iter()
        .find(|event| event.kind == "tool_intent")
        .unwrap();
    assert_eq!(intent.data["definition"]["description"], "Write a fixture");
}

#[tokio::test]
async fn maximum_length_action_identity_does_not_make_generated_events_invalid() {
    let host = Fixture::new();
    let owner = Owner::open(host.clone()).await.unwrap();
    let action = "x".repeat(256);
    owner
        .submit(action.clone(), "Write it".into(), 10)
        .await
        .unwrap();
    assert_eq!(owner.settled().await.unwrap().phase, Phase::Idle);
    let runtime = host.durable().runtime.unwrap();
    assert_eq!(runtime.runs[0].id, action);
    runtime.validate(4).unwrap();
}

#[tokio::test]
async fn ambiguous_tool_definitions_are_rejected_before_model_dispatch() {
    let host = Fixture::new();
    let definition = host.definitions()[0].clone();
    host.definitions.lock().unwrap().push(definition);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("action".into(), "Write it".into(), 10)
        .await
        .unwrap();
    assert_eq!(owner.settled().await.unwrap().phase, Phase::Interrupted);
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}
