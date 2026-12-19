use super::*;
use situate_core::plugins::{runtime, sources};

async fn accept_update(
    tls: &mut TlsFixture,
    s: &Scenario,
    previous: &SignedEntry,
) -> (SignedEntry, Units) {
    let mut uploaded = Vec::new();
    for _ in 0..2 {
        let packet = receive_packet(tls).await;
        let put = StagedUnitRequest::decode(&packet).unwrap();
        let StagedUnitRequest::Put { scope, id, bytes } = put else {
            panic!("expected upload")
        };
        assert_eq!(scope, s.scope);
        let unit = UnitRef::new(id, bytes.len(), Sha256::digest(bytes).into()).unwrap();
        release_packet(tls, Some(&put.encode_reference(unit).unwrap())).await;
        uploaded.push((unit, bytes.to_vec()));
    }
    let packet = receive_packet(tls).await;
    let submitted = PublicationRequest::decode(&packet).unwrap();
    let entry = submitted.entry().unwrap();
    let receipt = EntryReceipt::Committed {
        entry_hash: entry.hash(&s.scope),
    };
    release_packet(tls, Some(&submitted.encode_receipt(receipt).unwrap())).await;
    anchored_log(
        tls,
        s.scope,
        previous.hash(&s.scope),
        vec![(entry.clone(), None)],
    )
    .await;
    let Transition::Publication {
        head,
        previous: base,
        ..
    } = &entry.body().transition
    else {
        panic!("expected publication")
    };
    assert_eq!(*base, previous.hash(&s.scope));
    assert_eq!(head.manifest(), &uploaded[0].0);
    assert!(head.git_target().is_some());
    uploaded.reverse();
    (entry.clone(), uploaded)
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn incoming_source_choice_publishes_both_branches_for_the_other_device() {
    exchange_fork(Fork::IncomingSource).await
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn local_source_choice_publishes_a_successor_for_the_other_device() {
    exchange_fork(Fork::LocalSource).await
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn publishing_a_file_merge_rechecks_the_predecessor_without_downloading_its_packs_again() {
    exchange_fork(Fork::Files).await
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI for the two-device TLS fixture"]
async fn a_new_chat_and_a_continuation_cross_a_large_archive() {
    exchange_fork(Fork::Chat).await
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI for the two-device TLS fixture"]
async fn independent_completed_turns_keep_both_chats_on_each_device() {
    exchange_fork(Fork::Turns).await
}

enum Fork {
    Turns,
    Chat,
    Files,
    LocalSource,
    IncomingSource,
}

fn checkpoint_archive(device: &Source, root: &std::path::Path) {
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

async fn exchange_fork(fork: Fork) {
    let keep_local = matches!(fork, Fork::LocalSource);
    let mut s = Scenario::new(false);
    let source = Source::new();
    let root = source.root.path().canonicalize().unwrap();
    sources::create(&root, "sample").unwrap();
    sources::write(&root, "sample", "plugin.json", r#"{"id":"sample","schemaVersion":3,"name":"Sample","description":"Sample skill","skills":["SKILL.md"]}"#, None).unwrap();
    sources::write(&root, "sample", "SKILL.md", "Start", None).unwrap();
    sources::snapshot(&root, "sample").unwrap();
    if matches!(fork, Fork::Chat) {
        crate::workspaces::sync_capture_tests::seed_chat_archive(
            &Storage::open(&root, "archive").unwrap(),
        );
        checkpoint_archive(&source, &root);
    }
    if matches!(fork, Fork::Turns) {
        let storage = Storage::open(&root, "writer").unwrap();
        let initial = situate_core::conversation_history::HistoryEntry::new(
            "shared",
            None,
            "message",
            serde_json::json!({"message":{"role":"user","timestamp":0,"content":"Plan a garden"}}),
        );
        storage
            .append_conversation_entries("planning", 0, &[initial], Some("shared"))
            .unwrap();
        checkpoint_archive(&source, &root);
    }
    let peer = source.copy_with_edits(|_| ());
    let other = peer.root.path().canonicalize().unwrap();
    let _devices = matches!(fork, Fork::Chat | Fork::Turns).then(|| {
        use situate_core::ai_storage::ConversationDevice;
        [
            ConversationDevice::prepare(&root, source.data.path()).unwrap(),
            ConversationDevice::prepare(&other, peer.data.path()).unwrap(),
        ]
    });
    let (first, original) = capture_revision(&s, &source, None, 10, true);
    s.prefix = Some(first.clone());

    let pki = tempfile::tempdir().unwrap();
    let vaults = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let devices = [&source, &peer];
    let mut tls = TlsFixture::start(pki.path());
    let client = fixture_client(&tls.read().await, "a", NAMESPACE);
    let run = async |index: usize, poll: &mut TestPoll, may_sign: bool| {
        let device = devices[index];
        let data = device.data.path();
        exchange_with_poll(
            client
                .records(
                    data,
                    Arc::new(TestVault(vaults[index].path().to_owned())),
                    ADDRESS,
                )
                .unwrap(),
            (data, s.scope.service),
            OpenSession {
                workspaces: &device.state,
                window: WINDOW,
                authorization: &device.authorization,
                quit_pending: &|| false,
            },
            VERSION,
            Arc::new(TestVault(vaults[index].path().to_owned())),
            move |_, _, _| {
                assert!(may_sign);
                Ok(Ed25519KeyPair::from_seed_unchecked(&unhex(vector("rfc8032_seed"))).unwrap())
            },
            poll,
        )
        .await
    };
    for (index, device) in devices.iter().enumerate() {
        let vault = TestVault(vaults[index].path().to_owned());
        sign_in(&mut tls, "a", &client, device.data.path(), &vault).await;
        link_creator(&s, device, &first, &vault);
        let mut poll = TestPoll::default();
        let (result, ()) = tokio::join!(run(index, &mut poll, false), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, None).await;
            retained(&mut tls, s.scope, &original, true).await;
        });
        assert!(matches!(result.unwrap(), Exchange::Unchanged));
    }
    if matches!(fork, Fork::Chat) {
        use situate_core::conversation_history::HistoryEntry;
        let storage = Storage::open(&other, "writer").unwrap();
        let receiver = Storage::open(&root, "reader").unwrap();
        let note = root.join("Garden.md");
        tokio::fs::write(&note, "Still editing outside Situate")
            .await
            .unwrap();
        let mut reader = TestPoll::default();
        let mut previous = first;
        let mut units = original;
        for (index, text) in ["Hello", "Good morning"].into_iter().enumerate() {
            let start = std::time::Instant::now();
            if index == 0 {
                storage.create_conversation("greeting", "Greeting").unwrap();
            }
            let chat = storage
                .read_conversation_metadata("greeting")
                .unwrap()
                .unwrap();
            let id = format!("entry-{index}");
            let entry = HistoryEntry::new(
                id.clone(),
                (index > 0).then(|| "entry-0".into()),
                "message",
                serde_json::json!({"message":{"role":"user","timestamp":index+1,"content":text}}),
            );
            storage
                .append_conversation_entries("greeting", chat.revision, &[entry], Some(&id))
                .unwrap();
            checkpoint_archive(&peer, &other);
            let checkpoint = start.elapsed();
            let mut writer = TestPoll::default();
            let (result, (next, uploaded)) = tokio::join!(run(1, &mut writer, true), async {
                s.identify(&mut tls).await;
                s.send_log(&mut tls, (index > 0).then_some(&previous)).await;
                retained(&mut tls, s.scope, &units, true).await;
                accept_update(&mut tls, &s, &previous).await
            });
            assert!(matches!(result.unwrap(), Exchange::Published));
            let published = start.elapsed();
            let wire_bytes: usize = uploaded.iter().map(|(_, bytes)| bytes.len()).sum();
            assert!(
                wire_bytes < 64 << 10,
                "unexpected full transfer: {wire_bytes} bytes"
            );
            drop(writer);
            let (result, ()) = tokio::join!(run(0, &mut reader, false), async {
                s.identify(&mut tls).await;
                if index == 0 {
                    s.send_log(&mut tls, Some(&next)).await;
                } else {
                    send_publication_log(&mut tls, &s, &[&previous, &next]).await;
                }
                retained(&mut tls, s.scope, &uploaded, true).await;
            });
            assert!(matches!(result.unwrap(), Exchange::ConversationIntegrated));
            let saved = receiver.read_conversation("greeting").unwrap().unwrap();
            assert_eq!(saved.messages.as_array().unwrap().len(), index + 1);
            assert_eq!(saved.messages[index]["content"], text);
            assert_eq!(
                tokio::fs::read_to_string(&note).await.unwrap(),
                "Still editing outside Situate"
            );
            eprintln!(
                "Chat edit {index}: {wire_bytes} encrypted bytes, checkpoint after {checkpoint:?}, published after {published:?}, verified peer read after {:?}",
                start.elapsed()
            );
            previous = next;
            units = uploaded;
        }
        assert_eq!(
            receiver
                .read_conversation("archive-95")
                .unwrap()
                .unwrap()
                .messages
                .as_array()
                .unwrap()
                .len(),
            32
        );
        tls.stop().await;
        return;
    }
    let edit = |path: &Path, text: &str| {
        let old = sources::read(path, "sample", "SKILL.md").unwrap();
        sources::write(path, "sample", "SKILL.md", text, Some(&old.revision)).unwrap();
        sources::snapshot(path, "sample").unwrap()
    };
    let mut readers = Vec::new();
    let revisions = if matches!(fork, Fork::Turns) {
        use crate::workspaces::sync_capture_tests::saved_turn;
        for (device, path, number, branch) in
            [(&source, &root, 1, "Herbs"), (&peer, &other, 2, "Flowers")]
        {
            let storage = Storage::open(path, "writer").unwrap();
            let mut entries = saved_turn(number, branch);
            entries[0].parent_id = Some("shared".into());
            storage
                .append_conversation_entries(
                    "planning",
                    1,
                    &entries,
                    Some(&entries.last().unwrap().id),
                )
                .unwrap();
            assert_eq!(
                storage
                    .list_conversation_navigation_page(false, None)
                    .unwrap()
                    .len(),
                1
            );
            if number == 1 {
                storage.mark_reply_read("planning", "entry-a-1-9").unwrap();
            }
            readers.push(storage);
            checkpoint_archive(device, path);
        }
        None
    } else if matches!(fork, Fork::Files) {
        for (device, name) in [(devices[0], "local.md"), (devices[1], "peer.md")] {
            let (_, files) = device.authorization.file_context();
            crate::files::test_editor_store(&files, |store| {
                store.create_text(name, name).unwrap();
            });
        }
        None
    } else {
        Some((
            edit(&root, "Local instructions"),
            edit(&other, "Peer instructions"),
        ))
    };
    let mut poll = TestPoll::default();
    let (result, (second, divergent)) = tokio::join!(run(1, &mut poll, true), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, None).await;
        retained(&mut tls, s.scope, &original, true).await;
        accept_update(&mut tls, &s, &first).await
    });
    assert!(matches!(result.unwrap(), Exchange::Published));
    // Both simulated devices share the process-wide staging slot.
    drop(poll);
    let mut review = TestPoll::default();
    let (result, ()) = tokio::join!(run(0, &mut review, false), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, Some(&second)).await;
        retained(&mut tls, s.scope, &divergent, true).await;
    });
    if matches!(fork, Fork::Turns) {
        assert!(matches!(result.unwrap(), Exchange::ConversationIntegrated));
        checkpoint_archive(&source, &root);
        let (result, ()) = tokio::join!(run(0, &mut review, false), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&second)).await;
            retained(&mut tls, s.scope, &divergent, true).await;
        });
        assert!(matches!(result.unwrap(), Exchange::Integrated));
        drop(review);
        let mut resumed = TestPoll::default();
        let (result, (third, merge)) = tokio::join!(run(0, &mut resumed, true), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&second)).await;
            retained(&mut tls, s.scope, &divergent, true).await;
            accept_update(&mut tls, &s, &second).await
        });
        assert!(matches!(result.unwrap(), Exchange::Published));
        drop(resumed);
        let mut receiver = TestPoll::default();
        let (result, ()) = tokio::join!(run(1, &mut receiver, false), async {
            s.identify(&mut tls).await;
            send_publication_log(&mut tls, &s, &[&second, &third]).await;
            let mut missing = divergent[..divergent.len() - 1].to_vec();
            missing.extend(merge.clone());
            retained(&mut tls, s.scope, &missing, true).await;
        });
        assert!(matches!(result.unwrap(), Exchange::ReadsIntegrated));
        checkpoint_archive(&peer, &other);
        let (result, ()) = tokio::join!(run(1, &mut receiver, false), async {
            s.identify(&mut tls).await;
            send_publication_log(&mut tls, &s, &[&second, &third]).await;
            retained(&mut tls, s.scope, &merge, false).await;
        });
        assert!(matches!(result.unwrap(), Exchange::ConversationIntegrated));
        for (storage, (own, other)) in readers
            .iter()
            .zip([("Herbs", "Flowers"), ("Flowers", "Herbs")])
        {
            let chats = storage
                .list_conversation_navigation_page(false, None)
                .unwrap();
            assert_eq!(chats.len(), 2);
            let entries = chats
                .iter()
                .map(|chat| chat.reply_entry_id.clone().unwrap())
                .collect();
            assert_eq!(storage.read_replies(entries).unwrap(), ["entry-a-1-9"]);
            for chat in chats {
                let record = storage.read_conversation(&chat.id).unwrap().unwrap();
                assert_eq!(record.messages[0]["content"], "Plan a garden");
                assert_eq!(
                    record.messages[2]["content"][0]["text"],
                    if chat.id == "planning" { own } else { other }
                );
                assert_eq!(
                    record.runtime.unwrap().runs.last().unwrap().state,
                    "completed"
                );
            }
        }
        readers[1]
            .mark_reply_read("planning", "entry-a-2-9")
            .unwrap();
        checkpoint_archive(&peer, &other);
        let (result, (fourth, receipts)) = tokio::join!(run(1, &mut receiver, true), async {
            s.identify(&mut tls).await;
            send_publication_log(&mut tls, &s, &[&second, &third]).await;
            retained(&mut tls, s.scope, &merge, false).await;
            accept_update(&mut tls, &s, &third).await
        });
        assert!(matches!(result.unwrap(), Exchange::Published));
        drop(receiver);
        let mut returning = TestPoll::default();
        for first_check in [true, false] {
            let (result, ()) = tokio::join!(run(0, &mut returning, false), async {
                s.identify(&mut tls).await;
                send_publication_log(&mut tls, &s, &[&second, &third, &fourth]).await;
                let mut missing = merge[..merge.len() - 1].to_vec();
                missing.extend(receipts.clone());
                retained(&mut tls, s.scope, &missing, first_check).await;
            });
            if first_check {
                assert!(matches!(result.unwrap(), Exchange::ReadsIntegrated));
                checkpoint_archive(&source, &root);
            } else {
                assert!(matches!(result.unwrap(), Exchange::Unchanged));
            }
        }
        let reopened = Storage::open(&root, "reader").unwrap();
        let both = vec!["entry-a-1-9".to_string(), "entry-a-2-9".to_string()];
        assert_eq!(reopened.read_replies(both.clone()).unwrap(), both);
        tls.stop().await;
        return;
    }
    let Some((local, remote)) = revisions else {
        assert!(matches!(result.unwrap(), Exchange::Resolved(_)));
        fs::remove_dir_all(source.data.path().join("sync-ciphertext-cache-v1")).unwrap();
        let (result, _) = tokio::join!(run(0, &mut review, true), async {
            s.identify(&mut tls).await;
            s.send_log(&mut tls, Some(&second)).await;
            retained(&mut tls, s.scope, &divergent, false).await;
            accept_update(&mut tls, &s, &second).await
        });
        assert!(matches!(result.unwrap(), Exchange::Published));
        tls.stop().await;
        for name in ["local.md", "peer.md"] {
            assert_eq!(fs::read_to_string(root.join(name)).unwrap(), name);
        }
        return;
    };
    let Exchange::Reconcile(offer) = result.unwrap() else {
        panic!("expected source review")
    };
    review.choose_source(&offer, keep_local);
    drop(offer);
    assert_eq!(sources::head(&root, "sample").unwrap(), local);
    let (result, ()) = tokio::join!(run(0, &mut review, false), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, Some(&second)).await;
        retained(&mut tls, s.scope, &divergent, true).await;
    });
    assert!(matches!(result.unwrap(), Exchange::PluginIntegrated { id } if id == "sample"));
    let selected = sources::head(&root, "sample").unwrap();
    if keep_local {
        assert_ne!(selected, local);
        assert_ne!(selected, remote);
        assert_eq!(
            sources::read(&root, "sample", "SKILL.md").unwrap().text,
            "Local instructions"
        );
    } else {
        assert_eq!(selected, remote);
    }
    assert!(matches!(
        run(0, &mut review, false).await,
        Err(ExchangeError::Apply(_))
    ));
    drop(review);

    let mut resumed = TestPoll::default();
    let (result, (third, merge)) = tokio::join!(run(0, &mut resumed, true), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, Some(&second)).await;
        retained(&mut tls, s.scope, &divergent, true).await;
        accept_update(&mut tls, &s, &second).await
    });
    assert!(matches!(result.unwrap(), Exchange::Published));
    let mut receiver = TestPoll::default();
    let (result, ()) = tokio::join!(run(1, &mut receiver, false), async {
        s.identify(&mut tls).await;
        send_publication_log(&mut tls, &s, &[&second, &third]).await;
        let mut missing = divergent[..divergent.len() - 1].to_vec();
        missing.extend(merge);
        retained(&mut tls, s.scope, &missing, true).await;
    });
    let result = result.unwrap();
    if keep_local {
        assert!(matches!(result, Exchange::PluginIntegrated { id } if id == "sample"));
    } else {
        assert!(matches!(result, Exchange::Unchanged));
    }
    tls.stop().await;
    for path in [&root, &other] {
        assert_eq!(sources::head(path, "sample").unwrap(), selected);
        assert_eq!(
            sources::revision(path, "sample", "SKILL.md", &local.revision).unwrap(),
            b"Local instructions"
        );
        assert_eq!(
            sources::revision(path, "sample", "SKILL.md", &remote.revision).unwrap(),
            b"Peer instructions"
        );
        assert!(!runtime::list(path).unwrap().plugins[0].enabled);
    }
}
