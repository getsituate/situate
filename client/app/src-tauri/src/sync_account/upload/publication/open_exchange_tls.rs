use std::sync::atomic::Ordering;

use sha2::{Digest, Sha256};
use situate_core::{
    ai_storage::Storage,
    sync_mutation_journal::{MutationKey, PendingMutation},
};
use situate_sync_protocol::RetainedUnitRequest;

use super::*;
use crate::{
    sync_account::{
        recovery::{RecoveryTarget, key_handoff},
        setup::{
            binding::OpenLinkedBinding,
            exchange::{
                Exchange, ExchangeError, OpenSession, TestPoll, create_fixture_binding, exchange,
                exchange_with_poll, read_integrated,
            },
        },
        upload::capture_open_workspace,
    },
    workspaces::sync_capture_tests::{Source, VERSION, WINDOW},
};

#[path = "plugin_choice_tls.rs"]
mod plugin_choice;

const CONTENT_KEY: [u8; 32] = [0x35; 32];

fn capture(
    s: &Scenario,
    source: &Source,
    parent: Option<&SignedEntry>,
    nonce: u8,
) -> (SignedEntry, Units) {
    capture_revision(s, source, parent, nonce, false)
}

fn capture_revision(
    s: &Scenario,
    source: &Source,
    parent: Option<&SignedEntry>,
    nonce: u8,
    workspace: bool,
) -> (SignedEntry, Units) {
    let (parent_revision, previous, counter) = match parent {
        None => (None, s.pin.entry_hash, 1),
        Some(entry) => {
            let Transition::Publication { head, counter, .. } = &entry.body().transition else {
                panic!("expected publication");
            };
            (
                Some(head.revision()),
                entry.hash(&s.scope),
                counter.get() + 1,
            )
        }
    };
    let context = SealContext {
        scope: s.scope,
        epoch: s.pin.epoch,
        content_key: &CONTENT_KEY,
        revision: [nonce; 32],
        parent: parent_revision,
    };
    let capture = capture_open_workspace(
        &source.state,
        WINDOW,
        &source.authorization,
        || false,
        source.data.path(),
    )
    .unwrap();
    let mut revision = if workspace {
        capture.seal_workspace(context, source.data.path(), 1 << 20, None)
    } else {
        capture.seal(context, source.data.path(), 1 << 20)
    }
    .unwrap();
    let units = revision
        .units
        .iter_mut()
        .map(|unit| (unit.reference, unit.read().unwrap()))
        .collect();
    let entry = EntryBody {
        actor: s.genesis.body().actor,
        operation: [nonce + 1; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::new(counter).unwrap(),
            previous,
            head: revision.head,
        },
    }
    .sign(&s.scope, &s.signing)
    .unwrap();
    (entry, units)
}

async fn retained(tls: &mut TlsFixture, scope: Scope, units: &Units, all: bool) {
    let ordered =
        units
            .last()
            .into_iter()
            .chain(units.iter().take(if all { units.len() - 1 } else { 0 }));
    for (unit, bytes) in ordered {
        let request = RetainedUnitRequest { scope, id: unit.id };
        reply(
            tls,
            &request.encode(),
            &record_reply(&request.encode_unit(bytes).unwrap()),
        )
        .await;
    }
}

async fn receive_packet(tls: &mut TlsFixture) -> Vec<u8> {
    tls.input.write_all(b"a records ? hold\n").await.unwrap();
    unhex(tls.read().await["body"].as_str().unwrap())
}

async fn release_packet(tls: &mut TlsFixture, response: Option<&[u8]>) {
    let body = response.map_or_else(|| "-".into(), |body| hex(&record_reply(body)));
    tls.input
        .write_all(format!("release {body}\n").as_bytes())
        .await
        .unwrap();
    assert_eq!(tls.read().await, json!({"recordRequest": true}));
}

async fn send_extended_log(
    tls: &mut TlsFixture,
    s: &Scenario,
    committed: &SignedEntry,
    later: Option<&SignedEntry>,
) {
    let tail: Vec<_> = std::iter::once(committed).chain(later).collect();
    send_publication_log(tls, s, &tail).await;
}

async fn send_publication_log(tls: &mut TlsFixture, s: &Scenario, tail: &[&SignedEntry]) {
    let mut entries = vec![
        (s.genesis.clone(), Some(s.record)),
        (s.prefix.clone().unwrap(), None),
    ];
    entries.extend(tail.iter().map(|entry| ((*entry).clone(), None)));
    let log = RecoveryLogPage {
        tip: entries.last().unwrap().0.hash(&s.scope),
        entries,
    };
    let request = RecoveryLogRequest::new(s.scope, None, 128, None).unwrap();
    reply(
        tls,
        &request.encode(),
        &record_reply(&log.encode(request).unwrap()),
    )
    .await;
}

async fn anchored_log(
    tls: &mut TlsFixture,
    scope: Scope,
    anchor: Id,
    entries: Vec<(SignedEntry, Option<RecoveryRecord>)>,
) {
    let tip = entries
        .last()
        .map_or(anchor, |(entry, _)| entry.hash(&scope));
    let page = RecoveryLogPage { tip, entries };
    let request = RecoveryLogRequest::new(scope, Some(anchor), 128, None).unwrap();
    reply(
        tls,
        &request.encode(),
        &record_reply(&page.encode(request).unwrap()),
    )
    .await;
}

fn link_creator(
    s: &Scenario,
    source: &Source,
    first: &SignedEntry,
    vault: &TestVault,
) -> (RecoveryTarget, Pin) {
    let Transition::Publication { head, .. } = &first.body().transition else {
        panic!("expected publication");
    };
    let data = source.data.path();
    let location = source.authorization.file_context().0;
    let target = RecoveryTarget {
        binding: s.pin.scope.binding,
        scope: s.scope,
        device: s.genesis.body().actor,
        returning: true,
    };
    let (binding, reservation) = create_fixture_binding(data, &location, target).unwrap();
    let target = RecoveryTarget { binding, ..target };
    let genesis_pin = Pin {
        scope: target.pin_scope(),
        ..s.pin
    };
    let pin = Pin {
        counter: 1,
        entry_hash: first.hash(&s.scope),
        head_revision: Some(head.revision()),
        ..genesis_pin
    };
    let journal = MutationJournal::open(data, binding).unwrap();
    let genesis = PendingMutation::new(
        binding,
        MutationKey {
            action: 0,
            operation: s.genesis.body().operation,
            copy: Some(pin.scope.copy),
            ..reservation
        },
        unhex(vector("genesis_submit")),
    )
    .unwrap();
    journal.prepare(&genesis).unwrap();
    let pins = PinStore::open(data, pin.scope).unwrap();
    pins.initialize_new(&genesis_pin).unwrap();
    journal
        .record_creator_completion(&genesis, genesis_pin.entry_hash)
        .unwrap();
    pins.compare_and_replace(&genesis_pin, &pin).unwrap();
    vault
        .write(
            &key_handoff::address(&pin, pin.key_ref.unwrap()),
            &CONTENT_KEY,
        )
        .unwrap();
    (target, pin)
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn a_returning_reader_downloads_only_new_units_when_prior_ciphertext_is_cached() {
    use crate::sync_account::download::{open_inventory, stage_member_revision};

    let mut s = Scenario::new(false);
    let source = Source::new();
    let (first, original) = capture(&s, &source, None, 10);
    let mut projection =
        VerifiedLog::from_genesis(s.scope, s.pin.genesis_key, &s.genesis, s.record).unwrap();
    projection.replay_publication(&first).unwrap();
    let previous_head = projection.manifest_head().unwrap();
    let previous = open_inventory(
        &previous_head,
        &CONTENT_KEY,
        &original.last().unwrap().1,
        1 << 20,
    )
    .unwrap();
    let edited = source.copy_with_edits(|store| {
        store
            .create_text("Successor.md", "An incremental note")
            .unwrap();
    });
    let capture = capture_open_workspace(
        &edited.state,
        WINDOW,
        &edited.authorization,
        || false,
        edited.data.path(),
    )
    .unwrap();
    let mut prepared = capture
        .seal_after(
            SealContext {
                scope: s.scope,
                epoch: s.pin.epoch,
                content_key: &CONTENT_KEY,
                revision: [11; 32],
                parent: Some([10; 32]),
            },
            edited.data.path(),
            previous.manifest(),
        )
        .unwrap();
    assert_eq!(prepared.units.len(), 2);
    let new_units: Units = prepared
        .units
        .iter_mut()
        .map(|unit| (unit.reference, unit.read().unwrap()))
        .collect();
    let successor = EntryBody {
        actor: s.genesis.body().actor,
        operation: [12; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::new(2).unwrap(),
            previous: first.hash(&s.scope),
            head: prepared.head,
        },
    }
    .sign(&s.scope, &s.signing)
    .unwrap();
    s.prefix = Some(first);
    let receiver = tempfile::tempdir().unwrap();
    let pki = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    let data = receiver.path();
    sign_in(&mut tls, "a", &client, data, &vault).await;
    PinStore::open(data, s.pin.scope)
        .unwrap()
        .initialize_new(&s.pin)
        .unwrap();
    vault
        .write(
            &key_handoff::address(&s.pin, s.pin.key_ref.unwrap()),
            &CONTENT_KEY,
        )
        .unwrap();
    let target = RecoveryTarget {
        binding: s.pin.scope.binding,
        scope: s.scope,
        device: s.genesis.body().actor,
        returning: true,
    };
    let stage = || {
        stage_member_revision(
            client.records(data, vault.clone(), ADDRESS).unwrap(),
            vault.clone(),
            data,
            target,
            1 << 20,
        )
    };
    let (baseline, ()) = tokio::join!(stage(), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, true).await;
    });
    let baseline = baseline.unwrap();
    assert_eq!(baseline.manifest.packs.len(), 1);
    drop(baseline);
    let (expired, ()) = tokio::join!(stage(), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        let (reference, bytes) = original.last().unwrap();
        let read = RetainedUnitRequest {
            scope: s.scope,
            id: reference.id,
        };
        let response = record_reply(&read.encode_unit(bytes).unwrap());
        tls.input
            .write_all(
                format!(
                    "a records {} supersede:{}\n",
                    hex(&read.encode()),
                    hex(&response)
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        assert_eq!(tls.read().await, json!({"recordRequest": true}));
    });
    assert!(matches!(
        expired,
        Err(crate::sync_account::download::DownloadError::RevisionChanged)
    ));
    assert!(!data.read_dir().unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".sync-download-")
    }));
    let (latest, ()) = tokio::join!(stage(), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, Some(&successor)).await;
        retained(&mut tls, s.scope, &new_units, true).await;
    });
    let latest = latest.unwrap();
    assert_eq!(latest.manifest.packs.len(), 2);
    let parent = tempfile::tempdir().unwrap();
    let parent = parent.path().canonicalize().unwrap();
    let destination =
        situate_core::sync_portable_inventory::NewWorkspaceFolder::select(&parent, "Retrieved")
            .unwrap();
    let (folder, _) = latest
        .reconstruct(data, VERSION)
        .unwrap()
        .assemble()
        .unwrap()
        .install_new_folder(target, &destination)
        .unwrap();
    assert_eq!(
        fs::read_to_string(folder.path().join("Successor.md")).unwrap(),
        "An incremental note"
    );
    assert_eq!(
        fs::read_to_string(folder.path().join("Garden.md")).unwrap(),
        "Keep this note"
    );
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn file_only_successors_skip_unchanged_owners_and_reuse_a_verified_pack_prefix() {
    use crate::sync_account::download::open_inventory;

    let mut s = Scenario::new(false);
    let source = Source::new();
    let (first, original) = capture(&s, &source, None, 10);
    let mut projection =
        VerifiedLog::from_genesis(s.scope, s.pin.genesis_key, &s.genesis, s.record).unwrap();
    projection.replay_publication(&first).unwrap();
    let mut manifest = open_inventory(
        &projection.manifest_head().unwrap(),
        &CONTENT_KEY,
        &original.last().unwrap().1,
        1 << 20,
    )
    .unwrap()
    .manifest()
    .clone();
    s.prefix = Some(first.clone());

    let data = source.data.path();
    let pki = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data, &vault).await;
    let (_, pin) = link_creator(&s, &source, &first, &vault);
    let run = async |poll: &mut TestPoll| {
        exchange_with_poll(
            client.records(data, vault.clone(), ADDRESS).unwrap(),
            (data, s.scope.service),
            OpenSession {
                workspaces: &source.state,
                window: WINDOW,
                authorization: &source.authorization,
                quit_pending: &|| false,
            },
            VERSION,
            vault.clone(),
            |_, _, _| panic!("the receiver did not author a publication"),
            poll,
        )
        .await
    };
    let mut poll = TestPoll::default();
    let (result, ()) = tokio::join!(run(&mut poll), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    let pending = poll.pending.clone();
    assert!(!pending.load(Ordering::Relaxed));
    let local_note = source.root.path().join("Garden.md");
    fs::write(&local_note, "External unobserved write").unwrap();
    poll.remote_only = true;
    let (result, ()) = tokio::join!(run(&mut poll), async {
        s.identify(&mut tls).await;
        let request = RecoveryLogRequest::new(s.scope, Some(pin.entry_hash), 1, None).unwrap();
        let page = RecoveryLogPage {
            tip: pin.entry_hash,
            entries: vec![],
        };
        reply(
            &mut tls,
            &request.encode(),
            &record_reply(&page.encode(request).unwrap()),
        )
        .await;
    });
    assert!(matches!(result.unwrap(), Exchange::RemoteCurrent));
    fs::write(&local_note, "Keep this note").unwrap();
    let mut subsequent: Vec<SignedEntry> = Vec::new();
    for nonce in [20, 30] {
        fs::remove_dir_all(data.join("sync-ciphertext-cache-v1")).unwrap();
        let note = format!("File {nonce}.md");
        let sender = source.copy_with_edits(|store| {
            store.create_text(&note, "An incoming note").unwrap();
        });
        let mut prepared = capture_open_workspace(
            &sender.state,
            WINDOW,
            &sender.authorization,
            || false,
            sender.data.path(),
        )
        .unwrap()
        .seal_after(
            SealContext {
                scope: s.scope,
                epoch: s.pin.epoch,
                content_key: &CONTENT_KEY,
                revision: [nonce; 32],
                parent: Some(manifest.revision),
            },
            sender.data.path(),
            &manifest,
        )
        .unwrap();
        let added: Units = prepared
            .units
            .iter_mut()
            .map(|unit| (unit.reference, unit.read().unwrap()))
            .collect();
        assert_eq!(added.len(), 2);
        let (counter, hash) = projection.tip();
        let entry = EntryBody {
            actor: s.genesis.body().actor,
            operation: [nonce + 1; 32],
            transition: Transition::Publication {
                counter: NonZeroU64::new(counter + 1).unwrap(),
                previous: hash,
                head: prepared.head,
            },
        }
        .sign(&s.scope, &s.signing)
        .unwrap();
        projection.replay_publication(&entry).unwrap();
        manifest = open_inventory(
            &projection.manifest_head().unwrap(),
            &CONTENT_KEY,
            &added.last().unwrap().1,
            1 << 20,
        )
        .unwrap()
        .manifest()
        .clone();
        subsequent.push(entry.clone());
        let tail = subsequent.iter().collect::<Vec<_>>();
        let (result, ()) = tokio::join!(run(&mut poll), async {
            s.identify(&mut tls).await;
            if nonce == 20 {
                let request = RecoveryLogRequest::new(s.scope, Some(hash), 1, None).unwrap();
                let page = RecoveryLogPage {
                    tip: entry.hash(&s.scope),
                    entries: vec![(entry.clone(), None)],
                };
                reply(
                    &mut tls,
                    &request.encode(),
                    &record_reply(&page.encode(request).unwrap()),
                )
                .await;
            }
            send_publication_log(&mut tls, &s, &tail).await;
            let mut payloads = Vec::new();
            if nonce == 20 {
                payloads.push(original[0].clone());
            }
            payloads.extend(added);
            payloads.rotate_right(1); // The manifest is requested before its payloads.
            for (index, (unit, bytes)) in payloads.into_iter().enumerate() {
                let request = RetainedUnitRequest {
                    scope: s.scope,
                    id: unit.id,
                };
                assert_eq!(receive_packet(&mut tls).await, request.encode());
                if index == 0 {
                    assert!(pending.swap(false, Ordering::Relaxed));
                }
                release_packet(&mut tls, Some(&request.encode_unit(&bytes).unwrap())).await;
            }
        });
        assert!(matches!(result.unwrap(), Exchange::Integrated));
        assert_eq!(
            fs::read(source.root.path().join(&note)).unwrap(),
            b"An incoming note"
        );
        assert_eq!(
            read_integrated(data, pin.scope)
                .unwrap()
                .unwrap()
                .head
                .revision,
            [nonce; 32]
        );
        poll.remote_only = false;
    }
    assert_eq!(fs::read(&local_note).unwrap(), b"Keep this note");
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn restore_finishes_the_published_revision_after_a_successor_is_pinned() {
    use crate::sync_account::{
        download::stage_member_revision,
        recovery::{confirm_content_key, load_verified_member, verify_installed_baseline},
        restore_ipc::finish_install,
    };
    use situate_core::sync_portable_inventory::{
        InstallError, NewWorkspaceFolder, recover_installation,
    };

    let mut s = Scenario::new(false);
    let source = Source::new();
    let remote = source.copy_with_edits(|store| {
        store
            .create_text("Successor.md", "Not installed yet")
            .unwrap();
    });
    let (first, original) = capture(&s, &source, None, 10);
    let (later, successor) = capture(&s, &remote, Some(&first), 20);
    s.prefix = Some(first.clone());

    let receiver = tempfile::tempdir().unwrap();
    let data = receiver.path();
    let pki = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data, &vault).await;
    let target = RecoveryTarget {
        binding: s.pin.scope.binding,
        scope: s.scope,
        device: s.genesis.body().actor,
        returning: true,
    };
    let pins = PinStore::open(data, s.pin.scope).unwrap();
    pins.initialize_new(&s.pin).unwrap();
    vault
        .write(
            &key_handoff::address(&s.pin, s.pin.key_ref.unwrap()),
            &CONTENT_KEY,
        )
        .unwrap();
    let records = || client.records(data, vault.clone(), ADDRESS).unwrap();
    let (staged, ()) = tokio::join!(
        stage_member_revision(records(), vault.clone(), data, target, 1 << 20),
        async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, None).await;
            retained(&mut tls, s.scope, &original, true).await;
        },
    );
    let parent = tempfile::tempdir().unwrap();
    let parent = parent.path().canonicalize().unwrap();
    let folder = NewWorkspaceFolder::select(&parent, "Restored").unwrap();
    let (installed, expected) = staged
        .unwrap()
        .reconstruct(data, VERSION)
        .unwrap()
        .assemble()
        .unwrap()
        .install_new_folder(target, &folder)
        .unwrap();
    let restored = installed.path().to_owned();
    let old = *installed.pin();
    // Lose the in-memory baseline and open handles after rename, before attachment.
    drop(installed);
    assert_eq!(read_integrated(data, old.scope).unwrap(), None);
    assert!(!data.join("sync-bindings-v1").exists());
    fs::write(restored.join("Garden.md"), b"Keep local edits").unwrap();

    let (selected, ()) = tokio::join!(
        records().select_owner(target.scope, target.device),
        s.identify(&mut tls)
    );
    let selected = selected.unwrap();
    let verify_download = |receipt| {
        crate::sync_account::recovery::verified_download_key(
            &selected,
            vault.clone(),
            data,
            target,
            Some(receipt),
        )
    };
    let (verified, ()) = tokio::join!(verify_download(old), async {
        s.send_log(&mut tls, Some(&later)).await;
        retained(&mut tls, s.scope, &successor, false).await;
    });
    let (saved, latest, _) = verified.unwrap();
    assert!(saved == old);
    assert_eq!(latest.head_revision, Some([20; 32]));
    assert!(pins.load().unwrap() == old);
    let (current, ()) = tokio::join!(
        async {
            let (log, key, pin) = load_verified_member(&selected, vault.clone(), data, target)
                .await
                .unwrap();
            confirm_content_key(&selected, &log, &key.content_key)
                .await
                .unwrap();
            (log, key, pin)
        },
        async {
            s.send_log(&mut tls, Some(&later)).await;
            retained(&mut tls, s.scope, &successor, false).await;
        }
    );
    let (log, key, authorized) = current;
    assert_eq!(authorized.head_revision, Some([20; 32]));
    assert!(pins.load().unwrap() == authorized);
    let match_receipt = || recover_installation(data, &authorized, &folder).unwrap();
    let installed = match_receipt();
    assert!(*installed.pin() == old);

    let mismatched = Pin {
        entry_hash: [42; 32],
        ..old
    };
    let (unproven_download, ()) = tokio::join!(
        verify_download(mismatched),
        s.send_log(&mut tls, Some(&later)),
    );
    assert!(matches!(
        unproven_download,
        Err(crate::sync_account::recovery::RecoveryError::PinMismatch)
    ));
    let (unproven, ()) = tokio::join!(
        verify_installed_baseline(&selected, mismatched, authorized, &log, &key.content_key),
        s.send_log(&mut tls, Some(&later)),
    );
    assert!(matches!(
        unproven,
        Err(crate::sync_account::recovery::RecoveryError::PinMismatch)
    ));

    let baseline = || verify_installed_baseline(&selected, old, authorized, &log, &key.content_key);
    let (unknown, ()) = tokio::join!(baseline(), async {
        // A signed prefix is insufficient if it does not reach the authorized tip.
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, false).await;
    });
    assert!(matches!(
        unknown,
        Err(crate::sync_account::recovery::RecoveryError::Unconfirmed)
    ));
    assert_eq!(read_integrated(data, old.scope).unwrap(), None);
    assert!(!data.join("sync-bindings-v1").exists());

    let (baseline, ()) = tokio::join!(baseline(), async {
        s.send_log(&mut tls, Some(&later)).await;
        retained(&mut tls, s.scope, &original, false).await;
    });
    let baseline = baseline.unwrap();
    assert_eq!(baseline, expected);
    assert_eq!(baseline.head.revision, [10; 32]);

    let moved = parent.join("Moved");
    fs::rename(&restored, &moved).unwrap();
    fs::create_dir(&restored).unwrap();
    fs::write(restored.join("Garden.md"), b"Separate workspace").unwrap();
    assert!(matches!(
        recover_installation(data, &authorized, &folder),
        Err(InstallError::PublicationUnconfirmed(_))
    ));
    assert!(
        finish_install(
            &installed,
            target,
            &authorized,
            baseline,
            || panic!("wrong directory"),
            |_| panic!("wrong directory")
        )
        .is_err()
    );
    assert_eq!(read_integrated(data, old.scope).unwrap(), None);
    assert!(!data.join("sync-bindings-v1").exists());
    assert_eq!(
        fs::read(restored.join("Garden.md")).unwrap(),
        b"Separate workspace"
    );
    fs::rename(&restored, parent.join("Separate")).unwrap();
    fs::rename(&moved, &restored).unwrap();

    let opened = std::cell::Cell::new(false);
    finish_install(
        &match_receipt(),
        target,
        &authorized,
        baseline,
        || Ok(()),
        |admission| {
            assert!(*admission.pin() == old);
            assert!(data.join("sync-bindings-v1").exists());
            opened.set(true);
            Ok(())
        },
    )
    .unwrap();
    assert!(opened.get());
    assert_eq!(read_integrated(data, old.scope).unwrap(), Some(expected));
    assert!(pins.load().unwrap() == authorized);
    assert_eq!(
        fs::read(restored.join("Garden.md")).unwrap(),
        b"Keep local edits"
    );
    assert!(!restored.join("Successor.md").exists());
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn open_exchange_resumes_the_exact_capture_and_keeps_later_heads_detached() {
    let mut s = Scenario::new(false);
    let checkout = tempfile::tempdir().unwrap();
    std::fs::write(checkout.path().join(".git"), b"gitdir: worktree-metadata\n").unwrap();
    let mut source = Source::new();
    source.data = tempfile::tempdir_in(checkout.path()).unwrap();
    let remote = Source::with_edits(|store| {
        store.create_text("Remote.md", "Remote only").unwrap();
    });
    let (first, original) = capture(&s, &source, None, 10);
    s.prefix = Some(first.clone());
    let data = source.data.path();
    let pki = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data, &vault).await;
    let mut poll = TestPoll::default();
    let run = async |may_sign: bool, poll: &mut TestPoll| {
        exchange_with_poll(
            client.records(data, vault.clone(), ADDRESS).unwrap(),
            (data, s.scope.service),
            OpenSession {
                workspaces: &source.state,
                window: WINDOW,
                authorization: &source.authorization,
                quit_pending: &|| false,
            },
            VERSION,
            vault.clone(),
            move |_, _, _| {
                assert!(may_sign, "only a new publication may load signing material");
                Ok(Ed25519KeyPair::from_seed_unchecked(&unhex(vector("rfc8032_seed"))).unwrap())
            },
            poll,
        )
        .await
    };
    let unlinked = run(false, &mut poll).await;
    assert!(
        matches!(unlinked, Err(ExchangeError::NotLinked)),
        "unexpected error: {:?}",
        unlinked.err()
    );
    let (target, pin) = link_creator(&s, &source, &first, &vault);
    let journal = MutationJournal::open(data, target.binding).unwrap();
    let pins = PinStore::open(data, pin.scope).unwrap();
    let location = source.authorization.file_context().0;
    let linked = OpenLinkedBinding::load(
        data,
        &location.id,
        Path::new(&location.handle),
        s.scope.service,
    )
    .unwrap();
    linked.set_sync_enabled(false).unwrap();
    assert!(matches!(
        run(false, &mut poll).await,
        Err(ExchangeError::Closed)
    ));
    linked.set_sync_enabled(true).unwrap();

    let (result, ()) = tokio::join!(run(false, &mut poll), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    let (result, ()) = tokio::join!(run(false, &mut poll), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, false).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    let (result, ()) = tokio::join!(run(false, &mut poll), async {
        s.identify(&mut tls).await;
        anchored_log(&mut tls, s.scope, pin.entry_hash, vec![]).await;
        retained(&mut tls, s.scope, &original, false).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    poll.account_locator = [7; 32];
    let (result, ()) = tokio::join!(run(false, &mut poll), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, false).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    let storage = Storage::open(Path::new(&location.handle), &location.id).unwrap();
    storage
        .create_conversation("local", "Local conversation")
        .unwrap();
    let (result, (submitted, manifest)) = tokio::join!(run(true, &mut poll), async {
        s.identify(&mut tls).await;
        anchored_log(&mut tls, s.scope, pin.entry_hash, vec![]).await;
        retained(&mut tls, s.scope, &original, false).await;
        let mut uploaded = Vec::new();
        for _ in 0..2 {
            let packet = receive_packet(&mut tls).await;
            let put = StagedUnitRequest::decode(&packet).unwrap();
            let StagedUnitRequest::Put { scope, id, bytes } = put else {
                panic!("expected upload");
            };
            assert_eq!(scope, s.scope);
            let unit = UnitRef::new(id, bytes.len(), Sha256::digest(bytes).into()).unwrap();
            release_packet(&mut tls, Some(&put.encode_reference(unit).unwrap())).await;
            uploaded.push((unit, bytes.to_vec()));
        }
        let submitted = receive_packet(&mut tls).await;
        assert_eq!(journal.pending().unwrap().unwrap().body(), submitted);
        release_packet(&mut tls, None).await;
        (
            PublicationRequest::decode(&submitted).unwrap(),
            vec![uploaded.remove(0)],
        )
    });
    assert!(matches!(
        result,
        Err(ExchangeError::Publication(PublicationError::Transport(
            RecordError::Indeterminate
        )))
    ));
    assert_eq!(pins.load().unwrap().head_revision, Some([10; 32]));
    let pending = journal.pending().unwrap().unwrap();
    linked.set_sync_enabled(false).unwrap();
    assert!(matches!(
        run(false, &mut poll).await,
        Err(ExchangeError::Closed)
    ));
    let retained_intent = journal.pending().unwrap().unwrap();
    assert!(retained_intent.key() == pending.key());
    assert!(retained_intent.body() == pending.body());
    assert_eq!(pins.load().unwrap().head_revision, Some([10; 32]));
    linked.set_sync_enabled(true).unwrap();
    let committed = submitted.entry().unwrap();
    let Transition::Publication { head, previous, .. } = &committed.body().transition else {
        panic!("expected publication");
    };
    assert_eq!(previous.as_slice(), pin.entry_hash);
    assert_eq!(head.manifest(), &manifest[0].0);
    assert_eq!(
        head.payload()
            .iter()
            .filter(|reference| original.iter().any(|(unit, _)| unit == *reference))
            .count(),
        4
    );
    let lookup = PublicationRequest::read_receipt(s.scope, submitted.operation());
    let (result, ()) = tokio::join!(run(false, &mut poll), async {
        s.identify(&mut tls).await;
        send_receipt(
            &mut tls,
            &lookup,
            EntryReceipt::Committed {
                entry_hash: committed.hash(&s.scope),
            },
        )
        .await;
        send_extended_log(&mut tls, &s, committed, None).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Published));
    assert!(journal.pending().unwrap().is_none());
    let (result, ()) = tokio::join!(run(false, &mut poll), async {
        s.identify(&mut tls).await;
        anchored_log(&mut tls, s.scope, committed.hash(&s.scope), vec![]).await;
        retained(&mut tls, s.scope, &manifest, false).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    storage
        .create_conversation("later", "Keep this local edit")
        .unwrap();
    let (second, changed) = capture(&s, &remote, Some(committed), 20);
    let note = source.root.path().join("Garden.md");
    let tip = source
        .root
        .path()
        .join(".situate/history.git/refs/heads/main");
    let local_tip = fs::read(&tip).unwrap();
    for index in 0..2 {
        let (result, ()) = tokio::join!(run(false, &mut poll), async {
            s.identify(&mut tls).await;
            if index == 0 {
                anchored_log(
                    &mut tls,
                    s.scope,
                    committed.hash(&s.scope),
                    vec![(second.clone(), None)],
                )
                .await;
            } else {
                send_extended_log(&mut tls, &s, committed, Some(&second)).await;
            }
            retained(&mut tls, s.scope, &changed, true).await;
        });
        let Exchange::Reconcile(inputs) = result.unwrap() else {
            panic!("expected detached inputs");
        };
        let base = inputs.base.unwrap();
        assert_eq!(base.head.revision, head.revision());
        assert_eq!(inputs.incoming_head.head.revision, [20; 32]);
        assert_ne!(inputs.local_domains, base.domains);
        assert!(!inputs.identical_owner_exports);
        assert_eq!(
            inputs
                .local_capture
                .snapshot
                .git
                .roots()
                .active
                .to_string()
                .as_bytes(),
            local_tip.strip_suffix(b"\n").unwrap_or(&local_tip)
        );
        let checkout = checkout.path().canonicalize().unwrap();
        let temporary = std::env::temp_dir().canonicalize().unwrap();
        let incoming_history = inputs.incoming.history.path().to_owned();
        let local_stage = inputs.local_capture.staging.path().canonicalize().unwrap();
        for path in [&incoming_history, &local_stage] {
            assert!(path.starts_with(&temporary));
            assert!(!path.starts_with(&checkout));
        }
        assert!(!inputs.incoming.header.path().join(".situate").exists());
        assert_eq!(pins.load().unwrap().head_revision, Some([20; 32]));
        assert_eq!(fs::read(&tip).unwrap(), local_tip);
        assert_eq!(fs::read(&note).unwrap(), b"Keep this note");
        assert!(!source.root.path().join("Remote.md").exists());
        assert!(
            MutationJournal::open(data, target.binding)
                .unwrap()
                .pending()
                .unwrap()
                .is_none()
        );
        drop(inputs);
        assert!(!incoming_history.exists());
        assert!(!local_stage.exists());
    }

    let identify = ReservationRequest::Identify {
        service: s.scope.service,
    };
    let response = ReservationResponse::Identity(SessionIdentity {
        account: s.scope.account,
        device: target.device,
    });
    let (result, ()) = tokio::join!(run(false, &mut poll), async {
        tls.input
            .write_all(
                format!(
                    "a records {} hold:{}\n",
                    hex(&identify.encode()),
                    hex(&record_reply(&response.encode(identify).unwrap()))
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        assert_eq!(tls.read().await, json!({"held": true}));
        source
            .authorization
            .file_context()
            .1
            .close_ready
            .store(true, Ordering::Release);
        tls.input.write_all(b"release\n").await.unwrap();
        assert_eq!(tls.read().await, json!({"recordRequest": true}));
    });
    assert!(matches!(result, Err(ExchangeError::Closed)));
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn an_authenticated_later_publication_continues_a_partial_receive() {
    use situate_core::{
        plugins::{self, device_activation::DeviceActivation, runtime, sources},
        sync_portable_plugins,
    };
    let mut s = Scenario::new(false);
    let source = Source::new();
    let root = source.root.path().canonicalize().unwrap();
    sources::create(&root, "sample").unwrap();
    sources::write(&root, "sample", "plugin.json", r#"{"id":"sample","schemaVersion":3,"name":"Sample","description":"Sample skill","skills":["SKILL.md"]}"#, None).unwrap();
    sources::write(&root, "sample", "SKILL.md", "Keep a list.", None).unwrap();
    let listing = runtime::list(&root).unwrap();
    runtime::set_enabled(&root, "sample", true, listing.revision.as_deref()).unwrap();
    runtime::prepare(&root).unwrap();
    let legacy = sync_portable_plugins::capture(&root).unwrap();
    assert_ne!(
        legacy,
        sync_portable_plugins::capture_portable(&root).unwrap()
    );

    let peer = source.copy_with_edits(|store| {
        store
            .create_text("First.md", "Before the interruption")
            .unwrap();
    });
    let peer_root = peer.root.path().canonicalize().unwrap();
    fs::remove_file(peer_root.join(".situate/plugins/sample/.runtime/runtime-state.json")).unwrap();
    assert_eq!(
        plugins::runtime::check_enabled(&peer_root, "sample").unwrap_err(),
        "native.plugins.disabled"
    );
    const APPEARANCE: &str = ".situate/appearance.json";
    let incoming_appearance = br#"{"version":1,"accent":"sky"}"#;
    fs::write(peer.root.path().join(APPEARANCE), incoming_appearance).unwrap();
    let later = peer.copy_with_edits(|store| {
        store
            .create_text("Later.md", "Published during receipt")
            .unwrap();
    });
    let (first, original) = capture(&s, &source, None, 10);
    let (middle, middle_units) = capture(&s, &peer, Some(&first), 20);
    let (latest, latest_units) = capture(&s, &later, Some(&middle), 30);
    let _local_activation = DeviceActivation::prepare(&root, source.data.path()).unwrap();
    s.prefix = Some(first);
    let data = source.data.path();
    let pki = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data, &vault).await;
    let (target, pin) = link_creator(&s, &source, s.prefix.as_ref().unwrap(), &vault);
    let run = || {
        exchange(
            client.records(data, vault.clone(), ADDRESS).unwrap(),
            data,
            s.scope.service,
            OpenSession {
                workspaces: &source.state,
                window: WINDOW,
                authorization: &source.authorization,
                quit_pending: &|| false,
            },
            VERSION,
            vault.clone(),
            |_, _, _| panic!("a receive must not publish"),
        )
    };
    let (result, ()) = tokio::join!(run(), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    let baseline = read_integrated(data, pin.scope).unwrap().unwrap();
    assert_eq!(baseline.head.revision, [10; 32]);
    let (result, ()) = tokio::join!(run(), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, Some(&middle)).await;
        retained(&mut tls, s.scope, &middle_units, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::SettingsIntegrated));
    assert_eq!(read_integrated(data, pin.scope).unwrap(), Some(baseline));
    let local = source.root.path();
    assert_eq!(
        fs::read(local.join(APPEARANCE)).unwrap(),
        incoming_appearance
    );
    assert!(!local.join("First.md").exists());

    let local_appearance = br#"{"version":1,"accent":"peach"}"#;
    fs::write(local.join(APPEARANCE), local_appearance).unwrap();
    let (result, ()) = tokio::join!(run(), async {
        s.identify(&mut tls).await;
        send_extended_log(&mut tls, &s, &middle, Some(&latest)).await;
        retained(&mut tls, s.scope, &latest_units, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Integrated));
    assert_eq!(fs::read(local.join(APPEARANCE)).unwrap(), local_appearance);
    assert_eq!(
        fs::read(local.join("First.md")).unwrap(),
        b"Before the interruption"
    );
    assert_eq!(
        fs::read(local.join("Later.md")).unwrap(),
        b"Published during receipt"
    );
    assert!(runtime::check_enabled(&root, "sample").is_ok());
    assert_eq!(
        runtime::check_enabled(&peer_root, "sample").unwrap_err(),
        "native.plugins.disabled"
    );
    assert_eq!(
        read_integrated(data, pin.scope)
            .unwrap()
            .unwrap()
            .head
            .revision,
        [30; 32]
    );
    assert!(
        MutationJournal::open(data, target.binding)
            .unwrap()
            .pending()
            .unwrap()
            .is_none()
    );
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn divergent_conversations_are_received_and_published_as_two_separate_histories() {
    use situate_core::conversation_history::HistoryEntry;

    let mut s = Scenario::new(false);
    let source = Source::new();
    let chat_storage = |source: &Source| {
        Storage::open(&source.root.path().canonicalize().unwrap(), "sender").unwrap()
    };
    let append = |source: &Source, id: &str, parent: Option<&str>, text: &str| {
        let storage = chat_storage(source);
        let chat = storage
            .read_conversation_metadata("planning")
            .unwrap()
            .unwrap();
        let entry = HistoryEntry::new(
            id,
            parent.map(str::to_owned),
            "message",
            serde_json::json!({
                "message":{"role":"user", "timestamp":1, "content":text}
            }),
        );
        storage
            .append_conversation_entries("planning", chat.revision, &[entry], Some(id))
            .unwrap();
    };
    append(&source, "shared", None, "Plan a garden");
    let peer = source.copy_with_edits(|_| ());
    let (first, original) = capture(&s, &source, None, 10);
    s.prefix = Some(first.clone());
    append(&peer, "flowers", Some("shared"), "Plant flowers");
    let (second, divergent) = capture(&s, &peer, Some(&first), 20);
    let data = source.data.path();
    let pki = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data, &vault).await;
    let (target, pin) = link_creator(&s, &source, &first, &vault);
    let journal = MutationJournal::open(data, target.binding).unwrap();
    let run = async |may_sign: bool, authorization: &crate::workspaces::AuthorizationSession| {
        exchange(
            client.records(data, vault.clone(), ADDRESS).unwrap(),
            data,
            s.scope.service,
            OpenSession {
                workspaces: &source.state,
                window: WINDOW,
                authorization,
                quit_pending: &|| false,
            },
            VERSION,
            vault.clone(),
            move |_, _, _| {
                assert!(
                    may_sign,
                    "only the new publication may load signing material"
                );
                Ok(Ed25519KeyPair::from_seed_unchecked(&unhex(vector("rfc8032_seed"))).unwrap())
            },
        )
        .await
    };
    let (result, ()) = tokio::join!(run(false, &source.authorization), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    let baseline = read_integrated(data, pin.scope).unwrap().unwrap();
    append(&source, "herbs", Some("shared"), "Plant herbs");
    let (result, ()) = tokio::join!(run(false, &source.authorization), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, Some(&second)).await;
        retained(&mut tls, s.scope, &divergent, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::ConversationIntegrated));
    assert_eq!(read_integrated(data, pin.scope).unwrap(), Some(baseline));
    let authorization = source.reopen_session();
    let storage = chat_storage(&source);
    let conversations = storage.list_conversations_for_navigation().unwrap();
    assert_eq!(conversations.len(), 2);
    let other = conversations
        .iter()
        .find(|row| row.id != "planning")
        .unwrap();
    for (id, text) in [("planning", "Plant herbs"), (&other.id, "Plant flowers")] {
        let chat = storage.read_conversation(id).unwrap().unwrap();
        assert_eq!(chat.messages[0]["content"], "Plan a garden");
        assert_eq!(chat.messages[1]["content"], text);
    }
    let (result, ()) = tokio::join!(run(false, &authorization), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, Some(&second)).await;
        retained(&mut tls, s.scope, &divergent, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    let (result, published) = tokio::join!(run(true, &authorization), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, Some(&second)).await;
        retained(&mut tls, s.scope, &divergent, false).await;
        let mut uploaded = Vec::new();
        for _ in 0..2 {
            let packet = receive_packet(&mut tls).await;
            let put = StagedUnitRequest::decode(&packet).unwrap();
            let StagedUnitRequest::Put { scope, id, bytes } = put else {
                panic!("expected upload")
            };
            assert_eq!(scope, s.scope);
            let unit = UnitRef::new(id, bytes.len(), Sha256::digest(bytes).into()).unwrap();
            release_packet(&mut tls, Some(&put.encode_reference(unit).unwrap())).await;
            uploaded.push((unit, bytes.to_vec()));
        }
        let packet = receive_packet(&mut tls).await;
        let submitted = PublicationRequest::decode(&packet).unwrap();
        let entry = submitted.entry().unwrap();
        let receipt = EntryReceipt::Committed {
            entry_hash: entry.hash(&s.scope),
        };
        release_packet(&mut tls, Some(&submitted.encode_receipt(receipt).unwrap())).await;
        anchored_log(
            &mut tls,
            s.scope,
            second.hash(&s.scope),
            vec![(entry.clone(), None)],
        )
        .await;
        let Transition::Publication { head, .. } = &entry.body().transition else {
            panic!("expected publication")
        };
        assert_eq!(head.manifest(), &uploaded[0].0);
        head.revision()
    });
    assert!(matches!(result.unwrap(), Exchange::Published));
    assert_eq!(
        read_integrated(data, pin.scope)
            .unwrap()
            .unwrap()
            .head
            .revision,
        published
    );
    assert!(journal.pending().unwrap().is_none());
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn integrates_an_authenticated_edit_and_converges_on_a_merge_and_one_task_conflict_copy() {
    let mut s = Scenario::new(false);
    let source = Source::new();
    let peer = source.copy_with_edits(|store| {
        store
            .create_text("Remote.md", "first\ncommon\ncommon\nlast\n")
            .unwrap();
        let base = store.read_text("Garden.md").unwrap();
        store
            .save("Garden.md", &base, "A confirmed existing-file edit")
            .unwrap();
    });
    let (first, original) = capture(&s, &source, None, 10);
    let (next, appended) = capture(&s, &peer, Some(&first), 20);
    s.prefix = Some(first.clone());
    let data = source.data.path();
    let pki = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data, &vault).await;
    let (target, _) = link_creator(&s, &source, &first, &vault);
    let run = |may_sign: bool| {
        exchange(
            client.records(data, vault.clone(), ADDRESS).unwrap(),
            data,
            s.scope.service,
            OpenSession {
                workspaces: &source.state,
                window: WINDOW,
                authorization: &source.authorization,
                quit_pending: &|| false,
            },
            VERSION,
            vault.clone(),
            move |_, _, _| {
                assert!(
                    may_sign,
                    "only the new publication may load signing material"
                );
                Ok(Ed25519KeyPair::from_seed_unchecked(&unhex(vector("rfc8032_seed"))).unwrap())
            },
        )
    };
    let (result, ()) = tokio::join!(run(false), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    let local_note = source.root.path().join("Garden.md");
    let added = source.root.path().join("Remote.md");
    assert!(!added.exists());
    let (result, ()) = tokio::join!(run(false), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, Some(&next)).await;
        let payloads = vec![appended[0].clone(), appended.last().unwrap().clone()];
        retained(&mut tls, s.scope, &payloads, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Integrated));
    assert_eq!(fs::read(added).unwrap(), b"first\ncommon\ncommon\nlast\n");
    assert_eq!(
        fs::read(&local_note).unwrap(),
        b"A confirmed existing-file edit"
    );
    assert!(
        MutationJournal::open(data, target.binding)
            .unwrap()
            .pending()
            .unwrap()
            .is_none()
    );
    let (result, ()) = tokio::join!(run(false), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, Some(&next)).await;
        retained(&mut tls, s.scope, &appended, false).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));

    const TASK: &str = "83901d28-121a-4f08-a0c5-406aad7c7c17";
    let task_text = |title: &str| {
        format!("---\nsituate-id: {TASK}\n---\n\n- [ ] {title} <!-- situate-task-id: {TASK} -->\n")
    };
    let edit = |store: &mut ContentStore, name: &str, title: &str, clean: &str| {
        store.move_entry("Garden.md", name).unwrap();
        let base = store.read_text(name).unwrap();
        store.save(name, &base, &task_text(title)).unwrap();
        let base = store.read_text("Remote.md").unwrap();
        store.save("Remote.md", &base, clean).unwrap();
    };
    let peer = source.copy_with_edits(|store| {
        edit(
            store,
            "Meadow.md",
            "Incoming task",
            "first\ncommon\ncommon\nincoming\n",
        )
    });
    let (location, files) = source.authorization.file_context();
    let stamp = crate::files::sync_capture_stamp(&files).unwrap();
    crate::files::with_sync_writer(&files, Path::new(&location.handle), &stamp, |store| {
        edit(
            store,
            "Orchard.md",
            "Local task",
            "local\ncommon\ncommon\nlast\n",
        )
    })
    .unwrap();
    let (diverged, units) = capture(&s, &peer, Some(&next), 30);
    let (result, ()) = tokio::join!(run(false), async {
        s.identify(&mut tls).await;
        send_extended_log(&mut tls, &s, &next, Some(&diverged)).await;
        retained(&mut tls, s.scope, &units, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Resolved(files) if files.len() == 1));
    let copy = "Orchard (Conflict copy).md";
    assert_eq!(
        fs::read_to_string(source.root.path().join("Orchard.md")).unwrap(),
        task_text("Local task")
    );
    let projected = fs::read_to_string(source.root.path().join(copy)).unwrap();
    let task = situate_core::metadata::inspect_tasks(&projected).unwrap();
    assert_eq!(task.len(), 1);
    assert_eq!(task[0].text, "Incoming task");
    assert_ne!(task[0].id, TASK);
    assert_eq!(
        projected,
        task_text("Incoming task").replace(
            &format!("situate-task-id: {TASK}"),
            &format!("situate-task-id: {}", task[0].id)
        )
    );
    assert!(!local_note.exists());

    let (result, (submitted, published_units)) = tokio::join!(run(true), async {
        s.identify(&mut tls).await;
        send_extended_log(&mut tls, &s, &next, Some(&diverged)).await;
        retained(&mut tls, s.scope, &units, false).await;
        let mut uploaded = Vec::new();
        loop {
            let packet = receive_packet(&mut tls).await;
            if let Ok(request @ StagedUnitRequest::Put { scope, id, bytes }) =
                StagedUnitRequest::decode(&packet)
            {
                assert_eq!(scope, s.scope);
                let unit = UnitRef::new(id, bytes.len(), Sha256::digest(bytes).into()).unwrap();
                uploaded.push((unit, bytes.to_vec()));
                release_packet(&mut tls, Some(&request.encode_reference(unit).unwrap())).await;
            } else {
                let request = PublicationRequest::decode(&packet).unwrap();
                release_packet(&mut tls, None).await;
                let Transition::Publication { head, previous, .. } =
                    &request.entry().unwrap().body().transition
                else {
                    panic!("expected publication")
                };
                assert_eq!(*previous, diverged.hash(&s.scope));
                assert!(uploaded.iter().any(|(unit, _)| unit == head.manifest()));
                break (request, uploaded);
            }
        }
    });
    assert!(matches!(
        result,
        Err(ExchangeError::Publication(PublicationError::Transport(
            RecordError::Indeterminate
        )))
    ));
    let committed = submitted.entry().unwrap();
    let Transition::Publication { head, .. } = &committed.body().transition else {
        panic!("expected publication")
    };
    assert!(published_units.len() < head.payload().len() + 1);
    let lookup = PublicationRequest::read_receipt(s.scope, submitted.operation());
    let (result, ()) = tokio::join!(run(false), async {
        s.identify(&mut tls).await;
        send_receipt(
            &mut tls,
            &lookup,
            EntryReceipt::Committed {
                entry_hash: committed.hash(&s.scope),
            },
        )
        .await;
        send_publication_log(&mut tls, &s, &[&next, &diverged, committed]).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Published));

    let peer_data = peer.data.path();
    sign_in(&mut tls, "a", &client, peer_data, &vault).await;
    link_creator(&s, &peer, &first, &vault);
    let receive = || {
        exchange(
            client.records(peer_data, vault.clone(), ADDRESS).unwrap(),
            peer_data,
            s.scope.service,
            OpenSession {
                workspaces: &peer.state,
                window: WINDOW,
                authorization: &peer.authorization,
                quit_pending: &|| false,
            },
            VERSION,
            vault.clone(),
            |_, _, _| panic!("adoption must not create another publication"),
        )
    };
    for first_read in [true, false] {
        let (result, ()) = tokio::join!(receive(), async {
            s.identify(&mut tls).await;
            send_publication_log(&mut tls, &s, &[&next, &diverged, committed]).await;
            let count = if first_read {
                head.payload().len() + 1
            } else {
                1
            };
            let mut seen = std::collections::BTreeSet::new();
            for _ in 0..count {
                let request = RetainedUnitRequest::decode(&receive_packet(&mut tls).await).unwrap();
                assert_eq!(request.scope, s.scope);
                assert!(seen.insert(request.id));
                let (_, bytes) = published_units
                    .iter()
                    .chain(&units)
                    .find(|(unit, _)| unit.id == request.id)
                    .unwrap();
                release_packet(&mut tls, Some(&request.encode_unit(bytes).unwrap())).await;
            }
        });
        let result = result.unwrap();
        assert!(if first_read {
            matches!(result, Exchange::Resolved(files) if files.len() == 1)
        } else {
            matches!(result, Exchange::Unchanged)
        });
    }
    for root in [source.root.path(), peer.root.path()] {
        assert_eq!(
            fs::read_to_string(root.join("Orchard.md")).unwrap(),
            task_text("Local task")
        );
        assert_eq!(fs::read_to_string(root.join(copy)).unwrap(), projected);
        assert_eq!(
            fs::read(root.join("Remote.md")).unwrap(),
            b"local\ncommon\ncommon\nincoming\n"
        );
        for absent in ["Garden.md", "Meadow.md", "Orchard (Conflict copy 2).md"] {
            assert!(!root.join(absent).exists());
        }
    }
    tls.stop().await;
}
