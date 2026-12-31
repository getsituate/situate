use super::*;
use crate::ai_conversations::Context;
use situate_agent::{Progress, ProgressSink};
use std::sync::{Arc, Mutex as StdMutex};

pub(super) struct NativeRequest {
    pub key: RunKey,
    pub run_id: String,
    pub request_id: String,
    pub kind: RequestKind,
    pub sequence: u64,
    pub messages: Vec<Value>,
    pub definitions: Vec<Value>,
    pub max_tokens: Option<u64>,
}

pub(super) fn descriptor(choice: &model::Choice) -> Result<Value, String> {
    if let Some(model) = &choice.discovered {
        return model
            .descriptor(&choice.connection)
            .ok_or_else(|| "native.ai.model.chooseCatalog".into());
    }
    if choice.connection.provider == "custom" {
        return Ok(serde_json::json!({
            "id":choice.model,"name":choice.model,"provider":"custom",
            "api":"openai-completions","baseUrl":choice.connection.endpoint,
            "input":["text"],"reasoning":false,"cost":null,
            "contextWindow":32768,"maxTokens":4096,
            "compat":{"supportsStore":false,"supportsDeveloperRole":false,
                "supportsReasoningEffort":false,"supportsUsageInStreaming":false,
                "maxTokensField":"max_tokens"}
        }));
    }
    legacy_descriptor(choice)
}

#[cfg(not(any(test, feature = "native-smoke")))]
fn legacy_descriptor(_: &model::Choice) -> Result<Value, String> {
    Err("native.ai.model.chooseCatalog".into())
}

#[cfg(any(test, feature = "native-smoke"))]
fn legacy_descriptor(choice: &model::Choice) -> Result<Value, String> {
    let catalog: Value = serde_json::from_str(CATALOG).map_err(|_| NETWORK_ERROR)?;
    let mut descriptor = catalog["providers"]
        .as_array()
        .and_then(|providers| {
            providers
                .iter()
                .find(|p| p["id"] == choice.connection.provider)
        })
        .and_then(|provider| provider["models"].as_array())
        .and_then(|models| models.iter().find(|m| m["id"] == choice.model))
        .cloned()
        .ok_or_else(|| "native.ai.model.chooseCatalog".to_owned())?;
    if choice.connection.provider == "openai" && choice.connection.auth == Some(AuthKind::Oauth) {
        descriptor["compat"]["supportsMaxOutputTokens"] = serde_json::json!(false);
        descriptor["compat"]["requiresDeveloperRole"] = serde_json::json!(true);
    }
    Ok(descriptor)
}

pub(super) async fn execute(
    context: &Context,
    request: NativeRequest,
    progress: Option<ProgressSink>,
    cancel: CancellationToken,
) -> Result<Value, String> {
    let state = context.app.state::<Ai>();
    let (token, choice) = context.control(|| {
        state.dispatch_request(
            &request.key,
            &request.run_id,
            &request.request_id,
            request.kind,
            request.sequence,
        )
    })?;
    let diagnostic = crate::diagnostics::Operation::begin(
        &context.app,
        &context.window,
        &context.scope,
        crate::diagnostics::OperationKind::Model(request.kind),
        None,
    );
    let result = {
        let operation = execute_admitted(
            context,
            &request,
            choice,
            token.clone(),
            progress,
            diagnostic.as_ref(),
        );
        tokio::pin!(operation);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                token.cancel();
                operation.await
            }
            result = &mut operation => result,
        }
    };
    state.finish_request(&request.key, &request.run_id, &request.request_id)?;
    if let Some(diagnostic) = diagnostic {
        diagnostic.model_result(&result);
    }
    result
}

// A queued snapshot can already be waiting for iOS file coordination when
// the runtime polls the result. Only credential rotation needs continued access.
pub(super) fn rotation_access(
    connection: &Connection,
    lock: situate_core::ai_storage::StorageLock,
    storage: Storage,
) -> Option<(situate_core::ai_storage::StorageLock, Storage)> {
    connection
        .oauth
        .as_ref()
        .is_some_and(|grant| grant.expired())
        .then_some((lock, storage))
}

async fn execute_admitted(
    context: &Context,
    request: &NativeRequest,
    choice: model::Choice,
    token: CancellationToken,
    progress: Option<ProgressSink>,
    diagnostic: Option<&crate::diagnostics::Operation>,
) -> Result<Value, String> {
    let descriptor = descriptor(&choice)?;
    let (api, url, fixed_headers) = choice.target()?;
    let prepared = crate::ai_protocol::build_request(
        &api,
        &descriptor,
        &choice.thinking,
        &request.messages,
        &request.definitions,
        request.max_tokens,
    )?;
    model::validate_payload(&choice, &prepared.body)?;
    validate_headers(&api, &prepared.headers)?;
    let body = serde_json::to_string(&prepared.body).map_err(|_| NETWORK_ERROR)?;
    if body.len() > 32 * 1024 * 1024 {
        return Err("native.ai.conversation.tooLargeToSend".into());
    }
    let state = context.app.state::<Ai>();
    let gate = state.credential_guard(&context.scope, &token).await?;
    let prepared_context = context.clone();
    let prepared_choice = choice.clone();
    let prepared_token = token.clone();
    let (connection, rotation) = context
        .blocking(move || {
            prepared_context.with_location(|location| {
                if prepared_token.is_cancelled() {
                    return Err("native.ai.response.stopped".into());
                }
                let storage = storage(&prepared_context.app, location)?;
                let lock = storage.lock_credentials()?;
                let connection = load_connection_for_use(
                    &storage,
                    &prepared_context.app,
                    prepared_choice.connection.connection_id.as_deref(),
                )?;
                // Catalog availability is checked at turn admission, not between tool calls.
                model::validate_snapshot(&prepared_choice, &connection.config)?;
                let rotation = rotation_access(&connection, lock, storage);
                Ok((connection, rotation))
            })
        })
        .await?;
    let connection = match rotation {
        Some((lock, storage)) => {
            let result = refresh(context, storage, connection, token.clone(), diagnostic).await;
            publish_renewal(lock, || result, || access_changed(context))?
        }
        None => connection,
    };
    let credential = connection.credential_fingerprint();
    let generation = state
        .access_state(&context.scope, choice.connection.connection_id.as_deref())?
        .generation;
    drop(gate);
    context.validate()?;
    if token.is_cancelled() {
        return Err("native.ai.response.stopped".into());
    }
    request_local_network_permission(&context.app, &connection.config).await?;
    let mut headers = prepared.headers;
    headers.extend(fixed_headers);
    #[cfg(feature = "native-smoke")]
    let (url, body) = crate::agent_e2e::provider_request(&api, &url, &body)?;
    #[cfg(feature = "native-smoke")]
    if crate::agent_e2e::enabled() {
        headers.insert(
            "x-situate-test-kind".into(),
            match request.kind {
                RequestKind::Main => "main",
                RequestKind::Compaction => "compaction",
                RequestKind::Comment => "comment",
                RequestKind::Title => "title",
            }
            .into(),
        );
    }
    let assembler = Arc::new(StdMutex::new(crate::ai_protocol::Assembler::new(
        &api,
        descriptor,
        crate::ai_conversations::now_ms(),
    )?));
    let callback_assembler = assembler.clone();
    let (partial_send, mut partial_receive) = tokio::sync::watch::channel(None::<Value>);
    let mut capture = context
        .app
        .try_state::<crate::model_failure_capture::ModelFailureCapture>()
        .and_then(|state| state.start(&context.app));
    let body_capture = &mut capture;
    let mut timing = StreamTiming::default();
    let stream = &mut timing;
    let mut transport = Box::pin(send(
        (connection, api, url, body, headers),
        token.clone(),
        move |frame| {
            if matches!(frame, Frame::Headers { .. }) {
                stream.headers();
            }
            if let Frame::Data { bytes } = frame {
                let started = stream.data();
                if let Some(capture) = body_capture {
                    capture.push(&bytes);
                }
                let result = callback_assembler
                    .lock()
                    .map_err(|_| NETWORK_ERROR)?
                    .push(&bytes)
                    .map(|partial| {
                        if let Some(message) = partial {
                            partial_send.send_replace(Some(message));
                        }
                    });
                stream.processed(started);
                return result;
            }
            Ok(())
        },
        diagnostic,
    ));
    let mut progress_error = None;
    let mut progress_time = Duration::ZERO;
    let transport_result = loop {
        tokio::select! {
            result = &mut transport => break result,
            changed = partial_receive.changed(), if progress.is_some() && progress_error.is_none() => {
                if changed.is_err() { continue; }
                let started = tokio::time::Instant::now();
                let partial = partial_receive.borrow_and_update().clone();
                if let (Some(progress),Some(partial))=(&progress,partial)
                    && let Err(error)=progress.send(Progress::PartialMessage(partial)).await {
                    progress_error=Some(error);
                    token.cancel();
                }
                progress_time += started.elapsed();
            }
        }
    };
    drop(transport);
    if let Some(diagnostic) = diagnostic {
        timing.report(diagnostic, progress_time);
    }
    let mut assembler = Arc::try_unwrap(assembler)
        .map_err(|_| NETWORK_ERROR)?
        .into_inner()
        .map_err(|_| NETWORK_ERROR)?;
    let result = match transport_result {
        Err(error) => Err(progress_error.unwrap_or(error)),
        Ok(()) => {
            context.validate()?;
            if let Some(error) = progress_error {
                return Err(error);
            }
            assembler.finalize()
        }
    };
    if let Err(error) = &result {
        if error == REJECTED
            && let Some(id) = choice.connection.connection_id.as_deref()
            && state.reject_request(&context.scope, id, generation, credential)?
        {
            access_changed(context);
        }
        if !token.is_cancelled() {
            if let (Some(diagnostic), Some(code)) = (diagnostic, assembler.provider_code) {
                diagnostic.provider_failure(code);
            }
            if let Some(capture) = capture {
                capture
                    .failed(context.app.clone(), model_error_code(error))
                    .await;
            }
        }
        if let Some(progress) = progress {
            let _ = progress
                .send(Progress::PartialMessage(assembler.partial()))
                .await;
        }
    }
    result
}

#[derive(Default)]
struct StreamTiming {
    headers: Option<tokio::time::Instant>,
    last_data: Option<tokio::time::Instant>,
    first_data: Option<Duration>,
    longest_gap: Duration,
    frames: Duration,
}

impl StreamTiming {
    fn headers(&mut self) {
        self.headers = Some(tokio::time::Instant::now());
    }

    fn data(&mut self) -> tokio::time::Instant {
        let now = tokio::time::Instant::now();
        if let Some(start) = self.headers {
            self.first_data.get_or_insert(now - start);
            self.longest_gap = self.longest_gap.max(now - self.last_data.unwrap_or(start));
            self.last_data = Some(now);
        }
        now
    }

    fn processed(&mut self, started: tokio::time::Instant) {
        self.frames += started.elapsed();
    }

    fn report(self, diagnostic: &crate::diagnostics::Operation, progress: Duration) {
        if let Some(start) = self.headers {
            let end = tokio::time::Instant::now();
            diagnostic.model_stream(
                end - start,
                self.first_data,
                self.longest_gap.max(end - self.last_data.unwrap_or(start)),
                self.frames,
                progress,
            );
        }
    }
}

fn access_changed(context: &Context) {
    let _ = context
        .app
        .emit_to(&context.window, "ai-models-changed", &context.scope);
}

pub(super) fn publish_renewal<T>(
    lock: situate_core::ai_storage::StorageLock,
    finish: impl FnOnce() -> T,
    notify: impl FnOnce(),
) -> T {
    // A status read may need the lock for recovery and can schedule discovery for a stale catalog.
    drop(lock);
    let result = finish();
    notify();
    result
}

impl Ai {
    pub(super) async fn renew_access(
        &self,
        scope: &str,
        id: &str,
        renew: impl Future<Output = Result<Connection, String>>,
    ) -> Result<Connection, String> {
        let key = (scope.to_owned(), id.to_owned());
        let renewal = Arc::new(());
        {
            let mut states = self.access.lock().map_err(|_| NETWORK_ERROR)?;
            let state = states.entry(key.clone()).or_default();
            // Only a live request can distinguish its pending marker from an interrupted rotation.
            state.renewal = Arc::downgrade(&renewal);
        }
        let result = renew.await;
        let mut states = self.access.lock().map_err(|_| NETWORK_ERROR)?;
        let state = states.entry(key).or_default();
        drop(renewal);
        state.generation = state.generation.checked_add(1).ok_or(NETWORK_ERROR)?;
        state.issue = match &result {
            Ok(_) => None,
            // Rejection belongs to the saved grant, not to a later replacement with the same ID.
            Err(error) if error == REJECTED => None,
            Err(error) if error == "native.ai.response.stopped" => state.issue,
            Err(_) => Some(AccessIssue::RefreshFailed),
        };
        match result {
            Err(error) if error == crate::openai_oauth::ERROR => Err(REFRESH_FAILED.into()),
            other => other,
        }
    }
}

fn rotation_bytes(connection: &mut Connection) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec(&connection).map_err(|_| KEY_ERROR)?;
    if bytes.len() <= situate_core::ai_storage::connections::CONNECTION_BYTES
        || connection
            .oauth
            .as_ref()
            .is_some_and(|grant| grant.refresh_block.is_some())
    {
        return Ok(bytes);
    }
    // A longer replacement grant takes priority over the reconstructible model catalog.
    connection.catalog.take().ok_or(KEY_ERROR)?;
    serde_json::to_vec(connection).map_err(|_| KEY_ERROR.into())
}

pub(super) fn begin_rotation(
    storage: &Storage,
    keys: &impl KeyStore,
    connection: &mut Connection,
) -> Result<CredentialSnapshot, String> {
    connection.check_renewal()?;
    let snapshot = credential_snapshot(storage, connection, keys)?;
    // A provider can consume the old grant even if the app stops before saving its replacement.
    let previous = connection
        .oauth
        .as_mut()
        .ok_or(KEY_ERROR)?
        .refresh_block
        .replace(crate::openai_oauth::RefreshBlock::Unconfirmed);
    let bytes = rotation_bytes(connection);
    connection.oauth.as_mut().ok_or(KEY_ERROR)?.refresh_block = previous;
    let marker = bytes?;
    if let Err(error) = save_rotated_credentials(storage, keys, &snapshot, &marker) {
        // Cleanup can fail after publishing the marker. Only undo our own write, before dispatch.
        storage.recover_connection_publication(keys)?;
        discovery::ensure_unchanged(storage, &snapshot.record)?;
        let saved = storage
            .load_connection(keys, &snapshot.record.id)?
            .ok_or(KEY_ERROR)?;
        if saved.as_slice() == marker {
            connection.oauth.as_mut().ok_or(KEY_ERROR)?.refresh_block =
                Some(crate::openai_oauth::RefreshBlock::Retryable);
            save_rotated_credentials(storage, keys, &snapshot, &rotation_bytes(connection)?)?;
        }
        return Err(error);
    }
    Ok(snapshot)
}

pub(super) fn finish_rotation(
    storage: &Storage,
    keys: &impl KeyStore,
    snapshot: CredentialSnapshot,
    mut connection: Connection,
    result: Result<crate::openai_oauth::Credential, String>,
) -> Result<Connection, String> {
    let outcome = match result {
        Ok(grant) => {
            connection.oauth = Some(grant);
            Ok(())
        }
        Err(error) if error == REFRESH_UNCONFIRMED => return Err(error),
        Err(error) => {
            use crate::openai_oauth::RefreshBlock;
            let grant = connection.oauth.as_mut().ok_or(KEY_ERROR)?;
            grant.refresh_block = match error.as_str() {
                REJECTED => Some(RefreshBlock::Rejected),
                "native.ai.response.stopped" => grant.refresh_block,
                _ => Some(RefreshBlock::Retryable),
            };
            Err(error)
        }
    };
    let bytes = rotation_bytes(&mut connection)?;
    save_rotated_credentials(storage, keys, &snapshot, &bytes)?;
    outcome.map(|()| connection)
}

pub(super) trait RotationScope {
    fn validate_dispatch(&self) -> Result<(), String>;

    async fn with_storage<T: Send + 'static>(
        &self,
        operation: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String>;
}

impl RotationScope for Context {
    fn validate_dispatch(&self) -> Result<(), String> {
        self.validate()
    }

    async fn with_storage<T: Send + 'static>(
        &self,
        operation: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let context = self.clone();
        self.blocking(move || context.with_location(|_| operation()))
            .await
    }
}

pub(super) async fn refresh(
    context: &Context,
    storage: Storage,
    connection: Connection,
    token: CancellationToken,
    diagnostic: Option<&crate::diagnostics::Operation>,
) -> Result<Connection, String> {
    refresh_with(
        context,
        (&context.app.state::<Ai>(), &context.scope),
        storage,
        connection,
        token,
        OsKeys(context.app.clone()),
        |old, cancel| async move { crate::openai_oauth::refresh(&old, &cancel, diagnostic).await },
    )
    .await
}

pub(super) async fn refresh_with<Fut>(
    context: &impl RotationScope,
    (state, scope): (&Ai, &str),
    storage: Storage,
    mut connection: Connection,
    token: CancellationToken,
    keys: impl KeyStore + Send + 'static,
    dispatch: impl FnOnce(crate::openai_oauth::Credential, CancellationToken) -> Fut,
) -> Result<Connection, String>
where
    Fut: Future<Output = Result<crate::openai_oauth::Credential, String>>,
{
    let Some(old) = connection.oauth.clone().filter(|c| c.expired()) else {
        return Ok(connection);
    };
    let id = connection.config.connection_id.clone().ok_or(KEY_ERROR)?;
    let renew = async {
        if token.is_cancelled() {
            return Err("native.ai.response.stopped".into());
        }
        let (storage, connection, keys, expected) = context
            .with_storage(move || {
                let expected = begin_rotation(&storage, &keys, &mut connection)?;
                Ok((storage, connection, keys, expected))
            })
            .await?;
        // Rotating credentials must be retained even when Stop arrives after dispatch.
        let result = if token.is_cancelled() {
            Err("native.ai.response.stopped".into())
        } else {
            context.validate_dispatch()?;
            dispatch(old, CancellationToken::new()).await
        };
        context
            .with_storage(move || finish_rotation(&storage, &keys, expected, connection, result))
            .await
    };
    state.renew_access(scope, &id, renew).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{diagnostics::OperationKind, openai_oauth::diagnostic_tests::Capture};
    use tokio::time::advance;

    #[test]
    fn model_failures_distinguish_protocol_and_storage_without_copying_messages() {
        for (error, code) in [
            ("native.ai.protocol.providerRejected", "provider_rejected"),
            ("native.ai.protocol.incompleteStream", "incomplete_stream"),
            ("native.ai.protocol.invalidData", "invalid_response"),
            ("native.ai.access.keyStorage", "credential_unavailable"),
            ("native.ai.request.refreshFailed", "token_refresh_failed"),
            ("PRIVATE_MESSAGE", "unknown"),
        ] {
            let capture = Capture::new();
            capture
                .operation_kind(OperationKind::Model(RequestKind::Main), None)
                .model_result(&Err(error.into()));
            let records = capture.records();
            assert_eq!(records.last().unwrap()["attributes"]["error_code"], code);
            assert!(
                !serde_json::to_string(&records)
                    .unwrap()
                    .contains("PRIVATE_MESSAGE")
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn summary_diagnostics_separate_stream_gaps_from_local_work_without_content() {
        let capture = Capture::new();
        let operation = capture.operation_kind(OperationKind::Model(RequestKind::Compaction), None);
        let mut timing = StreamTiming::default();
        timing.headers();
        advance(Duration::from_secs(2)).await;
        let first = timing.data();
        advance(Duration::from_millis(150)).await;
        timing.processed(first);
        advance(Duration::from_millis(4850)).await;
        let second = timing.data();
        timing.processed(second);
        advance(Duration::from_secs(1)).await;
        timing.report(&operation, Duration::from_millis(25));
        operation.model_result(&Ok(serde_json::json!({
            "content": "PRIVATE_SUMMARY",
            "usage": {"input": 32000, "output": 2300, "details": "PRIVATE_USAGE"}
        })));

        let records = capture.records();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0]["attributes"]["request_kind"], "compaction");
        let stream = &records[1]["attributes"];
        assert_eq!(stream["stage"], "stream_timing");
        assert_eq!(stream["body_ms"], 8000.0);
        assert_eq!(stream["first_data_ms"], 2000.0);
        assert_eq!(stream["max_gap_ms"], 5000.0);
        assert_eq!(stream["frame_ms"], 150.0);
        assert_eq!(stream["progress_ms"], 25.0);
        assert_eq!(records[1]["context"], records[2]["context"]);
        let finished = &records[2]["attributes"];
        assert_eq!(finished["request_kind"], "compaction");
        assert_eq!(finished["input_tokens"], 32000);
        assert_eq!(finished["output_tokens"], 2300);
        assert_eq!(finished["outcome"], "success");
        let serialized = serde_json::to_string(&records).unwrap();
        assert!(!serialized.contains("PRIVATE_"));
    }
}
