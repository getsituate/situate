use super::*;
use situate_core::plugins::{runtime, sources};

async fn accept_update(
    tls: &mut TlsFixture,
    s: &Scenario,
    previous: &SignedEntry,
) -> (SignedEntry, Units) {
    let (submitted, uploaded) = receive_publication(tls, s.scope).await;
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
    let Transition::Publication { head: prior, .. } = &previous.body().transition else {
        panic!("expected prior publication")
    };
    assert_eq!(head.git_base(), Some(prior.git_target()));
    (entry.clone(), uploaded)
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn plugin_conflict_copy_preserves_both_branches_on_each_device() {
    exchange_fork(Fork::Source).await
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn plugin_conflict_copy_and_file_copy_converge_together() {
    exchange_fork(Fork::Mixed).await
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn plugin_conflict_copy_preserves_an_edit_against_deletion_on_each_device() {
    exchange_fork(Fork::Deletion).await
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
    Source,
    Mixed,
    Deletion,
}

async fn exchange_fork(fork: Fork) {
    let deleted = matches!(fork, Fork::Deletion);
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
        checkpoint_workspace(&source, &root);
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
        checkpoint_workspace(&source, &root);
    }
    if matches!(fork, Fork::Mixed) {
        let (_, files) = source.authorization.file_context();
        crate::files::test_editor_store(&files, |store| {
            store.create_text("Notes.md", "Original").unwrap();
        });
        checkpoint_workspace(&source, &root);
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
    let (first, original) = GitChain::new(&s).capture(&s, &source, 10);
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
            move |_| {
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
            checkpoint_workspace(&peer, &other);
            let checkpoint = start.elapsed();
            let mut writer = TestPoll::default();
            let ((), (next, uploaded)) = tokio::join!(
                async {
                    let result = run(1, &mut writer, true).await.unwrap();
                    assert!(
                        matches!(result, Exchange::Published),
                        "chat edit {index} did not publish"
                    );
                },
                async {
                    s.identify(&mut tls).await;
                    s.send_log(&mut tls, (index > 0).then_some(&previous)).await;
                    retained(&mut tls, s.scope, &units, true).await;
                    accept_update(&mut tls, &s, &previous).await
                }
            );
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
            checkpoint_workspace(device, path);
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
        if matches!(fork, Fork::Mixed) {
            for (device, text) in [(&source, "My plan"), (&peer, "Other plan")] {
                let (_, files) = device.authorization.file_context();
                crate::files::test_editor_store(&files, |store| {
                    let before = store.read_text("Garden.md").unwrap();
                    store.save("Garden.md", &before, text).unwrap();
                    if text == "My plan" {
                        store.delete_entry("Notes.md").unwrap();
                    } else {
                        let previous = store.read_text("Notes.md").unwrap();
                        store.save("Notes.md", &previous, "Saved edit").unwrap();
                    }
                });
            }
        }
        let local = if deleted {
            fs::remove_dir_all(root.join(".situate/plugins/sample")).unwrap();
            None
        } else {
            Some(edit(&root, "Local instructions"))
        };
        checkpoint_workspace(&source, &root);
        Some((local, edit(&other, "Peer instructions")))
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
        assert!(matches!(
            result.unwrap(),
            Exchange::ConversationForked { .. }
        ));
        checkpoint_workspace(&source, &root);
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
        checkpoint_workspace(&peer, &other);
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
        checkpoint_workspace(&peer, &other);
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
                checkpoint_workspace(&source, &root);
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
    let Exchange::PluginCopied { id: copy, copies } = result.unwrap() else {
        panic!("expected an automatic plugin copy")
    };
    assert!(copy.starts_with("sample-conflict-"));
    assert!(
        matches!(copies.as_slice(), [crate::sync_account::setup::exchange::PreservedChange::Plugin { name, copy: id }] if name == "Sample" && *id == copy)
    );
    checkpoint_workspace(&source, &root);
    let (result, ()) = tokio::join!(run(0, &mut review, false), async {
        s.identify(&mut tls).await;
        s.send_log(&mut tls, Some(&second)).await;
        retained(&mut tls, s.scope, &divergent, true).await;
    });
    if matches!(fork, Fork::Mixed) {
        assert!(matches!(result.unwrap(), Exchange::Resolved(copies) if copies.len()==2));
        checkpoint_workspace(&source, &root);
    } else {
        assert!(matches!(result.unwrap(), Exchange::Integrated));
    }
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
    for expected in [copy.as_str(), "sample"] {
        let (result, ()) = tokio::join!(run(1, &mut receiver, false), async {
            s.identify(&mut tls).await;
            send_publication_log(&mut tls, &s, &[&second, &third]).await;
            let mut missing = if expected == copy {
                divergent[..divergent.len() - 1].to_vec()
            } else {
                Vec::new()
            };
            missing.extend(merge.clone());
            retained(&mut tls, s.scope, &missing, true).await;
        });
        assert!(
            matches!(result.unwrap(), Exchange::PluginIntegrated { id } | Exchange::PluginCopied{id,..} if id == expected)
        );
        checkpoint_workspace(&peer, &other);
    }
    if matches!(fork, Fork::Mixed) {
        let (result, ()) = tokio::join!(run(1, &mut receiver, false), async {
            s.identify(&mut tls).await;
            send_publication_log(&mut tls, &s, &[&second, &third]).await;
            retained(&mut tls, s.scope, &merge, true).await;
        });
        assert!(matches!(
            result.unwrap(),
            Exchange::Resolved(_) | Exchange::Integrated
        ));
        for path in [&root, &other] {
            assert!(!path.join("Notes.md").exists());
            assert_eq!(
                fs::read_to_string(path.join("Notes (Conflict copy).md")).unwrap(),
                "Saved edit"
            );
            assert_eq!(
                fs::read_to_string(path.join("Garden.md")).unwrap(),
                "My plan"
            );
            assert_eq!(
                fs::read_to_string(path.join("Garden (Conflict copy).md")).unwrap(),
                "Other plan"
            );
        }
    }
    tls.stop().await;
    for path in [&root, &other] {
        if let Some(local) = &local {
            assert_eq!(sources::head(path, "sample").unwrap(), *local);
            assert_eq!(
                sources::read(path, "sample", "SKILL.md").unwrap().text,
                "Local instructions"
            );
        } else {
            assert!(!path.join(".situate/plugins/sample").exists());
        }
        assert_eq!(
            sources::read(path, &copy, "SKILL.md").unwrap().text,
            "Peer instructions"
        );
        assert_eq!(
            sources::revision(path, &copy, "SKILL.md", &remote.revision).unwrap(),
            b"Peer instructions"
        );
        let listing = runtime::list(path).unwrap();
        assert_eq!(listing.plugins.len(), if deleted { 1 } else { 2 });
        assert!(
            listing
                .plugins
                .iter()
                .all(|p| !p.enabled && p.error.is_none())
        );
    }
}
