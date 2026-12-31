use std::time::Duration;

use ring::signature::Ed25519KeyPair;
use situate_core::{
    ai_storage::Storage,
    content::{ContentStore, Draft},
    conversation_runtime::ContentReference,
    sync_mutation_journal::{MutationJournal, PendingMutation},
    sync_pin::{PinScope, PinStore},
    sync_portable_inventory::NewWorkspaceFolder,
    workspaces::{Location, create_for_onboarding},
};
use situate_sync_protocol::{
    AccountScope, CopyCatalogRequest, RecoveryKey, ReservationReceipt, ReservationResponse, Scope,
    SessionIdentity,
};
use uuid::Uuid;

use super::*;
use crate::sync_account::{
    download::{release, stage_member_revision, stage_verified_revision},
    portable::PACK_LIMITS,
    reconstruct::git::{GitWorkspace, roots},
    recovery::{
        RecoveryAttempt, RecoveryKeys, RecoveryTarget, coordinate as recover, reopen_member,
    },
    reservation::ReservationOwner,
    setup::creator::{
        CreatorTarget, GenesisAttempt, GenesisState, VerifiedCreator, coordinate as create_genesis,
        prepare_draft,
    },
    upload::{
        PrepareError, SealContext, prepare_closed_workspace,
        publication::{NewPublication, PublicationAttempt, coordinate as publish},
    },
};

const APP_VERSION: &str = situate_core::application_version();
const BUDGET: u64 = 4 * 1024 * 1024;
const NOTE: &str = "The garden gate opens at ten.";
const DRAFT: &str = "Confirm the opening time before Friday.";
const UPDATE: &str = "Bring the spare key on Friday.";
const UNICODE_NOTE: &str = if cfg!(windows) {
    "Notes/Überblick (offen).md"
} else {
    "Notes/Überblick \"offen\"?.md"
};
const FINDER_METADATA: &str = ".situate/history.git/refs/.DS_Store";

#[tokio::test]
#[ignore = "requires the isolated HTTPS/PostgreSQL/Mailpit instance from native-workspace-smoke.sh"]
async fn two_native_sessions_publish_and_restore_a_workspace() {
    let handoff = |name| std::env::var(name).expect("run native-workspace-smoke.sh");
    let http = LocalHttp::from_handoff(
        Some(&handoff("SITUATE_DEV_SYNC_API_URL")),
        Some(&handoff("SITUATE_DEV_SYNC_API_CA")),
        Some(&handoff("SITUATE_DEV_SYNC_SERVICE_NAMESPACE")),
    )
    .expect("valid disposable HTTPS handoff");
    let service = http.service_namespace();
    let creator = Client::new(http.clone(), b"smoke-creator");
    let receiver = Client::new(http, b"smoke-receiver");
    let mailpit = Mailpit::new(&handoff("SITUATE_SYNC_WORKSPACE_SMOKE_MAIL"));
    let email = format!("workspace-{}@example.test", Uuid::new_v4());
    let a_data = tempfile::tempdir().unwrap();
    let b_data = tempfile::tempdir().unwrap();
    let a_vault_dir = tempfile::tempdir().unwrap();
    let b_vault_dir = tempfile::tempdir().unwrap();
    let a_vault = Arc::new(TestVault(a_vault_dir.path().to_owned()));
    let b_vault = Arc::new(TestVault(b_vault_dir.path().to_owned()));
    let a = a_data.path();
    let b = b_data.path();
    let first_mail = sign_in(&creator, a, &a_vault, &email, &mailpit, None).await;
    // The second device uses the same address and observes the service's resend delay.
    tokio::time::sleep(Duration::from_secs(60)).await;
    sign_in(&receiver, b, &b_vault, &email, &mailpit, Some(&first_mail)).await;
    let a_records = || creator.records(a, a_vault.clone(), &email).unwrap();
    let b_records = || receiver.records(b, b_vault.clone(), &email).unwrap();
    let a_identity = a_records().identify().await.unwrap();
    let b_identity = b_records().identify().await.unwrap();
    assert_eq!(a_identity.account, b_identity.account);
    assert_ne!(a_identity.device, b_identity.device);
    let account = AccountScope {
        service,
        account: a_identity.account,
    };
    let binding = Uuid::new_v4();
    let a_journal = MutationJournal::open(a, binding).unwrap();
    let owner = ReservationOwner {
        service,
        identity: a_identity,
    };
    let operation = random_id();
    let request = owner.request(operation);
    let reservation =
        PendingMutation::new(binding, owner.key(operation), request.encode()).unwrap();
    assert!(
        a_journal
            .prepare_reservation(&reservation)
            .unwrap()
            .is_none()
    );
    let receipt @ ReservationReceipt::Committed { copy } =
        a_records().reserve(account, operation).await.unwrap()
    else {
        panic!("ordinary copy was not reserved");
    };
    a_journal
        .record_reservation_receipt(
            &reservation,
            &ReservationResponse::Receipt(receipt)
                .encode(request)
                .unwrap(),
        )
        .unwrap();
    let scope = Scope {
        service,
        account: account.account,
        copy,
    };
    let catalog = CopyCatalogRequest::new(account, None, 10).unwrap();
    assert!(
        b_records()
            .list_copies(catalog)
            .await
            .unwrap()
            .rows
            .is_empty()
    );
    let b_pin = pin_scope(scope, b_identity);
    let target = CreatorTarget {
        binding,
        scope,
        device: a_identity.device,
    };
    let (shown, printed) = prepare_draft(a_records(), a, target, random_id())
        .await
        .unwrap()
        .show();
    let recovery_key = RecoveryKey::parse(&printed).unwrap();
    drop(printed);
    let GenesisState::Ready(creator) = create_genesis(
        a_records(),
        a,
        target,
        GenesisAttempt::Start(Arc::new(shown.confirm_saved())),
        a_vault.clone(),
        a_vault.clone(),
    )
    .await
    .unwrap() else {
        panic!("creator genesis was not verified and pinned");
    };
    let a_pin = creator.pin.scope;
    let pins = PinStore::open(a, a_pin).unwrap();

    let parent = tempfile::tempdir().unwrap();
    let (location, moved, removed) = make_workspace(parent.path());
    let source = Path::new(&location.handle);
    let workspace_id = &location.id;
    let revision = random_id();
    let prepare = |creator: &VerifiedCreator| {
        prepare_closed_workspace(
            SealContext {
                scope,
                epoch: creator.pin.epoch,
                content_key: &creator.content_key,
                revision,
                parent: None,
            },
            source,
            workspace_id,
            a,
            BUDGET,
            None,
        )
    };
    let interrupted = source.join(".situate/history.git/refs/heads/main.lock");
    fs::write(&interrupted, b"unfinished ref update").unwrap();
    assert!(matches!(prepare(&creator), Err(PrepareError::Content(_))));
    assert!(a_journal.pending().unwrap().is_none());
    assert!(
        b_records()
            .list_copies(catalog)
            .await
            .unwrap()
            .rows
            .is_empty()
    );
    assert_eq!(fs::read(&interrupted).unwrap(), b"unfinished ref update");
    fs::remove_file(interrupted).unwrap();
    let GenesisState::Ready(creator) = create_genesis(
        a_records(),
        a,
        target,
        GenesisAttempt::Lookup,
        a_vault.clone(),
        a_vault.clone(),
    )
    .await
    .unwrap() else {
        panic!("the first upload must resume from the verified genesis");
    };
    assert!(creator.pin.scope == a_pin);
    let prepared = prepare(&creator).unwrap();
    let initial_target = prepared.head.git_target();
    let entry = publish(
        a_records(),
        a,
        a_pin,
        PublicationAttempt::Begin(Box::new(NewPublication {
            operation: random_id(),
            predecessor: creator.log,
            prepared,
            signing: &creator.signing,
        })),
    )
    .await
    .unwrap();
    assert_eq!(entry.body().counter(), 1);
    assert_eq!(pins.load().unwrap().head_revision, Some(revision));
    assert!(a_journal.pending().unwrap().is_none());
    let visible = b_records().list_copies(catalog).await.unwrap();
    assert_eq!(visible.rows.len(), 1);
    assert_eq!(visible.rows[0].copy, copy);

    let target = RecoveryTarget {
        binding: b_pin.binding,
        scope,
        device: b_identity.device,
        returning: false,
    };
    let receiver_signer = Ed25519KeyPair::from_seed_unchecked(&random_id()).unwrap();
    let recovery = recover(
        b_records(),
        b_vault.clone(),
        b,
        target,
        RecoveryAttempt::Begin(random_id()),
        RecoveryKeys {
            scope: b_pin,
            recovery: &recovery_key,
            signing: &receiver_signer,
            hpke: &random_id(),
        },
    )
    .await
    .unwrap();
    assert_eq!(recovery.log.tip().0, 2);
    drop(recovery);
    drop(recovery_key);

    let owner = reopen_member(
        a_records(),
        a_vault.clone(),
        a,
        RecoveryTarget {
            binding: a_pin.binding,
            scope,
            device: a_identity.device,
            returning: true,
        },
    )
    .await
    .unwrap();
    assert_eq!(owner.log.tip().0, 2);
    {
        let mut files = ContentStore::open(source).unwrap();
        files.create_text("Notes/Friday.md", UPDATE).unwrap();
    }
    let base = {
        let records = a_records()
            .select_owner(scope, a_identity.device)
            .await
            .unwrap();
        let base = stage_verified_revision(
            &records,
            a,
            &owner.log,
            pins.load().unwrap(),
            owner.content_key(),
            BUDGET,
            |_| {},
        )
        .await
        .unwrap();
        release(&records, base.lease).await;
        base
    };
    let private = tempfile::tempdir().unwrap();
    let history = situate_core::sync_git_snapshot::workspace::stage(
        base.packs,
        &roots(&base.manifest).unwrap(),
        &base.git_targets,
        PACK_LIMITS,
        private.path(),
    )
    .unwrap();
    let git = GitWorkspace::open(history, None).unwrap();
    let next_revision = random_id();
    let prepared = prepare_closed_workspace(
        SealContext {
            scope,
            epoch: owner.log.record().epoch,
            content_key: owner.content_key(),
            revision: next_revision,
            parent: Some(revision),
        },
        source,
        workspace_id,
        a,
        BUDGET,
        Some((&base.manifest, &git)),
    )
    .unwrap();
    assert_eq!(prepared.head.git_base(), Some(initial_target));
    let following = publish(
        a_records(),
        a,
        a_pin,
        PublicationAttempt::Begin(Box::new(NewPublication {
            operation: random_id(),
            predecessor: owner.log,
            prepared,
            signing: &creator.signing,
        })),
    )
    .await
    .unwrap();
    assert_eq!(following.body().counter(), 3);
    assert_eq!(pins.load().unwrap().head_revision, Some(next_revision));

    let staged = stage_member_revision(
        b_records(),
        b_vault.clone(),
        b,
        RecoveryTarget {
            returning: true,
            ..target
        },
        BUDGET,
    )
    .await
    .unwrap();
    let ready = staged
        .reconstruct(b, APP_VERSION)
        .unwrap()
        .assemble()
        .unwrap();
    let receiver_parent = tempfile::tempdir().unwrap();
    let destination = NewWorkspaceFolder::select(
        &receiver_parent.path().canonicalize().unwrap(),
        "Restored garden",
    )
    .unwrap();
    let (restored, _) = ready.install_new_folder(target, &destination).unwrap();
    let latest = PinStore::open(b, b_pin).unwrap().load().unwrap();
    assert_eq!(
        (latest.counter, latest.head_revision),
        (3, Some(next_revision))
    );
    let root = restored.path();
    assert_eq!(
        fs::read_to_string(root.join("Notes/Gate.md")).unwrap(),
        NOTE
    );
    let location = situate_core::workspaces::inspect(root).unwrap();
    let _lease = situate_migrations::prepare(root).unwrap();
    let marker = root.join(".situate");
    let history = ContentStore::open_existing_history(root, &marker).unwrap();
    let (_, path, note) = history.resolve_reference(&moved).unwrap().unwrap();
    assert_eq!((path.as_str(), note.text.as_str()), ("Notes/Gate.md", NOTE));
    assert!(history.resolve_reference(&removed).unwrap().is_none());
    assert_eq!(
        history.read_text("Notes/Notice.md").unwrap().text,
        "New notice"
    );
    assert_eq!(history.read_text("Notes/Friday.md").unwrap().text, UPDATE);
    assert_eq!(
        history.read_text(UNICODE_NOTE).unwrap().text,
        "Check the opening time."
    );
    assert!(!root.join(FINDER_METADATA).exists());
    assert_eq!(
        fs::read(source.join(FINDER_METADATA)).unwrap(),
        b"Finder metadata"
    );
    assert!(history.drafts().unwrap().is_empty());
    let detached = fs::read_dir(restored.recovery_root().join("file-drafts"))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(detached.len(), 1);
    let retained = fs::read(detached[0].path()).unwrap();
    assert_eq!(
        retained,
        fs::read(source.join(".situate/drafts").join(detached[0].file_name())).unwrap()
    );
    let chat = "conversations/opening/metadata.json";
    assert_eq!(
        fs::read(marker.join(chat)).unwrap(),
        fs::read(source.join(".situate").join(chat)).unwrap()
    );
    assert_eq!(
        Storage::open(root, &location.id)
            .unwrap()
            .read_conversation("opening")
            .unwrap()
            .unwrap()
            .draft,
        DRAFT
    );
    assert_eq!(
        fs::read_to_string(source.join("Notes/Gate.md")).unwrap(),
        NOTE
    );
    for record in [
        "workspace.json",
        "migrations.json",
        "native-onboarding.json",
    ] {
        assert_eq!(
            fs::read(marker.join(record)).unwrap(),
            fs::read(source.join(".situate").join(record)).unwrap()
        );
    }
}

fn pin_scope(scope: Scope, identity: SessionIdentity) -> PinScope {
    PinScope {
        binding: Uuid::new_v4(),
        service: scope.service,
        account: Uuid::from_bytes(*scope.account.as_bytes()),
        copy: Uuid::from_bytes(*scope.copy.as_bytes()),
        device: Uuid::from_bytes(*identity.device.as_bytes()),
    }
}

fn random_id() -> [u8; 32] {
    let mut id = [0; 32];
    OsRng.try_fill_bytes(&mut id).unwrap();
    id
}

fn make_workspace(parent: &Path) -> (Location, ContentReference, ContentReference) {
    let location = create_for_onboarding(parent, "Garden").unwrap();
    let root = Path::new(&location.handle);
    let lease = situate_migrations::prepare(root).unwrap();
    fs::create_dir(root.join("Notes")).unwrap();
    fs::write(root.join("Notes/Entrance.md"), "Check the gate.").unwrap();
    fs::write(root.join("Notes/Notice.md"), "Old notice").unwrap();
    let mut history = ContentStore::open(root).unwrap();
    let moved = history
        .capture_reference(&location.id, "Notes/Entrance.md", None)
        .unwrap();
    let removed = history
        .capture_reference(&location.id, "Notes/Notice.md", None)
        .unwrap();
    history
        .move_entry("Notes/Entrance.md", "Notes/Gate.md")
        .unwrap();
    let prior = history.read_text("Notes/Gate.md").unwrap();
    history.save("Notes/Gate.md", &prior, NOTE).unwrap();
    history.delete_entry("Notes/Notice.md").unwrap();
    history
        .create_text("Notes/Notice.md", "New notice")
        .unwrap();
    history
        .stage_draft(&Draft {
            path: "Notes/Gate.md".into(),
            base: Some(history.read_text("Notes/Gate.md").unwrap()),
            text: "Ask about the spare key.".into(),
        })
        .unwrap();
    history
        .create_text(UNICODE_NOTE, "Check the opening time.")
        .unwrap();
    drop(history);
    fs::write(root.join(FINDER_METADATA), b"Finder metadata").unwrap();
    let storage = Storage::open(root, &location.id).unwrap();
    situate_fixtures::seed_conversation(&storage, "opening", "Opening time", DRAFT, "").unwrap();
    drop(lease);
    (location, moved, removed)
}

async fn sign_in(
    client: &Client,
    data: &Path,
    vault: &TestVault,
    email: &str,
    mail: &Mailpit,
    previous: Option<&str>,
) -> String {
    let Reply::CodeSent { challenge_id } = client
        .execute(data, vault, request_code(email))
        .await
        .unwrap()
    else {
        panic!("expected a verification challenge");
    };
    let (id, code) = mail.code(email, previous).await;
    let response = client
        .execute(
            data,
            vault,
            Action::VerifyCode {
                email: email.into(),
                challenge_id: challenge_id.clone(),
                code,
            },
        )
        .await
        .unwrap();
    if previous.is_none() {
        assert_eq!(response, Reply::CreationRequired);
        assert_eq!(
            client
                .execute(
                    data,
                    vault,
                    Action::ConfirmCreation {
                        email: email.into(),
                        challenge_id
                    }
                )
                .await
                .unwrap(),
            Reply::SignedIn
        );
    } else {
        assert_eq!(response, Reply::SignedIn);
    }
    id
}

struct Mailpit {
    url: reqwest::Url,
    client: reqwest::Client,
}

impl Mailpit {
    fn new(raw: &str) -> Self {
        let url = reqwest::Url::parse(raw).unwrap();
        assert_eq!((url.scheme(), url.host_str()), ("http", Some("127.0.0.1")));
        assert!(url.username().is_empty() && url.password().is_none() && url.port().is_some());
        assert!(url.path() == "/" && url.query().is_none() && url.fragment().is_none());
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        Self { url, client }
    }

    async fn get(&self, path: &str) -> Value {
        let mut url = self.url.clone();
        url.set_path(path);
        self.client
            .get(url)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn code(&self, email: &str, previous: Option<&str>) -> (String, String) {
        for _ in 0..30 {
            let listing = self.get("/api/v1/messages").await;
            if let Some(id) = listing["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .find_map(|message| {
                    let id = message["ID"].as_str()?;
                    (Some(id) != previous
                        && message["To"]
                            .as_array()?
                            .iter()
                            .any(|entry| entry["Address"] == email))
                    .then_some(id)
                })
            {
                assert!(
                    id.bytes()
                        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
                );
                let message = self.get(&format!("/api/v1/message/{id}")).await;
                assert_eq!(message["From"]["Address"], "sync@example.test");
                let code = message["Text"]
                    .as_str()
                    .unwrap()
                    .split(|ch: char| !ch.is_ascii_digit())
                    .find(|value| value.len() == 6)
                    .unwrap();
                return (id.to_owned(), code.to_owned());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("local Mailpit did not deliver the code");
    }
}
