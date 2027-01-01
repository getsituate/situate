use std::sync::atomic::Ordering;

use sha2::{Digest, Sha256};
use situate_core::{
    ai_storage::Storage,
    sync_mutation_journal::{MutationKey, PendingMutation},
};
use situate_sync_protocol::{RetainedUnitRequest, manifest::Manifest};

use super::*;
use crate::{
    sync_account::{
        download::open_inventory,
        portable::{PACK_LIMITS, staging_dir},
        reconstruct::git::{GitWorkspace, roots},
        recovery::{RecoveryError, RecoveryTarget, key_handoff},
        setup::{
            binding::OpenLinkedBinding,
            exchange::{
                Exchange, ExchangeError, OpenSession, Scan, TestPoll, create_fixture_binding,
                exchange, exchange_with_poll, read_integrated,
            },
        },
        upload::capture_open_workspace,
    },
    workspaces::sync_capture_tests::{Source, VERSION, WINDOW},
};

#[path = "plugin_choice_tls.rs"]
mod plugin_choice;

const CONTENT_KEY: [u8; 32] = [0x35; 32];

fn checkpoint_workspace(device: &Source, root: &std::path::Path) {
    let snapshot = situate_core::workspace_history::WorkspaceSnapshot::capture_known(
        root,
        device.authorization.workspace_id(),
        device.data.path(),
        device.authorization.chat_trees(),
    )
    .unwrap();
    let (_, files) = device.authorization.file_context();
    crate::files::test_editor_store(&files, |store| store.record_workspace(&snapshot).unwrap());
}

struct GitChain {
    log: VerifiedLog,
    base: Option<(Manifest, GitWorkspace)>,
    private: tempfile::TempDir,
}

impl GitChain {
    fn new(s: &Scenario) -> Self {
        Self {
            log: VerifiedLog::from_genesis(s.scope, s.pin.genesis_key, &s.genesis, s.record)
                .unwrap(),
            base: None,
            private: staging_dir(&std::env::temp_dir(), "situate-test-history-").unwrap(),
        }
    }

    fn capture(&mut self, s: &Scenario, source: &Source, nonce: u8) -> (SignedEntry, Units) {
        let (counter, previous) = self.log.tip();
        let context = SealContext {
            scope: s.scope,
            epoch: s.pin.epoch,
            content_key: &CONTENT_KEY,
            revision: [nonce; 32],
            parent: self.log.head().map(|head| head.revision()),
        };
        let capture = capture_open_workspace(
            &source.state,
            WINDOW,
            &source.authorization,
            || false,
            source.data.path(),
        )
        .unwrap();
        let mut revision = capture
            .snapshot
            .seal_workspace(
                context,
                source.data.path(),
                1 << 20,
                self.base.as_ref().map(|(manifest, git)| (manifest, git)),
            )
            .unwrap();
        assert_eq!(
            revision.head.git_base(),
            self.log.head().map(|head| head.git_target())
        );
        let units = revision
            .units
            .iter_mut()
            .map(|unit| (unit.reference, unit.read().unwrap()))
            .collect();
        let entry = EntryBody {
            actor: s.genesis.body().actor,
            operation: [nonce + 1; 32],
            transition: Transition::Publication {
                counter: NonZeroU64::new(counter + 1).unwrap(),
                previous,
                head: revision.head,
            },
        }
        .sign(&s.scope, &s.signing)
        .unwrap();
        self.append(&entry, &units);
        (entry, units)
    }

    fn append(&mut self, entry: &SignedEntry, units: &Units) {
        use situate_core::sync_git_snapshot::workspace;
        self.log.replay_publication(entry).unwrap();
        let head = self.log.manifest_head().unwrap();
        let inventory =
            open_inventory(&head, &CONTENT_KEY, &units.last().unwrap().1, 1 << 20).unwrap();
        let manifest = inventory.manifest();
        let index = self
            .base
            .as_ref()
            .map_or(0, |(previous, _)| previous.packs.len());
        assert_eq!(manifest.packs.len(), index + 1);
        let path = self.private.path();
        let payload = inventory
            .assemble(index, path, 1 << 20, |reference| {
                let (_, bytes) = units
                    .iter()
                    .find(|(unit, _)| unit.id == reference.id)
                    .unwrap();
                Ok(std::io::Cursor::new(bytes))
            })
            .unwrap();
        let pack = inventory.open_assembled_pack(index, payload).unwrap();
        let roots = roots(manifest).unwrap();
        let history = match self.base.take() {
            Some((_, prior)) => workspace::extend(
                prior.history,
                vec![pack],
                &roots,
                self.log.git_targets(),
                PACK_LIMITS,
            ),
            None => workspace::stage(
                vec![pack],
                &roots,
                self.log.git_targets(),
                PACK_LIMITS,
                path,
            ),
        }
        .unwrap();
        self.base = Some((manifest.clone(), GitWorkspace::open(history, None).unwrap()));
    }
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

async fn receive_publication(
    tls: &mut TlsFixture,
    expected_scope: Scope,
) -> (PublicationRequest, Units) {
    let mut uploaded = Vec::new();
    loop {
        let packet = receive_packet(tls).await;
        let Ok(request @ StagedUnitRequest::Put { scope, id, bytes }) =
            StagedUnitRequest::decode(&packet)
        else {
            let request = PublicationRequest::decode(&packet).unwrap();
            assert_eq!(request.scope(), expected_scope);
            assert_eq!(request.encode(), packet);
            let Transition::Publication { head, .. } = &request.entry().unwrap().body().transition
            else {
                panic!("expected publication");
            };
            let index = uploaded
                .iter()
                .position(|(unit, _)| unit == head.manifest())
                .unwrap();
            let manifest = uploaded.remove(index);
            uploaded.push(manifest);
            return (request, uploaded);
        };
        assert_eq!(scope, expected_scope);
        let unit = UnitRef::new(id, bytes.len(), Sha256::digest(bytes).into()).unwrap();
        release_packet(tls, Some(&request.encode_reference(unit).unwrap())).await;
        uploaded.push((unit, bytes.to_vec()));
    }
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
    use crate::sync_account::download::stage_member_revision;

    let mut s = Scenario::new(false);
    let source = Source::new();
    let mut chain = GitChain::new(&s);
    let (first, original) = chain.capture(&s, &source, 10);
    let edited = source.copy_with_edits(|store| {
        store
            .create_text("Successor.md", "An incremental note")
            .unwrap();
    });
    let (successor, new_units) = chain.capture(&s, &edited, 11);
    assert_eq!(new_units.len(), 2);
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
async fn blocked_revision_polls_the_authenticated_tip_without_replaying_or_acknowledging_it() {
    let mut s = Scenario::new(false);
    let source = Source::new();
    let mut chain = GitChain::new(&s);
    let (first, original) = chain.capture(&s, &source, 10);
    s.prefix = Some(first.clone());
    let data = source.data.path();
    let pki = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data, &vault).await;
    let (_, pin) = link_creator(&s, &source, &first, &vault);
    let run = async |poll: &mut TestPoll, version: &'static str| {
        exchange_with_poll(
            client.records(data, vault.clone(), ADDRESS).unwrap(),
            (data, s.scope.service),
            OpenSession {
                workspaces: &source.state,
                window: WINDOW,
                authorization: &source.authorization,
                quit_pending: &|| false,
            },
            version,
            vault.clone(),
            |_| panic!("the receiver did not author a publication"),
            poll,
        )
        .await
    };
    let mut poll = TestPoll::default();
    let (result, ()) = tokio::join!(run(&mut poll, "0.1.6"), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, true).await;
    });
    assert!(matches!(result, Err(ExchangeError::Reconstruction(_))));
    poll.scan = Scan::Blocked;
    let request = RecoveryLogRequest::new(s.scope, Some(pin.entry_hash), 1, None).unwrap();
    let page = RecoveryLogPage {
        tip: pin.entry_hash,
        entries: vec![],
    };
    for failures in [1, 2] {
        for _ in 0..failures {
            let mut probe = Box::pin(run(&mut poll, "0.1.6"));
            tokio::select! {
                packet = receive_packet(&mut tls) => assert_eq!(packet, request.encode()),
                _ = &mut probe => panic!("expected an authenticated tip check"),
            }
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(13)).await;
            assert!(matches!(
                probe.await,
                Err(ExchangeError::BlockedProbe(RecordError::ReadTimeout))
            ));
            tokio::time::resume();
            release_packet(&mut tls, None).await;
        }
        let (result, ()) = tokio::join!(run(&mut poll, "0.1.6"), async {
            reply(
                &mut tls,
                &request.encode(),
                &record_reply(&page.encode(request).unwrap()),
            )
            .await;
        });
        assert!(matches!(result.unwrap(), Exchange::BlockedUnchanged));
    }
    assert!(read_integrated(data, pin.scope).unwrap().is_none());

    poll.scan = Scan::Full;
    let (result, ()) = tokio::join!(run(&mut poll, "0.1.6"), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, true).await;
    });
    assert!(matches!(result, Err(ExchangeError::Reconstruction(_))));

    let sender = source.copy_with_edits(|store| {
        store.create_text("Incoming.md", "A later change").unwrap();
    });
    let (next, units) = chain.capture(&s, &sender, 20);
    let page = RecoveryLogPage {
        tip: next.hash(&s.scope),
        entries: vec![(next.clone(), None)],
    };
    poll.scan = Scan::Blocked;
    let (result, ()) = tokio::join!(run(&mut poll, VERSION), async {
        reply(
            &mut tls,
            &request.encode(),
            &record_reply(&page.encode(request).unwrap()),
        )
        .await;
        s.identify(&mut tls).await;
        send_publication_log(&mut tls, &s, &[&next]).await;
        retained(&mut tls, s.scope, &units, true).await;
    });
    let Exchange::Reconcile(review) = result.unwrap() else {
        panic!("without an integrated baseline, the new revision needs review");
    };
    assert_eq!(review.incoming_head.head.revision, [20; 32]);
    assert!(review.base.is_none());
    assert!(!source.root.path().join("Incoming.md").exists());
    assert!(read_integrated(data, pin.scope).unwrap().is_none());
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn file_only_successors_skip_unchanged_owners_and_reuse_a_verified_pack_prefix() {
    let mut s = Scenario::new(false);
    let source = Source::new();
    let mut chain = GitChain::new(&s);
    let (first, original) = chain.capture(&s, &source, 10);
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
            |_| panic!("the receiver did not author a publication"),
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
    poll.scan = Scan::Local;
    for _ in 0..7 {
        assert!(matches!(
            run(&mut poll).await.unwrap(),
            Exchange::LocalCurrent
        ));
    }
    poll.scan = Scan::Both;
    let (result, traffic) = tokio::join!(run(&mut poll), async {
        let request = RecoveryLogRequest::new(s.scope, Some(pin.entry_hash), 1, None).unwrap();
        let body = receive_packet(&mut tls).await;
        assert_eq!(body, request.encode());
        let reply = RecoveryLogPage {
            tip: pin.entry_hash,
            entries: vec![],
        }
        .encode(request)
        .unwrap();
        release_packet(&mut tls, Some(&reply)).await;
        (body.len(), reply.len())
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    assert_eq!(traffic, (109, 109));
    let pending = poll.pending.clone();
    assert!(!pending.load(Ordering::Relaxed));
    let local_note = source.root.path().join("Garden.md");
    fs::write(&local_note, "External unobserved write").unwrap();
    poll.scan = Scan::Remote;
    let (result, ()) = tokio::join!(run(&mut poll), async {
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
    let request = RecoveryLogRequest::new(s.scope, Some(pin.entry_hash), 1, None).unwrap();
    let bearer = format!(
        "{}:bearer",
        client.account_scope(&canonical_email(ADDRESS).unwrap())
    );
    vault.write(&bearer, &[0xcd; 32]).unwrap();
    let records = client.records(data, vault.clone(), ADDRESS).unwrap();
    let previous = Sha256::digest("ab".repeat(32)).into();
    assert!(
        records
            .poll_member(previous, request)
            .await
            .unwrap()
            .is_none()
    );
    vault.write(&bearer, &[0xab; 32]).unwrap();
    let probe = request.encode();
    let (result, ()) = tokio::join!(
        run(&mut poll),
        reply(
            &mut tls,
            &probe,
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n"
        )
    );
    assert!(matches!(
        result,
        Err(ExchangeError::AccessUnknown(RecordError::Rejected(
            reqwest::StatusCode::FORBIDDEN
        )))
    ));
    let (result, ()) = tokio::join!(
        run(&mut poll),
        reply(
            &mut tls,
            &probe,
            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n"
        )
    );
    assert!(matches!(
        result,
        Err(ExchangeError::Recovery(RecoveryError::Transport(
            RecordError::Rejected(reqwest::StatusCode::UNAUTHORIZED)
        )))
    ));
    assert!(matches!(
        run(&mut poll).await,
        Err(ExchangeError::Recovery(RecoveryError::Transport(
            RecordError::SessionExpired
        )))
    ));
    sign_in(&mut tls, "a", &client, data, &vault).await;
    poll.scan = Scan::Both;
    let mut subsequent: Vec<SignedEntry> = Vec::new();
    for nonce in [20, 30] {
        fs::remove_dir_all(data.join("sync-ciphertext-cache-v1")).unwrap();
        let note = format!("File {nonce}.md");
        let sender = source.copy_with_edits(|store| {
            store.create_text(&note, "An incoming note").unwrap();
        });
        let hash = chain.log.tip().1;
        let (entry, added) = chain.capture(&s, &sender, nonce);
        assert_eq!(added.len(), 2);
        subsequent.push(entry.clone());
        let tail = subsequent.iter().collect::<Vec<_>>();
        let (result, ()) = tokio::join!(run(&mut poll), async {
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
            s.identify(&mut tls).await;
            if nonce == 20 {
                anchored_log(&mut tls, s.scope, hash, vec![(entry.clone(), None)]).await;
            } else {
                send_publication_log(&mut tls, &s, &tail).await;
            }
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
        poll.scan = Scan::Full;
    }
    assert_eq!(fs::read(&local_note).unwrap(), b"Keep this note");
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn restore_on_the_creator_device_verifies_existing_access_without_another_admission() {
    use crate::sync_account::{
        download::stage_member_revision,
        recipient_keys::receive_binding,
        restore_ipc::{Reply, check_access, download_target, finish_install},
    };

    let mut s = Scenario::new(false);
    let source = Source::new();
    let data = source.data.path();
    let (first, units) = GitChain::new(&s).capture(&s, &source, 10);
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let (creator, pin) = link_creator(&s, &source, &first, &vault);
    s.prefix = Some(first);
    let selection = RecoveryTarget {
        binding: receive_binding(s.scope, creator.device),
        ..creator
    };
    assert_ne!(selection.binding, creator.binding);
    let pki = tempfile::tempdir().unwrap();
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data, &vault).await;
    let access = check_access(
        client.records(data, vault.clone(), ADDRESS).unwrap(),
        data,
        selection,
        vault.clone(),
        || panic!("a creator does not need pairing"),
    );
    tokio::join!(
        async {
            let reply = access.await.unwrap();
            assert!(matches!(reply, Reply::Access { unlocked: true }));
        },
        async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, None).await;
            retained(&mut tls, s.scope, &units, false).await;
        },
    );
    let grant = download_target(data, selection).unwrap();
    let (staged, ()) = tokio::join!(
        stage_member_revision(
            client.records(data, vault.clone(), ADDRESS).unwrap(),
            vault.clone(),
            data,
            grant,
            1 << 20
        ),
        async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, None).await;
            retained(&mut tls, s.scope, &units, true).await;
        },
    );
    let parent = tempfile::tempdir().unwrap();
    let folder = situate_core::sync_portable_inventory::NewWorkspaceFolder::select(
        &parent.path().canonicalize().unwrap(),
        "Second",
    )
    .unwrap();
    let (copy, installed, baseline) = staged
        .unwrap()
        .reconstruct(data, VERSION)
        .unwrap()
        .assemble()
        .unwrap()
        .install_copy(data, grant, &CONTENT_KEY, &*vault, &folder)
        .unwrap();
    assert_ne!(copy.binding, creator.binding);
    let restored = installed.path().to_owned();
    finish_install(&installed, copy, baseline, || Ok(()), |_| Ok(())).unwrap();
    drop(installed);
    let location = situate_core::workspaces::sync_destination(&restored).unwrap();
    let linked = OpenLinkedBinding::load(data, &location.id, &restored, s.scope.service).unwrap();
    let installed_pin = PinStore::open(data, copy.pin_scope())
        .unwrap()
        .load()
        .unwrap();
    assert!(linked.creator_key_pin(installed_pin).unwrap() == Some(pin));
    assert!(PinStore::open(data, pin.scope).unwrap().load().unwrap() == pin);
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn a_fresh_download_after_rename_installs_the_current_head_and_leaves_the_first_folder_alone()
{
    use crate::sync_account::{download::stage_member_revision, restore_ipc::finish_install};
    use situate_core::sync_portable_inventory::NewWorkspaceFolder;

    let mut s = Scenario::new(false);
    let source = Source::new();
    let remote = source.copy_with_edits(|store| {
        store
            .create_text("Successor.md", "Not installed yet")
            .unwrap();
    });
    let mut chain = GitChain::new(&s);
    let (first, original) = chain.capture(&s, &source, 10);
    let (later, successor) = chain.capture(&s, &remote, 20);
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
    let (first_copy, installed, _) = staged
        .unwrap()
        .reconstruct(data, VERSION)
        .unwrap()
        .assemble()
        .unwrap()
        .install_copy(data, target, &CONTENT_KEY, &*vault, &folder)
        .unwrap();
    let restored = installed.path().to_owned();
    let old = *installed.pin();
    assert_ne!(first_copy.binding, target.binding);
    assert!(!installed.recovery_root().join("install-v1.json").exists());
    // Simulate process loss after rename, before recording the baseline.
    drop(installed);
    assert_eq!(read_integrated(data, old.scope).unwrap(), None);
    assert!(!data.join("sync-bindings-v1").exists());
    fs::write(restored.join("Garden.md"), b"Keep local edits").unwrap();

    let (fresh, ()) = tokio::join!(
        stage_member_revision(records(), vault.clone(), data, target, 1 << 20),
        async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&later)).await;
            retained(&mut tls, s.scope, &successor, true).await;
        },
    );
    let other = NewWorkspaceFolder::select(&parent, "New folder").unwrap();
    let (copy, installed, baseline) = fresh
        .unwrap()
        .reconstruct(data, VERSION)
        .unwrap()
        .assemble()
        .unwrap()
        .install_copy(data, target, &CONTENT_KEY, &*vault, &other)
        .unwrap();
    assert_ne!(first_copy.binding, copy.binding);
    assert_ne!(target.binding, copy.binding);
    assert_eq!(installed.pin().head_revision, Some([20; 32]));
    assert_eq!(pins.load().unwrap().head_revision, Some([20; 32]));
    assert_eq!(
        *key_handoff::load_pinned(&*vault, installed.pin()).unwrap(),
        CONTENT_KEY
    );
    finish_install(
        &installed,
        copy,
        baseline,
        || Ok(()),
        |admission| {
            assert!(data.join("sync-bindings-v1").exists());
            assert_eq!(
                fs::read(admission.path().join("Successor.md")).unwrap(),
                b"Not installed yet"
            );
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        read_integrated(data, copy.pin_scope()).unwrap(),
        Some(baseline)
    );
    assert!(PinStore::open(data, old.scope).unwrap().load().unwrap() == old);
    assert_eq!(read_integrated(data, old.scope).unwrap(), None);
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
    let mut chain = GitChain::new(&s);
    let (first, original) = chain.capture(&s, &source, 10);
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
            move |_| {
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
        anchored_log(&mut tls, s.scope, pin.entry_hash, vec![]).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    poll.scan = Scan::Local;
    poll.account_locator = [7; 32];
    let (result, ()) = tokio::join!(run(false, &mut poll), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    let storage = Storage::open(Path::new(&location.handle), &location.id).unwrap();
    storage
        .create_conversation("local", "Local conversation")
        .unwrap();
    checkpoint_workspace(&source, Path::new(&location.handle));
    let (result, (submitted, uploaded)) = tokio::join!(run(true, &mut poll), async {
        s.identify(&mut tls).await;
        anchored_log(&mut tls, s.scope, pin.entry_hash, vec![]).await;
        retained(&mut tls, s.scope, &original, true).await;
        let (submitted, uploaded) = receive_publication(&mut tls, s.scope).await;
        assert_eq!(
            journal.pending().unwrap().unwrap().body(),
            submitted.encode()
        );
        release_packet(&mut tls, None).await;
        (submitted, uploaded)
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
    chain.append(committed, &uploaded);
    assert!(head.payload().contains(&original[0].0));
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
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));
    // The local receipt must still allow a log-only poll after journal recovery.
    poll.scan = Scan::Remote;
    let (result, ()) = tokio::join!(run(false, &mut poll), async {
        let tip = committed.hash(&s.scope);
        let request = RecoveryLogRequest::new(s.scope, Some(tip), 1, None).unwrap();
        let page = RecoveryLogPage {
            tip,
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
    poll.scan = Scan::Full;
    let remote = source.copy_with_edits(|store| {
        store.create_text("Remote.md", "Remote only").unwrap();
    });
    let remote_root = remote.root.path().canonicalize().unwrap();
    Storage::open(&remote_root, &location.id)
        .unwrap()
        .create_conversation("later", "Concurrent remote edit")
        .unwrap();
    checkpoint_workspace(&remote, &remote_root);
    // A one-sided file addition can advance independently of a blocked chat.
    let (_, files) = source.authorization.file_context();
    crate::files::test_editor_store(&files, |store| {
        store.create_text("Local.md", "Local only").unwrap();
    });
    storage
        .create_conversation("later", "Keep this local edit")
        .unwrap();
    checkpoint_workspace(&source, Path::new(&location.handle));
    let (second, changed) = chain.capture(&s, &remote, 20);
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
                let mut missing = vec![uploaded[0].clone()];
                missing.extend(changed.clone());
                retained(&mut tls, s.scope, &missing, true).await;
            } else {
                send_extended_log(&mut tls, &s, committed, Some(&second)).await;
                retained(&mut tls, s.scope, &changed, true).await;
            }
        });
        let Exchange::Reconcile(inputs) = result.unwrap() else {
            panic!("expected detached inputs");
        };
        let base = inputs.base.unwrap();
        assert_eq!(base.head.revision, head.revision());
        assert_eq!(inputs.incoming_head.head.revision, [20; 32]);
        assert_ne!(inputs.local_domains, base.domains);

        assert!(storage.read_conversation("later").unwrap().is_some());
        let checkout = checkout.path().canonicalize().unwrap();
        let temporary = std::env::temp_dir().canonicalize().unwrap();
        let incoming_history = inputs.incoming.git.history.files().path().to_owned();
        let local_stage = inputs.local_capture.staging.path().canonicalize().unwrap();
        for path in [&incoming_history, &local_stage] {
            assert!(path.starts_with(&temporary));
            assert!(!path.starts_with(&checkout));
        }
        assert!(!inputs.incoming.path().join(".situate").exists());
        assert!(
            !inputs
                .incoming
                .path()
                .join(".sync-workspace-stage-v1")
                .exists()
        );
        assert_eq!(pins.load().unwrap().head_revision, Some([20; 32]));
        assert_eq!(fs::read(&tip).unwrap(), local_tip);
        assert_eq!(fs::read(&note).unwrap(), b"Keep this note");
        assert_eq!(
            fs::read(source.root.path().join("Local.md")).unwrap(),
            b"Local only"
        );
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
async fn upgrading_before_installing_the_first_chat_can_resume_it() {
    first_chat_upgrade(false).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn upgrading_after_deleting_the_only_chat_does_not_restore_it() {
    first_chat_upgrade(true).await;
}

async fn first_chat_upgrade(deleted: bool) {
    use crate::sync_account::setup::exchange::{
        INTERRUPT_BEFORE_CHAT_INSTALL, save_legacy_chat_intent,
    };
    let mut s = Scenario::new(false);
    let source = Source::new();
    let root = source.root.path().canonicalize().unwrap();
    let peer = source.copy_with_edits(|_| {});
    let directory = root.join(".situate/conversations");
    fs::remove_dir_all(&directory).unwrap();
    let mut chain = GitChain::new(&s);
    let (first, original) = chain.capture(&s, &source, 10);
    let (added, units) = chain.capture(&s, &peer, 20);
    s.prefix = Some(first);
    let data = source.data.path();
    let pki = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data, &vault).await;
    let (_, pin) = link_creator(&s, &source, s.prefix.as_ref().unwrap(), &vault);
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
            |_| panic!("a receive must not publish"),
        )
    };
    let (result, ()) = tokio::join!(run(), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));

    for interrupt in [true, false] {
        let (result, ()) = tokio::join!(
            async {
                if interrupt && deleted {
                    use crate::sync_account::setup::exchange::INTERRUPT_CHAT_COMMIT;
                    INTERRUPT_CHAT_COMMIT.scope((), run()).await
                } else if interrupt {
                    INTERRUPT_BEFORE_CHAT_INSTALL.scope((), run()).await
                } else {
                    run().await
                }
            },
            async {
                s.identify(&mut tls).await;
                s.send_log(&mut tls, Some(&added)).await;
                retained(&mut tls, s.scope, &units, true).await;
            }
        );
        if interrupt {
            assert!(matches!(result, Err(ExchangeError::ApplyInterrupted)));
            save_legacy_chat_intent(data, pin.scope);
            if deleted {
                Storage::open(&root, "reader")
                    .unwrap()
                    .delete_conversation("planning")
                    .unwrap();
                assert!(directory.is_dir());
            } else {
                assert!(!directory.exists());
            }
        } else if deleted {
            assert!(matches!(result, Err(ExchangeError::ApplyInterrupted)));
            assert!(!directory.join("planning").exists());
            tls.stop().await;
            return;
        } else {
            assert!(matches!(result.unwrap(), Exchange::ConversationIntegrated));
        }
    }
    assert!(
        Storage::open(&root, "reader")
            .unwrap()
            .read_conversation_metadata("planning")
            .unwrap()
            .is_some()
    );
    assert_eq!(
        read_integrated(data, pin.scope)
            .unwrap()
            .unwrap()
            .head
            .revision,
        [20; 32]
    );
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn a_skipped_copy_deletion_reaches_an_unchanged_conversation_baseline() {
    let mut s = Scenario::new(false);
    let source = Source::new();
    let root = source.root.path().canonicalize().unwrap();
    let local = Storage::open(&root, "reader").unwrap();
    let _device =
        situate_core::ai_storage::ConversationDevice::prepare(&root, source.data.path()).unwrap();
    local.create_conversation("notes", "Notes").unwrap();
    let peer = source.copy_with_edits(|_| {});
    let remote = Storage::open(&peer.root.path().canonicalize().unwrap(), "writer").unwrap();
    let mut chain = GitChain::new(&s);
    let (first, original) = chain.capture(&s, &source, 10);
    remote.delete_conversation("planning").unwrap();
    remote.delete_conversation("notes").unwrap();
    let (removed, units) = chain.capture(&s, &peer, 20);
    s.prefix = Some(first);
    let data = source.data.path();
    let pki = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data, &vault).await;
    let (_, pin) = link_creator(&s, &source, s.prefix.as_ref().unwrap(), &vault);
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
            |_| panic!("a receive must not publish"),
        )
    };
    let (result, ()) = tokio::join!(run(), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Unchanged));

    local.set_conversation_archived("planning", true).unwrap();
    local.set_conversation_archived("notes", true).unwrap();
    for index in 0..3 {
        let (result, ()) = tokio::join!(run(), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&removed)).await;
            retained(&mut tls, s.scope, &units, true).await;
        });
        if index < 2 {
            assert!(matches!(
                result.unwrap(),
                Exchange::ConversationForked { .. }
            ));
        } else {
            assert!(matches!(result.unwrap(), Exchange::Integrated));
        }
    }
    let baseline = read_integrated(data, pin.scope).unwrap().unwrap();
    assert_eq!(baseline.head.revision, [20; 32]);
    let publisher = source.copy_with_edits(|_| {});
    let (copy, copy_units) = chain.capture(&s, &publisher, 30);
    let published =
        Storage::open(&publisher.root.path().canonicalize().unwrap(), "writer").unwrap();
    published.delete_conversation("planning").unwrap();
    published.delete_conversation("notes").unwrap();
    let (deleted, deleted_units) = chain.capture(&s, &publisher, 40);
    let later = publisher.copy_with_edits(|store| {
        store
            .create_text("Notes.md", "An unrelated change")
            .unwrap();
    });
    let (head, latest) = chain.capture(&s, &later, 50);
    for remaining in [1, 0] {
        let (result, ()) = tokio::join!(run(), async {
            s.identify(&mut tls).await;
            send_publication_log(&mut tls, &s, &[&removed, &copy, &deleted, &head]).await;
            let mut missing = Vec::new();
            if remaining == 1 {
                missing.extend_from_slice(&copy_units[..copy_units.len() - 1]);
                missing.extend_from_slice(&deleted_units[..deleted_units.len() - 1]);
            }
            missing.extend(latest.clone());
            retained(&mut tls, s.scope, &missing, true).await;
        });
        let outcome = result.unwrap();
        assert_eq!(
            local.list_conversations_for_navigation().unwrap().len(),
            remaining
        );
        assert!(matches!(outcome, Exchange::ConversationIntegrated));
    }
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn an_authenticated_later_publication_continues_a_partial_receive() {
    partial_receive(Interruption::AfterChats).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn a_successor_removes_a_chat_installed_during_a_partial_receive() {
    partial_receive(Interruption::BetweenChats).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn a_local_continuation_during_a_partial_receive_survives_the_successor() {
    partial_receive(Interruption::ContinueLocally).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn a_deleted_conflict_copy_stays_deleted_while_receiving_the_next_chat() {
    partial_receive(Interruption::DeleteCopy).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn deleting_a_copy_offline_after_an_interrupted_install_does_not_restore_it() {
    partial_receive(Interruption::BeforeCommit).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn editing_a_copy_offline_after_an_interrupted_install_keeps_the_edit() {
    partial_receive(Interruption::RenameBeforeCommit).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn a_deleted_title_fork_does_not_block_recovery() {
    partial_receive(Interruption::DeleteTitleFork).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn an_interrupted_removal_survives_an_unrelated_offline_edit() {
    partial_receive(Interruption::RemoveChat).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn an_interrupted_single_owner_removal_survives_an_unrelated_edit() {
    partial_receive(Interruption::SingleRemoval).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn deleting_an_updated_chat_before_commit_does_not_restore_it() {
    partial_receive(Interruption::DeleteUpdate).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn a_retained_draft_keeps_its_physical_chat_after_an_incoming_deletion() {
    partial_receive(Interruption::RetainedDraft).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn upgrading_an_ambiguous_receive_keeps_the_deletion_and_unresolved_intent() {
    partial_receive(Interruption::LegacyDeleteUpdate).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn upgrading_after_deleting_an_interrupted_addition_does_not_restore_it() {
    for edit_file in [true, false] {
        partial_receive(Interruption::LegacyDeleteAddition { edit_file }).await;
    }
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn upgrading_before_installing_a_continuation_can_resume_it() {
    partial_receive(Interruption::LegacyBeforeContinuation).await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn upgrading_after_a_confirmed_partial_receive_does_not_restore_a_deleted_chat() {
    partial_receive(Interruption::LegacyPartial).await;
}

enum Interruption {
    LegacyPartial,
    LegacyBeforeContinuation,
    LegacyDeleteAddition { edit_file: bool },
    LegacyDeleteUpdate,
    RetainedDraft,
    SingleRemoval,
    DeleteUpdate,
    DeleteTitleFork,
    RemoveChat,
    RenameBeforeCommit,
    BeforeCommit,
    DeleteCopy,
    AfterChats,
    BetweenChats,
    ContinueLocally,
}

async fn partial_receive(interruption: Interruption) {
    let title_fork = matches!(interruption, Interruption::DeleteTitleFork);
    let draft = matches!(interruption, Interruption::RetainedDraft);
    let single = draft || matches!(interruption, Interruption::SingleRemoval);
    let legacy_addition = matches!(interruption, Interruption::LegacyDeleteAddition { .. });
    let legacy = legacy_addition || matches!(interruption, Interruption::LegacyDeleteUpdate);
    let delete_update = matches!(
        interruption,
        Interruption::LegacyDeleteUpdate | Interruption::DeleteUpdate
    );
    let removal = single || matches!(interruption, Interruption::RemoveChat);
    let rename_copy = matches!(interruption, Interruption::RenameBeforeCommit);
    let before_commit = rename_copy || matches!(interruption, Interruption::BeforeCommit);
    let delete_copy = before_commit || matches!(interruption, Interruption::DeleteCopy);
    let interrupt_chats = matches!(
        interruption,
        Interruption::BetweenChats | Interruption::ContinueLocally
    );
    let continue_locally = matches!(interruption, Interruption::ContinueLocally);
    use situate_core::plugins::{self, device_activation::DeviceActivation, runtime, sources};
    let mut s = Scenario::new(false);
    let source = Source::new();
    let root = source.root.path().canonicalize().unwrap();
    sources::create(&root, "sample").unwrap();
    sources::write(&root, "sample", "plugin.json", r#"{"id":"sample","schemaVersion":3,"name":"Sample","description":"Sample skill","skills":["SKILL.md"]}"#, None).unwrap();
    sources::write(&root, "sample", "SKILL.md", "Keep a list.", None).unwrap();
    let listing = runtime::list(&root).unwrap();
    runtime::set_enabled(&root, "sample", true, listing.revision.as_deref()).unwrap();
    runtime::prepare(&root).unwrap();

    Storage::open(&root, "writer")
        .unwrap()
        .create_conversation("retired", "Old conversation")
        .unwrap();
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
    let packages = ["calendar", "garden"];
    let add_package = |path: &std::path::Path, id: &str| {
        sources::create(path, id).unwrap();
        let manifest = serde_json::json!({"id":id,"schemaVersion":3,"name":id,"description":"Sample skill","skills":["SKILL.md"]});
        sources::write(path, id, "plugin.json", &manifest.to_string(), None).unwrap();
        sources::write(path, id, "SKILL.md", "Keep a list.", None).unwrap();
        sources::snapshot(path, id).unwrap()
    };
    for id in packages {
        add_package(&peer_root, id);
    }
    let old = sources::read(&peer_root, "sample", "SKILL.md").unwrap();
    sources::write(
        &peer_root,
        "sample",
        "SKILL.md",
        "Updated list.",
        Some(&old.revision),
    )
    .unwrap();
    let update = sources::snapshot(&peer_root, "sample").unwrap();
    plugins::device_setup::share_selection(&peer_root, &update).unwrap();
    let append = |path: &std::path::Path, id: &str, parent: Option<&str>| {
        let storage = Storage::open(path, "writer").unwrap();
        let chat = storage
            .read_conversation_metadata("planning")
            .unwrap()
            .unwrap();
        let entry = situate_core::conversation_history::HistoryEntry::new(
            id,
            parent.map(str::to_owned),
            "message",
            serde_json::json!({"message":{"role":"user","timestamp":chat.revision+1,"content":id}}),
        );
        storage
            .append_conversation_entries("planning", chat.revision, &[entry], Some(id))
            .unwrap();
    };
    if removal {
        Storage::open(&peer_root, "writer")
            .unwrap()
            .delete_conversation("retired")
            .unwrap();
    } else if !title_fork {
        append(&peer_root, "first", None);
    }
    if delete_copy || title_fork || delete_update {
        let storage = Storage::open(&peer_root, "writer").unwrap();
        let mut chat = storage
            .read_conversation_metadata("retired")
            .unwrap()
            .unwrap();
        chat.title = "Renamed".into();
        storage
            .update_conversation_metadata(&chat, chat.revision)
            .unwrap();
    }
    if matches!(interruption, Interruption::LegacyPartial) {
        let storage = Storage::open(&peer_root, "writer").unwrap();
        storage.create_conversation("added", "First").unwrap();
        storage.create_conversation("second", "Second").unwrap();
    }
    if interrupt_chats || legacy_addition {
        Storage::open(&peer_root, "writer")
            .unwrap()
            .create_conversation("ephemeral", "Short lived")
            .unwrap();
    }
    let later = peer.copy_with_edits(|store| {
        store
            .create_text("Later.md", "Published during receipt")
            .unwrap();
    });
    let mut chain = GitChain::new(&s);
    let (first, original) = chain.capture(&s, &source, 10);
    let (middle, middle_units) = if single {
        let only = source.copy_with_edits(|_| {});
        Storage::open(&only.root.path().canonicalize().unwrap(), "writer")
            .unwrap()
            .delete_conversation("retired")
            .unwrap();
        chain.capture(&s, &only, 20)
    } else {
        chain.capture(&s, &peer, 20)
    };
    if !removal && !title_fork {
        append(
            &later.root.path().canonicalize().unwrap(),
            "second",
            Some("first"),
        );
    }
    let writer = Storage::open(&later.root.path().canonicalize().unwrap(), "writer").unwrap();
    writer.delete_conversation("retired").unwrap();
    if interrupt_chats {
        writer.delete_conversation("ephemeral").unwrap();
    }
    writer
        .create_conversation("another", "New on the peer")
        .unwrap();
    let (latest, latest_units) = chain.capture(&s, &later, 30);
    let _local_activation = DeviceActivation::prepare_upgrade(&root, source.data.path()).unwrap();
    runtime::check_enabled(&root, "sample").unwrap();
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
            |_| panic!("a receive must not publish"),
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
    if draft {
        struct OpenDraft {
            path: std::path::PathBuf,
            oversized: std::sync::atomic::AtomicBool,
        }
        impl situate_core::sync_portable_conversations::RetainedChat for OpenDraft {
            fn checkpoint_draft(
                &self,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = std::io::Result<bool>> + Send + '_>,
            > {
                Box::pin(async move {
                    if self.oversized.load(std::sync::atomic::Ordering::SeqCst) {
                        return Err(std::io::ErrorKind::FileTooLarge.into());
                    }
                    let local = Storage::open(&self.path, "reader").unwrap();
                    let mut metadata = local
                        .read_conversation_metadata("retired")
                        .unwrap()
                        .unwrap();
                    if metadata.legacy_draft.is_some() {
                        return Ok(false);
                    }
                    metadata.legacy_draft =
                        Some(serde_json::json!({"text":"Unsent","attachments":[],"references":[]}));
                    local
                        .update_conversation_metadata(&metadata, metadata.revision)
                        .unwrap();
                    Ok(true)
                })
            }
            fn has_draft(&self) -> std::io::Result<bool> {
                Ok(true)
            }
        }
        let owner = Arc::new(OpenDraft {
            path: root.to_path_buf(),
            oversized: std::sync::atomic::AtomicBool::new(true),
        });
        source
            .authorization
            .chat_trees()
            .watch_retained("retired", owner.clone());
        let (result, ()) = tokio::join!(run(), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&middle)).await;
            retained(&mut tls, s.scope, &middle_units, true).await;
        });
        assert!(matches!(result.unwrap(), Exchange::PendingMutation));
        assert_eq!(
            read_integrated(data, pin.scope)
                .unwrap()
                .unwrap()
                .head
                .revision,
            baseline.head.revision
        );
        let local = Storage::open(&root, "reader").unwrap();
        assert!(
            local
                .read_conversation("retired")
                .unwrap()
                .unwrap()
                .draft
                .is_empty()
        );
        owner
            .oversized
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let (result, ()) = tokio::join!(run(), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&middle)).await;
            retained(&mut tls, s.scope, &middle_units, true).await;
        });
        assert!(matches!(result.unwrap(), Exchange::PendingMutation));
        let (result, ()) = tokio::join!(run(), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&middle)).await;
            retained(&mut tls, s.scope, &middle_units, true).await;
        });
        assert!(
            matches!(result.unwrap(), Exchange::ConversationForked {id, ..} if id == "retired")
        );
        let local = Storage::open(&root, "reader").unwrap();
        assert_eq!(
            local.read_conversation("retired").unwrap().unwrap().draft,
            "Unsent"
        );
        let mut chat = local
            .read_conversation_metadata("retired")
            .unwrap()
            .unwrap();
        chat.title = "My retained conversation".into();
        local
            .update_conversation_metadata(&chat, chat.revision)
            .unwrap();
        drop(owner);
        tls.stop().await;
        return;
    }
    if matches!(interruption, Interruption::LegacyBeforeContinuation) {
        use crate::sync_account::setup::exchange::{
            INTERRUPT_BEFORE_CHAT_INSTALL, save_legacy_chat_intent,
        };
        let local = Storage::open(&root, "reader").unwrap();
        let (result, ()) = tokio::join!(INTERRUPT_BEFORE_CHAT_INSTALL.scope((), run()), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&middle)).await;
            retained(&mut tls, s.scope, &middle_units, true).await;
        });
        assert!(matches!(result, Err(ExchangeError::ApplyInterrupted)));
        assert!(
            local
                .read_conversation_metadata("planning")
                .unwrap()
                .unwrap()
                .selected_entry_id
                .is_none()
        );
        save_legacy_chat_intent(data, pin.scope);
        let (result, ()) = tokio::join!(run(), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&middle)).await;
            retained(&mut tls, s.scope, &middle_units, true).await;
        });
        assert!(matches!(result.unwrap(), Exchange::ConversationIntegrated));
        assert_eq!(
            local
                .read_conversation_metadata("planning")
                .unwrap()
                .unwrap()
                .selected_entry_id
                .as_deref(),
            Some("first")
        );
        tls.stop().await;
        return;
    }
    if removal || title_fork || delete_update || legacy_addition {
        use crate::sync_account::setup::exchange::INTERRUPT_CHAT_COMMIT;
        let local = Storage::open(&root, "reader").unwrap();
        let _runtime = situate_core::ai_storage::ConversationDevice::prepare(&root, data).unwrap();
        if title_fork {
            let mut chat = local
                .read_conversation_metadata("retired")
                .unwrap()
                .unwrap();
            chat.title = "Local title".into();
            local
                .update_conversation_metadata(&chat, chat.revision)
                .unwrap();
        }
        let (result, ()) = tokio::join!(INTERRUPT_CHAT_COMMIT.scope((), run()), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&middle)).await;
            retained(&mut tls, s.scope, &middle_units, true).await;
        });
        assert!(matches!(result, Err(ExchangeError::ApplyInterrupted)));
        if let Interruption::LegacyDeleteAddition { edit_file } = interruption {
            assert!(local.read_conversation("ephemeral").unwrap().is_some());
            crate::sync_account::setup::exchange::save_legacy_chat_intent(data, pin.scope);
            local.delete_conversation("ephemeral").unwrap();
            if edit_file {
                let (_, files) = source.authorization.file_context();
                crate::files::test_editor_store(&files, |store| {
                    store.create_text("Offline.md", "Offline change").unwrap();
                });
            }
        } else if delete_update {
            assert_eq!(
                local
                    .read_conversation_metadata("planning")
                    .unwrap()
                    .unwrap()
                    .selected_entry_id
                    .as_deref(),
                Some("first")
            );
            if legacy {
                crate::sync_account::setup::exchange::save_legacy_chat_intent(data, pin.scope);
            }
            local.delete_conversation("planning").unwrap();
        } else if title_fork {
            let copy = local
                .list_conversations_for_navigation()
                .unwrap()
                .into_iter()
                .find(|chat| chat.title == "Renamed")
                .unwrap();
            local.delete_conversation(&copy.id).unwrap();
        } else {
            assert!(local.read_conversation("retired").unwrap().is_none());
        }
        if !delete_update && !legacy_addition {
            append(&root, "offline", None);
        }
        let (result, ()) = tokio::join!(run(), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&middle)).await;
            retained(&mut tls, s.scope, &middle_units, true).await;
        });
        if legacy {
            let missing = if legacy_addition {
                "ephemeral"
            } else {
                "planning"
            };
            assert!(local.read_conversation(missing).unwrap().is_none());
            assert!(matches!(result, Err(ExchangeError::ApplyInterrupted)));
            assert_eq!(read_integrated(data, pin.scope).unwrap(), Some(baseline));
            assert_eq!(
                local.list_conversations_for_navigation().unwrap().len(),
                if legacy_addition { 2 } else { 1 }
            );
            tls.stop().await;
            return;
        }
        assert!(matches!(result.unwrap(), Exchange::ConversationIntegrated));
        if delete_update {
            let (result, ()) = tokio::join!(run(), async {
                s.identify(&mut tls).await;
                s.send_log(&mut tls, Some(&middle)).await;
                retained(&mut tls, s.scope, &middle_units, true).await;
            });
            assert!(matches!(result.unwrap(), Exchange::ConversationIntegrated));
            assert_eq!(
                local
                    .read_conversation_metadata("retired")
                    .unwrap()
                    .unwrap()
                    .title,
                "Renamed"
            );
            assert!(local.read_conversation("planning").unwrap().is_none());
            assert_eq!(local.list_conversations_for_navigation().unwrap().len(), 1);
            tls.stop().await;
            return;
        }
        assert_eq!(
            local
                .read_conversation_metadata("planning")
                .unwrap()
                .unwrap()
                .selected_entry_id
                .as_deref(),
            Some("offline")
        );
        assert_eq!(
            local.read_conversation("retired").unwrap().is_some(),
            title_fork
        );
        tls.stop().await;
        return;
    }
    if delete_copy {
        let local = Storage::open(&root, "reader").unwrap();
        local.delete_conversation("planning").unwrap();
        local.delete_conversation("retired").unwrap();
        let _runtime = situate_core::ai_storage::ConversationDevice::prepare(&root, data).unwrap();
        let mut removed = None;
        if before_commit {
            use crate::sync_account::setup::exchange::INTERRUPT_CHAT_COMMIT;
            let ids = || {
                local
                    .list_conversations_for_navigation()
                    .unwrap()
                    .into_iter()
                    .map(|chat| chat.id)
                    .collect::<std::collections::BTreeSet<_>>()
            };
            let before = ids();
            let (result, ()) = tokio::join!(INTERRUPT_CHAT_COMMIT.scope((), run()), async {
                s.identify(&mut tls).await;
                s.send_log(&mut tls, Some(&middle)).await;
                retained(&mut tls, s.scope, &middle_units, true).await;
            });
            assert!(matches!(result, Err(ExchangeError::ApplyInterrupted)));
            let id = ids().difference(&before).next().unwrap().clone();
            drop(_runtime);
            let reopened =
                situate_core::ai_storage::ConversationDevice::prepare(&root, data).unwrap();
            if rename_copy {
                let mut metadata = local.read_conversation_metadata(&id).unwrap().unwrap();
                metadata.title = "Offline title".into();
                local
                    .update_conversation_metadata(&metadata, metadata.revision)
                    .unwrap();
            } else {
                local.delete_conversation(&id).unwrap();
            }
            local.create_conversation("offline", "Offline").unwrap();
            drop(reopened);
            removed = Some(id);
        }
        let _resumed = before_commit
            .then(|| situate_core::ai_storage::ConversationDevice::prepare(&root, data).unwrap());
        for index in 0..2 {
            let (result, ()) = tokio::join!(run(), async {
                s.identify(&mut tls).await;
                s.send_log(&mut tls, Some(&middle)).await;
                retained(&mut tls, s.scope, &middle_units, true).await;
            });
            let result = result.unwrap();
            if before_commit && index == 0 {
                if rename_copy {
                    assert!(
                        matches!(result, Exchange::ConversationForked {id, title} if Some(&id) == removed.as_ref() && title == "Offline title")
                    );
                } else {
                    assert!(matches!(result, Exchange::ConversationIntegrated));
                }
                continue;
            }
            let Exchange::ConversationForked { id, .. } = result else {
                panic!("expected a preserved edit")
            };
            if let Some(first) = removed.as_deref() {
                assert_ne!(first, id);
                assert_eq!(
                    local.read_conversation(first).unwrap().is_some(),
                    rename_copy
                );
                assert!(local.read_conversation(&id).unwrap().is_some());
                tls.stop().await;
                return;
            } else {
                local.delete_conversation(&id).unwrap();
                removed = Some(id);
            }
        }
        panic!("missing second copy");
    }
    let (result, ()) = tokio::join!(run(), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, Some(&middle)).await;
        retained(&mut tls, s.scope, &middle_units, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::ConversationIntegrated));
    assert_eq!(read_integrated(data, pin.scope).unwrap(), Some(baseline));
    if matches!(interruption, Interruption::LegacyPartial) {
        let local = Storage::open(&root, "reader").unwrap();
        assert!(local.read_conversation("added").unwrap().is_some());
        crate::sync_account::setup::exchange::save_legacy_chat_progress(data, pin.scope);
        local.delete_conversation("added").unwrap();
        let (result, ()) = tokio::join!(run(), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&middle)).await;
            retained(&mut tls, s.scope, &middle_units, true).await;
        });
        assert!(local.read_conversation("added").unwrap().is_none());
        assert!(matches!(result, Err(ExchangeError::ApplyInterrupted)));
        assert_eq!(read_integrated(data, pin.scope).unwrap(), Some(baseline));
        tls.stop().await;
        return;
    }
    if interrupt_chats {
        let local = Storage::open(&root, "reader").unwrap();
        assert!(local.read_conversation("ephemeral").unwrap().is_some());
        if continue_locally {
            let entry = situate_core::conversation_history::HistoryEntry::new(
                "local",
                None,
                "message",
                json!({"message":{"role":"user","timestamp":1,"content":"Keep this"}}),
            );
            local
                .append_conversation_entries("ephemeral", 0, &[entry], Some("local"))
                .unwrap();
        }
        let mut copied = false;
        for _ in 0..6 {
            let (result, ()) = tokio::join!(run(), async {
                s.identify(&mut tls).await;
                send_extended_log(&mut tls, &s, &middle, Some(&latest)).await;
                retained(&mut tls, s.scope, &latest_units, true).await;
            });
            match result.unwrap() {
                Exchange::ConversationIntegrated => (),
                Exchange::ConversationForked { id, .. } if continue_locally => {
                    assert_eq!(id, "ephemeral");
                    assert!(!copied);
                    copied = true;
                }
                Exchange::SettingsIntegrated => break,
                _ => panic!("expected conversations before settings"),
            }
        }
        assert_eq!(copied, continue_locally);
        if continue_locally {
            assert_eq!(
                local
                    .read_conversation("ephemeral")
                    .unwrap()
                    .unwrap()
                    .messages[0]["content"],
                "Keep this"
            );
        } else {
            assert!(local.read_conversation("ephemeral").unwrap().is_none());
        }
        assert!(local.read_conversation("another").unwrap().is_some());
        assert!(local.read_conversation("retired").unwrap().is_none());
        assert_eq!(
            fs::read(root.join(APPEARANCE)).unwrap(),
            incoming_appearance
        );
        tls.stop().await;
        return;
    }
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
    let local_package = add_package(&root, "local-only");
    let storage = Storage::open(&root, "reader").unwrap();
    storage
        .create_conversation("local-chat", "Local notes")
        .unwrap();
    storage.set_conversation_archived("planning", true).unwrap();
    assert!(storage.read_conversation("retired").unwrap().is_some());
    for _ in 0..3 {
        let (result, ()) = tokio::join!(run(), async {
            s.identify(&mut tls).await;
            send_extended_log(&mut tls, &s, &middle, Some(&latest)).await;
            retained(&mut tls, s.scope, &latest_units, true).await;
        });
        assert!(matches!(result.unwrap(), Exchange::ConversationIntegrated));
        assert_eq!(read_integrated(data, pin.scope).unwrap(), Some(baseline));
    }
    assert!(storage.read_conversation("another").unwrap().is_some());
    assert!(storage.read_conversation("retired").unwrap().is_none());
    assert!(
        storage
            .list_conversations_for_navigation()
            .unwrap()
            .iter()
            .any(|c| c.id == "planning" && c.archived)
    );
    assert_eq!(
        storage
            .read_conversation("planning")
            .unwrap()
            .unwrap()
            .messages[1]["content"],
        "second"
    );
    for expected in packages.into_iter().chain(["sample"]) {
        let (result, ()) = tokio::join!(run(), async {
            s.identify(&mut tls).await;
            send_extended_log(&mut tls, &s, &middle, Some(&latest)).await;
            retained(&mut tls, s.scope, &latest_units, true).await;
        });
        assert!(matches!(result.unwrap(), Exchange::PluginIntegrated { id } if id == expected));
        assert_eq!(
            sources::head(&root, expected).unwrap(),
            sources::head(&peer_root, expected).unwrap()
        );
        assert_eq!(read_integrated(data, pin.scope).unwrap(), Some(baseline));
        assert!(!local.join("Later.md").exists());
    }
    let (result, ()) = tokio::join!(run(), async {
        s.identify(&mut tls).await;
        send_extended_log(&mut tls, &s, &middle, Some(&latest)).await;
        retained(&mut tls, s.scope, &latest_units, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::Integrated));
    assert!(
        storage
            .read_conversation_metadata("local-chat")
            .unwrap()
            .is_some()
    );
    assert_eq!(sources::head(&root, "local-only").unwrap(), local_package);
    assert_eq!(fs::read(local.join(APPEARANCE)).unwrap(), local_appearance);
    assert_eq!(
        fs::read(local.join("First.md")).unwrap(),
        b"Before the interruption"
    );
    assert_eq!(
        fs::read(local.join("Later.md")).unwrap(),
        b"Published during receipt"
    );
    assert_eq!(
        runtime::load(&root, "sample").unwrap().skills[0].text,
        "Keep a list."
    );
    let listing = runtime::list(&root).unwrap();
    let running = listing.plugins.iter().find(|p| p.id == "sample").unwrap();
    assert_eq!(plugins::device_setup::offer(&root, running), Some(update));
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
    let mut chain = GitChain::new(&s);
    let (first, original) = chain.capture(&s, &source, 10);
    let (next, appended) = chain.capture(&s, &peer, 20);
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
            move |_| {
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
        retained(&mut tls, s.scope, &appended, true).await;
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
    let (diverged, units) = chain.capture(&s, &peer, 30);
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
        retained(&mut tls, s.scope, &units, true).await;
        let publication = receive_publication(&mut tls, s.scope).await;
        release_packet(&mut tls, None).await;
        publication
    });
    assert!(matches!(
        result,
        Err(ExchangeError::Publication(PublicationError::Transport(
            RecordError::Indeterminate
        )))
    ));
    let committed = submitted.entry().unwrap();
    let Transition::Publication { head, previous, .. } = &committed.body().transition else {
        panic!("expected publication")
    };
    assert_eq!(*previous, diverged.hash(&s.scope));
    assert!(head.payload().contains(&units[0].0));
    assert!(!published_units.iter().any(|(unit, _)| unit == &units[0].0));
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
            |_| panic!("adoption must not create another publication"),
        )
    };
    for first_read in [true, false] {
        let (result, ()) = tokio::join!(receive(), async {
            s.identify(&mut tls).await;
            send_publication_log(&mut tls, &s, &[&next, &diverged, committed]).await;
            let count = if first_read {
                head.payload().len() + 1
            } else {
                0
            };
            let mut seen = std::collections::BTreeSet::new();
            for _ in 0..count {
                let request = RetainedUnitRequest::decode(&receive_packet(&mut tls).await).unwrap();
                assert_eq!(request.scope, s.scope);
                assert!(seen.insert(request.id));
                let (_, bytes) = published_units
                    .iter()
                    .chain(&units)
                    .chain(&appended)
                    .chain(&original)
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
