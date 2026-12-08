use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};

use security_framework::os::macos::keychain::{
    CreateOptions, KeychainUserInteractionLock, SecKeychain,
};
use serde::Deserialize;
use tauri::{Manager, utils::config::AppDirectoriesOverride};

use crate::sync_account::{Service, local_http::LocalHttp};

const INVALID: &str = "Invalid synchronization smoke isolation";
const MAIL: &str = "Could not read the synchronization smoke email";
const SIGN_IN_SUBJECT: &str = "Situate sign-in code";
const RESTART_SUBJECT: &str = "Situate sync restart code";
const COPY_DELETION_SUBJECT: &str = "Situate synced copy deletion code";
const ACCOUNT_DELETION_SUBJECT: &str = "Situate account deletion code";
static STEP: OnceLock<&str> = OnceLock::new();
static VAULT: OnceLock<Mutex<SecKeychain>> = OnceLock::new();
static NO_DIALOGS: OnceLock<KeychainUserInteractionLock> = OnceLock::new();
static LEGACY_SIGN_IN_LEASE: Mutex<Option<fs::File>> = Mutex::new(None);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Handoff {
    api_port: u16,
    mail_port: u16,
    ca: String,
    namespace: String,
    email: String,
}

pub(crate) fn reuses_profile() -> bool {
    matches!(
        STEP.get().copied(),
        Some("returning" | "replace-key" | "receiver-resume" | "resume-setup" | "quota-check")
    )
}

pub(crate) fn active() -> bool {
    STEP.get().is_some()
}

pub(crate) fn publisher() -> bool {
    STEP.get() == Some(&"publisher")
}

pub(crate) fn before_receive_commit() {
    if STEP.get() == Some(&"receiver") {
        super::progress(
            "",
            "sync-receive-first-owner-installed",
            serde_json::Value::Null,
        );
        // Keep the writer and cursor leases until the native runner kills this process.
        std::thread::sleep(std::time::Duration::from_secs(30));
    }
}

pub(crate) fn after_first_staged_unit(uploaded: u64, total: u64) {
    if STEP.get() == Some(&"setup")
        && uploaded > 0
        && uploaded < total
        && std::env::var("SITUATE_SMOKE_INTERRUPT_UPLOAD").as_deref() == Ok("1")
    {
        super::progress("", "sync-first-unit-staged", serde_json::Value::Null);
        // Keep the publication intent in place until the runner kills this process.
        std::thread::sleep(Duration::from_secs(30));
    }
}

pub(crate) fn returning_trace(stage: &'static str) {
    if STEP.get() == Some(&"returning") {
        super::progress("", stage, serde_json::Value::Null);
    }
}

pub(crate) fn publication_trace(stage: &'static str) {
    if matches!(STEP.get().copied(), Some("setup" | "publisher" | "restart")) {
        super::progress("", stage, serde_json::Value::Null);
    }
}

pub(crate) fn watchdog_seconds() -> u64 {
    if matches!(
        STEP.get().copied(),
        Some("publisher" | "receiver" | "receiver-resume")
    ) {
        380
    } else {
        150
    }
}

pub(crate) fn prepare_context(
    context: &mut tauri::Context<tauri::Wry>,
) -> Result<(), &'static str> {
    let mut args = std::env::args().skip(1);
    let Some(arg) = args.next() else {
        return Ok(());
    };
    let Some(step) = arg.strip_prefix("--sync-workspace-smoke=") else {
        return if arg == "--sync-workspace-smoke" {
            Err(INVALID)
        } else {
            Ok(())
        };
    };
    let step = match step {
        "setup" => "setup",
        "resume-setup" => "resume-setup",
        "returning" => "returning",
        "replace-key" => "replace-key",
        "quota-setup" => "quota-setup",
        "quota-check" => "quota-check",
        "quota-restore" => "quota-restore",
        "restore" => "restore",
        "restart" => "restart",
        "restart-restore" => "restart-restore",
        "copy-deletion" => "copy-deletion",
        "account-deletion" => "account-deletion",
        "publisher" => "publisher",
        "receiver" => "receiver",
        "receiver-resume" => "receiver-resume",
        _ => return Err(INVALID),
    };
    let Some(AppDirectoriesOverride::Root(parent)) = &context.config().app.app_directories_override
    else {
        return Err(INVALID);
    };
    let owner = std::env::var("SITUATE_SMOKE_OWNER").map_err(|_| INVALID)?;
    let root = parent.join(match step {
        "returning" | "replace-key" | "resume-setup" => "setup",
        "quota-check" => "quota-setup",
        "receiver-resume" => "receiver",
        _ => step,
    });
    if !cfg!(debug_assertions)
        || args.next().is_some()
        || crate::agent_e2e::enabled()
        || context.config().identifier != "dev.situate.client.smoke"
        || !parent.ends_with(format!(".situate-test-runs/{owner}/isolation"))
        || uuid::Uuid::parse_str(&owner).is_err()
        || std::env::var_os("SITUATE_SMOKE_ROOT")
            .map(PathBuf::from)
            .as_ref()
            != Some(&root)
        || root.canonicalize().map_err(|_| INVALID)? != root
        || !private_directory(parent)?
        || !private_directory(&root)?
        || read_private(&parent.join(".smoke-owner"), 36)? != owner
        || read_private(&root.join(".smoke-owner"), 36)? != owner
    {
        return Err(INVALID);
    }
    STEP.set(step).map_err(|_| INVALID)?;
    context.config_mut().app.app_directories_override = Some(AppDirectoriesOverride::Root(root));
    Ok(())
}

fn private_directory(path: &Path) -> Result<bool, &'static str> {
    let info = fs::symlink_metadata(path).map_err(|_| INVALID)?;
    Ok(info.is_dir() && info.mode() & 0o077 == 0)
}

fn read_private(path: &Path, max: u64) -> Result<String, &'static str> {
    use std::io::Read;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| INVALID)?;
    let info = file.metadata().map_err(|_| INVALID)?;
    if !info.is_file() || info.nlink() != 1 || info.mode() & 0o077 != 0 || info.len() > max {
        return Err(INVALID);
    }
    let mut text = String::new();
    (&mut file)
        .take(max + 1)
        .read_to_string(&mut text)
        .map_err(|_| INVALID)?;
    (text.len() as u64 <= max).then_some(text).ok_or(INVALID)
}

pub(super) fn service(
    app: &tauri::AppHandle,
    root: &Path,
) -> Result<Service, Box<dyn std::error::Error>> {
    let handoff: Handoff =
        serde_json::from_str(&read_private(&root.join("sync-smoke.json"), 8192)?)
            .map_err(|_| INVALID)?;
    let owner = read_private(&root.join(".smoke-owner"), 36)?;
    if handoff.api_port == 0
        || handoff.mail_port == 0
        || handoff.api_port == handoff.mail_port
        || handoff.email != format!("workspace-{owner}@example.test")
    {
        return Err(INVALID.into());
    }
    let http = LocalHttp::from_handoff(
        Some(&format!("https://127.0.0.1:{}", handoff.api_port)),
        Some(&handoff.ca),
        Some(&handoff.namespace),
    )
    .ok_or(INVALID)?;
    NO_DIALOGS
        .set(SecKeychain::disable_user_interaction()?)
        .map_err(|_| INVALID)?;
    let keychain = root.join("sync-smoke.keychain");
    let password_file = root.join("sync-smoke.keychain-password");
    let (mut vault, password) = if reuses_profile() {
        let password = read_private(&password_file, 32)?;
        if password.len() != 32 || !password.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(INVALID.into());
        }
        let mut exists = false;
        for path in [&keychain, &root.join("sync-smoke.keychain-db")] {
            match fs::symlink_metadata(path) {
                Ok(metadata) if metadata.is_file() && metadata.nlink() == 1 => exists = true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                _ => return Err(INVALID.into()),
            }
        }
        if !exists {
            return Err(INVALID.into());
        }
        (SecKeychain::open(&keychain)?, password)
    } else {
        let password = uuid::Uuid::new_v4().simple().to_string();
        let vault = CreateOptions::new()
            .password(&password)
            .prompt_user(false)
            .create(&keychain)?;
        if matches!(
            STEP.get().copied(),
            Some("setup" | "receiver" | "quota-setup")
        ) {
            write_private(&password_file, &password)?;
        }
        (vault, password)
    };
    vault.unlock(Some(&password))?;
    VAULT.set(Mutex::new(vault)).map_err(|_| INVALID)?;
    app.manage(handoff);
    if matches!(
        STEP.get().copied(),
        Some("setup" | "publisher" | "restart" | "quota-setup")
    ) {
        let location = situate_core::workspaces::create(root, "Garden")?;
        let path = Path::new(&location.handle);
        let _lease = crate::workspace_preparation::prepare_local(path)?;
        let mut files = situate_core::content::ContentStore::open(path)?;
        files.create_text("gate.md", "The garden gate opens at ten.\n")?;
        if STEP.get().copied() == Some("setup") {
            use situate_core::content::OperationOutcome;
            files.create_text("Café.md", "The garden opens on Friday.\n")?;
            if !matches!(
                files.move_entry("Café.md", "Café \"open\"?.md")?,
                OperationOutcome::Complete { .. }
            ) {
                return Err(INVALID.into());
            }
            let conversations = situate_core::ai_storage::Storage::open(path, &location.id)?;
            seed_conversations(&conversations)?;
            seed_plugin_history(path)?;
            let marker = path.join(".situate");
            fs::write(
                marker.join("appearance.json"),
                br#"{"version":1,"accent":"sky"}"#,
            )?;
            fs::write(
                marker.join("keyboard-shortcuts.json"),
                br#"{"version":1,"bindings":{"macos":{"navigation.files":"Meta+F8"}}}"#,
            )?;
            for file in [
                ".DS_Store",
                "history.git/refs/.DS_Store",
                "import-notes.txt",
            ] {
                fs::write(marker.join(file), b"Only on the source device")?;
            }
        }
        if publisher() {
            use situate_core::content::{OperationOutcome, SaveOutcome};
            let conversations = situate_core::ai_storage::Storage::open(path, &location.id)?;
            conversations.create_conversation("garden-00", "Earlier garden work")?;
            seed_work_history(&conversations)?;
            if !matches!(
                files.create_folder("seed-bed")?,
                OperationOutcome::Complete { .. }
            ) || !matches!(
                files.create_text("seed-bed/soil.txt", "Seedlings · 水\n")?,
                SaveOutcome::Saved { .. }
            ) || !matches!(
                files.create_text(
                    "schedule.md",
                    "---\nsituate-id: 'cd906f2c-d76e-4927-bb88-8ad0fa2b6101'\nowner: garden\n---\n\n- [ ] Plan beds <!-- situate-task-id: 83901d28-121a-4f08-a0c5-406aad7c7c17 -->\n[Task](situate:83901d28-121a-4f08-a0c5-406aad7c7c17)\n",
                )?,
                SaveOutcome::Saved { .. }
            ) {
                return Err(INVALID.into());
            }
        }
        let mut registry = situate_core::workspace_registry::Registry::default();
        registry.opened(location, true);
        registry.save(&root.join("workspaces-v1.json"))?;
    }
    Ok(Service::from_local_http(Some(http)))
}

fn seed_conversations(storage: &situate_core::ai_storage::Storage) -> Result<(), String> {
    use serde_json::json;
    use situate_core::conversation_history::HistoryEntry;

    let attachment = storage.put_attachment("text/plain", "garden.txt", b"Seedlings: two.\n")?;
    storage.create_conversation_with_draft(
        "garden-00",
        "Garden notes",
        "Review the attachment".into(),
        situate_core::conversation_runtime::Runtime {
            draft_attachments: vec![attachment],
            ..Default::default()
        },
        None,
        false,
    )?;
    seed_work_history(storage)?;
    let notes = "Water the seedlings after sunrise.\n".repeat(22_000);
    for ordinal in 1..85 {
        let id = format!("garden-{ordinal:02}");
        let chat = storage.create_conversation(&id, "Garden notes")?;
        let entry = HistoryEntry::new(
            "notes",
            None,
            "message",
            json!({"message":{"role":"user","timestamp":1,"content":notes}}),
        );
        storage.append_conversation_entries(&id, chat.revision, &[entry], Some("notes"))?;
    }
    Ok(())
}

fn seed_work_history(storage: &situate_core::ai_storage::Storage) -> Result<(), String> {
    use serde_json::json;
    use situate_core::conversation_history::HistoryEntry;

    let entry = |id, parent: Option<&str>, kind, data| {
        HistoryEntry::new(id, parent.map(str::to_owned), kind, data)
    };
    let records = [
        entry(
            "first",
            None,
            "message",
            json!({"message":{"role":"user","timestamp":1,"content":"Count the seedlings."}}),
        ),
        entry(
            "tool-call",
            Some("first"),
            "message",
            json!({"message":{"role":"assistant","timestamp":2,"stopReason":"toolUse","usage":null,"responseId":"fixture-provider-only","content":[{"type":"toolCall","id":"count","name":"list_garden","arguments":{"localValue":"fixture-provider-only"}}]}}),
        ),
        entry(
            "tool-result",
            Some("tool-call"),
            "message",
            json!({"message":{"role":"toolResult","toolCallId":"count","toolName":"list_garden","timestamp":3,"isError":false,"content":[{"type":"text","text":"There are two seedlings."}],"details":{"localValue":"fixture-provider-only"}}}),
        ),
        entry(
            "tool-outcome",
            Some("tool-result"),
            "event",
            json!({"id":"outcome","runId":"run","sequence":1,"type":"tool_execution_end","data":{"toolCallId":"count","isError":false,"resultEntryId":"tool-result","durationMs":1,"outcome":"observed"}}),
        ),
    ];
    let chat = storage
        .read_conversation_metadata("garden-00")?
        .ok_or(INVALID)?;
    storage.append_conversation_entries(
        "garden-00",
        chat.revision,
        &records,
        Some("tool-outcome"),
    )?;
    Ok(())
}

fn seed_plugin_history(path: &Path) -> Result<(), String> {
    use situate_core::plugins::{
        scheduling::{Action, CatchUp, Definition, Rule, store},
        sources,
    };
    let id = "garden-review";
    sources::create(path, id)?;
    sources::write(
        path,
        id,
        "plugin.json",
        r#"{"id":"garden-review","schemaVersion":3,"name":"Garden Review","description":"Synthetic garden review","skills":["SKILL.md"]}"#,
        None,
    )?;
    sources::write(path, id, "SKILL.md", "Review the garden notes.\n", None)?;
    let device = uuid::Uuid::from_u128(0x2d61023dd3754ecb99c6bffd6d20fd50);
    let epoch = uuid::Uuid::from_u128(0xc03c98572be4432ea628c02419925e04);
    let revision = sources::snapshot(path, id)?.revision;
    store::remember_activation(
        path,
        id,
        &revision,
        &store::ActivationOrigin {
            device,
            time_zone: Some("Etc/UTC".into()),
        },
    )?;
    let rule = Rule::Interval {
        start: 100,
        seconds: 60,
    };
    let schedule = store::Schedule {
        definition: Definition {
            id: "daily".into(),
            title: "Daily review".into(),
            description: String::new(),
            rule: rule.clone(),
            catch_up: CatchUp::Latest,
            allow_multiple_devices: false,
            action: Action::Agent {
                prompt: "Summarize the garden notes".into(),
            },
        },
        rule,
        selected: [(device, 100)].into_iter().collect(),
        paused: false,
        withdrawn: false,
        epoch,
    };
    store::save_schedules(
        path,
        id,
        &[("daily".into(), schedule)].into_iter().collect(),
    )?;
    let mut progress = store::Progress::default();
    progress.advance(
        epoch,
        store::Run {
            due: 160,
            status: store::Status::Completed,
            conversation: Some("garden-00".into()),
        },
    );
    store::save_progress(path, id, "daily", store::Stream::manual(device), &progress)
}

pub(crate) fn with_vault<T>(
    operation: impl FnOnce(&SecKeychain) -> Result<T, crate::device_secret::Error>,
) -> Option<Result<T, crate::device_secret::Error>> {
    active().then(|| {
        use crate::device_secret::Error;
        let keychain = VAULT
            .get()
            .ok_or(Error::Unavailable)?
            .lock()
            .map_err(|_| Error::Failed)?;
        operation(&keychain)
    })
}

async fn code(
    handoff: &Handoff,
    expected: usize,
    subject: Option<&str>,
) -> Result<String, &'static str> {
    let origin = format!("http://127.0.0.1:{}", handoff.mail_port);
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|_| MAIL)?;
    async fn get(http: &reqwest::Client, url: String) -> Result<serde_json::Value, &'static str> {
        let mut response = http.get(url).send().await.map_err(|_| MAIL)?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(MAIL);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| MAIL)? {
            if bytes.len() + chunk.len() > 32768 {
                return Err(MAIL);
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| MAIL)
    }
    for _ in 0..30 {
        let listing = get(&http, format!("{origin}/api/v1/messages")).await?;
        let messages: Vec<_> = listing["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|message| {
                message["To"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|address| address["Address"] == handoff.email)
                    && subject.is_none_or(|subject| message["Subject"] == subject)
            })
            .collect();
        if messages.len() == expected {
            let id = messages[0]["ID"]
                .as_str()
                .filter(|id| {
                    !id.is_empty()
                        && id.len() <= 64
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                })
                .ok_or(MAIL)?;
            let message = get(&http, format!("{origin}/api/v1/message/{id}")).await?;
            if message["From"]["Address"] != "sync@example.test"
                || subject.is_some_and(|subject| message["Subject"] != subject)
            {
                return Err(MAIL);
            }
            let mut candidates = message["Text"]
                .as_str()
                .ok_or(MAIL)?
                .split(|c: char| !c.is_ascii_digit())
                .filter(|word| word.len() == 6);
            let code = candidates.next().ok_or(MAIL)?;
            return candidates
                .next()
                .is_none()
                .then(|| code.to_owned())
                .ok_or(MAIL);
        }
        if messages.len() > expected {
            return Err(MAIL);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(MAIL)
}

async fn pair_message(
    root: &Path,
    role: &str,
    action: &str,
    value: Option<String>,
) -> Result<String, &'static str> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let run = root.ancestors().nth(2).ok_or(INVALID)?;
    let socket = run
        .parent()
        .ok_or(INVALID)?
        .join(".native-vm-owners")
        .join(run.file_name().ok_or(INVALID)?)
        .join("pair.sock");
    let value = value.as_deref().unwrap_or_default();
    if action.len() > 16
        || !action.bytes().all(|b| b.is_ascii_alphabetic())
        || value.len() > 97
        || !value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'-'))
    {
        return Err(INVALID);
    }
    let request = if value.is_empty() {
        format!("{role} {action}")
    } else {
        format!("{role} {action} {value}")
    };
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut connection = tokio::net::UnixStream::connect(socket).await?;
        connection.write_all(request.as_bytes()).await?;
        connection.shutdown().await?;
        let mut reply = String::new();
        connection.take(100).read_to_string(&mut reply).await?;
        Ok::<_, std::io::Error>(reply)
    })
    .await
    .map_err(|_| INVALID)?
    .map_err(|_| INVALID)
}

fn write_private(path: &Path, contents: &str) -> Result<String, &'static str> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(contents.as_bytes()))
        .map_err(|_| INVALID)?;
    Ok(String::new())
}

fn save_mixed_conversation(
    app: &tauri::AppHandle,
    window: &str,
    scope: &str,
    id: &str,
) -> Result<(), String> {
    use serde_json::json;
    use situate_core::conversation_history::HistoryEntry;

    crate::workspaces::with_open_storage(app, window, scope, |location| {
        let storage = crate::ai::local_storage(app, location)?;
        let attachment =
            storage.put_attachment("image/png", "beds.png", b"\x89PNG\r\n\x1a\n\0\xff")?;
        let title = if id == "first-mixed-chat" {
            "First garden record"
        } else {
            "Next garden record"
        };
        let chat = storage.create_conversation(id, title)?;
        let user = HistoryEntry::new(
            "user-1",
            None,
            "message",
            json!({"message": {"role": "user", "timestamp": 1, "content": [
                {"type": "text", "text": "Check the beds."},
                {"type": "image", "mimeType": "image/png", "data": format!("attachment:{}", attachment.id)}
            ]}}),
        );
        let reply = HistoryEntry::new(
            "assistant-1",
            Some("user-1".into()),
            "message",
            json!({"message": {"role": "assistant", "timestamp": 2, "usage": null,
                "stopReason": "stop", "content": [{"type": "text", "text": "Check the soil."}]}}),
        );
        storage.append_conversation_entries(
            id,
            chat.revision,
            &[user, reply],
            Some("assistant-1"),
        )?;
        Ok(())
    })
}

fn continue_garden_conversation(
    app: &tauri::AppHandle,
    window: &str,
    scope: &str,
) -> Result<(), String> {
    use serde_json::json;
    use situate_core::conversation_history::HistoryEntry;

    crate::workspaces::with_open_storage(app, window, scope, |location| {
        let storage = crate::ai::local_storage(app, location)?;
        let chat = storage
            .read_conversation_metadata("garden-00")?
            .ok_or(INVALID)?;
        let attachment =
            storage.put_attachment("image/png", "garden-plan.png", b"\x89PNG\r\n\x1a\n\x01")?;
        super::progress(
            window,
            "sync-continuation-attachment-stored",
            serde_json::Value::Null,
        );
        let entries = [
            HistoryEntry::new(
                "water-request",
                chat.selected_entry_id,
                "message",
                json!({"message":{"role":"user","timestamp":4,"content":[{"type":"text","text":"When should I water the seedlings?"},{"type":"image","mimeType":"image/png","data":format!("attachment:{}", attachment.id)}]}}),
            ),
            HistoryEntry::new(
                "water-answer",
                Some("water-request".into()),
                "message",
                json!({"message":{"role":"assistant","timestamp":5,"stopReason":"stop","usage":null,"content":[{"type":"text","text":"Water the seedlings on Friday."}]}}),
            ),
            HistoryEntry::new(
                "water-run",
                Some("water-answer".into()),
                "run",
                json!({"id":"water","state":"completed","startedAt":4,"endedAt":5,"references":[]}),
            ),
        ];
        storage.append_conversation_entries(
            "garden-00",
            chat.revision,
            &entries,
            Some("water-run"),
        )?;
        super::progress(
            window,
            "sync-continuation-history-stored",
            serde_json::Value::Null,
        );
        Ok(())
    })
}

fn append_latch_reply(app: &tauri::AppHandle, window: &str, scope: &str) -> Result<(), String> {
    use serde_json::json;
    use situate_core::conversation_history::HistoryEntry;

    crate::workspaces::with_open_storage(app, window, scope, |location| {
        let storage = crate::ai::local_storage(app, location)?;
        let chat = storage
            .read_conversation_metadata("garden-00")?
            .ok_or(INVALID)?;
        if chat.selected_entry_id.as_deref() != Some("water-run") {
            return Err(INVALID.into());
        }
        let entries = [
            HistoryEntry::new(
                "latch-request",
                chat.selected_entry_id,
                "message",
                json!({"message":{"role":"user","timestamp":7,"content":[{"type":"text","text":"When should I fix the latch?"}]}}),
            ),
            HistoryEntry::new(
                "latch-answer",
                Some("latch-request".into()),
                "message",
                json!({"message":{"role":"assistant","timestamp":8,"stopReason":"stop","usage":null,"content":[{"type":"text","text":"Repair the latch tomorrow."}]}}),
            ),
            HistoryEntry::new(
                "latch-run",
                Some("latch-answer".into()),
                "run",
                json!({"id":"latch","state":"completed","startedAt":7,"endedAt":8,"references":[]}),
            ),
        ];
        storage.append_conversation_entries(
            "garden-00",
            chat.revision,
            &entries,
            Some("latch-run"),
        )?;
        Ok(())
    })
}

pub(super) async fn invoke(
    window: tauri::WebviewWindow,
    action: &str,
    key: Option<String>,
) -> Result<String, &'static str> {
    let app = window.app_handle();
    let root = app.path().app_data_dir().map_err(|_| INVALID)?;
    let exchange = root.parent().ok_or(INVALID)?;
    let recovery = exchange.join("recovery-key");
    let handoff = app.try_state::<Handoff>().ok_or(INVALID)?;
    match (STEP.get().copied(), window.label(), action) {
        (Some("setup" | "restart" | "quota-setup"), label, "saveKey")
            if label.starts_with("workspace-") =>
        {
            let key = key.ok_or(INVALID)?;
            situate_sync_protocol::RecoveryKey::parse(&key).map_err(|_| INVALID)?;
            write_private(&recovery, &key)
        }
        (Some("restart"), label, "email" | "code" | "restartCode" | "saveRestartCopy")
            if label.starts_with("workspace-") =>
        {
            match action {
                "email" => Ok(handoff.email.clone()),
                "code" => code(&handoff, 1, Some(SIGN_IN_SUBJECT)).await,
                "restartCode" => code(&handoff, 1, Some(RESTART_SUBJECT)).await,
                _ => {
                    let reference = uuid::Uuid::parse_str(key.as_deref().ok_or(INVALID)?)
                        .map_err(|_| INVALID)?;
                    write_private(&exchange.join("restart-copy"), &reference.to_string())
                }
            }
        }
        (Some("setup" | "resume-setup"), label, "holdLegacySignIn")
            if label.starts_with("workspace-") =>
        {
            let data = app.path().app_local_data_dir().map_err(|_| INVALID)?;
            if data != root {
                return Err(INVALID);
            }
            let mut slot = LEGACY_SIGN_IN_LEASE.lock().map_err(|_| INVALID)?;
            if slot.is_some() {
                return Err(INVALID);
            }
            *slot = app
                .state::<Service>()
                .hold_legacy_sign_in_for_smoke(&data, &handoff.email)
                .map_err(|_| INVALID)?;
            Ok(if slot.is_some() { "held" } else { "busy" }.into())
        }
        (Some("setup" | "resume-setup"), label, "releaseLegacySignIn")
            if label.starts_with("workspace-") =>
        {
            LEGACY_SIGN_IN_LEASE
                .lock()
                .map_err(|_| INVALID)?
                .take()
                .ok_or(INVALID)?;
            Ok(String::new())
        }
        (
            Some(
                step @ ("setup" | "returning" | "receiver-resume" | "replace-key" | "resume-setup"
                | "quota-check"),
            ),
            label,
            "assertSignInCount",
        ) if label.starts_with("workspace-") => {
            let expected = if matches!(
                step,
                "setup" | "replace-key" | "resume-setup" | "quota-check"
            ) {
                1
            } else {
                2
            };
            code(&handoff, expected, Some(SIGN_IN_SUBJECT))
                .await
                .map(|_| String::new())
        }
        (Some("quota-check"), label, "createLargeNote") if label.starts_with("workspace-") => {
            use std::io::Write;
            crate::workspaces::with_open_storage_root(
                app,
                label,
                key.as_deref().ok_or(INVALID)?,
                |workspace| {
                    let write = || -> std::io::Result<()> {
                        if workspace != root.join("Garden") {
                            return Err(std::io::ErrorKind::PermissionDenied.into());
                        }
                        let mut file = fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(workspace.join("large-note.bin"))?;
                        let mut state = 0xa97b_8c31_u32;
                        let mut bytes = vec![0; 1024 * 1024];
                        for _ in 0..12 {
                            for word in bytes.chunks_exact_mut(4) {
                                state ^= state << 13;
                                state ^= state >> 17;
                                state ^= state << 5;
                                word.copy_from_slice(&state.to_le_bytes());
                            }
                            file.write_all(&bytes)?;
                        }
                        file.sync_all()
                    };
                    write().map_err(|_| INVALID.to_owned())
                },
            )
            .map_err(|_| INVALID)?;
            Ok(String::new())
        }
        (Some("setup" | "publisher" | "resume-setup" | "quota-setup"), label, "email" | "code")
            if label.starts_with("workspace-") =>
        {
            if action == "email" {
                Ok(handoff.email.clone())
            } else {
                code(&handoff, 1, None).await
            }
        }
        (Some("receiver"), "main", "email") => Ok(handoff.email.clone()),
        (Some("receiver"), "main", "code") => code(&handoff, 2, None).await,
        (Some("receiver"), label, "email") if label.starts_with("workspace-") => {
            Ok(handoff.email.clone())
        }
        (Some(role @ ("publisher" | "receiver")), label, "reauthCode")
            if label.starts_with("workspace-") =>
        {
            let expected = if role == "publisher" { 3 } else { 4 };
            code(&handoff, expected, Some(SIGN_IN_SUBJECT)).await
        }
        (Some("receiver"), label, action @ ("saveFirstMixedChat" | "saveNextMixedChat"))
            if label.starts_with("workspace-") =>
        {
            let id = if action == "saveFirstMixedChat" {
                "first-mixed-chat"
            } else {
                "next-mixed-chat"
            };
            save_mixed_conversation(app, label, key.as_deref().ok_or(INVALID)?, id)
                .map_err(|_| INVALID)?;
            Ok(String::new())
        }
        (Some("publisher"), label, "reviseGardenPlugin") if label.starts_with("workspace-") => {
            use situate_core::plugins::sources;
            crate::workspaces::with_open_storage(
                app,
                label,
                key.as_deref().ok_or(INVALID)?,
                |location| {
                    let root = Path::new(&location.handle);
                    let before = sources::read(root, "garden-review", "SKILL.md")?;
                    sources::write(
                        root,
                        "garden-review",
                        "SKILL.md",
                        "Review the revised garden notes.\n",
                        Some(&before.revision),
                    )?;
                    Ok(())
                },
            )
            .map_err(|_| INVALID)?;
            Ok(String::new())
        }
        (Some("publisher"), label, "saveGardenPlugin") if label.starts_with("workspace-") => {
            crate::workspaces::with_open_storage(
                app,
                label,
                key.as_deref().ok_or(INVALID)?,
                |location| seed_plugin_history(Path::new(&location.handle)),
            )
            .map_err(|_| INVALID)?;
            Ok(String::new())
        }
        (Some("receiver"), label, "continueGardenConversation")
            if label.starts_with("workspace-") =>
        {
            continue_garden_conversation(app, label, key.as_deref().ok_or(INVALID)?)
                .map_err(|_| INVALID)?;
            Ok(String::new())
        }
        (Some("publisher"), label, "continueAfterDraft") if label.starts_with("workspace-") => {
            append_latch_reply(app, label, key.as_deref().ok_or(INVALID)?).map_err(|_| INVALID)?;
            Ok(String::new())
        }
        (Some(role @ ("publisher" | "receiver" | "receiver-resume")), label, action)
            if label == "main" || label.starts_with("workspace-") =>
        {
            pair_message(
                &root,
                if role == "receiver-resume" {
                    "receiver"
                } else {
                    role
                },
                action.strip_prefix("pair-").ok_or(INVALID)?,
                key,
            )
            .await
        }
        (Some("copy-deletion" | "account-deletion"), "main", "email") => Ok(handoff.email.clone()),
        (Some("copy-deletion" | "account-deletion"), "main", "code") => {
            code(&handoff, 2, Some(SIGN_IN_SUBJECT)).await
        }
        (Some("copy-deletion"), "main", "deletionCode") => {
            code(&handoff, 1, Some(COPY_DELETION_SUBJECT)).await
        }
        (Some("account-deletion"), "main", "deletionCode") => {
            code(&handoff, 1, Some(ACCOUNT_DELETION_SUBJECT)).await
        }
        (Some("restore" | "restart-restore" | "quota-restore"), "main", "email") => {
            Ok(handoff.email.clone())
        }
        (Some("restore" | "quota-restore"), "main", "code") => code(&handoff, 2, None).await,
        (Some("restart-restore"), "main", "code") => code(&handoff, 2, Some(SIGN_IN_SUBJECT)).await,
        (Some("restart-restore"), "main", "restartCopy") => {
            read_private(&exchange.join("restart-copy"), 36)
        }
        (Some("replace-key"), label, "saveReplacementKey") if label.starts_with("workspace-") => {
            let key = key.ok_or(INVALID)?;
            situate_sync_protocol::RecoveryKey::parse(&key).map_err(|_| INVALID)?;
            if key == read_private(&recovery, 128)? {
                return Err(INVALID);
            }
            write_private(&exchange.join("replacement-key"), &key)
        }
        (Some("restore"), "main", "readOldKey") => {
            let key = read_private(&recovery, 128)?;
            fs::remove_file(recovery).map_err(|_| INVALID)?;
            Ok(key)
        }
        (
            Some(step @ ("restore" | "restart-restore" | "quota-restore" | "copy-deletion")),
            "main",
            "readKey",
        ) => {
            let path = if step == "restore" {
                exchange.join("replacement-key")
            } else {
                recovery
            };
            let key = read_private(&path, 128)?;
            fs::remove_file(path).map_err(|_| INVALID)?;
            Ok(key)
        }
        _ => Err(INVALID),
    }
}

pub(super) fn inject(webview: &tauri::Webview<tauri::Wry>) -> tauri::Result<()> {
    let view = match (STEP.get().copied(), webview.label()) {
        (Some("setup"), label) if label.starts_with("workspace-") => "setup",
        (Some("quota-setup"), label) if label.starts_with("workspace-") => "quota-setup",
        (Some("quota-check"), "main") => "quota-check-chooser",
        (Some("quota-check"), label) if label.starts_with("workspace-") => "quota-check",
        (Some("quota-restore"), "main") => "quota-restore",
        (Some("returning" | "replace-key"), "main") => "returning-chooser",
        (Some("returning"), label) if label.starts_with("workspace-") => "returning",
        (Some("replace-key"), label) if label.starts_with("workspace-") => "replace-key",
        (Some("restore"), "main") => "restore",
        (Some("restart-restore"), "main") => "restart-restore",
        (Some("copy-deletion"), "main") => "copy-deletion",
        (Some("copy-deletion"), label) if label.starts_with("workspace-") => {
            "copy-deletion-restored"
        }
        (Some("account-deletion"), "main") => "account-deletion",
        (Some("restore" | "restart-restore" | "quota-restore"), label)
            if label.starts_with("workspace-") =>
        {
            "restored"
        }
        (Some("restart"), label) if label.starts_with("workspace-") => "restart",
        (Some("publisher"), label) if label.starts_with("workspace-") => "publisher",
        (Some("receiver"), "main") => "pair",
        (Some("receiver"), label) if label.starts_with("workspace-") => "receiver",
        (Some("resume-setup"), "main") => "resume-setup-chooser",
        (Some("resume-setup"), label) if label.starts_with("workspace-") => "resume-setup",
        (Some("receiver-resume"), "main") => "receiver-resume-chooser",
        (Some("receiver-resume"), label) if label.starts_with("workspace-") => "receiver-resume",
        _ => return Ok(()),
    };
    let pair = if matches!(
        view,
        "publisher" | "pair" | "receiver" | "receiver-resume" | "receiver-resume-chooser"
    ) {
        include_str!("sync-smoke-pair.js")
    } else {
        ""
    };
    let restart = if view == "restart" {
        include_str!("sync-smoke-restart.js")
    } else {
        ""
    };
    let deletion = if matches!(view, "copy-deletion" | "account-deletion") {
        include_str!("sync-smoke-deletion.js")
    } else {
        ""
    };
    webview.eval(format!(
        "window.syncSmokeStep = '{view}';\n{pair}\n{restart}\n{deletion}\n{}\n{}",
        include_str!("sync-smoke-publication.js"),
        include_str!("sync-smoke.js")
    ))
}
