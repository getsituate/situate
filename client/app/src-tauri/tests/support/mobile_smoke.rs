use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use situate_core::{ai_storage::Storage, workspace_registry::Registry, workspaces::Location};
use std::{collections::BTreeSet, fs, path::PathBuf, sync::OnceLock};
use tauri::Manager;

const INVALID: &str = "Native iOS smoke isolation is invalid";
const PLUGIN: &str = "native-ios-worker";
const LEGACY_THEME: &str = r#"["paper","first-installation","mist"]"#;
const EFFECT: &str = "Synthetic iOS Worker effect\n";
const NOTE: &str = "Synthetic native iOS note\n";
const ATTACHED_TEXT: &str = "Synthetic iOS attachment: retained Unicode 🌍\n";
const REFERENCE_TEXT: &str = "Synthetic iOS referenced source\n";
const IMAGE: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
const RELEASE_CONVERSATION: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/situate-migrations/tests/fixtures/m0001/releases/0.1.3/native-conversation-compatibility.json.fixture"
));
const RELEASE_OPAQUE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/situate-migrations/tests/fixtures/m0001/releases/0.1.3/opaque-state.json.fixture"
));
const SERVICE: &str = r#"export default ({scheduling}) => ({
  ...(scheduling ? {schedules: [
    {id:'record-run',title:'Record scheduled run',description:'Save a synthetic workspace file.',
      rule:{kind:'interval',start:0,seconds:15},catchUp:'skip',action:{kind:'export',name:'recordRun'}},
    {id:'weekly',title:'Weekly check',description:'Read the synthetic workspace file.',
      rule:{kind:'weekly',time:'00:00',weekdays:[7]},catchUp:'skip',action:{kind:'export',name:'readEffect'}},
  ]} : {}),
  tools: [{name:'record',description:'Record one synthetic native Worker effect.',parameters:{type:'object',properties:{},additionalProperties:false},
    async execute(_args,host) {
      const saved = await host.files.write('ios-worker-effect.txt','Synthetic iOS Worker effect\n',null);
      if(saved.isError !== false || !saved.historyRevision) throw new Error('effect-not-saved');
      return {content:[{type:'text',text:'Synthetic iOS Worker effect recorded.'}],details:{saved:true}};
    }}],
  exports: {
    async recordRun(_args,host) {
      const path = 'ios-scheduled-run.txt';
      const text = 'Synthetic iOS scheduled effect\n';
      const before = await host.files.read(path).catch(() => null);
      if (before?.text !== text) {
        const saved = await host.files.write(path,text,null);
        if(saved.isError !== false || !saved.historyRevision) throw new Error('schedule-effect-not-saved');
      }
      return true;
    },
    async readEffect(_args,host) { return (await host.files.read('ios-worker-effect.txt')).text; },
    async signIn(_args,host) {
      try {
        await host.oauth.authorize({
          connection:'mobile',clientId:'fixture',scopes:['read'],
          resourceOrigin:'https://api.invalid',tokenUrl:'https://sign.invalid/token',
          deviceUrl:'https://sign.invalid/device'
        });
      } catch (error) {
        return error.message;
      }
      return null;
    },
    async hang(_args,host) {
      async function* body() {
        yield Uint8Array.of(0,128,255);
        // The next pull means the host staged the block. Never finish the upload.
        await host.files.write('ios-worker-running.txt','Synthetic Worker entered\n',null);
        for(;;){}
      }
      await host.http.request({method:'PUT',url:'http://127.0.0.1:0/',uploadMode:'staged',body:body()});
    },
    hangClose(_args,host) {
      host.files.write('ios-worker-closing.txt','Synthetic closing Worker entered\n',null).catch(()=>{});
      for(;;){}
    }
  }
});"#;

struct Run {
    app: tauri::AppHandle,
    id: String,
    launch: String,
    phase: String,
    root: PathBuf,
    container: PathBuf,
    documents: PathBuf,
    provider: String,
    token: String,
    supervisor: String,
}
static RUN: OnceLock<Run> = OnceLock::new();
static DELETED_KEYS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(ios_shell_worker)]
static SHELL_FIFO: OnceLock<fs::File> = OnceLock::new();
#[cfg(ios_shell_worker)]
const SHELL_FIFO_PATH: &str = ".situate/native-smoke-shell-fifo";

#[cfg(ios_shell_worker)]
fn hold_shell_fifo(root: &std::path::Path) -> Result<(), String> {
    use std::{
        ffi::CString,
        os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    };
    let path = root.join(SHELL_FIFO_PATH);
    let native = CString::new(path.as_os_str().as_bytes()).map_err(|_| INVALID)?;
    if unsafe { libc::mkfifo(native.as_ptr(), 0o600) } != 0 {
        return Err(INVALID.into());
    }
    let flags = libc::O_NONBLOCK | libc::O_NOFOLLOW;
    let _reader = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(&path)
        .map_err(|_| INVALID)?;
    let writer = fs::OpenOptions::new()
        .write(true)
        .custom_flags(flags)
        .open(&path)
        .map_err(|_| INVALID)?;
    SHELL_FIFO.set(writer).map_err(|_| INVALID.into())
}

fn run() -> Result<&'static Run, String> {
    RUN.get().ok_or_else(|| INVALID.into())
}
fn variable(name: &str) -> Result<String, String> {
    std::env::var(name).map_err(|_| INVALID.into())
}
fn uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|id| id.to_string() == value)
}
fn regular(path: &std::path::Path, limit: u64) -> Result<Vec<u8>, String> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt, OpenOptionsSyncExt};
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    let directory = cap_std::fs::Dir::open_ambient_dir(
        path.parent().ok_or(INVALID)?,
        cap_std::ambient_authority(),
    )
    .map_err(|_| INVALID)?;
    let mut options = cap_std::fs::OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No).nonblock(true);
    let file = directory
        .open_with(path.file_name().ok_or(INVALID)?, &options)
        .map_err(|_| INVALID)?
        .into_std();
    let metadata = file.metadata().map_err(|_| INVALID)?;
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.len() > limit {
        return Err(INVALID.into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() as u64 > limit {
        return Err(INVALID.into());
    }
    Ok(bytes)
}
fn marker(path: &std::path::Path) -> Result<Value, String> {
    serde_json::from_slice(&regular(path, 4096)?).map_err(|_| INVALID.into())
}
fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn workspace_name(run: &Run) -> String {
    format!("Native iOS {}", run.id)
}
fn onboarding_workspace(run: &Run) -> String {
    format!("Native iOS setup {}", run.id)
}
fn guided_workspace(run: &Run) -> String {
    format!("Native iOS guided {}", run.id)
}
fn conversation(run: &Run) -> String {
    format!("native-ios-{}", run.id)
}

pub(crate) fn guard(app: &tauri::AppHandle) -> Result<(), String> {
    if app.config().identifier != "dev.situate.client.smoke" {
        return Err(INVALID.into());
    }
    let id = variable("SITUATE_NATIVE_IOS_RUN_ID")?;
    let launch = variable("SITUATE_NATIVE_IOS_LAUNCH_ID")?;
    let phase = variable("SITUATE_NATIVE_IOS_PHASE")?;
    let provider = variable("SITUATE_NATIVE_IOS_PROVIDER")?;
    let token = variable("SITUATE_NATIVE_IOS_TOKEN")?;
    let supervisor = variable("SITUATE_NATIVE_IOS_SUPERVISOR")?;
    if !uuid(&id)
        || !uuid(&launch)
        || !matches!(
            phase.as_str(),
            "onboarding" | "resume" | "guided" | "exercise" | "reopen" | "cleanup"
        )
        || token.len() != 64
        || !token.bytes().all(|b| b.is_ascii_hexdigit())
        || supervisor.len() != 64
        || !supervisor.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(INVALID.into());
    }
    crate::agent_e2e::validate_broker(&provider)?;
    let documents = app.path().document_dir().map_err(|_| INVALID)?;
    let container = documents
        .parent()
        .ok_or(INVALID)?
        .canonicalize()
        .map_err(|_| INVALID)?;
    let raw_root = app.path().app_data_dir().map_err(|_| INVALID)?;
    let relative = raw_root
        .strip_prefix(documents.parent().ok_or(INVALID)?)
        .map_err(|_| INVALID)?;
    if !relative
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
        || marker(&container.join(".native-ios-smoke-owner"))? != json!({"version":1,"runId":id})
    {
        return Err(INVALID.into());
    }
    let root = container.join(relative);
    for path in root
        .ancestors()
        .take_while(|path| *path != container.as_path())
    {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(INVALID.into()),
        }
    }
    match fs::symlink_metadata(&documents) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&documents).map_err(|_| INVALID)?
        }
        _ => return Err(INVALID.into()),
    }
    let documents = documents.canonicalize().map_err(|_| INVALID)?;
    if documents.parent() != Some(container.as_path()) {
        return Err(INVALID.into());
    }
    match phase.as_str() {
        "onboarding" if root.join("workspaces-v1.json").exists() => return Err(INVALID.into()),
        "resume" if marker(&root.join("mobile-about.json"))?["runId"] != id => {
            return Err(INVALID.into());
        }
        "guided" if marker(&root.join("mobile-first-day.json"))?["runId"] != id => {
            return Err(INVALID.into());
        }
        "exercise" if marker(&root.join("mobile-onboarding-complete.json"))?["runId"] != id => {
            return Err(INVALID.into());
        }
        "reopen" if marker(&root.join("mobile-smoke-checkpoint.json"))?["runId"] != id => {
            return Err(INVALID.into());
        }
        _ => {}
    }
    let asset = app
        .asset_resolver()
        .get("executor-supervisor.js".into())
        .ok_or(INVALID)?;
    if digest(&asset.bytes) != supervisor {
        return Err("Native iOS executor artifact does not match the build".into());
    }
    RUN.set(Run {
        app: app.clone(),
        id,
        launch,
        phase,
        root,
        container,
        documents,
        provider,
        token,
        supervisor,
    })
    .map_err(|_| INVALID.to_owned())
}

pub(crate) fn bootstrap() -> Result<(), String> {
    let run = run()?;
    crate::agent_e2e::ENVIRONMENT
        .set(crate::agent_e2e::Environment {
            config: crate::agent_e2e::Config {
                workspace_root: run.root.clone(),
                provider_base_url: run.provider.clone(),
                provider_token: run.token.clone(),
                model: if matches!(run.phase.as_str(), "onboarding" | "resume" | "guided") {
                    "gpt-4o-mini".into()
                } else {
                    "gpt-4.1-mini".into()
                },
                mode: "fixture".into(),
                journey: "workspace".into(),
                report_path: run.root.join("mobile-agent-report.json"),
                phase: run.phase.clone(),
                max_output_tokens: 1024,
                timeout_ms: 120_000,
            },
            service: format!("dev.situate.native-ios.{}", run.id),
            ready: Default::default(),
            secondary_stage: Default::default(),
            keys: Default::default(),
        })
        .map_err(|_| INVALID.to_owned())?;
    crate::ai::setup_model_metadata(&run.app);
    crate::agent_e2e::RESTART_PENDING.store(
        matches!(
            run.phase.as_str(),
            "onboarding" | "resume" | "guided" | "exercise"
        ),
        std::sync::atomic::Ordering::Release,
    );
    Ok(())
}

pub(crate) fn model_discovery_endpoint(
    endpoint: &reqwest::Url,
    secret: &str,
) -> Result<reqwest::Url, String> {
    let run = run()?;
    if !matches!(run.phase.as_str(), "onboarding" | "exercise")
        || endpoint.as_str() != "https://api.openai.com/v1/models"
        || secret != run.token
    {
        return Err(INVALID.into());
    }
    let mut url = reqwest::Url::parse(&run.provider).map_err(|_| INVALID)?;
    url.set_path("/v1/models");
    Ok(url)
}

fn owned_workspace(
    app: &tauri::AppHandle,
    location: &Location,
    name: &str,
) -> Result<PathBuf, String> {
    let run = run()?;
    if location.kind != "ios-documents" || location.name != name {
        return Err(INVALID.into());
    }
    let root = crate::files::local_root(app, location)?
        .ok_or(INVALID)?
        .canonicalize()
        .map_err(|_| INVALID)?;
    if root != run.documents.join(name)
        || marker(&run.container.join(".native-ios-smoke-owner"))?
            != json!({"version":1,"runId":run.id})
    {
        return Err(INVALID.into());
    }
    Ok(root)
}

pub(crate) fn seed_workspace(
    app: &tauri::AppHandle,
    location: &Location,
    registry: &mut Registry,
) -> Result<(), String> {
    use std::io::Write;
    let run = run()?;
    if run.phase == "guided" {
        let root = owned_workspace(app, location, &guided_workspace(run))?;
        situate_core::onboarding::OnboardingStorage::open(&root, &location.id)?.initialize()?;
        return Ok(());
    }
    let root = owned_workspace(app, location, &workspace_name(run))?;
    let managed = root.join(".situate");
    let info = fs::symlink_metadata(&managed).map_err(|_| INVALID)?;
    if run.phase != "exercise"
        || !info.is_dir()
        || info.file_type().is_symlink()
        || managed.join("migrations.json").exists()
    {
        return Err(INVALID.into());
    }
    let mut conversation: Value =
        serde_json::from_slice(RELEASE_CONVERSATION).map_err(|_| INVALID)?;
    let opaque: Value = serde_json::from_slice(RELEASE_OPAQUE).map_err(|_| INVALID)?;
    conversation["nativeFixtureOpaque"] = opaque["unknown"].clone();
    let conversation = serde_json::to_vec(&conversation).map_err(|_| INVALID)?;
    for (name, bytes) in [
        (
            "native-conversation-compatibility.json",
            conversation.as_slice(),
        ),
        ("opaque-state.json", RELEASE_OPAQUE),
    ] {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(managed.join(name))
            .map_err(|_| INVALID)?;
        file.write_all(bytes).map_err(|_| INVALID)?;
        file.sync_all().map_err(|_| INVALID)?;
    }
    let themes = app
        .path()
        .app_local_data_dir()
        .map_err(|_| INVALID)?
        .join("workspace-themes");
    fs::create_dir_all(&themes).map_err(|_| INVALID)?;
    crate::agent_e2e::write_private(
        &themes.join(format!("{}.json", digest(location.id.as_bytes()))),
        &serde_json::to_vec(&json!({"version":1,"selection":LEGACY_THEME})).map_err(|_| INVALID)?,
    )?;
    registry.opened(location.clone(), true);
    registry.close(&location.id);
    Ok(())
}

fn verify_tool_results(
    messages: &Value,
    content: &situate_core::content::ContentStore,
) -> Result<(), String> {
    let mut results = messages
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .filter(|message| message["role"] == "toolResult");
    for _ in 0..3 {
        if results
            .next()
            .is_none_or(|message| message["isError"] != false)
        {
            return Err(INVALID.into());
        }
    }
    if cfg!(ios_shell_preview) {
        for (outcome, output, changed) in [
            ("exited", "keep\n", Some(("ios-shell.txt", "keep\nother\n"))),
            (
                if cfg!(ios_shell_worker) {
                    "cancelled"
                } else {
                    "timedOut"
                },
                "",
                Some(("ios-shell-timeout.txt", "entered\n")),
            ),
            ("exited", "keep\nother\nentered\n", None),
        ] {
            let message = results.next().ok_or(INVALID)?;
            let reply: Value =
                serde_json::from_str(message["content"][0]["text"].as_str().ok_or(INVALID)?)
                    .map_err(|_| INVALID)?;
            if message["toolName"] != "shell"
                || message["isError"] != (outcome != "exited")
                || reply["reconciliationError"] != Value::Null
                || reply["commandResult"]["Ok"]["outcome"] != outcome
                || reply["commandResult"]["Ok"]["stdout"]["text"] != output
                || reply["commandResult"]["Ok"]["stdout"]["incomplete"] != false
                || reply["commandResult"]["Ok"]["stderr"]["incomplete"] != false
            {
                return Err(INVALID.into());
            }
            let before = reply["beforeHistoryRevision"].as_str().ok_or(INVALID)?;
            let after = reply["afterHistoryRevision"].as_str().ok_or(INVALID)?;
            if let Some((path, expected)) = changed {
                if before == after
                    || content.read_revision(path, after).map_err(|_| INVALID)?
                        != expected.as_bytes()
                {
                    return Err(INVALID.into());
                }
            } else if before != after {
                return Err(INVALID.into());
            }
        }
    }
    if results.next().is_some() {
        return Err(INVALID.into());
    }
    Ok(())
}

fn verify_migration(root: &std::path::Path, storage: &Storage) -> Result<(), String> {
    let source: Value = serde_json::from_slice(RELEASE_CONVERSATION).map_err(|_| INVALID)?;
    let context = storage
        .read_conversation_context("compatibility")?
        .ok_or(INVALID)?;
    let record = context.project_record()?;
    let migration = marker(&root.join(".situate/migrations.json"))?;
    if root
        .join(".situate/native-conversation-compatibility.json")
        .exists()
        || regular(&root.join(".situate/opaque-state.json"), 4096)? != RELEASE_OPAQUE
        || migration["lastAppliedMigration"] != 5
        || migration["minimumReaderEpoch"] != 5
        || migration["minimumAppVersion"] != "2026.12.73"
        || !context.entries.iter().any(|entry| {
            entry.kind == "legacy"
                && entry.data["field"] == "nativeFixtureOpaque"
                && entry.data["value"] == json!({"retain":[1,2,3]})
        })
        || context
            .entries
            .iter()
            .filter(|entry| entry.kind == "message")
            .count()
            != 2
        || record.title != source["title"].as_str().ok_or(INVALID)?
        || record.draft != source["draft"].as_str().ok_or(INVALID)?
        || record.messages[0] != source["messages"][0]
        || record.runtime.as_ref().is_none_or(|runtime| {
            !runtime.runs.is_empty()
                || runtime.pending.len() != 1
                || runtime.pending[0].id != "queued-1"
                || runtime.pending[0].text != "Retained queued input"
                || runtime.pending[0].state != "pending"
        })
    {
        return Err("Native iOS migration did not preserve retained work".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn mobile_smoke_info() -> Result<Value, String> {
    let run = run()?;
    Ok(
        json!({"runId":run.id,"phase":run.phase,"workspaceName":workspace_name(run),"onboardingWorkspace":onboarding_workspace(run),"guidedWorkspace":guided_workspace(run),"onboardingToken":(run.phase == "onboarding").then_some(&run.token),"conversation":conversation(run),"shellWorker":cfg!(ios_shell_worker),"duo":run.phase == "reopen" && std::env::var("SITUATE_NATIVE_IOS_DUO").as_deref() == Ok("1"),"textAttachment":ATTACHED_TEXT,"referenceText":REFERENCE_TEXT,"imageBase64":IMAGE}),
    )
}

#[tauri::command]
pub(crate) fn mobile_smoke_shell_close_ready() -> Result<bool, String> {
    let run = run()?;
    if !cfg!(ios_shell_worker) || run.phase != "exercise" {
        return Err(INVALID.into());
    }
    let file = run
        .documents
        .join(workspace_name(run))
        .join("ios-shell-close.txt");
    Ok(regular(&file, 64).is_ok_and(|bytes| bytes == b"closing\n"))
}

fn check_login_coordination(app: &tauri::AppHandle, location: &Location) -> Result<(), String> {
    let storage = crate::ai::login::login_storage(app, location)?;
    let _credentials = storage.lock_credentials()?;
    let (send, receive) = std::sync::mpsc::channel();
    let (app, location) = (app.clone(), location.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let result = crate::files::CoordinatedAccess::begin(&app, &location)
            .and_then(|mut access| access.finish());
        let _ = send.send(result);
    });
    receive
        .recv_timeout(std::time::Duration::from_secs(5))
        .map_err(|_| "Pending AI sign-in blocked workspace file access".to_owned())?
}

fn check_sync_device(account: &str) -> Result<(), String> {
    use crate::device_secret::{Error, Store};
    use security_framework::item::{ItemClass, ItemSearchOptions};

    if !matches!(
        crate::sync_account::records::labels::hostname().as_deref(),
        Some("iPhone" | "iPad")
    ) {
        return Err("sync-device-name".into());
    }
    const SERVICE: &str = "dev.situate.smoke.sync";
    let vault = Store::new(SERVICE, "Sync smoke");
    if vault.get(account) != Err(Error::Missing) {
        return Err(INVALID.into());
    }
    let check = (|| {
        vault
            .set(account, &[1; 32])
            .map_err(|_| "sync-key-create")?;
        vault
            .set(account, &[2; 32])
            .map_err(|_| "sync-key-update")?;
        let items = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(SERVICE)
            .account(account)
            .load_attributes(true)
            .search()
            .map_err(|_| "sync-key-attributes")?;
        let attributes = items
            .first()
            .and_then(|item| item.simplify_dict())
            .ok_or("sync-key-attributes")?;
        // Security.framework represents kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as cku.
        if attributes.get("pdmn").map(String::as_str) != Some("cku") {
            return Err("sync-key-attributes");
        }
        if vault.get(account) != Ok([2; 32]) {
            return Err("sync-key-read");
        }
        Ok(())
    })();
    vault.delete(account).map_err(|_| INVALID)?;
    if vault.get(account) != Err(Error::Missing) {
        return Err(INVALID.into());
    }
    check.map_err(String::from)
}

#[tauri::command]
pub(crate) async fn mobile_smoke_prepare(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let run = run()?;
        crate::workspaces::with_current(&app, window.label(), &scope, |location| {
            let root = owned_workspace(&app, location, &workspace_name(run))?;
            verify_migration(&root, &Storage::open(&root, &scope)?)?;
            check_sync_device(&run.id)?;
            // The migration fixture retains opaque legacy chat fields that cannot be exported.
            situate_core::sync_portable_plugins::capture_portable(&root)
                .map_err(|_| "sync-capture")?;
            crate::ai::e2e::configure(&app, location, "gpt-4.1-mini", &run.token, run.phase == "exercise")?;
            if run.phase == "exercise" {
                use situate_core::plugins::{publication, runtime, sources};
                check_login_coordination(&app, location)?;
                let _access = crate::files::CoordinatedAccess::begin(&app, location)?;
                #[cfg(ios_shell_worker)]
                hold_shell_fifo(&root)?;
                let probe = "portable-skill";
                Storage::open(&root, &scope)?.create_development_conversation(
                    "00000000-0000-4000-8000-000000000001", probe, None, "Device setup", "", ""
                )?;
                sources::create(&root, probe)?;
                let manifest = json!({"schemaVersion":3,"id":probe,"name":"Portable skill",
                    "description":"Synthetic skill.","skills":["skill.md"],"deviceSetup":false,"platforms":["macos"]});
                for (path, text) in [("plugin.json", manifest.to_string()), ("skill.md", "Sort by date.".into())] {
                    if !matches!(sources::write(&root, probe, path, &text, None)?, situate_core::content::SaveOutcome::Saved { .. }) {
                        return Err("Native iOS skill fixture was not saved".into());
                    }
                }
                // The inactive probe must not open a setup dialog over the workspace on relaunch.
                situate_core::plugins::device_setup::defer(&root, &sources::snapshot(&root, probe)?)?;
                sources::create(&root, PLUGIN)?;
                for (path, text) in [("plugin.json", json!({"schemaVersion":3,"id":PLUGIN,"name":"Native iOS Worker","description":"Synthetic native invocation fixture.","deviceSetup":false,"platforms":["ios"],"serviceEntry":"service.js","exports":["recordRun","readEffect","signIn","hang","hangClose"]}).to_string()), ("service.js", SERVICE.to_string())] {
                    match sources::write(&root, PLUGIN, path, &text, None)? {
                        situate_core::content::SaveOutcome::Saved { .. } => {},
                        _ => return Err("Native iOS fixture source was not saved".into()),
                    }
                }
                let selected = vec![sources::snapshot(&root, PLUGIN)?];
                let checked = publication::checked_closure(&root, &selected)?;
                if publication::publish(&root, &selected, &checked, &[])?.status != publication::PublicationStatus::Published { return Err("Native iOS fixture publication failed".into()); }
                crate::plugin_scheduling::remember_activation(&app, &root, &selected)?;
                let before = runtime::list(&root)?;
                runtime::set_enabled(&root, PLUGIN, true, before.revision.as_deref())?;
            }
            if !root.join(".situate/history.git/refs/situate/plugins").is_dir()
                || root.join(".situate/plugins").join(PLUGIN).join(".situate/history.git").try_exists().map_err(|_| INVALID)?
            {
                return Err("Native iOS plugin history is outside the workspace repository".into());
            }
            Ok(())
        })
    }).await.map_err(|_| INVALID.to_owned())?
}

fn key_missing(result: Result<Vec<u8>, String>) -> Result<bool, String> {
    match result {
        Ok(_) => Ok(false),
        Err(error) if error == "native.ai.secureStore.missing" => Ok(true),
        Err(error) => Err(error),
    }
}

fn validate_key_account(account: &str) -> Result<(), String> {
    let suffix = account.strip_prefix("connection:").ok_or(INVALID)?;
    if suffix.len() != 48
        || !suffix
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(INVALID.into());
    }
    Ok(())
}

pub(super) fn record_key(account: &str) -> Result<(), String> {
    let run = run()?;
    if marker(&run.container.join(".native-ios-smoke-owner"))?
        != json!({"version":1,"runId":run.id})
    {
        return Err(INVALID.into());
    }
    validate_key_account(account)
}

pub(crate) fn cleanup_keys(keys: &BTreeSet<String>) -> Result<(), String> {
    let run = run()?;
    if marker(&run.container.join(".native-ios-smoke-owner"))?
        != json!({"version":1,"runId":run.id})
    {
        return Err(INVALID.into());
    }
    for account in keys {
        validate_key_account(account)?;
    }
    for account in keys {
        let existed = !key_missing(crate::provider_platform::key_get(&run.app, account))?;
        crate::provider_platform::key_delete(&run.app, account)?;
        if !key_missing(crate::provider_platform::key_get(&run.app, account))? {
            return Err("Native iOS credential cleanup failed".into());
        }
        if existed {
            DELETED_KEYS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
    }
    Ok(())
}

fn failure_stage(stage: Option<&str>) -> &str {
    match stage {
        Some(
            stage @ ("bootstrap"
            | "onboarding-create"
            | "onboarding-access"
            | "onboarding-resume"
            | "onboarding-overview"
            | "onboarding-back"
            | "onboarding-edit"
            | "onboarding-move"
            | "onboarding-return"
            | "onboarding-about"
            | "onboarding-chat"
            | "onboarding-guided"
            | "onboarding-connect"
            | "onboarding-check"
            | "onboarding-reopen"
            | "onboarding-working-method"
            | "onboarding-draft"
            | "workspace-parent"
            | "workspace-create"
            | "workspace-open"
            | "workspace-prepare"
            | "sync-device-name"
            | "sync-key-create"
            | "sync-key-update"
            | "sync-key-attributes"
            | "sync-key-read"
            | "sync-capture"
            | "migration"
            | "attachments"
            | "references"
            | "presentation"
            | "duo-split"
            | "duo-open"
            | "duo-book"
            | "duo-close"
            | "duo-restore"
            | "duo-menus"
            | "duo-verified"
            | "workspace-close"
            | "workspace-close-inactive"
            | "workspace-close-snapshot"
            | "workspace-close-submit"
            | "workspace-close-shell-ready"
            | "workspace-close-dialog"
            | "workspace-close-cancel"
            | "workspace-close-confirm-dialog"
            | "workspace-close-drain"
            | "workspace-close-authority"
            | "workspace-reopen"
            | "conversation"
            | "model-refresh"
            | "shell-background"
            | "shell-background-timeout"
            | "native-terminal"
            | "native-terminal-timeout"
            | "native-result"
            | "native-tools"
            | "schedule-discovery"
            | "schedule-interval-version"
            | "schedule-device"
            | "schedule-weekly-version"
            | "schedule-weekly-zone"
            | "schedule-weekly-next"
            | "schedule-automatic"
            | "schedule-background-selection"
            | "schedule-background-checkpoint"
            | "schedule-foreground"
            | "schedule-background-observe"
            | "schedule-background-timeout"
            | "schedule-background-ran"
            | "schedule-manual"
            | "schedule-retained"
            | "worker-platform-probe"
            | "worker-sign-in"
            | "worker-enter"
            | "worker-stop"
            | "worker-outcome"
            | "worker-idle"
            | "worker-readback"
            | "diagnostics"
            | "verify"),
        ) => stage,
        _ => "verification",
    }
}

#[tauri::command]
pub(crate) async fn mobile_smoke_progress(checkpoints: Vec<(String, u64)>) -> Result<(), String> {
    let run = run()?;
    if run.phase == "cleanup"
        || checkpoints.is_empty()
        || checkpoints.len() > 64
        || checkpoints
            .iter()
            .any(|(stage, _)| failure_stage(Some(stage)) != stage.as_str())
    {
        return Err(INVALID.into());
    }
    let path = run
        .container
        .join(format!(".native-ios-smoke-progress-{}", run.launch));
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = serde_json::to_vec(&checkpoints).map_err(|_| INVALID.to_owned())?;
        crate::agent_e2e::write_private(&path, &bytes)
    })
    .await
    .map_err(|_| INVALID.to_owned())?
}

#[tauri::command]
pub(crate) async fn mobile_smoke_resumed(transition: String) -> Result<Value, String> {
    let run = run()?;
    if run.phase != "exercise"
        || !matches!(transition.as_str(), "shell" | "schedule")
        || (transition == "shell" && !cfg!(ios_shell_worker))
    {
        return Err(INVALID.into());
    }
    let path = run.container.join(format!(
        ".native-ios-smoke-resumed-{transition}-{}",
        run.launch
    ));
    if !path.try_exists().map_err(|_| INVALID)? {
        return Ok(Value::Null);
    }
    let evidence = marker(&path)?;
    if transition == "shell" {
        return Ok(evidence["resumed"].clone());
    }
    let due = evidence["due"].as_i64().ok_or(INVALID)?;
    let Some(window) = tauri_plugin_executor_platform::scheduling_window(&run.app).await else {
        return Ok(Value::Null);
    };
    if window.since <= due {
        return Err(INVALID.into());
    }
    Ok(json!({"due": due, "foregroundSince": window.since}))
}

fn cleanup_error_code(error: &str) -> &str {
    match error {
        code @ ("native.ai.secureStore.locked"
        | "native.ai.secureStore.unavailable"
        | "native.ai.secureStore.failed"
        | "native.ai.secureStore.invalid") => code,
        _ => "native.smoke.cleanupFailed",
    }
}

fn sanitize_ipc_trace(trace: Option<&Value>) -> Value {
    let Some(rows) = trace.and_then(Value::as_array) else {
        return json!([]);
    };
    json!(
        rows.iter()
            .take(32)
            .filter_map(|row| {
                let command = row["command"].as_str()?;
                let operation = row["operation"].as_str()?;
                if !matches!(
                    (command, operation),
                    ("plugin_executor", "stop")
                        | ("plugin_process_abort", "abort")
                        | ("ai_conversations_abort", "abort")
                        | ("ai_conversation_action", "draft")
                        | ("workspace_action", "close")
                ) {
                    return None;
                }
                let status = row["status"].as_str()?;
                if !matches!(status, "pending" | "completed" | "rejected") {
                    return None;
                }
                let code = if status == "rejected" {
                    Some(match row["code"].as_str() {
                        Some(
                            code @ ("native.plugins.unavailable"
                            | "native.plugins.hostCancelled"
                            | "native.plugins.stateSaveFailed"
                            | "native.plugins.actionSaveFailed"
                            | "native.plugins.stateOutcomeUnknown"
                            | "native.ai.request.failed"
                            | "native.ai.turn.inactive"
                            | "native.ai.conversation.unsaved"),
                        ) => code,
                        _ => "unclassified",
                    })
                } else {
                    None
                };
                Some(json!({"command":command,"operation":operation,"status":status,"code":code}))
            })
            .collect::<Vec<_>>()
    )
}

#[tauri::command]
pub(crate) async fn mobile_smoke_ipc_trace(ipc_trace: Value) -> Result<(), String> {
    let run = run()?;
    if run.phase != "exercise" {
        return Err(INVALID.into());
    }
    let path = run
        .container
        .join(format!(".native-ios-smoke-ipc-{}", run.launch));
    let bytes = serde_json::to_vec(&sanitize_ipc_trace(Some(&ipc_trace)))
        .map_err(|_| INVALID.to_owned())?;
    tauri::async_runtime::spawn_blocking(move || crate::agent_e2e::write_private(&path, &bytes))
        .await
        .map_err(|_| INVALID.to_owned())?
}

#[tauri::command]
pub(crate) async fn mobile_smoke_finish(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    scope: Option<String>,
    failure: Option<String>,
    ipc_trace: Option<Value>,
) -> Result<(), String> {
    let verified = if run()?.phase == "cleanup" {
        Ok(())
    } else if failure.is_none() {
        let scope = scope.ok_or(INVALID)?;
        let verify_app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let run = run()?;
            crate::workspaces::with_open_storage(&verify_app, window.label(), &scope, |location| {
                if matches!(run.phase.as_str(), "onboarding" | "resume") {
                    use situate_core::first_day::{FirstDay, Stage};
                    let root = owned_workspace(&verify_app, location, &onboarding_workspace(run))?;
                    let data = verify_app.path().app_local_data_dir().map_err(|_| INVALID)?;
                    crate::sync_account::setup::check_ios_storage(&data, location, &root)
                        .map_err(|_| "sync-capture")?;
                    let storage = Storage::open(&root, &scope)?;
                    let (expected, checkpoint) = if run.phase == "onboarding" {
                        (Stage::About, "mobile-about.json")
                    } else {
                        (Stage::Complete, "mobile-first-day.json")
                    };
                    if FirstDay(&storage).stage()? != Some(expected) {
                        return Err(INVALID.into());
                    }
                    return crate::agent_e2e::write_private(
                        &run.root.join(checkpoint),
                        &serde_json::to_vec(&json!({"runId": run.id})).map_err(|_| INVALID)?,
                    );
                }
                if run.phase == "guided" {
                    let root = owned_workspace(&verify_app, location, &guided_workspace(run))?;
                    let storage = situate_core::onboarding::OnboardingStorage::open(&root, &scope)?;
                    let record = storage.load()?.record.ok_or(INVALID)?;
                    if record.entered || record.step != situate_core::onboarding::Step::Access || record.conversation_id.is_some() {
                        return Err(INVALID.into());
                    }
                    return crate::agent_e2e::write_private(
                        &run.root.join("mobile-onboarding-complete.json"),
                        &serde_json::to_vec(&json!({"runId": run.id})).map_err(|_| INVALID)?,
                    );
                }
                let root = owned_workspace(&verify_app, location, &workspace_name(run))?;
                let appearance = situate_core::appearance::Storage::open(&root)?.snapshot()?;
                if appearance.theme.as_deref() != Some(LEGACY_THEME) {
                    return Err("Native iOS workspace did not retain the migrated theme".into());
                }
                let files = crate::workspaces::file_session(&verify_app, window.label(), &scope)?;
                crate::files::with_content_store(&verify_app, &files, |content| {
                    let storage = Storage::open(&root, &scope)?;
                    verify_migration(&root, &storage)?;
                    let record = storage.read_conversation(&conversation(run))?.ok_or(INVALID)?;
                    let page = storage.read_conversation_history(&conversation(run), None, 128)?;
                    let original = page.entries.iter().find(|entry| entry.kind == "message" && entry.data.get("input").is_some()).ok_or(INVALID)?;
                    let attachments: Vec<situate_core::attachment::AttachmentRef> = serde_json::from_value(original.data["input"]["attachments"].clone()).map_err(|_| INVALID)?;
                    let references: Vec<situate_core::conversation_runtime::ContentReference> = serde_json::from_value(original.data["input"]["references"].clone()).map_err(|_| INVALID)?;
                    if attachments.len() != 2 || references.len() != 1 || references[0].workspace_id() != scope {
                        return Err("Native iOS retained input identities are invalid".into());
                    }
                    let image = base64::engine::general_purpose::STANDARD.decode(IMAGE).map_err(|_| INVALID)?;
                    for (index, (name, mime, expected)) in [("ios-source.txt", "text/plain", ATTACHED_TEXT.as_bytes()), ("ios-pixel.png", "image/png", image.as_slice())].into_iter().enumerate() {
                        let (saved, bytes) = storage.read_attachment(&attachments[index].id)?;
                        if saved != attachments[index] || saved.name != name || saved.mime_type != mime || bytes != expected {
                            return Err("Native iOS retained attachment bytes changed".into());
                        }
                    }
                    let (_, path, version) = content.resolve_reference(&references[0]).map_err(|error| error.to_string())?.ok_or(INVALID)?;
                    if path != "ios-reference-moved.txt" || version.text != REFERENCE_TEXT || record.runtime.as_ref().and_then(|runtime| runtime.runs.first()).is_none_or(|run| run.references != references) {
                        return Err("Native iOS retained reference changed identity or contents".into());
                    }
                    verify_tool_results(&record.messages, content)?;
                    #[cfg(ios_shell_worker)]
                    {
                        let head = content.history().map_err(|_| INVALID)?.into_iter().next().ok_or(INVALID)?;
                        if content.read_revision("ios-shell-close.txt", &head.revision).map_err(|_| INVALID)? != b"closing\n"
                            || root.join("ios-shell-close-late.txt").try_exists().map_err(|_| INVALID)? {
                            return Err("Native iOS closed shell changes are invalid".into());
                        }
                        if run.phase == "exercise" {
                            fs::remove_file(root.join(SHELL_FIFO_PATH)).map_err(|_| INVALID)?;
                        }
                    }
                    if cfg!(ios_shell_preview)
                        && (content.read_text("ios-shell.txt").map_err(|e| e.to_string())?.text != "keep\nother\n"
                            || content.read_text("ios-shell-timeout.txt").map_err(|e| e.to_string())?.text != "entered\n"
                            || root.join("ios-shell-late.txt").try_exists().map_err(|_| INVALID)?) {
                        return Err("Native iOS shell changes are invalid".into());
                    }
                    if record.version != 2 || record.runtime.as_ref().is_none_or(|runtime| runtime.runs.len() != 1 || runtime.runs[0].state != "completed")
                        || content.read_text("ios-smoke-note.txt").map_err(|e| e.to_string())?.text != NOTE
                        || content.read_text("ios-worker-effect.txt").map_err(|e| e.to_string())?.text != EFFECT
                        || content.read_text("ios-worker-running.txt").map_err(|e| e.to_string())?.text != "Synthetic Worker entered\n"
                        || (!cfg!(ios_shell_worker) && content.read_text("ios-worker-closing.txt").map_err(|e| e.to_string())?.text != "Synthetic closing Worker entered\n") { return Err("Native iOS durable results are invalid".into()); }
                    let checkpoint = json!({"version":1,"runId":run.id,"recordDigest":digest(&serde_json::to_vec(&record).map_err(|_| INVALID)?),"historyCount":content.history().map_err(|e| e.to_string())?.len(),"migrationHistoryDigest":digest(&regular(&root.join(".situate/conversations/compatibility/history.jsonl"), 65536)?)});
                    if run.phase == "exercise" {
                        crate::agent_e2e::write_private(&run.root.join("mobile-smoke-checkpoint.json"), &serde_json::to_vec(&checkpoint).map_err(|_| INVALID)?)?;
                        crate::agent_e2e::write_private(&run.root.join("smoke-restart.json"), b"{}")?;
                    } else if marker(&run.root.join("mobile-smoke-checkpoint.json"))? != checkpoint { return Err("Native iOS relaunch changed retained work".into()); }
                    Ok(())
                })
            })
        }).await.map_err(|_| INVALID.to_owned())?
    } else {
        Err("Native iOS journey failed".into())
    };
    let run = run()?;
    let should_cleanup = matches!(run.phase.as_str(), "reopen" | "cleanup") || verified.is_err();
    let cleanup_result = if should_cleanup {
        crate::agent_e2e::RESTART_PENDING.store(false, std::sync::atomic::Ordering::Release);
        tauri::async_runtime::spawn_blocking(crate::agent_e2e::cleanup)
            .await
            .unwrap_or_else(|_| Err("native.smoke.cleanupFailed".into()))
    } else {
        Ok(())
    };
    let keys_deleted = should_cleanup && cleanup_result.is_ok();
    let cleanup_error = cleanup_result
        .err()
        .map(|error| cleanup_error_code(&error).to_owned());
    let passed = verified.is_ok()
        && cleanup_error.is_none()
        && (run.phase != "reopen" || DELETED_KEYS.load(std::sync::atomic::Ordering::Acquire) > 0);
    let report = json!({"version":1,"runId":run.id,"launchId":run.launch,"phase":run.phase,"passed":passed,"qualification":"debug","locationKind":"ios-documents","supervisorSha256":run.supervisor,"ipcTrace":sanitize_ipc_trace(ipc_trace.as_ref()),"keysDeleted":keys_deleted,"cleanupError":cleanup_error,"deletedKeys":DELETED_KEYS.load(std::sync::atomic::Ordering::Acquire),"stage":if passed {if run.phase == "cleanup" {"cleanup"} else {"complete"}} else if run.phase == "cleanup" {"cleanup"} else {failure_stage(failure.as_deref())}});
    let url = run.provider.replace("/v1/responses", "/report");
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|_| INVALID)?
        .post(url)
        .bearer_auth(&run.token)
        .json(&report)
        .send()
        .await
        .map_err(|_| INVALID)?
        .error_for_status()
        .map_err(|_| INVALID)?;
    // Report acknowledgement must not trigger another cleanup attempt in the WebView.
    Ok(())
}
