use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};

#[cfg(target_os = "macos")]
use security_framework::os::macos::keychain::{
    CreateOptions, KeychainUserInteractionLock, SecKeychain,
};
use serde::Deserialize;
use situate_host::{SyncStorage, SyncStorageHost};
#[cfg(target_os = "macos")]
use std::os::unix::fs::MetadataExt;
use tauri::{Manager, utils::config::AppDirectoriesOverride};

use crate::sync_account::{Service, local_http::LocalHttp};

#[path = "sync_smoke_aging.rs"]
mod aging;

const INVALID: &str = "Invalid synchronization smoke isolation";
const MAIL: &str = "Could not read the synchronization smoke email";
const SIGN_IN_SUBJECT: &str = "Situate sign-in code";
const RESTART_SUBJECT: &str = "Situate sync restart code";
const COPY_DELETION_SUBJECT: &str = "Situate synced copy deletion code";
const ACCOUNT_DELETION_SUBJECT: &str = "Situate account deletion code";
static STEP: OnceLock<&str> = OnceLock::new();
static HOSTED: OnceLock<()> = OnceLock::new();
#[cfg(target_os = "macos")]
static VAULT: OnceLock<Mutex<SecKeychain>> = OnceLock::new();
#[cfg(target_os = "macos")]
static NO_DIALOGS: OnceLock<KeychainUserInteractionLock> = OnceLock::new();
static LEGACY_SIGN_IN_LEASE: Mutex<Option<fs::File>> = Mutex::new(None);
static QUOTA_CAPTURE_FAULT: Mutex<Option<QuotaCaptureFault>> = Mutex::new(None);
static CAPTURE_POLLS: Mutex<&str> = Mutex::new("idle");
static POLLS_FINISHED: std::sync::Condvar = std::sync::Condvar::new();

pub(crate) fn pause_for_capture_polls() -> bool {
    if STEP.get() != Some(&"receiver") {
        return false;
    }
    if aging::scale() {
        return aging::begin_capture();
    }
    let mut phase = CAPTURE_POLLS.lock().expect("capture poll lock");
    if *phase != "armed" {
        return false;
    }
    *phase = "paused";
    let (mut phase, _) = POLLS_FINISHED
        .wait_timeout_while(phase, Duration::from_secs(20), |phase| *phase == "paused")
        .expect("capture poll wait");
    if *phase != "released" {
        *phase = "timedOut";
        return false;
    }
    true
}

pub(crate) fn complete_capture_polls() {
    if aging::scale() {
        aging::finish_capture();
    } else {
        *CAPTURE_POLLS.lock().expect("capture poll lock") = "captured";
    }
}

#[derive(Clone, Copy)]
pub(crate) enum QuotaCaptureFault {
    StorageFull,
    SnapshotLimit,
}

pub(crate) fn quota_capture_fault(staging: &Path) -> Option<QuotaCaptureFault> {
    if STEP.get() == Some(&"quota-local")
        && staging.parent() == Some(std::env::temp_dir().as_path())
    {
        *QUOTA_CAPTURE_FAULT.lock().expect("quota fault lock")
    } else {
        None
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Handoff {
    api_port: u16,
    mail_port: u16,
    ca: String,
    namespace: String,
    email: String,
    hosted_token: Option<String>,
}

pub(crate) fn reuses_profile() -> bool {
    matches!(
        STEP.get().copied(),
        Some(
            "returning"
                | "previous-connection"
                | "previous-folder"
                | "local-after-folder"
                | "local-after-previous"
                | "replace-key"
                | "receiver-resume"
                | "resume-setup"
                | "resume-restore"
                | "repeat-restore"
                | "open-restored"
                | "quota-check"
                | "quota-local"
                | "copy-deletion-reopen"
        )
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
    if matches!(
        STEP.get().copied(),
        Some("returning" | "publisher" | "receiver" | "receiver-resume")
    ) {
        super::progress("", stage, serde_json::Value::Null);
    }
}

pub(crate) fn publication_trace(stage: &'static str) {
    if matches!(STEP.get().copied(), Some("setup" | "publisher" | "restart")) {
        super::progress("", stage, serde_json::Value::Null);
    }
}

pub(crate) fn watchdog_seconds() -> u64 {
    if aging::profile().is_some() || HOSTED.get().is_some() {
        return 1480;
    }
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
        #[cfg(windows)]
        "cleanup" => "cleanup",
        "setup" => "setup",
        "resume-setup" => "resume-setup",
        "returning" => "returning",
        "previous-connection" => "previous-connection",
        "previous-folder" => "previous-folder",
        "local-after-folder" => "local-after-folder",
        "local-after-previous" => "local-after-previous",
        "replace-key" => "replace-key",
        "quota-setup" => "quota-setup",
        "quota-check" => "quota-check",
        "quota-local" => "quota-local",
        "quota-restore" => "quota-restore",
        "restore" => "restore",
        "resume-restore" => "resume-restore",
        "repeat-restore" => "repeat-restore",
        "open-restored" => "open-restored",
        "restart" => "restart",
        "restart-restore" => "restart-restore",
        "copy-deletion" => "copy-deletion",
        "copy-deletion-reopen" => "copy-deletion-reopen",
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
    let run = uuid::Uuid::parse_str(&owner).map_err(|_| INVALID)?;
    if run.to_string() != owner {
        return Err(INVALID);
    }
    #[cfg(target_os = "macos")]
    let valid_parent = parent.ends_with(format!(".situate-test-runs/{owner}/isolation"));
    #[cfg(windows)]
    let valid_parent = parent
        == &PathBuf::from(std::env::var_os("USERPROFILE").ok_or(INVALID)?)
            .join(format!(".sync-{}", &owner[..18]))
            .join("data");
    let root = parent.join(match step {
        "returning"
        | "previous-connection"
        | "local-after-previous"
        | "replace-key"
        | "resume-setup" => "setup",
        "resume-restore" | "repeat-restore" | "open-restored" | "previous-folder"
        | "local-after-folder" => "restore",
        "quota-check" => "quota-setup",
        "quota-local" => "quota-restore",
        "receiver-resume" => "receiver",
        "copy-deletion-reopen" => "copy-deletion",
        _ => step,
    });
    if !cfg!(debug_assertions)
        || args.next().is_some()
        || crate::agent_e2e::enabled()
        || context.config().identifier != "dev.situate.client.smoke"
        || !valid_parent
        || std::env::var_os("SITUATE_SMOKE_ROOT")
            .map(PathBuf::from)
            .as_ref()
            != Some(&root)
        || !canonical_root(&root)?
        || !private_directory(parent)?
        || !private_directory(&root)?
        || read_private(&parent.join(".smoke-owner"), 36)? != owner
        || read_private(&root.join(".smoke-owner"), 36)? != owner
    {
        return Err(INVALID);
    }
    #[cfg(windows)]
    {
        if step == "cleanup" {
            situate_host_windows::test_support::clear_sync_credentials(run).map_err(|_| INVALID)?;
            println!("SITUATE_SYNC_CREDENTIALS_CLEARED");
            std::process::exit(0);
        }
        let profile = root.file_name().and_then(|s| s.to_str()).ok_or(INVALID)?;
        situate_host_windows::test_support::use_sync_profile(run, profile).map_err(|_| INVALID)?;
    }
    aging::configure(step)?;
    STEP.set(step).map_err(|_| INVALID)?;
    context.config_mut().app.app_directories_override = Some(AppDirectoriesOverride::Root(root));
    Ok(())
}

fn canonical_root(path: &Path) -> Result<bool, &'static str> {
    let real = path.canonicalize().map_err(|_| INVALID)?;
    #[cfg(windows)]
    let real = situate_host_windows::fs::display_path(&real);
    Ok(real == path)
}

fn private_directory(path: &Path) -> Result<bool, &'static str> {
    SyncStorage::open_directory(path)
        .map(|_| true)
        .map_err(|_| INVALID)
}

fn read_private(path: &Path, max: u64) -> Result<String, &'static str> {
    use std::io::Read;
    let mut file = SyncStorage::open_record(path).map_err(|_| INVALID)?;
    if file.metadata().map_err(|_| INVALID)?.len() > max {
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
    if handoff.api_port == 0 || handoff.mail_port == 0 || handoff.api_port == handoff.mail_port {
        return Err(INVALID.into());
    }
    if cfg!(windows) && handoff.hosted_token.is_some() {
        return Err(INVALID.into());
    }
    if let Some(token) = &handoff.hosted_token {
        if !matches!(STEP.get().copied(), Some("publisher" | "receiver"))
            || token.len() != 64
            || !token.bytes().all(|b| b.is_ascii_hexdigit())
            || handoff.email.len() > 254
            || !handoff.email.contains('@')
        {
            return Err(INVALID.into());
        }
        HOSTED.set(()).map_err(|_| INVALID)?;
    } else if handoff.email != format!("workspace-{owner}@example.test") {
        return Err(INVALID.into());
    }
    let http = LocalHttp::from_handoff(
        Some(&format!("https://127.0.0.1:{}", handoff.api_port)),
        Some(&handoff.ca),
        Some(&handoff.namespace),
    )
    .ok_or(INVALID)?;
    #[cfg(target_os = "macos")]
    open_vault(root)?;
    app.manage(handoff);
    if matches!(
        STEP.get().copied(),
        Some("setup" | "publisher" | "restart" | "quota-setup")
    ) {
        let location = situate_core::workspaces::create(root, "Garden")?;
        let path = Path::new(&location.handle);
        let _lease = crate::workspace_preparation::prepare(app, &location, false, Some("main"))?;
        if publisher() && aging::profile().is_some() {
            aging::install(root, path)?;
        }
        let mut files = situate_core::content::ContentStore::open(path)?;
        files.create_text("gate.md", "The garden gate opens at ten.\n")?;
        if STEP.get().copied() == Some("setup") {
            use situate_core::content::OperationOutcome;
            files.create_text("Café.md", "The garden opens on Friday.\n")?;
            if !matches!(
                files.move_entry(
                    "Café.md",
                    if cfg!(windows) {
                        "Café (open).md"
                    } else {
                        "Café \"open\"?.md"
                    }
                )?,
                OperationOutcome::Complete { .. }
            ) {
                return Err(INVALID.into());
            }
            let conversations = situate_core::ai_storage::Storage::open(path, &location.id)?;
            seed_conversations(&conversations)?;
            seed_plugin_history(path, "garden-review")?;
            // Publish from a workspace with a completed offline checkpoint
            // and later settings changes, even on a fast first launch.
            files.record_workspace(
                &situate_core::workspace_history::WorkspaceSnapshot::capture(
                    path,
                    &location.id,
                    root,
                )?,
            )?;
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
            seed_device_activation(path)?;
            let conversations = situate_core::ai_storage::Storage::open(path, &location.id)?;
            conversations.create_conversation("garden-00", "Earlier garden work")?;
            if let Some(profile) = aging::profile() {
                profile.populate(path, &conversations)?;
            }
            seed_work_history(&conversations)?;
            if std::env::var("SITUATE_SMOKE_SEED_PAIRED_PLUGIN").as_deref() == Ok("1") {
                seed_plugin_history(path, "initial-garden-review")?;
            }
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
        if aging::profile().is_some() {
            super::progress("", "aging-open-start", serde_json::Value::Null);
        }
        let mut registry = situate_core::workspace_registry::Registry::default();
        if STEP.get().copied() == Some("setup") {
            let local = situate_core::workspaces::create(root, "Local notebook")?;
            fs::write(
                Path::new(&local.handle).join("private.md"),
                b"Only in the local notebook",
            )?;
            registry.known.push(local);
        }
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
        let mut entries = vec![HistoryEntry::new(
            "notes",
            None,
            "message",
            json!({"message":{"role":"user","timestamp":1,"content":notes}}),
        )];
        if ordinal == 84 {
            let log = "Watered the seedlings and checked the soil.\n".repeat(24);
            for day in 1..5000 {
                entries.push(HistoryEntry::new(
                    format!("log-{day}"),
                    entries.last().map(|entry| entry.id.clone()),
                    "message",
                    json!({"message":{"role":"user","timestamp":day + 1,"content":format!("Day {day}: {log}")}}),
                ));
            }
        }
        storage.append_conversation_entries(
            &id,
            chat.revision,
            &entries,
            entries.last().map(|entry| entry.id.as_str()),
        )?;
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
    if storage
        .read_conversation_entry("garden-00", "tool-call")?
        .as_ref()
        != Some(&records[1])
    {
        return Err(INVALID.into());
    }
    Ok(())
}

fn seed_device_activation(path: &Path) -> Result<(), String> {
    use situate_core::plugins::{runtime, sources};
    let id = "garden-notes";
    sources::create(path, id)?;
    sources::write(
        path,
        id,
        "plugin.json",
        r#"{"id":"garden-notes","schemaVersion":3,"name":"Garden Notes","description":"Garden notes skill","skills":["SKILL.md"]}"#,
        None,
    )?;
    sources::write(path, id, "SKILL.md", "Keep a list of seedlings.\n", None)?;
    let listing = runtime::list(path)?;
    runtime::set_enabled(path, id, true, listing.revision.as_deref())?;
    runtime::prepare(path)?;
    Ok(())
}

fn seed_plugin_history(path: &Path, id: &str) -> Result<(), String> {
    use situate_core::plugins::{
        scheduling::{Action, CatchUp, Definition, Rule, store},
        sources,
    };
    sources::create(path, id)?;
    sources::write(
        path,
        id,
        "plugin.json",
        &serde_json::json!({
            "id": id, "schemaVersion": 3, "name": "Garden Review",
            "description": "Review garden notes", "skills": ["SKILL.md"]
        })
        .to_string(),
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

#[cfg(target_os = "macos")]
fn open_vault(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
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
            Some(
                "setup"
                    | "receiver"
                    | "restore"
                    | "quota-setup"
                    | "quota-restore"
                    | "copy-deletion"
            )
        ) {
            write_private(&password_file, &password)?;
        }
        (vault, password)
    };
    vault.unlock(Some(&password))?;
    VAULT.set(Mutex::new(vault)).map_err(|_| INVALID)?;
    Ok(())
}

#[cfg(target_os = "macos")]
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

async fn operator_input(handoff: &Handoff, step: &str) -> Result<String, &'static str> {
    let token = handoff.hosted_token.as_ref().ok_or(INVALID)?;
    let response = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(if step == "upgrade" {
            620
        } else {
            130
        }))
        .build()
        .map_err(|_| MAIL)?
        .post(format!("http://127.0.0.1:{}/{step}", handoff.mail_port))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|_| MAIL)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(MAIL);
    }
    let value = response.text().await.map_err(|_| MAIL)?;
    let valid = if step == "upgrade" {
        value == "ready"
    } else {
        value.len() == 6 && value.bytes().all(|b| b.is_ascii_digit())
    };
    valid.then_some(value).ok_or(MAIL)
}

async fn code(
    handoff: &Handoff,
    expected: usize,
    subject: Option<&str>,
) -> Result<String, &'static str> {
    if handoff.hosted_token.is_some() {
        let role = STEP.get().copied().ok_or(INVALID)?;
        return operator_input(handoff, role).await;
    }
    code_for(handoff, &handoff.email, expected, subject).await
}

async fn code_for(
    handoff: &Handoff,
    email: &str,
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
                    .any(|address| address["Address"] == email)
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
    #[cfg(target_os = "macos")]
    let run = root.ancestors().nth(2).ok_or(INVALID)?;
    #[cfg(target_os = "macos")]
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
        #[cfg(target_os = "macos")]
        let mut connection = tokio::net::UnixStream::connect(socket).await?;
        #[cfg(windows)]
        let mut connection = {
            let input = read_private(&root.join("pair-bridge"), 80)
                .map_err(|_| std::io::ErrorKind::InvalidData)?;
            let (port, token) = input
                .split_once(':')
                .ok_or(std::io::ErrorKind::InvalidData)?;
            let port = port
                .parse::<u16>()
                .map_err(|_| std::io::ErrorKind::InvalidData)?;
            if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            let mut socket =
                tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await?;
            socket.write_all(token.as_bytes()).await?;
            socket
        };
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
    SyncStorage::create_record(path)
        .and_then(|mut file| file.write_all(contents.as_bytes()))
        .map_err(|_| INVALID)?;
    Ok(String::new())
}

fn deletion_journal(data: &Path) -> Result<String, &'static str> {
    use sha2::{Digest, Sha256};
    use situate_core::sync_mutation_journal::MutationJournal;
    use situate_sync_protocol::CopyManagementAction;

    let mut pending = None;
    for entry in fs::read_dir(data.join("sync-mutation-journal")).map_err(|_| INVALID)? {
        let path = entry.map_err(|_| INVALID)?.path();
        if path.extension().and_then(|value| value.to_str()) != Some("pending") {
            continue;
        }
        if pending.replace(path).is_some() {
            return Err(INVALID);
        }
    }
    let path = pending.ok_or(INVALID)?;
    let binding = path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or(INVALID)?;
    let binding = uuid::Uuid::parse_str(binding).map_err(|_| INVALID)?;
    let record = MutationJournal::open(data, binding)
        .and_then(|journal| journal.pending())
        .map_err(|_| INVALID)?
        .ok_or(INVALID)?;
    let key = record.key();
    if key.action != CopyManagementAction::Delete as u8 {
        return Err(INVALID);
    }
    Ok(serde_json::json!({
        "account": key.account,
        "device": key.device,
        "copy": key.copy.ok_or(INVALID)?,
        "operationId": key.operation,
        "digest": format!("{:x}", Sha256::digest(fs::read(path).map_err(|_| INVALID)?)),
    })
    .to_string())
}

fn preserved_folder_digest(root: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};

    fn hash_tree(path: &Path, hash: &mut Sha256) -> std::io::Result<()> {
        let mut entries = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name();
            let name = name.as_encoded_bytes();
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name);
            let kind = entry.file_type()?;
            if kind.is_dir() {
                hash.update(b"d");
                hash_tree(&entry.path(), hash)?;
            } else if kind.is_file() {
                hash.update(b"f");
                let mut file = fs::File::open(entry.path())?;
                let mut content = Sha256::new();
                std::io::copy(&mut file, &mut content)?;
                hash.update(content.finalize());
            } else {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
        }
        hash.update(0u64.to_le_bytes());
        Ok(())
    }

    let registry =
        situate_core::workspace_registry::Registry::load(&root.join("workspaces-v1.json"))
            .map_err(|_| std::io::ErrorKind::InvalidData)?;
    let [workspace] = registry.known.as_slice() else {
        return Err(std::io::ErrorKind::InvalidData.into());
    };
    let folder = Path::new(&workspace.handle).canonicalize()?;
    let isolated = root.parent().ok_or(std::io::ErrorKind::InvalidData)?;
    let parent = folder.parent().ok_or(std::io::ErrorKind::InvalidData)?;
    if !registry.restore.is_empty()
        || workspace.name != "Preserved garden"
        || folder.file_name().and_then(|name| name.to_str()) != Some("Preserved garden")
        || parent.parent() != Some(isolated.canonicalize()?.as_path())
        || !parent
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("workspace-smoke-"))
            .is_some_and(|id| id.parse::<u64>().is_ok())
    {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut hash = Sha256::new();
    hash.update(workspace.id.as_bytes());
    hash.update(folder.as_os_str().as_encoded_bytes());
    hash_tree(&folder, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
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
        let tool_call = HistoryEntry::new(
            "tool-call",
            Some("user-1".into()),
            "message",
            json!({"message": {"role":"assistant", "timestamp":2, "usage":null,
                "stopReason":"toolUse", "content":[{"type":"toolCall", "id":"count", "name":"garden_inventory", "arguments":{}}]}}),
        );
        let tool_result = HistoryEntry::new(
            "tool-result",
            Some("tool-call".into()),
            "message",
            json!({"message": {"role":"toolResult", "timestamp":3, "toolCallId":"count", "toolName":"garden_inventory", "isError":false,
                "content":[{"type":"text", "text":"There are two seedlings."}]}}),
        );
        let reply = HistoryEntry::new(
            "assistant-1",
            Some("tool-result".into()),
            "message",
            json!({"message": {"role": "assistant", "timestamp": 4, "usage": null,
                "stopReason": "stop", "content": [{"type": "text", "text": "Check the soil."}]}}),
        );
        let run = HistoryEntry::new(
            "garden-finished",
            Some("assistant-1".into()),
            "run",
            json!({"id":"garden", "state":"completed", "startedAt":1, "endedAt":4, "references":[]}),
        );
        storage.append_conversation_entries(
            id,
            chat.revision,
            &[user, tool_call, tool_result, reply, run],
            Some("garden-finished"),
        )?;
        Ok(())
    })
}

fn continue_garden_conversation(
    app: &tauri::AppHandle,
    window: &str,
    scope: &str,
    id: &str,
) -> Result<(), String> {
    use serde_json::json;
    use situate_core::conversation_history::HistoryEntry;

    crate::workspaces::with_open_storage(app, window, scope, |location| {
        let storage = crate::ai::local_storage(app, location)?;
        let chat = storage.read_conversation_metadata(id)?.ok_or(INVALID)?;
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
        storage.append_conversation_entries(id, chat.revision, &entries, Some("water-run"))?;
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
        (Some("receiver"), label, "upgrade") if label.starts_with("workspace-") => {
            operator_input(&handoff, "upgrade").await
        }
        (Some("publisher" | "receiver"), _, "hostname") => {
            crate::sync_account::records::labels::hostname().ok_or_else(|| INVALID.into())
        }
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
        (Some(step), label, "holdLegacySignIn" | "holdPairingAccount")
            if (action == "holdLegacySignIn"
                && ((step == "restore" && label == "main")
                    || (matches!(step, "setup" | "resume-setup")
                        && label.starts_with("workspace-"))))
                || (action == "holdPairingAccount"
                    && ((step == "publisher" && label.starts_with("workspace-"))
                        || (step == "receiver" && label == "main"))) =>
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
                .hold_account_for_smoke(
                    &data,
                    (action == "holdLegacySignIn").then_some(handoff.email.as_str()),
                )
                .map_err(|_| INVALID)?;
            Ok(if slot.is_some() { "held" } else { "busy" }.into())
        }
        (Some(step), label, "releaseLegacySignIn" | "releasePairingAccount")
            if (action == "releaseLegacySignIn"
                && ((step == "restore" && label == "main")
                    || (matches!(step, "setup" | "resume-setup")
                        && label.starts_with("workspace-"))))
                || (action == "releasePairingAccount"
                    && ((step == "publisher" && label.starts_with("workspace-"))
                        || (step == "receiver" && label == "main"))) =>
        {
            LEGACY_SIGN_IN_LEASE
                .lock()
                .map_err(|_| INVALID)?
                .take()
                .ok_or(INVALID)?;
            if step == "restore" {
                use crate::sync_account::{Action, Reply, sync_account};
                let session = sync_account(
                    app.clone(),
                    window.clone(),
                    Action::Session {
                        email: handoff.email.clone(),
                    },
                )
                .await
                .map_err(|_| INVALID)?;
                if !matches!(
                    session,
                    Reply::Session {
                        has_saved_session: true
                    }
                ) {
                    return Err(INVALID);
                }
            }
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
        (Some("restore" | "resume-restore"), "main", "assertSignInCount") => {
            code(&handoff, 2, Some(SIGN_IN_SUBJECT))
                .await
                .map(|_| String::new())
        }
        (Some("receiver"), label, "timeCapture")
            if aging::scale() && label.starts_with("workspace-") =>
        {
            aging::capture(key.as_deref().ok_or(INVALID)?)
        }
        (Some("receiver"), label, "capturePolls") if label.starts_with("workspace-") => {
            let mut phase = CAPTURE_POLLS.lock().map_err(|_| INVALID)?;
            match (key.as_deref(), *phase) {
                (Some("arm"), "idle") => *phase = "armed",
                (Some("release"), "paused") => {
                    *phase = "released";
                    POLLS_FINISHED.notify_one();
                }
                (Some("status"), _) => (),
                _ => return Err(INVALID),
            }
            Ok((*phase).to_owned())
        }
        (Some("quota-local"), label, "armQuotaCaptureFault") if label.starts_with("workspace-") => {
            let phase = std::env::var("SITUATE_SMOKE_QUOTA_PHASE").map_err(|_| INVALID)?;
            let fault = match phase.as_str() {
                "localStorageFull" => QuotaCaptureFault::StorageFull,
                "snapshotTooLarge" => QuotaCaptureFault::SnapshotLimit,
                _ => return Err(INVALID),
            };
            let mut active = QUOTA_CAPTURE_FAULT.lock().map_err(|_| INVALID)?;
            if active.is_some() {
                return Err(INVALID);
            }
            *active = Some(fault);
            Ok(phase)
        }
        (Some("quota-local"), label, "clearQuotaCaptureFault")
            if label.starts_with("workspace-") =>
        {
            QUOTA_CAPTURE_FAULT
                .lock()
                .map_err(|_| INVALID)?
                .take()
                .ok_or(INVALID)?;
            Ok(String::new())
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
        (Some("receiver" | "returning"), label, "email") if label.starts_with("workspace-") => {
            Ok(handoff.email.clone())
        }
        (Some(role @ ("publisher" | "receiver")), label, "reauthCode")
            if label.starts_with("workspace-") =>
        {
            let expected = if role == "publisher" { 3 } else { 4 };
            code(&handoff, expected, Some(SIGN_IN_SUBJECT)).await
        }
        (Some("receiver"), label, "remoteSignInCode") if label.starts_with("workspace-") => {
            code(&handoff, 5, Some(SIGN_IN_SUBJECT)).await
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
                |location| seed_plugin_history(Path::new(&location.handle), "garden-review"),
            )
            .map_err(|_| INVALID)?;
            Ok(String::new())
        }
        (
            Some("receiver"),
            label,
            action @ ("continueGardenConversation" | "continueMixedChat"),
        ) if label.starts_with("workspace-") => {
            let id = if action == "continueMixedChat" {
                "first-mixed-chat"
            } else {
                "garden-00"
            };
            continue_garden_conversation(app, label, key.as_deref().ok_or(INVALID)?, id)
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
        (Some("copy-deletion" | "copy-deletion-reopen" | "account-deletion"), "main", "email") => {
            Ok(handoff.email.clone())
        }
        (Some(step @ ("copy-deletion" | "copy-deletion-reopen")), "main", "deletionPhase") => {
            Ok(step.into())
        }
        (
            Some("copy-deletion" | "copy-deletion-reopen"),
            "main",
            action @ ("rememberDeletionJournal" | "checkDeletionJournal"),
        ) => {
            let data = app.path().app_local_data_dir().map_err(|_| INVALID)?;
            let observed = deletion_journal(&data)?;
            let checkpoint = root.join("deletion-journal-checkpoint");
            if action == "rememberDeletionJournal" {
                write_private(&checkpoint, &observed)?;
            } else if read_private(&checkpoint, 1024)? != observed {
                return Err(INVALID);
            }
            Ok(observed)
        }
        (
            Some(step @ ("copy-deletion" | "copy-deletion-reopen")),
            "main",
            action @ ("rememberDeletionFolder" | "checkDeletionFolder"),
        ) => {
            let observed = tokio::task::spawn_blocking({
                let root = root.clone();
                move || preserved_folder_digest(&root)
            })
            .await
            .map_err(|_| INVALID)?;
            let observed = observed.map_err(|_| INVALID)?;
            let checkpoint = root.join("deletion-folder-checkpoint");
            if action == "rememberDeletionFolder" && step == "copy-deletion" {
                write_private(&checkpoint, &observed)
            } else if action == "checkDeletionFolder" && read_private(&checkpoint, 64)? == observed
            {
                Ok(String::new())
            } else {
                Err(INVALID)
            }
        }
        (
            Some("copy-deletion" | "copy-deletion-reopen"),
            "main",
            action @ ("checkMemberAccess" | "checkMemberDenied"),
        ) => {
            use crate::sync_account::records::RecordError;
            use situate_sync_protocol::{RecoveryLogRequest, Scope, UuidV4};

            #[derive(Deserialize)]
            struct Selection {
                account: uuid::Uuid,
                device: uuid::Uuid,
                copy: uuid::Uuid,
            }
            let selected: Selection =
                serde_json::from_str(key.as_deref().ok_or(INVALID)?).map_err(|_| INVALID)?;
            let v4 = |id: uuid::Uuid| UuidV4::from_bytes(*id.as_bytes()).map_err(|_| INVALID);
            let mut namespace = [0; 32];
            for (index, byte) in namespace.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&handoff.namespace[index * 2..index * 2 + 2], 16)
                    .map_err(|_| INVALID)?;
            }
            let scope = Scope {
                service: namespace,
                account: v4(selected.account)?,
                copy: v4(selected.copy)?,
            };
            let data = app.path().app_local_data_dir().map_err(|_| INVALID)?;
            let service = app.state::<Service>();
            let records = service
                .records(&data, &handoff.email)
                .map_err(|_| INVALID)?;
            let identity = records.identify().await.map_err(|_| INVALID)?;
            if identity.account != scope.account || identity.device != v4(selected.device)? {
                return Err(INVALID);
            }
            let request = RecoveryLogRequest::new(scope, None, 1, None).map_err(|_| INVALID)?;
            match (action, records.read_recovery_log(request, None).await) {
                ("checkMemberAccess", Ok(page)) if !page.entries.is_empty() => Ok(String::new()),
                (
                    "checkMemberDenied",
                    Err(RecordError::Rejected(reqwest::StatusCode::FORBIDDEN)),
                ) => Ok(String::new()),
                _ => Err(INVALID),
            }
        }
        (Some("copy-deletion" | "account-deletion"), "main", "code") => {
            code(&handoff, 2, Some(SIGN_IN_SUBJECT)).await
        }
        (Some("copy-deletion"), "main", "deletionCode") => {
            code(&handoff, 1, Some(COPY_DELETION_SUBJECT)).await
        }
        (Some("account-deletion"), "main", "deletionCode") => {
            code(&handoff, 1, Some(ACCOUNT_DELETION_SUBJECT)).await
        }
        (
            Some(
                "restore" | "resume-restore" | "repeat-restore" | "open-restored"
                | "restart-restore" | "quota-restore",
            ),
            "main",
            "email",
        ) => Ok(handoff.email.clone()),
        (Some("restore" | "quota-restore"), "main", "code") => code(&handoff, 2, None).await,
        (
            Some("restore"),
            "main",
            "otherEmail" | "otherCode" | "otherFreshCode" | "expireOtherSession",
        ) if key.is_none() => {
            let email = format!("restore-{}", handoff.email);
            match action {
                "otherEmail" => Ok(email),
                "otherCode" => code_for(&handoff, &email, 1, Some(SIGN_IN_SUBJECT)).await,
                "otherFreshCode" => code_for(&handoff, &email, 2, Some(SIGN_IN_SUBJECT)).await,
                "expireOtherSession" => {
                    use crate::sync_account::{Action, Reply, sync_account};
                    if app.path().app_local_data_dir().map_err(|_| INVALID)? != root {
                        return Err(INVALID);
                    }
                    let result =
                        sync_account(app.clone(), window.clone(), Action::SignOutAll { email })
                            .await;
                    if matches!(
                        result,
                        Ok(Reply::SignedOutAll {
                            credential_cleanup_pending: false
                        })
                    ) {
                        Ok(String::new())
                    } else {
                        Err(INVALID)
                    }
                }
                _ => Err(INVALID),
            }
        }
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
        (Some("restore"), "main", "rememberRestoreCopy") => {
            let copy =
                uuid::Uuid::try_parse(key.as_deref().ok_or(INVALID)?).map_err(|_| INVALID)?;
            write_private(&root.join("restore-copy"), &copy.simple().to_string())
        }
        (Some("resume-restore"), "main", "restoreCopy") => {
            read_private(&root.join("restore-copy"), 32)
        }
        (Some("resume-restore"), "main", "verifyInterruptedDownload") => {
            let destination = PathBuf::from(key.ok_or(INVALID)?);
            let parent = destination.parent().ok_or(INVALID)?;
            let name = destination
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| *name == "Garden")
                .ok_or(INVALID)?;
            let parent_id = parent
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix("workspace-smoke-"))
                .ok_or(INVALID)?;
            if parent_id.is_empty()
                || !parent_id.bytes().all(|byte| byte.is_ascii_digit())
                || !parent.symlink_metadata().map_err(|_| INVALID)?.is_dir()
            {
                return Err(INVALID);
            }
            let parent = parent.canonicalize().map_err(|_| INVALID)?;
            if parent.parent() != Some(exchange.canonicalize().map_err(|_| INVALID)?.as_path())
                || parent.read_dir().map_err(|_| INVALID)?.next().is_some()
            {
                return Err(INVALID);
            }
            let registry =
                situate_core::workspace_registry::Registry::load(&root.join("workspaces-v1.json"))
                    .map_err(|_| INVALID)?;
            if !registry.known.is_empty() || !registry.restore.is_empty() {
                return Err(INVALID);
            }
            let destination = parent.join(name);
            #[cfg(windows)]
            let destination = situate_host_windows::fs::display_path(&destination);
            write_private(
                &root.join("interrupted-destination"),
                destination.to_str().ok_or(INVALID)?,
            )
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
        (Some("quota-local"), "main") => "quota-local-chooser",
        (Some("quota-check"), label) if label.starts_with("workspace-") => "quota-check",
        (Some("quota-local"), label) if label.starts_with("workspace-") => "quota-local",
        (Some("quota-restore"), "main") => "quota-restore",
        (
            Some("returning" | "previous-connection" | "local-after-previous" | "replace-key"),
            "main",
        ) => "returning-chooser",
        (Some("previous-folder" | "local-after-folder"), "main") => "folder-chooser",
        (
            Some(
                step @ ("returning"
                | "previous-connection"
                | "local-after-previous"
                | "previous-folder"
                | "local-after-folder"),
            ),
            label,
        ) if label.starts_with("workspace-") => step,
        (Some("replace-key"), label) if label.starts_with("workspace-") => "replace-key",
        (Some("restore"), "main") => "restore",
        (Some("resume-restore"), "main") => "resume-restore",
        (Some("repeat-restore"), "main") => "repeat-restore",
        (Some("open-restored"), "main") => "open-restored",
        (Some("restart-restore"), "main") => "restart-restore",
        (Some("copy-deletion" | "copy-deletion-reopen"), "main") => "copy-deletion",
        (Some("copy-deletion"), label) if label.starts_with("workspace-") => {
            "copy-deletion-restored"
        }
        (Some("account-deletion"), "main") => "account-deletion",
        (Some("resume-restore"), label) if label.starts_with("workspace-") => "restored-check",
        (Some("repeat-restore" | "open-restored" | "restart-restore" | "quota-restore"), label)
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
    let aging = aging::profile().map_or_else(String::new, |profile| {
        format!(
            "window.syncSmokeAging = {};\n{}\n{}",
            serde_json::json!(profile),
            include_str!("sync-smoke-aging.js"),
            if aging::scale() {
                include_str!("sync-smoke-scale.js")
            } else {
                ""
            }
        )
    });
    webview.eval(format!(
        "window.syncSmokeHosted = {};\nwindow.syncSmokeStep = '{view}';\n{aging}\n{pair}\n{restart}\n{deletion}\n{}\n{}",
        HOSTED.get().is_some(),
        include_str!("sync-smoke-publication.js"),
        include_str!("sync-smoke.js")
    ))
}
