use crate::*;
use situate_core::conversation_runtime::Checkpoint;

#[derive(Default)]
pub(super) struct OlderContext {
    range: Option<HistoryRange>,
    pub messages: Vec<(String, Value)>,
    pub pending_trim: usize,
}

impl OlderContext {
    pub fn from_projection(context: &ConversationContext) -> Result<Self, String> {
        if !context.truncated {
            return Ok(Self::default());
        }
        let first_kept = context
            .compaction
            .as_ref()
            .map(|entry| {
                entry.data["firstKeptEntryId"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or("chat.compactionFailed")
            })
            .transpose()?;
        Ok(Self {
            range: Some(HistoryRange {
                before: context.next_before.clone().ok_or("chat.compactionFailed")?,
                first_kept,
            }),
            ..Self::default()
        })
    }

    pub fn first_kept(&self) -> Option<&str> {
        self.messages
            .get(self.pending_trim)
            .map(|(id, _)| id.as_str())
    }

    pub fn commit(&mut self) {
        self.messages
            .drain(..std::mem::take(&mut self.pending_trim));
    }
}

struct HistoryRange {
    before: String,
    first_kept: Option<String>,
}

impl<H: Host> Owner<H> {
    pub(super) async fn resolve_history_input(
        &self,
        entry: &HistoryEntry,
        message: &Value,
        cached: Option<&Value>,
        cancel: &CancellationToken,
    ) -> Result<Option<Value>, String> {
        let Some(input) = entry.data.get("input") else {
            return Ok(Some(message.clone()));
        };
        let id = input["id"]
            .as_str()
            .ok_or("native.ai.conversation.versionInvalid")?;
        if self.host.input_state(id.to_owned()).await?.as_deref() != Some("consumed") {
            return Ok(None);
        }
        if let Some(resolved) = cached {
            return Ok(Some(resolved.clone()));
        }
        let resolved = self
            .host
            .input(
                Input {
                    text: persistence::message_text(message),
                    attachments: serde_json::from_value(
                        input.get("attachments").cloned().unwrap_or(json!([])),
                    )
                    .map_err(|_| "native.ai.conversation.versionInvalid")?,
                    references: serde_json::from_value(
                        input.get("references").cloned().unwrap_or(json!([])),
                    )
                    .map_err(|_| "native.ai.conversation.versionInvalid")?,
                },
                message["timestamp"].as_u64().unwrap_or_default(),
                cancel.clone(),
            )
            .await?;
        Ok(Some(resolved))
    }

    pub(crate) async fn bootstrap_context(
        self: &Arc<Self>,
        action: &str,
        config: &RunConfig,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        let (mut before, first_kept, checkpoint, cached) = {
            let state = self.state.lock().await;
            let Some(range) = &state.older.range else {
                return Ok(());
            };
            (
                range.before.clone(),
                range.first_kept.clone(),
                state
                    .snapshot
                    .record
                    .runtime
                    .as_ref()
                    .and_then(|r| r.checkpoint.clone()),
                state.resolved_inputs.clone(),
            )
        };

        // Walk backwards from the original projection, not the UI cursor, which can move on save.
        let mut recent: Vec<(String, Value)> = Vec::new();
        let mut tokens = 0;
        let mut summary = String::new();
        let summary_config = compaction::summary_config(config);
        loop {
            if cancel.is_cancelled() {
                return Err("native.ai.response.stopped".into());
            }
            let page = self.host.history(Some(before.clone()), 128).await?;
            let start = first_kept
                .as_ref()
                .and_then(|id| page.entries.iter().position(|e| &e.id == id));
            let done = start.is_some() || page.next_before.is_none();
            if done && first_kept.is_some() && start.is_none() {
                return Err("chat.compactionFailed".into());
            }
            let mut source = Vec::new();
            for entry in page.entries[start.unwrap_or_default()..]
                .iter()
                .rev()
                .filter(|entry| entry.kind == "message")
            {
                if cancel.is_cancelled() {
                    return Err("native.ai.response.stopped".into());
                }
                let original = &entry.data["message"];
                transcript::validate(original)?;
                let Some(message) = self
                    .resolve_history_input(entry, original, cached.get(&entry.id), cancel)
                    .await?
                else {
                    continue;
                };
                if cancel.is_cancelled() {
                    return Err("native.ai.response.stopped".into());
                }
                // Keep a model window outside the transcript. A result cannot start the retained suffix.
                if tokens < config.context_window
                    || recent
                        .last()
                        .is_some_and(|(_, m)| m["role"] == "toolResult")
                {
                    tokens += compaction::tokens(&message);
                    recent.push((entry.id.clone(), message));
                } else {
                    source.push(message);
                }
            }
            if !source.is_empty() || (done && !summary.is_empty() && checkpoint.is_some()) {
                source.reverse();
                if done {
                    source = compaction::compact(&source, checkpoint.as_ref());
                }
                for chunk in compaction::chunks(&source, &summary_config)?
                    .into_iter()
                    .rev()
                {
                    let prompt = format!(
                        "Summary of later segments:\n{summary}\nEarlier segment (precedes that summary):\n{chunk}"
                    );
                    summary = self
                        .request_summary(action, prompt, &summary_config, cancel)
                        .await?;
                }
            }
            if done {
                break;
            }
            before = page
                .next_before
                .filter(|next| next != &before)
                .ok_or("chat.compactionFailed")?;
        }
        recent.reverse();
        let mut state = self.state.lock().await;
        if cancel.is_cancelled() {
            return Err("native.ai.response.stopped".into());
        }
        self.check_active(&state, action)?;
        state.older.messages = recent;
        state.older.range = None;
        if !summary.is_empty() {
            let mut record = state.snapshot.record.clone();
            record.runtime.get_or_insert_default().checkpoint = Some(Checkpoint {
                source_count: 0,
                summary,
                run_id: action.into(),
            });
            self.persist(&mut state, record).await?;
        }
        Ok(())
    }

    pub(crate) async fn request_summary(
        self: &Arc<Self>,
        action: &str,
        prompt: String,
        config: &RunConfig,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        let response = self
            .request(
                action,
                RequestKind::Compaction,
                vec![json!({"role":"user","content":prompt,"timestamp":self.host.now_ms()})],
                vec![],
                config,
                cancel,
            )
            .await?;
        if response["stopReason"] != "stop"
            || response["content"]
                .as_array()
                .is_none_or(|blocks| blocks.iter().any(|block| block["type"] == "toolCall"))
        {
            return Err("chat.compactionFailed".into());
        }
        let summary = response["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("");
        if summary.trim().is_empty() {
            return Err("chat.compactionFailed".into());
        }
        Ok(summary.trim().into())
    }
}
