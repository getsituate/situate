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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Handoff {
    api_port: u16,
    mail_port: u16,
    ca: String,
    namespace: String,
    email: String,
}

pub(crate) fn active() -> bool {
    STEP.get().is_some()
}

pub(crate) fn publisher() -> bool {
    STEP.get() == Some(&"publisher")
}

pub(crate) fn publication_trace(stage: &'static str) {
    if matches!(STEP.get().copied(), Some("setup" | "publisher" | "restart")) {
        super::progress("", stage, serde_json::Value::Null);
    }
}

pub(crate) fn watchdog_seconds() -> u64 {
    if matches!(STEP.get().copied(), Some("publisher" | "receiver")) {
        300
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
        "restore" => "restore",
        "restart" => "restart",
        "restart-restore" => "restart-restore",
        "copy-deletion" => "copy-deletion",
        "account-deletion" => "account-deletion",
        "publisher" => "publisher",
        "receiver" => "receiver",
        _ => return Err(INVALID),
    };
    let Some(AppDirectoriesOverride::Root(parent)) = &context.config().app.app_directories_override
    else {
        return Err(INVALID);
    };
    let owner = std::env::var("SITUATE_SMOKE_OWNER").map_err(|_| INVALID)?;
    let root = parent.join(step);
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
    let password = uuid::Uuid::new_v4().simple().to_string();
    let mut vault = CreateOptions::new()
        .password(&password)
        .prompt_user(false)
        .create(root.join("sync-smoke.keychain"))?;
    vault.unlock(Some(&password))?;
    VAULT.set(Mutex::new(vault)).map_err(|_| INVALID)?;
    app.manage(handoff);
    if matches!(STEP.get().copied(), Some("setup" | "publisher" | "restart")) {
        let location = situate_core::workspaces::create(root, "Garden")?;
        let path = Path::new(&location.handle);
        let _lease = crate::workspace_preparation::prepare_local(path)?;
        let mut files = situate_core::content::ContentStore::open(path)?;
        files.create_text("gate.md", "The garden gate opens at ten.\n")?;
        if publisher() {
            use situate_core::content::{OperationOutcome, SaveOutcome};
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
        (Some("setup" | "restart"), label, "saveKey") if label.starts_with("workspace-") => {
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
        (Some("setup" | "publisher"), label, "email" | "code")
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
        (Some(role @ ("publisher" | "receiver")), label, action)
            if label == "main" || label.starts_with("workspace-") =>
        {
            pair_message(
                &root,
                role,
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
        (Some("restore" | "restart-restore"), "main", "email") => Ok(handoff.email.clone()),
        (Some("restore"), "main", "code") => code(&handoff, 2, None).await,
        (Some("restart-restore"), "main", "code") => code(&handoff, 2, Some(SIGN_IN_SUBJECT)).await,
        (Some("restart-restore"), "main", "restartCopy") => {
            read_private(&exchange.join("restart-copy"), 36)
        }
        (Some("restore" | "restart-restore"), "main", "readKey") => {
            let key = read_private(&recovery, 128)?;
            fs::remove_file(recovery).map_err(|_| INVALID)?;
            Ok(key)
        }
        _ => Err(INVALID),
    }
}

pub(super) fn inject(webview: &tauri::Webview<tauri::Wry>) -> tauri::Result<()> {
    let view = match (STEP.get().copied(), webview.label()) {
        (Some("setup"), label) if label.starts_with("workspace-") => "setup",
        (Some("restore"), "main") => "restore",
        (Some("restart-restore"), "main") => "restart-restore",
        (Some("copy-deletion"), "main") => "copy-deletion",
        (Some("account-deletion"), "main") => "account-deletion",
        (Some("restore" | "restart-restore"), label) if label.starts_with("workspace-") => {
            "restored"
        }
        (Some("restart"), label) if label.starts_with("workspace-") => "restart",
        (Some("publisher"), label) if label.starts_with("workspace-") => "publisher",
        (Some("receiver"), "main") => "pair",
        (Some("receiver"), label) if label.starts_with("workspace-") => "receiver",
        _ => return Ok(()),
    };
    let pair = if matches!(view, "publisher" | "pair" | "receiver") {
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
