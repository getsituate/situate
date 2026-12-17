use super::*;
use crate::{
    ai_storage::Storage,
    content::{Draft, portable_drafts},
    durable_storage::testing,
    plugins::{runtime, sources},
    sync_git_snapshot::{
        CapturedGitHistory, allows_retained_ref, stage_authenticated_history, stage_local_history,
    },
    sync_pack::PackPreflightLimits,
    sync_pin::{KeyRef, Pin, PinScope, PinStore},
    sync_portable_conversations as conversations, sync_portable_plugins as plugins,
};
use ring::signature::Ed25519KeyPair;
use sha2::{Digest, Sha256};
use situate_sync_protocol::{
    EntryBody, Head, RecoveryRecord, Scope, SignedEntry, Transition, UnitPosition, VerifiedLog,
    assembly::{AuthenticatedInventory, Descriptor},
    manifest::{Chunk, Manifest, ManifestPolicy, Payload, RetainedRoot},
    seal,
};
use std::{io::Write, num::NonZeroU64, os::unix::fs::PermissionsExt};

const APP: &str = "2026.12.4";
const IDENTITY: &str = include_str!("../fixtures/identity.fixture");
const COMPATIBILITY: &str = include_str!("../fixtures/migrations-2026.11.27.fixture");
const LIMIT: u64 = 1 << 20;
const PLUGIN: &str = "sample";
const MANIFEST: &str = r#"{"schemaVersion":3,"id":"sample","name":"Sample","description":"Sample","skills":["SKILL.md"]}"#;

#[test]
fn exact_revision_reopens_in_an_independent_workspace_without_activating_recovery_records() {
    let source = tempfile::tempdir().unwrap();
    let sender = source.path().canonicalize().unwrap();
    let marker = sender.join(MARKER);
    fs::create_dir(&marker).unwrap();
    fs::write(marker.join("workspace.json"), IDENTITY).unwrap();
    fs::write(marker.join("migrations.json"), COMPATIBILITY).unwrap();
    fs::write(marker.join("working-method.md"), b"Keep notes\r\n").unwrap();
    let appearance = br#"{"version":1,"accent":"sky","retainedAppearanceField":true}"#;
    let shortcuts = br#"{"version":1,"bindings":{"macos":{"navigation.files":"Meta+F8"}},"retainedShortcutField":true}"#;
    fs::write(marker.join("appearance.json"), appearance).unwrap();
    fs::write(marker.join("keyboard-shortcuts.json"), shortcuts).unwrap();
    for local in ["layout.json", ".DS_Store", "notes-from-user.txt"] {
        fs::write(marker.join(local), b"only on sender").unwrap();
    }
    fs::create_dir(sender.join("assets")).unwrap();
    fs::write(sender.join("assets/run"), [0, 0xff, 13, 10]).unwrap();
    fs::set_permissions(sender.join("assets/run"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        sender.join(".gitattributes"),
        b"* text eol=lf filter=unavailable\n",
    )
    .unwrap();
    fs::write(sender.join("plugin.json"), b"original").unwrap();
    fs::write(sender.join("note.md"), b"same bytes").unwrap();
    let mut store = ContentStore::open(&sender).unwrap();
    let original = store
        .capture_reference("synthetic", "note.md", None)
        .unwrap();
    let original_revision = store.history().unwrap()[0].revision.clone();
    let ref_name = format!("refs/situate/migrations/plugin-manifests/{original_revision}");
    let retained = store
        .retain_revision_edit(&original_revision, "plugin.json", b"revised", &ref_name)
        .unwrap();
    let draft = Draft {
        path: "note.md".into(),
        base: Some(store.read_text("note.md").unwrap()),
        text: "Text from the first file".into(),
    };
    store.delete_entry("note.md").unwrap();
    store.create_text("note.md", "same bytes").unwrap();
    let replacement = store
        .capture_reference("synthetic", "note.md", None)
        .unwrap();
    store.stage_draft(&draft).unwrap();
    let expected_history = store.history().unwrap();
    let ai = Storage::open(&sender, "synthetic").unwrap();
    let attachment = ai
        .put_attachment("text/plain", "note.txt", b"Attachment")
        .unwrap();
    ai.create_conversation_with_draft(
        "retained",
        "Garden",
        "Notes".into(),
        crate::conversation_runtime::Runtime {
            draft_attachments: vec![attachment.clone()],
            ..Default::default()
        },
        None,
        false,
    )
    .unwrap();
    ai.set_conversation_archived("retained", true).unwrap();
    let chat = ai.read_conversation("retained").unwrap().unwrap();
    sources::create(&sender, PLUGIN).unwrap();
    sources::write(&sender, PLUGIN, "plugin.json", MANIFEST, None).unwrap();
    sources::write(&sender, PLUGIN, "SKILL.md", "Synthetic plugin\n", None).unwrap();
    let plugin = sources::snapshot(&sender, PLUGIN).unwrap();
    let activation = serde_json::to_vec(&serde_json::json!({
        "version": 1,
        "generation": "1a2b3c4d-1111-4111-8111-111111111111",
        "plugins": [{ "id": PLUGIN, "enabled": true, "incarnation": plugin.incarnation, "revision": plugin.revision }]
    })).unwrap();
    fs::write(
        marker.join("plugins/sample/.runtime/runtime-state.json"),
        &activation,
    )
    .unwrap();

    let home = tempfile::tempdir().unwrap();
    let git = home.path().join(".git");
    fs::create_dir(&git).unwrap();
    fs::write(git.join("HEAD"), b"ref: refs/heads/main\n").unwrap();
    let receiver = tempfile::tempdir_in(home.path()).unwrap();
    let destination_tree = tempfile::tempdir_in(home.path()).unwrap();
    let destination = destination_tree
        .path()
        .canonicalize()
        .unwrap()
        .join("selected");
    fs::create_dir(&destination).unwrap();
    let target = NewWorkspaceFolder::select(&destination, "Restored").unwrap();
    let restored = &destination.join("Restored");
    let pin = published_pin();
    let pins = PinStore::open(receiver.path(), pin.scope).unwrap();
    pins.initialize_new(&pin).unwrap();
    let prior = destination.join("prior");
    fs::create_dir_all(prior.join(MARKER)).unwrap();
    fs::write(prior.join("note.md"), b"Prior copy").unwrap();
    let reserved = WorkspaceReservation::reserve(receiver.path()).unwrap();
    let path = reserved.path().to_owned();
    let history_stage = private_temp(receiver.path());
    let staged_domains = |path: &Path| {
        (
            stage_header(&capture_header(&sender).unwrap(), path, APP).unwrap(),
            history(
                store.capture_git_history(&sender, path, LIMIT).unwrap(),
                history_stage.path(),
            ),
            conversations::reconstruct(&conversations::capture(&ai).unwrap(), path).unwrap(),
            plugins::reconstruct(&plugins::capture(&sender).unwrap(), path).unwrap(),
            portable_drafts::stage_recovery(&portable_drafts::capture(&sender).unwrap(), path)
                .unwrap(),
        )
    };
    let (header, history, conversations, plugins, drafts) = staged_domains(&path);
    for path in [
        conversations.path(),
        drafts.recovery_root(),
        &plugins.path().join("plugins/sample"),
    ] {
        assert!(crate::workspaces::inspect(path).is_err());
    }
    fs::write(
        conversations.path().join("invalid"),
        b"Not a conversation record",
    )
    .unwrap();
    assert!(
        reserved
            .assemble(header, history, conversations, plugins, drafts)
            .is_err()
    );
    assert!(!path.exists());
    assert_eq!(fs::read(prior.join("note.md")).unwrap(), b"Prior copy");
    assert_eq!(store.history().unwrap(), expected_history);
    assert_eq!(store.drafts().unwrap(), std::slice::from_ref(&draft));
    assert_eq!(
        fs::read(marker.join("working-method.md")).unwrap(),
        b"Keep notes\r\n"
    );

    let reserved = WorkspaceReservation::reserve(receiver.path()).unwrap();
    let (header, history, conversations, plugins, drafts) = staged_domains(reserved.path());
    let replaced = reserved.path().to_owned();
    let displaced = replaced.with_file_name("displaced");
    fs::rename(&replaced, &displaced).unwrap();
    let header_replacement = header.path().join("replacement");
    fs::create_dir_all(header.path()).unwrap();
    fs::write(&header_replacement, b"unowned").unwrap();
    assert!(
        reserved
            .assemble(header, history, conversations, plugins, drafts)
            .is_err()
    );
    assert_eq!(fs::read(header_replacement).unwrap(), b"unowned");
    assert!(!replaced.join(WORKSPACE).exists());

    let reserved = WorkspaceReservation::reserve(receiver.path()).unwrap();
    let (header, history, conversations, plugins, drafts) = staged_domains(reserved.path());
    let marker = header.path().join(STAGED_MARKER);
    fs::rename(&marker, marker.with_file_name("original-marker")).unwrap();
    fs::create_dir(&marker).unwrap();
    fs::write(marker.join("replacement"), b"unowned").unwrap();
    assert!(
        reserved
            .assemble(header, history, conversations, plugins, drafts)
            .is_err()
    );
    assert_eq!(fs::read(marker.join("replacement")).unwrap(), b"unowned");

    let assemble = || {
        let reserved = WorkspaceReservation::reserve(receiver.path()).unwrap();
        let (header, history, conversations, plugins, drafts) = staged_domains(reserved.path());
        reserved
            .assemble(header, history, conversations, plugins, drafts)
            .unwrap()
    };
    for entry in [WORKSPACE, UNPUBLISHED_MARKER] {
        let ready = assemble();
        let replaced = if entry == WORKSPACE {
            ready.path().to_owned()
        } else {
            ready.path().join(entry)
        };
        let displaced = replaced.with_file_name("displaced");
        fs::rename(&replaced, &displaced).unwrap();
        fs::create_dir(&replaced).unwrap();
        fs::write(replaced.join("replacement"), b"unowned").unwrap();
        assert!(ready.install(&target, &pin).is_err());
        assert!(!restored.exists());
        assert_eq!(fs::read(replaced.join("replacement")).unwrap(), b"unowned");
        assert!(displaced.exists());
    }
    let ready = assemble();
    let marker = ready.path().join(MARKER);
    fs::create_dir(&marker).unwrap();
    fs::write(marker.join("replacement"), b"unowned").unwrap();
    assert!(ready.install(&target, &pin).is_err());
    assert_eq!(fs::read(marker.join("replacement")).unwrap(), b"unowned");
    assert!(!restored.exists());

    let ready = assemble();
    let private = ready.path();
    assert_ne!(
        same_file::Handle::from_path(private).unwrap(),
        same_file::Handle::from_path(&sender).unwrap()
    );
    assert!(!private.join(MARKER).exists());
    assert!(!private.join(".git").exists());
    let nested = private.join(UNPUBLISHED_MARKER).join("plugins/sample");
    assert!(nested.join(MARKER).is_dir());
    assert!(crate::workspaces::inspect(&nested).is_err());
    assert_eq!(
        fs::read(
            ready
                .plugin_activation_evidence()
                .join("sample/runtime-state.json")
        )
        .unwrap(),
        activation
    );
    assert_eq!(
        ready.draft_recovery().read().unwrap(),
        std::slice::from_ref(&draft)
    );

    let attempt = private.parent().unwrap().to_owned();
    let later = Pin {
        counter: 2,
        entry_hash: [9; 32],
        ..pin
    };
    pins.compare_and_replace(&pin, &later).unwrap();
    assert!(matches!(
        ready.install(&target, &pin),
        Err(InstallError::PinChanged)
    ));
    assert!(!restored.exists());
    assert!(!attempt.exists());

    assert!(matches!(
        recover_installation(receiver.path(), &later, &target),
        Err(InstallError::PinChanged)
    ));
    let original_parent = destination.with_file_name("original-parent");
    fs::rename(&destination, &original_parent).unwrap();
    let retired = retire_unpublished_installation(receiver.path(), pin.scope).unwrap();
    fs::rename(&original_parent, &destination).unwrap();
    assert_eq!(
        fs::read(retired.join("plugin-activation/sample/runtime-state.json")).unwrap(),
        activation
    );
    let retired_draft = fs::read_dir(retired.join("file-drafts"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    assert!(
        fs::read_to_string(retired_draft.path())
            .unwrap()
            .contains(&draft.text)
    );
    assert!(crate::workspaces::inspect(&retired.join(WORKSPACE)).is_err());

    let ready = assemble();
    let path = ready.path().parent().unwrap().to_owned();
    let recording = testing::start();
    recording.fail_after(1);
    assert!(matches!(
        ready.install(&target, &later),
        Err(InstallError::Storage(_))
    ));
    drop(recording);
    assert!(!restored.exists());
    let unpublished = path
        .with_file_name(format!("install-{}", pin.scope.binding))
        .join(WORKSPACE);
    assert!(unpublished.join(MARKER).is_dir());
    assert!(crate::workspaces::inspect(&unpublished).is_err());
    let unrelated = path.with_file_name("pending");
    fs::create_dir(&unrelated).unwrap();
    fs::write(unrelated.join("preserve"), b"unrelated").unwrap();
    let held = WorkspaceReservation::reserve(receiver.path()).unwrap();
    assert!(recover_installation(receiver.path(), &later, &target).is_err());
    assert!(retire_unpublished_installation(receiver.path(), pin.scope).is_err());
    drop(held);

    let marker = unpublished.join(MARKER);
    let original_marker = marker.with_file_name("original-marker");
    fs::rename(&marker, &original_marker).unwrap();
    fs::create_dir(&marker).unwrap();
    assert!(retire_unpublished_installation(receiver.path(), pin.scope).is_err());
    assert!(marker.is_dir());
    fs::remove_dir(&marker).unwrap();
    fs::rename(&original_marker, &marker).unwrap();

    fs::rename(&destination, &original_parent).unwrap();
    fs::create_dir(&destination).unwrap();
    let replacement_parent = NewWorkspaceFolder::select(&destination, "Restored").unwrap();
    assert!(recover_installation(receiver.path(), &later, &target).is_err());
    assert!(matches!(
        recover_installation(receiver.path(), &later, &replacement_parent),
        Err(InstallError::DestinationMismatch)
    ));
    assert!(!restored.exists());
    assert!(!original_parent.join("Restored").exists());
    fs::remove_dir(&destination).unwrap();
    fs::rename(&original_parent, &destination).unwrap();

    assert!(matches!(
        recover_installation(receiver.path(), &pin, &target),
        Err(InstallError::PinChanged)
    ));
    assert!(!restored.exists());

    assert!(
        published_installation(receiver.path(), pin.scope)
            .unwrap()
            .is_none()
    );
    assert!(!restored.exists());

    // Create a competing directory after the install was durably prepared.
    fs::create_dir(restored).unwrap();
    assert!(matches!(
        recover_installation(receiver.path(), &later, &target),
        Err(InstallError::DestinationOccupied)
    ));
    assert_eq!(fs::read_dir(restored).unwrap().count(), 0);
    fs::remove_dir(restored).unwrap();

    let recording = testing::start();
    recording.fail_after(2);
    assert!(matches!(
        recover_installation(receiver.path(), &later, &target),
        Err(InstallError::PublicationUnconfirmed(_))
    ));
    drop(recording);
    assert!(restored.join(MARKER).is_dir());
    assert!(matches!(
        retire_unpublished_installation(receiver.path(), pin.scope),
        Err(InstallError::PublicationUnconfirmed(_))
    ));
    let wrong = NewWorkspaceFolder::select(&destination, "Other").unwrap();
    assert!(matches!(
        recover_installation(receiver.path(), &later, &wrong),
        Err(InstallError::DestinationMismatch)
    ));
    let wrong_device = Pin {
        scope: PinScope {
            device: uuid::Uuid::new_v4(),
            ..pin.scope
        },
        ..later
    };
    assert!(recover_installation(receiver.path(), &wrong_device, &target).is_err());
    let advanced = Pin {
        counter: 3,
        entry_hash: [10; 32],
        ..later
    };
    pins.compare_and_replace(&later, &advanced).unwrap();
    let published = published_installation(receiver.path(), pin.scope)
        .unwrap()
        .unwrap();
    assert_eq!(published.path(), restored);
    let next = Pin {
        scope: PinScope {
            binding: uuid::Uuid::new_v4(),
            ..pin.scope
        },
        key_ref: KeyRef::new(uuid::Uuid::new_v4()),
        ..advanced
    };
    let choose = || {
        published
            .with_authenticated_admission(&advanced, |admission| {
                admission.select_download(pin.scope, next.scope)
            })
            .unwrap()
    };
    assert!(choose().is_err());
    assert!(current_download(receiver.path(), pin.scope).unwrap().scope == pin.scope);
    PinStore::open(receiver.path(), next.scope)
        .unwrap()
        .initialize_new(&next)
        .unwrap();
    choose().unwrap();
    assert!(choose().is_err());
    let active = current_download(receiver.path(), pin.scope).unwrap();
    assert!(active.scope == next.scope);
    assert_eq!(active.previous, Some(pin.scope.binding));
    assert!(pins.load().unwrap() == advanced);
    assert!(
        published_installation(receiver.path(), next.scope)
            .unwrap()
            .is_none()
    );
    let receipt = recover_installation(receiver.path(), &advanced, &target).unwrap();
    assert_eq!(receipt.path(), restored);
    assert!(*receipt.pin() == later);
    assert!(matches!(
        receipt.with_admission(|_| panic!("a stale pin cannot admit the workspace")),
        Err(InstallError::PinChanged)
    ));
    assert_eq!(fs::read(unrelated.join("preserve")).unwrap(), b"unrelated");
    assert_eq!(
        fs::read(
            receipt
                .recovery_root()
                .join("plugin-activation/sample/runtime-state.json")
        )
        .unwrap(),
        activation
    );
    let drafts = fs::read_dir(receipt.recovery_root().join("file-drafts"))
        .unwrap()
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(drafts.len(), 1);
    let detached = restored
        .join(MARKER)
        .join(crate::content::portable_drafts::DETACHED);
    assert_eq!(
        fs::read(detached.join(drafts[0].file_name())).unwrap(),
        fs::read(drafts[0].path()).unwrap(),
    );
    assert!(
        crate::content::read_recovery_drafts(restored)
            .unwrap()
            .is_empty()
    );
    assert!(
        fs::read_to_string(drafts[0].path())
            .unwrap()
            .contains(&draft.text)
    );

    assert_eq!(
        fs::read(restored.join("assets/run")).unwrap(),
        [0, 0xff, 13, 10]
    );
    assert_eq!(
        fs::metadata(restored.join("assets/run")).unwrap().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(restored.join("note.md")).unwrap().mode() & 0o777,
        0o600
    );
    for local in ["layout.json", ".DS_Store", "notes-from-user.txt"] {
        assert!(!restored.join(MARKER).join(local).exists());
        assert_eq!(
            fs::read(sender.join(MARKER).join(local)).unwrap(),
            b"only on sender"
        );
    }
    assert_eq!(
        fs::read(restored.join(".situate/appearance.json")).unwrap(),
        appearance
    );
    assert_eq!(
        fs::read(restored.join(".situate/keyboard-shortcuts.json")).unwrap(),
        shortcuts
    );
    assert_eq!(
        capture_header(restored).unwrap(),
        capture_header(&sender).unwrap()
    );
    assert_eq!(
        content::read_working_method(restored)
            .unwrap()
            .unwrap()
            .text,
        "Keep notes\r\n"
    );
    let reopened = ContentStore::open(restored).unwrap();
    assert_eq!(reopened.history().unwrap(), expected_history);
    assert!(reopened.drafts().unwrap().is_empty());
    assert!(reopened.resolve_reference(&original).unwrap().is_none());
    assert_eq!(
        reopened
            .resolve_reference(&replacement)
            .unwrap()
            .unwrap()
            .2
            .text,
        "same bytes"
    );
    assert_eq!(
        reopened.read_revision("plugin.json", &retained).unwrap(),
        b"revised"
    );
    let receiver_ai = Storage::open(restored, "synthetic").unwrap();
    assert_eq!(
        serde_json::to_value(receiver_ai.read_conversation("retained").unwrap().unwrap()).unwrap(),
        serde_json::to_value(chat).unwrap()
    );
    assert_eq!(
        receiver_ai.read_attachment(&attachment.id).unwrap(),
        (attachment, b"Attachment".to_vec())
    );
    assert_eq!(
        sources::read(restored, PLUGIN, "SKILL.md").unwrap().text,
        "Synthetic plugin\n"
    );
    assert_eq!(
        runtime::load(restored, PLUGIN).err().unwrap(),
        "native.plugins.disabled"
    );
    drop(reopened);
    assert!(!path.exists());

    let competitor = published_pin();
    PinStore::open(receiver.path(), competitor.scope)
        .unwrap()
        .initialize_new(&competitor)
        .unwrap();
    let identity = same_file::Handle::from_path(restored).unwrap();
    assert!(matches!(
        assemble().install(&target, &competitor),
        Err(InstallError::DestinationOccupied)
    ));
    let recording = testing::start();
    recording.fail_after(0);
    let Err(InstallError::RetirementUnconfirmed { recovery_root, .. }) =
        retire_unpublished_installation(receiver.path(), competitor.scope)
    else {
        panic!("expected a failure after moving the private bundle");
    };
    drop(recording);
    assert!(recovery_root.join("file-drafts").is_dir());
    assert_eq!(identity, same_file::Handle::from_path(restored).unwrap());
    assert_eq!(fs::read(restored.join("note.md")).unwrap(), b"same bytes");

    let moved = destination.join("Moved");
    fs::rename(restored, &moved).unwrap();
    fs::create_dir_all(restored.join(MARKER)).unwrap();
    fs::write(restored.join("existing"), b"Replacement").unwrap();
    assert!(matches!(
        recover_installation(receiver.path(), &advanced, &target),
        Err(InstallError::PublicationUnconfirmed(_))
    ));
    assert_eq!(fs::read(restored.join("existing")).unwrap(), b"Replacement");
    assert!(moved.join(MARKER).is_dir());
    assert_eq!(fs::read(prior.join("note.md")).unwrap(), b"Prior copy");
}

#[test]
fn restores_beside_git_metadata_but_not_inside_it() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let git_objects = home.join(".git/objects");
    let documents = home.join("Documents");
    let app_data = home.join("AppData");
    for directory in [&git_objects, &documents, &app_data] {
        fs::create_dir_all(directory).unwrap();
    }

    NewWorkspaceFolder::select(&documents, "Restored").unwrap();
    let reserved = WorkspaceReservation::reserve(&app_data).unwrap();
    assert!(reserved.path().starts_with(&app_data));
    assert!(git_objects.read_dir().unwrap().next().is_none());

    assert!(NewWorkspaceFolder::select(&git_objects, "Restored").is_err());
    assert!(WorkspaceReservation::reserve(&git_objects).is_err());
    assert!(crate::sync_git_snapshot::staging_parent(&git_objects).is_err());
    let bare = home.join("bare");
    fs::create_dir(&bare).unwrap();
    fs::write(bare.join("HEAD"), b"ref: refs/heads/main\n").unwrap();
    NewWorkspaceFolder::select(&bare, "Restored").unwrap();
    crate::sync_git_snapshot::staging_parent(&bare).unwrap();
    fs::create_dir(bare.join("objects")).unwrap();
    assert!(NewWorkspaceFolder::select(&bare, "Restored").is_err());
    assert!(crate::sync_git_snapshot::staging_parent(&bare).is_err());
}

#[test]
fn destination_selection_rejects_live_and_redirected_parents() {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().canonicalize().unwrap();
    let live = parent.join("live");
    let nested = live.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir(live.join(MARKER)).unwrap();
    assert!(NewWorkspaceFolder::select(&nested, "New").is_err());
    let redirected = parent.join("redirected");
    std::os::unix::fs::symlink(&nested, &redirected).unwrap();
    assert!(NewWorkspaceFolder::select(&redirected, "New").is_err());
    assert!(NewWorkspaceFolder::select(&parent, "../escape").is_err());
    let writable = parent.join("shared");
    fs::create_dir(&writable).unwrap();
    fs::set_permissions(&writable, fs::Permissions::from_mode(0o770)).unwrap();
    assert!(NewWorkspaceFolder::select(&writable, "New").is_err());
    let acl = parent.join("acl");
    fs::create_dir(&acl).unwrap();
    assert!(NewWorkspaceFolder::select(&acl, "New").is_ok());
    assert!(
        std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone allow add_file"])
            .arg(&acl)
            .status()
            .unwrap()
            .success()
    );
    assert!(NewWorkspaceFolder::select(&acl, "New").is_err());
}

#[test]
fn reservation_excludes_other_attempts_and_leaves_a_replaced_slot_alone() {
    let receiver = tempfile::tempdir().unwrap();
    let first = WorkspaceReservation::reserve(receiver.path()).unwrap();
    let path = first.path().to_owned();
    fs::write(path.join("unfinished"), b"partial").unwrap();
    assert!(WorkspaceReservation::reserve(receiver.path()).is_err());
    let displaced = path.with_file_name("displaced");
    fs::rename(&path, &displaced).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(path.join("replacement"), b"unowned").unwrap();
    drop(first);

    let next = WorkspaceReservation::reserve(receiver.path()).unwrap();
    let next_path = next.path().to_owned();
    assert_ne!(next_path, path);
    drop(next);
    assert!(!next_path.exists());
    assert_eq!(fs::read(path.join("replacement")).unwrap(), b"unowned");
    assert_eq!(fs::read(displaced.join("unfinished")).unwrap(), b"partial");
}

#[test]
fn cleanup_does_not_follow_a_replaced_application_data_directory() {
    let temp = tempfile::tempdir().unwrap();
    let app_data = temp.path().canonicalize().unwrap().join("app-data");
    fs::create_dir(&app_data).unwrap();
    let reservation = WorkspaceReservation::reserve(&app_data).unwrap();
    let slot = reservation
        .path()
        .strip_prefix(&app_data)
        .unwrap()
        .to_owned();
    let moved = app_data.with_file_name("original-app-data");
    fs::rename(&app_data, &moved).unwrap();
    fs::create_dir_all(app_data.join(&slot)).unwrap();
    fs::write(app_data.join(&slot).join("replacement"), b"unowned").unwrap();
    drop(reservation);
    assert!(moved.join(&slot).is_dir());
    assert_eq!(
        fs::read(app_data.join(slot).join("replacement")).unwrap(),
        b"unowned"
    );
}

fn published_pin() -> Pin {
    use uuid::Uuid;
    Pin {
        scope: PinScope {
            binding: Uuid::new_v4(),
            service: [2; 32],
            account: Uuid::new_v4(),
            copy: Uuid::new_v4(),
            device: Uuid::new_v4(),
        },
        genesis_key: [3; 32],
        counter: 1,
        entry_hash: [4; 32],
        epoch: NonZeroU64::MIN,
        recovery_generation: NonZeroU64::MIN,
        head_revision: Some([5; 32]),
        key_ref: KeyRef::new(Uuid::new_v4()),
    }
}

fn private_temp(parent: &Path) -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent.canonicalize().unwrap())
        .unwrap()
}

fn history(capture: CapturedGitHistory, stage: &Path) -> ValidatedGitHistory {
    let roots = capture.roots.clone();
    let local = stage_local_history(capture, stage, LIMIT).unwrap();
    let bytes = ordinary_pack(local.repository());
    drop(local);
    let mut log = VerifiedLog::from_genesis(
        Scope::decode(&fixture("scope")).unwrap(),
        fixture("genesis_key").try_into().unwrap(),
        &SignedEntry::decode(&fixture("genesis")).unwrap(),
        RecoveryRecord::decode(&fixture("record")).unwrap(),
    )
    .unwrap();
    let epoch = NonZeroU64::MIN;
    let key = [9; 32];
    let revision = [10; 32];
    let unit = seal(
        log.scope(),
        epoch,
        &key,
        revision,
        UnitPosition::Payload(0),
        &bytes,
    )
    .unwrap();
    let manifest = Manifest {
        revision,
        parent: None,
        active: roots.active.as_bytes().try_into().unwrap(),
        retained: roots
            .retained
            .iter()
            .map(|(name, oid)| RetainedRoot {
                name: name.clone(),
                commit: oid.as_bytes().try_into().unwrap(),
            })
            .collect(),
        packs: vec![Payload {
            byte_length: bytes.len() as u64,
            digest: Sha256::digest(&bytes).into(),
            chunks: vec![Chunk {
                origin: revision,
                unit: unit.reference,
                segment: None,
            }],
        }],
        exports: vec![],
    };
    let policy = ManifestPolicy {
        max_manifest_bytes: 4096,
        max_retained_refs: 1,
        max_ref_name_bytes: 128,
        max_payload_bytes: LIMIT,
        allows_retained_ref: &allows_retained_ref,
        supported_exports: &[],
    };
    let sealed = seal(
        log.scope(),
        epoch,
        &key,
        revision,
        UnitPosition::Manifest,
        &manifest.encode(&policy).unwrap(),
    )
    .unwrap();
    let publication = EntryBody {
        actor: log.creator().device,
        operation: [7; 32],
        transition: Transition::Publication {
            counter: epoch,
            previous: log.tip().1,
            head: Head::new(revision, sealed.reference, vec![unit.reference]).unwrap(),
        },
    }
    .sign(
        log.scope(),
        &Ed25519KeyPair::from_seed_unchecked(&[b'G'; 32]).unwrap(),
    )
    .unwrap();
    log.replay_publication(&publication).unwrap();
    let head = log.manifest_head().unwrap();
    let inventory = AuthenticatedInventory::open(&head, &key, &sealed.bytes, &policy).unwrap();
    let pack = inventory
        .assemble(Descriptor::Pack(0), stage, LIMIT, |_| {
            Ok(unit.bytes.as_slice())
        })
        .unwrap();
    let pack = inventory.open_assembled_pack(0, pack).unwrap();
    let _decoder = crate::sync_pack::decode_fixture();
    stage_authenticated_history(
        pack,
        &roots,
        PackPreflightLimits {
            pack_bytes: LIMIT,
            objects: 1024,
            object_bytes: LIMIT,
            inflated_bytes: LIMIT,
        },
        stage,
    )
    .unwrap()
}

fn ordinary_pack(repo: &git2::Repository) -> Vec<u8> {
    // The local exporter can emit deltas; the network reader accepts ordinary entries only.
    let db = repo.odb().unwrap();
    let mut ids = Vec::new();
    db.foreach(|id| {
        ids.push(*id);
        true
    })
    .unwrap();
    ids.sort_unstable();
    let mut pack = b"PACK\0\0\0\x02".to_vec();
    pack.extend((ids.len() as u32).to_be_bytes());
    for id in ids {
        let object = db.read(id).unwrap();
        let mut size = object.data().len();
        let mut byte = (object.kind() as u8) << 4 | (size & 15) as u8;
        size >>= 4;
        while size > 0 {
            pack.push(byte | 128);
            byte = (size & 127) as u8;
            size >>= 7;
        }
        pack.push(byte);
        let mut stream = flate2::write::ZlibEncoder::new(&mut pack, flate2::Compression::fast());
        stream.write_all(object.data()).unwrap();
        stream.finish().unwrap();
    }
    let mut sha = sha1collisiondetection::Sha1CD::default();
    sha.update(&pack);
    pack.extend(sha.finalize_cd().unwrap());
    pack
}

fn fixture(name: &str) -> Vec<u8> {
    let encoded = include_str!(
        "../../../../../../services/backend/sync-protocol/tests/vectors/manifest_v1.txt"
    )
    .lines()
    .filter_map(|line| line.split_once(' '))
    .find_map(|(key, value)| (key == name).then_some(value))
    .unwrap();
    let (pairs, remainder) = encoded.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty());
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}
