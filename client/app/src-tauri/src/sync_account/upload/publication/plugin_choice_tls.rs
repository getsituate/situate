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

enum Fork {
    Files,
    LocalSource,
    IncomingSource,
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
    let peer = source.copy_with_edits(|_| ());
    let other = peer.root.path().canonicalize().unwrap();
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
    let edit = |path: &Path, text: &str| {
        let old = sources::read(path, "sample", "SKILL.md").unwrap();
        sources::write(path, "sample", "SKILL.md", text, Some(&old.revision)).unwrap();
        sources::snapshot(path, "sample").unwrap()
    };
    let revisions = if matches!(fork, Fork::Files) {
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
