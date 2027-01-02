use super::*;

pub(super) async fn load_state<H: Host>(
    host: &H,
    context: ConversationContext,
) -> Result<(State, bool), String> {
    let (mut record, message_entry_ids) = persistence::project(&context)?;
    if record.version != 2 {
        return Err("native.ai.conversation.versionInvalid".into());
    }
    if let Some(runtime) = &mut record.runtime {
        for event in &mut runtime.events {
            if let Some(id) = event.data["resultEntryId"].as_str() {
                let original = host
                    .entry(id.to_owned())
                    .await?
                    .ok_or("native.ai.conversation.versionInvalid")?;
                event.data["result"] = persistence::tool_result(&original.data["message"]);
            }
        }
    }
    let saved = record.clone();
    let mut interrupted = false;
    if let Some(runtime) = &mut record.runtime {
        for run in &mut runtime.runs {
            if run.state == "running" {
                run.state = "interrupted".into();
                interrupted = true;
            }
        }
    }
    let last_run = record.runtime.as_ref().and_then(|r| r.runs.last());
    let state = State {
        snapshot: Snapshot {
            context_estimate: None,
            draft_too_large: false,
            draft_stored: context.metadata.legacy_draft.is_some(),
            phase: if last_run.is_some_and(|run| run.state != "completed") {
                Phase::Interrupted
            } else {
                Phase::Idle
            },
            retained_run_id: last_run.map(|run| run.id.clone()),
            reply_entry_id: context.metadata.reply_entry_id().map(str::to_owned),
            action_id: last_run.map(|run| run.id.clone()),
            message_entry_ids,
            selected_entry_id: context.metadata.selected_entry_id.clone(),
            history_before: context.next_before.clone(),
            message_offset: context.message_offset,
            event_offset: context.event_offset,
            has_history: context.metadata.message_count > 0,
            record,
            error: None,
            task_active: false,
            position: 0,
            partial_message: None,
            activity_comment: String::new(),
            question_busy: false,
        },
        cancel: CancellationToken::new(),
        pending: None,
        resume_after_draft: None,
        deferred: None,
        cleanup_required: false,
        title_epoch: 0,
        older: context::OlderContext::from_projection(&context)?,
        metadata: context.metadata,
        saved,
        batch: None,
        resolved_inputs: Default::default(),
        input_entry_ids: context
            .entries
            .iter()
            .chain(context.active_entries.iter())
            .filter_map(|entry| {
                entry.data["input"]["id"]
                    .as_str()
                    .map(|id| (id.to_owned(), entry.id.clone()))
            })
            .collect(),
        active_inputs: vec![],
        draft_receipts: Default::default(),
    };
    Ok((state, interrupted))
}

pub(super) fn receipts(record: &ConversationRecord) -> impl Iterator<Item = (String, Value)> + '_ {
    record
        .runtime
        .iter()
        .flat_map(|runtime| &runtime.events)
        .filter(|event| event.kind == "action_accepted")
        .map(|event| (event.run_id.clone(), event.data["action"].clone()))
}

impl<H: Host> Owner<H> {
    /// Save unsent input before deriving a conflict copy from the portable chat.
    pub async fn checkpoint_retained_draft(&self) -> Result<bool, String> {
        let _action = self
            .actions
            .try_lock()
            .map_err(|_| "native.ai.conversation.conflict")?;
        let mut state = self
            .state
            .try_lock()
            .map_err(|_| "native.ai.conversation.conflict")?;
        self.host.validate_session()?;
        if self.quiescence_for(&state) != Quiescence::Idle {
            return Err("native.ai.conversation.conflict".into());
        }
        let input = actions::draft(&state.snapshot.record);
        if input == Input::default() {
            return Ok(false);
        }
        let changed = self.save_retained_input(&mut state, &input).await?;
        if changed || state.snapshot.draft_too_large {
            self.publish(&mut state);
        }
        if state.snapshot.draft_too_large {
            return Err("native.ai.conversation.tooLargeToSave".into());
        }
        Ok(changed)
    }

    pub(super) async fn save_retained_input(
        &self,
        state: &mut State,
        input: &Input,
    ) -> Result<bool, String> {
        let draft = persistence::updated_draft(&state.metadata, input)?;
        if state.metadata.legacy_draft.as_ref() == Some(&draft) {
            state.snapshot.draft_too_large = false;
            return Ok(false);
        }
        let mut metadata = state.metadata.clone();
        metadata.legacy_draft = Some(draft);
        let saved = match self
            .host
            .update_metadata(metadata, state.metadata.revision)
            .await
        {
            Ok(saved) => saved,
            Err(failure) if failure.error == "native.ai.conversation.tooLargeToSave" => {
                state.snapshot.draft_too_large = true;
                return Ok(false);
            }
            Err(failure) => return Err(failure.error),
        };
        state.snapshot.draft_too_large = false;
        state.snapshot.record.revision = saved.revision;
        state.saved.revision = saved.revision;
        actions::set_draft(&mut state.saved, input.clone());
        state.metadata = saved;
        Ok(true)
    }

    pub(super) async fn save_competing_drafts(&self, state: &mut State) -> Result<(), String> {
        let incoming = state
            .metadata
            .legacy_draft
            .clone()
            .ok_or("native.ai.conversation.versionInvalid")?;
        self.host.preserve_draft(incoming).await?;
        let local = actions::draft(&state.snapshot.record);
        self.save_retained_input(state, &local).await?;
        Ok(())
    }

    /// Update the existing subscription after another writer installs a newer
    /// history. Reading past runs does not resume them or write recovery records.
    pub async fn refresh_retained(&self) -> Result<(), String> {
        self.host.validate_session()?;
        let (revision, development) = {
            let state = self.state.lock().await;
            (state.metadata.revision, state.metadata.development.clone())
        };
        let Some(context) = self.host.load_after(revision, development.clone()).await? else {
            return Ok(());
        };
        let (mut fresh, _) = load_state(self.host.as_ref(), context).await?;
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let mut state = self.state.lock().await;
                self.host.validate_session()?;
                if fresh.metadata.id != state.metadata.id {
                    return Err("native.ai.conversation.invalidId".into());
                }
                // An origin translation changes the relationship, not the transcript
                // revision. Never apply a stale read over a later translation.
                if fresh.metadata.revision < state.metadata.revision
                    || (fresh.metadata.revision == state.metadata.revision
                        && (state.metadata.revision != revision
                            || state.metadata.development != development
                            || fresh.metadata.development == development))
                {
                    return Ok(());
                }
                match self.quiescence_for(&state) {
                    Quiescence::Active => (),
                    Quiescence::CleanupRequired | Quiescence::PersistenceFailed => return Ok(()),
                    Quiescence::Idle => {
                        let draft = actions::draft(&state.snapshot.record);
                        let base = persistence::stored_draft(&state.metadata)?;
                        let mut result = Ok(());
                        if state.snapshot.draft_too_large || draft != base {
                            fresh.snapshot.draft_too_large = state.snapshot.draft_too_large;
                            let incoming = actions::draft(&fresh.snapshot.record);
                            let competing = incoming != base
                                && incoming != draft
                                && incoming != Input::default();
                            actions::set_draft(&mut fresh.snapshot.record, draft);
                            if competing {
                                result = self.save_competing_drafts(&mut fresh).await;
                                if let Err(error) = &result {
                                    state.resume_after_draft = Some(fresh.snapshot.phase);
                                    fresh.snapshot.phase = Phase::PersistenceFailed;
                                    fresh.snapshot.error = Some(error.clone());
                                }
                            }
                        }
                        let mut accepted = self.receipts.lock().unwrap_or_else(|e| e.into_inner());
                        for (id, receipt) in receipts(&fresh.snapshot.record) {
                            accepted.entry(id).or_insert(receipt);
                        }
                        fresh.snapshot.position = state.snapshot.position;
                        state.snapshot = fresh.snapshot;
                        state.saved = fresh.saved;
                        state.metadata = fresh.metadata;
                        state.older = fresh.older;
                        state.input_entry_ids = fresh.input_entry_ids;
                        state.resolved_inputs.clear();
                        self.publish(&mut state);
                        return result;
                    }
                }
            }
            changed.await;
        }
    }
}
