use super::*;

fn seed(host: &Fixture, rows: Vec<(&str, &str, Value)>) {
    let metadata = host
        .storage
        .read_conversation_metadata("chat")
        .unwrap()
        .unwrap();
    let mut parent = metadata.selected_entry_id;
    let entries: Vec<_> = rows
        .into_iter()
        .map(|(id, kind, data)| {
            let entry = HistoryEntry::new(id, parent.clone(), kind, data);
            parent = Some(id.to_owned());
            entry
        })
        .collect();
    host.storage
        .append_conversation_entries("chat", metadata.revision, &entries, parent.as_deref())
        .unwrap();
}

async fn finish(owner: &Owner<Fixture>) -> Snapshot {
    tokio::time::timeout(std::time::Duration::from_secs(5), owner.settled())
        .await
        .expect("owner did not settle")
        .unwrap()
}

#[tokio::test]
async fn a_complete_conversation_has_no_older_page_after_saving_or_reopening() {
    let host = Fixture::new();
    *host.turns.lock().unwrap() = VecDeque::from([turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    assert!(owner.snapshot().await.unwrap().history_before.is_none());
    owner
        .submit("first".into(), "First request".into(), 1)
        .await
        .unwrap();
    let saved = finish(&owner).await;
    assert_eq!(saved.message_offset, 0);
    assert_eq!(saved.event_offset, 0);
    assert!(saved.history_before.is_none());
    let reopened = Owner::open(host).await.unwrap();
    assert!(reopened.snapshot().await.unwrap().history_before.is_none());
}

#[tokio::test]
async fn recalled_originals_are_history_only_after_submit_and_reopen() {
    let host = Fixture::new();
    *host.turns.lock().unwrap() = VecDeque::from([turn(false), turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner.apply("queued".into(), json!({"version":1,"type":"enqueue","kind":"followUp","input":{"text":"Recalled request","attachments":[],"references":[]},"timestamp":1})).await.unwrap();
    owner
        .apply("recall".into(), json!({"version":1,"type":"recall"}))
        .await
        .unwrap();
    owner
        .submit("new".into(), "New request".into(), 2)
        .await
        .unwrap();
    finish(&owner).await;
    let reopened = Owner::open(host.clone()).await.unwrap();
    assert_eq!(host.models.load(Ordering::SeqCst), 1);
    reopened
        .submit("later".into(), "Later request".into(), 3)
        .await
        .unwrap();
    finish(&reopened).await;
    for context in host.model_inputs.lock().unwrap().iter() {
        assert!(
            !context
                .iter()
                .any(|message| message["content"] == "Recalled request")
        );
    }
    let history = host
        .storage
        .read_conversation_history("chat", None, 1000)
        .unwrap();
    assert_eq!(
        history
            .entries
            .iter()
            .filter(|entry| entry.kind == "message"
                && entry.data["message"]["content"] == "Recalled request")
            .count(),
        1
    );
    assert_eq!(
        host.storage
            .find_conversation_input_state("chat", "queued")
            .unwrap()
            .as_deref(),
        Some("recalled")
    );
}

#[tokio::test]
async fn published_queue_with_migration_identity_and_omitted_references_is_consumed_once() {
    let published: Value = serde_json::from_str(include_str!("../../situate-migrations/tests/fixtures/m0001/releases/0.1.3/native-conversation-compatibility.json.fixture")).unwrap();
    let mut input = published["runtime"]["pending"][0].clone();
    assert!(input.get("references").is_none());
    let text = input.as_object_mut().unwrap().remove("text").unwrap();
    input["state"] = json!("waiting");
    let host = Fixture::new();
    seed(
        &host,
        vec![(
            "migration-4",
            "message",
            json!({"message":{"role":"user","content":text,"timestamp":1},"input":input}),
        )],
    );
    *host.turns.lock().unwrap() = VecDeque::from([turn(false), turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    assert!(
        owner
            .snapshot()
            .await
            .unwrap()
            .record
            .runtime
            .as_ref()
            .unwrap()
            .pending[0]
            .references
            .is_empty()
    );
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
    owner
        .submit("fresh".into(), "Fresh request".into(), 2)
        .await
        .unwrap();
    finish(&owner).await;
    let contexts = host.model_inputs.lock().unwrap();
    assert_eq!(contexts.len(), 2);
    assert!(!contexts[0].iter().any(|message| message["content"] == text));
    assert_eq!(
        contexts[1]
            .iter()
            .filter(|message| message["content"] == text)
            .count(),
        1
    );
    assert_eq!(
        host.storage
            .find_conversation_input_state("chat", "queued-1")
            .unwrap()
            .as_deref(),
        Some("consumed")
    );
    assert_eq!(
        host.storage
            .find_conversation_entry("chat", "migration-4")
            .unwrap()
            .unwrap()
            .data["message"]["content"],
        text
    );
}

#[tokio::test]
async fn full_legacy_action_receipts_replay_without_an_inferred_input_entry() {
    let host = Fixture::new();
    let raw = json!({"version":1,"type":"submit","input":{"text":"Published request","attachments":[],"references":[]},"timestamp":1});
    seed(
        &host,
        vec![(
            "migration-receipt",
            "event",
            json!({"id":"accepted","runId":"published","sequence":1,"type":"action_accepted","data":{"action":raw}}),
        )],
    );
    let owner = Owner::open(host.clone()).await.unwrap();
    owner.apply("published".into(), raw.clone()).await.unwrap();
    let mut changed = raw;
    changed["input"]["text"] = json!("Changed request");
    assert_eq!(
        owner.apply("published".into(), changed).await.unwrap_err(),
        "native.ai.conversation.conflict"
    );
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_tool_result_is_appended_once_when_final_save_waits_for_a_reader() {
    use std::time::{Duration, Instant};

    let host = Fixture::new();
    host.gate.forget_permits(20);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("run".into(), "Write it".into(), 1)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), host.entered.notified())
        .await
        .unwrap();
    host.gate.add_permits(1);
    tokio::time::timeout(Duration::from_secs(5), host.entered.notified())
        .await
        .unwrap();
    let read_lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(host.root.path().join(".situate/conversations.lock"))
        .unwrap();
    read_lock.try_lock_shared().unwrap();
    let before = host.storage.list_conversations().unwrap();
    let reader = std::thread::spawn({
        let host = host.clone();
        move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            while host.storage.conversation_lock_wait().is_none() {
                assert!(
                    Instant::now() < deadline,
                    "expected the pending save to contend"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            read_lock.unlock().unwrap();
        }
    });
    host.gate.add_permits(1);
    let settled = finish(&owner).await;
    reader.join().unwrap();
    assert_eq!(settled.phase, Phase::Idle);
    assert!(settled.error.is_none());
    assert!(settled.record.revision > before[0].revision);
    assert_eq!(host.models.load(Ordering::SeqCst), 2);
    assert_eq!(host.effects.load(Ordering::SeqCst), 1);
    let page = host
        .storage
        .read_conversation_history("chat", None, 1000)
        .unwrap();
    assert_eq!(page.metadata.revision, settled.record.revision);
    assert_eq!(
        page.entries
            .iter()
            .filter(|entry| {
                entry.kind == "message"
                    && entry.data["message"]["role"] == "assistant"
                    && entry.data["message"]["content"][0]["text"] == "Finished"
            })
            .count(),
        1
    );
    let results: Vec<_> = page
        .entries
        .iter()
        .filter(|entry| entry.kind == "message" && entry.data["message"]["role"] == "toolResult")
        .collect();
    assert_eq!(results.len(), 1);
    let end = page
        .entries
        .iter()
        .find(|entry| entry.kind == "event" && entry.data["type"] == "tool_execution_end")
        .unwrap();
    assert!(end.data["data"].get("result").is_none());
    assert_eq!(end.data["data"]["resultEntryId"], results[0].id);
    let accepted = page
        .entries
        .iter()
        .find(|entry| entry.kind == "event" && entry.data["type"] == "input_accepted")
        .unwrap();
    assert!(accepted.data["data"].get("input").is_none());
    let reopened = Owner::open(host.clone()).await.unwrap();
    assert_eq!(
        reopened
            .snapshot()
            .await
            .unwrap()
            .record
            .runtime
            .unwrap()
            .events
            .iter()
            .find(|event| event.kind == "tool_execution_end")
            .unwrap()
            .data["result"]["details"]["saved"],
        true
    );
}

#[tokio::test]
async fn a_submitted_legacy_draft_is_cleared_only_after_durable_acceptance() {
    let host = Fixture::new();
    let mut metadata = host
        .storage
        .read_conversation_metadata("chat")
        .unwrap()
        .unwrap();
    metadata.legacy_draft = Some(json!({"text":"Retained draft","attachments":[],"references":[]}));
    host.storage
        .update_conversation_metadata(&metadata, metadata.revision)
        .unwrap();
    *host.turns.lock().unwrap() = VecDeque::from([turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    assert_eq!(
        owner.snapshot().await.unwrap().record.draft,
        "Retained draft"
    );
    host.fail_at("input", false);
    assert!(
        owner
            .submit("run".into(), "Retained draft".into(), 1)
            .await
            .is_err()
    );
    assert!(
        host.storage
            .read_conversation_metadata("chat")
            .unwrap()
            .unwrap()
            .legacy_draft
            .is_some()
    );
    owner.retry_persistence().await.unwrap();
    assert!(
        host.storage
            .read_conversation_metadata("chat")
            .unwrap()
            .unwrap()
            .legacy_draft
            .is_none()
    );
    let reopened = Owner::open(host.clone()).await.unwrap();
    assert!(reopened.snapshot().await.unwrap().record.draft.is_empty());
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
}

#[test]
fn identical_inputs_in_one_batch_keep_distinct_logical_and_physical_identities() {
    let host = Fixture::new();
    let mut record = host.durable();
    record.messages = json!([{"role":"user","content":"Same","timestamp":1},{"role":"user","content":"Same","timestamp":1}]);
    for id in ["one", "two"] {
        record.runtime.get_or_insert_default().pending.push(
            situate_core::conversation_runtime::Pending {
                id: id.into(),
                kind: "steering".into(),
                state: "pending".into(),
                text: "Same".into(),
                attachments: vec![],
                references: vec![],
                timestamp: 1,
            },
        );
    }
    save_record(&host.storage, &record).unwrap();
    let entries = host
        .storage
        .read_conversation_history("chat", None, 1000)
        .unwrap()
        .entries;
    let inputs: Vec<_> = entries
        .iter()
        .filter(|entry| entry.kind == "message")
        .map(|entry| {
            (
                entry.id.as_str(),
                entry.data["input"]["id"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(inputs, vec![("input-one", "one"), ("input-two", "two")]);
}

#[tokio::test]
async fn empty_migrated_conversations_do_not_count_opaque_preservation_as_history() {
    let host = Fixture::new();
    seed(
        &host,
        vec![(
            "migration-version",
            "legacy",
            json!({"version":2,"opaque":"retained"}),
        )],
    );
    let owner = Owner::open(host).await.unwrap();
    let snapshot = owner.snapshot().await.unwrap();
    assert!(!snapshot.has_history);
    assert!(snapshot.selected_entry_id.is_some());
}

#[tokio::test]
async fn reopening_with_an_unanswered_tool_question_preserves_event_order() {
    let host = Fixture::new();
    let question = json!({"id":"follow-up","prompt":"Continue with the import?"});
    seed(
        &host,
        vec![
            (
                "tool-end",
                "event",
                json!({"id":"tool-end","runId":"import","sequence":1,"type":"tool_execution_end","data":{}}),
            ),
            (
                "question",
                "event",
                json!({"id":"question","runId":"import","sequence":2,"type":"question_presented","data":question}),
            ),
            (
                "work-end",
                "event",
                json!({"id":"work-end","runId":"import","sequence":3,"type":"work_block_end","data":{}}),
            ),
        ],
    );

    let reopened = Owner::open(host).await.unwrap();
    let (snapshot, _) = reopened.subscribe().await.unwrap();
    let runtime = snapshot.record.runtime.as_ref().unwrap();
    assert_eq!(
        runtime
            .events
            .iter()
            .map(|event| (event.kind.as_str(), event.sequence))
            .collect::<Vec<_>>(),
        [
            ("tool_execution_end", 1),
            ("question_presented", 2),
            ("work_block_end", 3),
        ]
    );
    assert_eq!(questions::pending(&snapshot.record), Some(question));
}

#[tokio::test]
async fn settled_question_events_leave_the_window_without_losing_the_active_question() {
    for answered in [false, true] {
        let host = Fixture::new();
        let owner = Owner::open(host.clone()).await.unwrap();
        owner.apply("old-present".into(), json!({"version":1,"type":"presentQuestion","question":{"id":"settled","prompt":"Earlier question"}})).await.unwrap();
        owner
            .apply(
                "old-close".into(),
                json!({"version":1,"type":"supersedeQuestion","questionId":"settled"}),
            )
            .await
            .unwrap();
        owner.apply("current-present".into(), json!({"version":1,"type":"presentQuestion","question":{"id":"current","prompt":"Current question","context":{"revision":"captured"}}})).await.unwrap();
        if answered {
            *host.question_outcome.lock().unwrap() = Some(Err("host-action-failed".into()));
            owner.apply("current-answer".into(), json!({"version":1,"type":"answerQuestion","response":{"questionId":"current","text":"Answer"},"input":{"text":"Answer","attachments":[],"references":[]},"timestamp":1})).await.unwrap();
        }
        {
            let mut state = owner.state.lock().await;
            let mut record = state.snapshot.record.clone();
            for index in 0..270 {
                append_event(
                    &mut record,
                    &format!("notice-{index}"),
                    "plugin_available",
                    json!({"pluginId":"fixture"}),
                );
            }
            owner.persist(&mut state, record).await.unwrap();
        }
        let snapshot = owner.snapshot().await.unwrap();
        let events = &snapshot.record.runtime.as_ref().unwrap().events;
        assert!(
            events.len() <= 258,
            "retained {} events with answered={answered}: {:?}",
            events.len(),
            events
                .iter()
                .filter(|event| event.kind.starts_with("question_"))
                .map(|event| (&event.kind, &event.run_id, &event.data))
                .collect::<Vec<_>>()
        );
        assert!(!events.iter().any(|event| event.data["id"] == "settled" || event.data["questionId"] == "settled"));
        if answered {
            assert_eq!(
                questions::action_pending(&snapshot.record).as_deref(),
                Some("current")
            );
        } else {
            assert_eq!(
                questions::pending(&snapshot.record).unwrap()["id"],
                "current"
            );
        }
        let reopened = Owner::open(host.clone()).await.unwrap();
        let (restored, _) = reopened.subscribe().await.unwrap();
        assert_eq!(
            questions::pending(&restored.record),
            questions::pending(&snapshot.record)
        );
        assert_eq!(
            questions::action_pending(&restored.record),
            questions::action_pending(&snapshot.record)
        );
        let history = host
            .storage
            .read_conversation_history("chat", None, 1000)
            .unwrap();
        assert_eq!(
            history
                .entries
                .iter()
                .filter(|entry| entry.kind == "event"
                    && (entry.data["data"]["id"] == "settled"
                        || entry.data["data"]["questionId"] == "settled"))
                .count(),
            2
        );
        assert!(!history.entries.iter().any(|entry| entry.kind == "event"
            && matches!(
                entry.data["type"].as_str(),
                Some("question_superseded" | "question_action_completed")
            )
            && entry.data["data"]["questionId"] == "current"));
        assert_eq!(host.models.load(Ordering::SeqCst), 0);
    }
}

fn older_input_history(host: &Fixture) -> Value {
    let attachment = host
        .storage
        .put_attachment("text/plain", "source.txt", b"Attachment facts for summary")
        .unwrap();
    let original = json!({"message":{"role":"user","content":"Read source","timestamp":1},"input":{"id":"old-input","kind":"steering","state":"waiting","timestamp":1,"attachments":[attachment],"references":[{"kind":"historical","workspaceId":"workspace","path":"note.md","revision":"a".repeat(40)}]}});
    let mut entries = vec![
        HistoryEntry::new("old-original", None, "message", original.clone()),
        HistoryEntry::new(
            "old-consumed",
            Some("old-original".into()),
            "inputStatus",
            json!({"inputId":"old-input","state":"consumed"}),
        ),
    ];
    let mut parent = Some("old-consumed".into());
    for index in 0..320 {
        let id = format!("later-{index}");
        entries.push(HistoryEntry::new(id.clone(), parent, "message", json!({"message":{"role":"user","content":format!("Later {index}"),"timestamp":index+2}})));
        parent = Some(id);
    }
    host.storage
        .append_conversation_entries("chat", 0, &entries, parent.as_deref())
        .unwrap();
    original
}

fn use_small_context(host: &Fixture) {
    let mut config = host.config.lock().unwrap();
    config.context_window = 5000;
    config.max_tokens = 512;
}

#[tokio::test]
async fn older_compaction_resolves_consumed_input_sources_without_copying_them_to_history() {
    let host = Fixture::new();
    let original = older_input_history(&host);
    use_small_context(&host);
    *host.turns.lock().unwrap() = VecDeque::from([turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("new".into(), "Current request".into(), 400)
        .await
        .unwrap();
    assert_eq!(finish(&owner).await.phase, Phase::Idle);
    let requests = host.requests.lock().unwrap();
    assert!(
        requests
            .iter()
            .filter(|request| request.kind == RequestKind::Compaction)
            .any(|request| request
                .context
                .iter()
                .any(|message| persistence::message_text(message)
                    .contains("Attachment facts for summary")))
    );
    let inputs = host.inputs.lock().unwrap();
    let resolved = inputs
        .iter()
        .find(|input| input.text == "Read source")
        .unwrap();
    assert_eq!(
        json!(resolved.attachments),
        original["input"]["attachments"]
    );
    assert_eq!(json!(resolved.references), original["input"]["references"]);
    assert_eq!(
        inputs
            .iter()
            .filter(|input| input.text == "Read source")
            .count(),
        1
    );
    assert_eq!(
        host.storage
            .find_conversation_entry("chat", "old-original")
            .unwrap()
            .unwrap()
            .data,
        original
    );
    let history = std::fs::read_to_string(
        host.root
            .path()
            .join(".situate/conversations/chat/history.jsonl"),
    )
    .unwrap();
    assert!(!history.contains("Attachment facts for summary"));
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn cancelling_older_input_resolution_waits_for_the_resolver_without_main_dispatch() {
    let host = Fixture::new();
    let original = older_input_history(&host);
    host.input_gate.forget_permits(100);
    host.input_gate.add_permits(1);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("new".into(), "Current request".into(), 400)
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let entered = host.input_entered.notified();
            tokio::pin!(entered);
            entered.as_mut().enable();
            if host
                .inputs
                .lock()
                .unwrap()
                .iter()
                .any(|input| input.text == "Read source")
            {
                break;
            }
            entered.await;
        }
    })
    .await
    .expect("older input did not reach its resolver");
    owner.cancel_retained();
    assert!(owner.snapshot().await.unwrap().task_active);
    host.input_gate.add_permits(1);
    let stopped = finish(&owner).await;
    assert_eq!(stopped.phase, Phase::Interrupted);
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
    assert!(
        stopped
            .record
            .runtime
            .as_ref()
            .unwrap()
            .checkpoint
            .is_none()
    );
    assert_eq!(
        host.storage
            .find_conversation_entry("chat", "old-original")
            .unwrap()
            .unwrap()
            .data,
        original
    );
}

fn history_message(text: &str) -> Value {
    json!({"message":{"role":"user","content":text,"timestamp":1}})
}

fn seed_summary(host: &Fixture) {
    seed(
        host,
        vec![
            ("old", "message", history_message("Already summarized")),
            ("kept", "message", history_message("First retained request")),
            (
                "summary",
                "compaction",
                json!({"firstKeptEntryId":"kept","summary":"Saved decision","runId":"prior"}),
            ),
        ],
    );
}

#[tokio::test]
async fn reopening_a_long_tail_reuses_the_saved_summary_without_resummarizing_originals() {
    let host = Fixture::new();
    seed_summary(&host);
    let ids: Vec<_> = (0..300).map(|i| format!("later-{i}")).collect();
    seed(
        &host,
        ids.iter()
            .map(|id| (id.as_str(), "message", history_message(id)))
            .collect(),
    );
    *host.turns.lock().unwrap() = VecDeque::from([turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("next".into(), "Continue".into(), 400)
        .await
        .unwrap();
    assert_eq!(finish(&owner).await.phase, Phase::Idle);
    let requests = host.requests.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.kind == RequestKind::Compaction)
            .count(),
        0
    );
    let main = requests
        .iter()
        .find(|r| r.kind == RequestKind::Main)
        .unwrap();
    let text: Vec<_> = main.context.iter().map(persistence::message_text).collect();
    assert!(text[0].contains("Saved decision"));
    assert_eq!(text[1], "First retained request");
    assert_eq!(text[2..text.len() - 1], ids);
    assert_eq!(text.last().unwrap(), "Continue");
    assert!(!text.iter().any(|s| s.contains("Already summarized")));
}

fn append_run_updates(host: &Fixture, count: usize) {
    let ids: Vec<_> = (0..count).map(|i| format!("update-{count}-{i}")).collect();
    seed(
        host,
        ids.iter()
            .map(|id| {
                (
                    id.as_str(),
                    "run",
                    json!({"id":"prior","state":"completed","startedAt":1,"endedAt":2}),
                )
            })
            .collect(),
    );
}

#[tokio::test]
async fn technical_entries_on_a_sibling_branch_do_not_trigger_or_inherit_a_summary() {
    let host = Fixture::new();
    seed(
        &host,
        vec![
            (
                "root",
                "message",
                json!({"message":{"role":"user","content":"Shared request","timestamp":1}}),
            ),
            (
                "other",
                "compaction",
                json!({"firstKeptEntryId":"other","summary":"Other branch","runId":"elsewhere"}),
            ),
        ],
    );
    host.storage
        .append_conversation_entries(
            "chat",
            1,
            &[HistoryEntry::new(
                "branch",
                Some("root".into()),
                "message",
                json!({"message":{"role":"user","content":"Selected branch","timestamp":2}}),
            )],
            Some("branch"),
        )
        .unwrap();
    append_run_updates(&host, 300);
    *host.turns.lock().unwrap() = VecDeque::from([turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("next".into(), "Continue".into(), 400)
        .await
        .unwrap();
    let snapshot = finish(&owner).await;
    assert_eq!(snapshot.phase, Phase::Idle);
    assert_eq!(snapshot.message_offset, 2);
    assert!(snapshot.record.runtime.unwrap().checkpoint.is_none());
    let requests = host.requests.lock().unwrap();
    assert!(!requests.iter().any(|r| r.kind == RequestKind::Compaction));
    let main = requests
        .iter()
        .find(|r| r.kind == RequestKind::Main)
        .unwrap();
    assert_eq!(
        main.context
            .iter()
            .map(persistence::message_text)
            .collect::<Vec<_>>(),
        ["Shared request", "Selected branch", "Continue"]
    );
}

#[tokio::test]
async fn summary_keeps_a_call_and_uncertain_result_together_across_storage_pages() {
    let host = Fixture::new();
    use_small_context(&host);
    seed_summary(&host);
    seed(
        &host,
        vec![("call", "message", json!({"message":turn(true)}))],
    );
    append_run_updates(&host, 140);
    let result = json!({
        "role":"toolResult","toolCallId":"call-1","toolName":"write","timestamp":21,
        "content":[{"type":"text","text":"Outcome unknown"}],"isError":true
    });
    seed(
        &host,
        vec![
            ("result", "message", json!({"message":result})),
            ("large", "message", history_message(&"A".repeat(16000))),
        ],
    );
    append_run_updates(
        &host,
        situate_core::conversation_history::ACTIVE_HISTORY_LIMIT,
    );
    *host.turns.lock().unwrap() = VecDeque::from([turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("next".into(), "Continue".into(), 400)
        .await
        .unwrap();
    assert_eq!(finish(&owner).await.phase, Phase::Idle);
    let requests = host.requests.lock().unwrap();
    let prompts = requests
        .iter()
        .filter(|r| r.kind == RequestKind::Compaction)
        .map(|r| persistence::message_text(&r.context[0]))
        .collect::<Vec<_>>();
    let receipt = prompts
        .iter()
        .find(|p| p.contains("Outcome unknown"))
        .unwrap();
    assert!(receipt.contains(r#""type":"toolCall""#));
    assert!(receipt.contains("Saved decision"));
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn reopening_keeps_values_from_an_old_file_revision_in_chat_and_summary() {
    let host = Fixture::new();
    use_small_context(&host);
    seed_summary(&host);
    let mut call = turn(true);
    call["content"][0]["name"] = json!("read");
    call["content"][0]["arguments"] = json!({"path":"lab/approval.md"});
    let text = format!(
        "{}Code FALKE-739; limit 17.4 C.",
        "Inspection field. ".repeat(200)
    );
    let result = json!({
        "role":"toolResult","toolCallId":"call-1","toolName":"read","timestamp":21,
        "content":[{"type":"text","text":text}],"isError":false,
        "details":{"path":"lab/approval.md","revision":"r-56"}
    });
    seed(
        &host,
        vec![
            ("call", "message", json!({"message":call})),
            ("result", "message", json!({"message":result})),
        ],
    );
    append_run_updates(&host, 300);
    *host.turns.lock().unwrap() = VecDeque::from([turn(false), turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit(
            "first".into(),
            "Keep the old values; the file was replaced.".into(),
            400,
        )
        .await
        .unwrap();
    assert_eq!(finish(&owner).await.phase, Phase::Idle);
    {
        let requests = host.requests.lock().unwrap();
        assert!(!requests.iter().any(|r| r.kind == RequestKind::Compaction));
        let main = requests
            .iter()
            .find(|r| r.kind == RequestKind::Main)
            .unwrap();
        assert!(main.context.contains(&result));
    }
    owner
        .submit("second".into(), "Recent work. ".repeat(560), 401)
        .await
        .unwrap();
    assert_eq!(finish(&owner).await.phase, Phase::Idle);
    let requests = host.requests.lock().unwrap();
    let prompts = requests
        .iter()
        .filter(|r| r.kind == RequestKind::Compaction)
        .map(|r| persistence::message_text(&r.context[0]))
        .collect::<Vec<_>>();
    assert_eq!(prompts.len(), 1);
    for fact in [
        "Saved decision",
        "lab/approval.md",
        "r-56",
        "FALKE-739",
        "17.4 C",
    ] {
        assert!(prompts[0].contains(fact), "{fact}");
    }
}

#[tokio::test]
async fn oversized_reference_docs_do_not_force_a_summary_on_reopen() {
    let host = Fixture::new();
    use_small_context(&host);
    seed_summary(&host);
    let mut call = turn(true);
    call["content"][0]["name"] = json!("read_plugin_development");
    call["content"][0]["arguments"] = json!({"resource":"agent-tools"});
    let result = json!({
        "role":"toolResult","toolCallId":"call-1","toolName":"read_plugin_development","timestamp":21,
        "content":[{"type":"text","text":"Tool reference. ".repeat(1500)}],"isError":false
    });
    seed(
        &host,
        vec![
            ("call", "message", json!({"message":call})),
            ("result", "message", json!({"message":result})),
        ],
    );
    append_run_updates(&host, 300);
    *host.turns.lock().unwrap() = VecDeque::from([turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("next".into(), "Continue".into(), 400)
        .await
        .unwrap();
    assert_eq!(finish(&owner).await.phase, Phase::Idle);
    let requests = host.requests.lock().unwrap();
    assert!(!requests.iter().any(|r| r.kind == RequestKind::Compaction));
    let main = requests
        .iter()
        .find(|r| r.kind == RequestKind::Main)
        .unwrap();
    assert!(persistence::message_text(&main.context[0]).contains("Saved decision"));
    assert_eq!(main.context[2], call);
    assert!(!persistence::message_text(&main.context[3]).contains("Tool reference."));
    assert_eq!(main.context[4]["content"], "Continue");
    assert_eq!(
        host.storage
            .find_conversation_entry("chat", "result")
            .unwrap()
            .unwrap()
            .data["message"],
        result
    );
}

#[tokio::test]
async fn a_tool_call_outside_the_visible_page_stays_with_its_result() {
    let host = Fixture::new();
    seed_summary(&host);
    let call = turn(true);
    let result = json!({
        "role":"toolResult","toolCallId":"call-1","toolName":"write","timestamp":21,
        "content":[{"type":"text","text":"Outcome unknown"}],"isError":true
    });
    seed(
        &host,
        vec![
            ("call", "message", json!({"message":call})),
            ("result", "message", json!({"message":result})),
        ],
    );
    append_run_updates(
        &host,
        situate_core::conversation_history::ACTIVE_HISTORY_LIMIT - 1,
    );
    *host.turns.lock().unwrap() = VecDeque::from([turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    assert_eq!(
        owner.snapshot().await.unwrap().message_entry_ids,
        ["result"]
    );
    owner
        .submit("next".into(), "Continue".into(), 400)
        .await
        .unwrap();
    assert_eq!(finish(&owner).await.phase, Phase::Idle);
    let inputs = host.model_inputs.lock().unwrap();
    assert_eq!(inputs[0][2..4], [call, result]);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_new_checkpoint_can_keep_messages_before_the_visible_page_across_reopen() {
    let host = Fixture::new();
    seed_summary(&host);
    let ids: Vec<_> = (0..14).map(|i| format!("request-{i}")).collect();
    let messages = ids.iter().map(|id| {
        let content = format!("{id}: {}", "x".repeat(1500));
        (
            id.as_str(),
            "message",
            json!({"message":{"role":"user","content":content,"timestamp":3}}),
        )
    });
    seed(&host, messages.collect());
    append_run_updates(&host, 300);
    use_small_context(&host);
    *host.turns.lock().unwrap() = VecDeque::from([turn(false), turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("next".into(), "Continue".into(), 400)
        .await
        .unwrap();
    assert_eq!(finish(&owner).await.phase, Phase::Idle);
    drop(owner);
    let first = host.model_inputs.lock().unwrap()[0].clone();
    assert!(
        first
            .iter()
            .any(|m| persistence::message_text(m).starts_with("request-13:"))
    );
    {
        let requests = std::mem::take(&mut *host.requests.lock().unwrap());
        let prompts: Vec<_> = requests
            .iter()
            .filter(|r| r.kind == RequestKind::Compaction)
            .flat_map(|r| r.context.iter().map(persistence::message_text))
            .collect();
        assert!(prompts.iter().any(|p| p.contains("Saved decision")));
        assert!(prompts.iter().all(|p| !p.contains("Already summarized")));
    }
    host.config.lock().unwrap().context_window = 200000;
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("again".into(), "Next".into(), 401)
        .await
        .unwrap();
    assert_eq!(finish(&owner).await.phase, Phase::Idle);
    assert!(
        !host
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|r| r.kind == RequestKind::Compaction)
    );
    let inputs = host.model_inputs.lock().unwrap();
    assert_eq!(&inputs[1][..first.len()], first);
    assert_eq!(inputs[1].len(), first.len() + 2);
    assert_eq!(persistence::message_text(inputs[1].last().unwrap()), "Next");
}

#[tokio::test]
async fn smaller_model_rejects_an_oversized_handoff_before_replacing_the_saved_summary() {
    let host = Fixture::new();
    use_small_context(&host);
    seed_summary(&host);
    host.config.lock().unwrap().instructions =
        vec![json!({"role":"system","content":"System. ".repeat(600)})];
    seed(
        &host,
        vec![("large", "message", history_message(&"x".repeat(7_500)))],
    );
    host.compaction_response.lock().unwrap()["content"][0]["text"] = json!("x".repeat(18_000));
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("small".into(), "Continue".into(), 401)
        .await
        .unwrap();
    let snapshot = finish(&owner).await;
    assert_eq!(snapshot.error.as_deref(), Some("chat.compactionFailed"));
    assert_eq!(host.models.load(Ordering::SeqCst), 0);
    assert_eq!(
        host.durable().runtime.unwrap().checkpoint.unwrap().summary,
        "Saved decision"
    );
}

#[tokio::test]
async fn smaller_model_can_resegment_a_saved_summary_larger_than_its_window() {
    for size in [30, 30_000] {
        let host = Fixture::new();
        seed(
            &host,
            vec![
                ("old", "message", history_message("Already summarized")),
                ("kept", "message", history_message(&"x".repeat(size))),
                (
                    "summary",
                    "compaction",
                    json!({
                        "firstKeptEntryId":"kept","summary":"~".repeat(36_000),"runId":"prior"
                    }),
                ),
            ],
        );
        {
            let mut config = host.config.lock().unwrap();
            config.context_window = 4096;
            config.max_tokens = 4096;
        }
        *host.turns.lock().unwrap() = VecDeque::from([turn(false)]);
        let owner = Owner::open(host.clone()).await.unwrap();
        owner
            .submit("small".into(), "Continue".into(), 401)
            .await
            .unwrap();
        let snapshot = finish(&owner).await;
        assert_eq!(snapshot.phase, Phase::Idle, "{:?}", snapshot.error);
        let requests = host.requests.lock().unwrap();
        let (main, summaries) = requests.split_last().unwrap();
        assert_eq!(main.kind, RequestKind::Main);
        assert!(snapshot.context_estimate.unwrap().tokens < 4096);
        let mut carried = 0;
        for request in summaries {
            assert_eq!(request.kind, RequestKind::Compaction);
            let prompt = persistence::message_text(&request.context[0]);
            assert!(!prompt.contains("Already summarized"));
            carried += prompt.matches('~').count();
            let input = compaction::tokens(&request.context[0])
                + request
                    .config
                    .instructions
                    .iter()
                    .map(compaction::tokens)
                    .sum::<u64>();
            assert!(input + request.config.max_tokens <= 4096);
        }
        assert_eq!(carried, 36_000);
    }
}

async fn check_smaller_model(host: Arc<Fixture>, reopen: bool) {
    {
        let mut config = host.config.lock().unwrap();
        config.settings = json!({"main":"large"});
        config.context_window = 1_000_000;
        config.instructions = vec![json!({"role":"system","content":"Instructions. ".repeat(500)})];
    }
    *host.turns.lock().unwrap() = VecDeque::from([turn(false), turn(false), turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    owner
        .submit("large".into(), "Review.".into(), 400)
        .await
        .unwrap();
    let snapshot = finish(&owner).await;
    assert_eq!(snapshot.phase, Phase::Idle);
    let initial = snapshot.context_estimate.unwrap().tokens;
    assert!((500_000..510_000).contains(&initial), "{initial}");
    {
        let requests = std::mem::take(&mut *host.requests.lock().unwrap());
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].kind, RequestKind::Main);
        assert_eq!(requests[0].config.settings["main"], "large");
    }
    {
        let mut config = host.config.lock().unwrap();
        config.settings = json!({"main":"small"});
        config.context_window = 200_000;
        config.max_tokens = 32_000;
    }
    let owner = if reopen {
        drop(owner);
        Owner::open(host.clone()).await.unwrap()
    } else {
        owner
    };
    owner
        .submit("small".into(), "Explain only.".into(), 401)
        .await
        .unwrap();
    let snapshot = finish(&owner).await;
    assert_eq!(snapshot.phase, Phase::Idle, "{:?}", snapshot.error);
    let estimate = snapshot.context_estimate.unwrap();
    assert_eq!((estimate.window, estimate.threshold), (200_000, 126_000));
    let requests = std::mem::take(&mut *host.requests.lock().unwrap());
    let (main, summaries) = requests.split_last().unwrap();
    assert_eq!(main.kind, RequestKind::Main);
    assert_eq!(main.context.last().unwrap()["content"], "Explain only.");
    let mut payload = 0;
    for request in &requests {
        let config = &request.config;
        assert_eq!(config.settings["main"], "small");
        assert_eq!(config.context_window, 200_000);
        let tokens = compaction::overhead(config, &request.definitions)
            + request.context.iter().map(compaction::tokens).sum::<u64>();
        assert!(
            tokens + config.max_tokens <= config.context_window,
            "{:?}: {tokens} input tokens",
            request.kind
        );
        for message in &request.context {
            payload += persistence::message_text(message).matches('~').count();
        }
    }
    assert_eq!(payload, 1_500_000);
    assert!(summaries.len() >= 3);
    for request in summaries {
        assert_eq!(request.kind, RequestKind::Compaction);
        assert!(!persistence::message_text(&request.context[0]).contains("Explain only."));
    }
    assert!(estimate.tokens <= estimate.threshold);
    assert_eq!(host.effects.load(Ordering::SeqCst), 0);
    drop(owner);
    let reopened = Owner::open(host.clone()).await.unwrap();
    reopened
        .submit("next".into(), "And now?".into(), 402)
        .await
        .unwrap();
    assert_eq!(finish(&reopened).await.phase, Phase::Idle);
    let requests = host.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].kind, RequestKind::Main);
}

#[tokio::test]
async fn smaller_model_compacts_half_a_million_tokens_before_its_first_reply() {
    for reopen in [false, true] {
        let host = Fixture::new();
        seed_summary(&host);
        let ids = (0..100).map(|i| format!("part-{i}")).collect::<Vec<_>>();
        seed(
            &host,
            ids.iter()
                .map(|id| (id.as_str(), "message", history_message(&"~".repeat(15_000))))
                .collect(),
        );
        if reopen {
            append_run_updates(&host, 300);
        }
        check_smaller_model(host, reopen).await;
    }
}

#[tokio::test]
async fn smaller_model_summarizes_the_whole_parallel_batch_despite_a_short_last_result() {
    let host = Fixture::new();
    let mut call = turn(true);
    call["content"] = json!(
        ["a", "b", "c", "d"]
            .map(|id| json!({"type":"toolCall","id":id,"name":"read","arguments":{}}))
    );
    let mut rows = vec![
        (
            "prior",
            "message",
            history_message("Read the observations."),
        ),
        ("call", "message", json!({"message":call})),
    ];
    for id in ["a", "b", "c", "d"] {
        let text = if id == "d" {
            "Last result".into()
        } else {
            "~".repeat(500_000)
        };
        rows.push((
            id,
            "message",
            json!({"message":{
                "role":"toolResult","toolCallId":id,"toolName":"read","timestamp":21,
                "content":[{"type":"text","text":text}],"isError":false
            }}),
        ));
    }
    seed(&host, rows);
    check_smaller_model(host, false).await;
}

#[tokio::test]
async fn bootstrap_compaction_streams_old_originals_and_releases_summarized_cache() {
    let host = Fixture::new();
    use_small_context(&host);
    let mut parent = None;
    let mut entries = Vec::new();
    for index in 0..320 {
        let id = format!("original-{index}");
        entries.push(HistoryEntry::new(id.clone(), parent, "message", json!({"message":{"role":"user","content":format!("Original {index}"),"timestamp":index}})));
        parent = Some(id);
    }
    host.storage
        .append_conversation_entries("chat", 0, &entries, parent.as_deref())
        .unwrap();
    *host.turns.lock().unwrap() = VecDeque::from([turn(false), turn(false)]);
    let owner = Owner::open(host.clone()).await.unwrap();
    assert!(
        owner
            .snapshot()
            .await
            .unwrap()
            .record
            .messages
            .as_array()
            .unwrap()
            .len()
            <= 256
    );
    owner
        .submit("new".into(), "Current request".into(), 400)
        .await
        .unwrap();
    let state = finish(&owner).await;
    assert!(state.message_offset > 0);
    assert!(state.record.messages.as_array().unwrap().len() < 260);
    assert!(
        host.requests
            .lock()
            .unwrap()
            .iter()
            .any(|request| request.kind == RequestKind::Compaction)
    );
    assert!(
        state
            .record
            .messages
            .as_array()
            .unwrap()
            .iter()
            .all(|message| !persistence::message_text(message).contains("Context summary"))
    );
    owner
        .submit("next".into(), "Next request".into(), 401)
        .await
        .unwrap();
    finish(&owner).await;
    assert!(
        !host
            .model_inputs
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .iter()
            .any(|message| message["content"] == "Original 0")
    );
    assert_eq!(
        host.storage
            .find_conversation_entry("chat", "original-0")
            .unwrap()
            .unwrap()
            .data["message"]["content"],
        "Original 0"
    );
}
