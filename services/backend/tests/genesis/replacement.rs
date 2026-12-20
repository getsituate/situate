use super::*;

fn request(log: &VerifiedLog, operation: u8) -> (RecoveryReplacementRequest, RecoveryKey) {
    request_as(
        log,
        operation,
        log.creator().device,
        &Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap(),
    )
}

fn request_as(
    log: &VerifiedLog,
    operation: u8,
    actor: UuidV4,
    signer: &Ed25519KeyPair,
) -> (RecoveryReplacementRequest, RecoveryKey) {
    let (key, envelope) = create_recovery(
        log.scope(),
        log.record().epoch,
        NonZeroU64::new(log.record().generation.get() + 1).unwrap(),
        &[3; 32],
        &log.creator().signing_key,
    )
    .unwrap();
    let (counter, previous) = log.tip();
    let entry = EntryBody {
        actor,
        operation: [operation; 32],
        transition: Transition::RecoveryReplacement {
            counter: NonZeroU64::new(counter + 1).unwrap(),
            previous,
            record_hash: envelope.record.hash(log.scope()),
        },
    }
    .sign(log.scope(), signer)
    .unwrap();
    (
        RecoveryReplacementRequest::submit(*log.scope(), entry, attach(&envelope)).unwrap(),
        key,
    )
}

#[test]
fn recovery_pages_recheck_publication_evidence_behind_later_replacements() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let candidate = sign_in(&db, &mut store, &support::fresh_device());
    let (_, keys) = recipient(&candidate, 8);
    let (copy, _, original) = CopyFixture::with_recovery(&mut store, &owner, 1);
    let scope = copy.scope;
    let Transition::Genesis { creator, .. } = copy.genesis.body().transition else {
        unreachable!()
    };
    let mut log =
        VerifiedLog::from_genesis(scope, creator.signing_key, &copy.genesis, original.record)
            .unwrap();
    let first = publish(&copy, &mut store, &owner);
    log.replay(&first).unwrap();
    let replace = |store: &mut Store, log: &mut VerifiedLog, operation| {
        let (replacement, _) = request(log, operation);
        let (entry, attachment) = replacement.submission().unwrap();
        assert_eq!(
            store.replace_v1_recovery(&owner, &replacement).unwrap(),
            EntryReceipt::Committed {
                entry_hash: entry.hash(&scope)
            }
        );
        log.replay_item(entry, Some(attachment.record)).unwrap();
    };
    replace(&mut store, &mut log, 2);
    let revision = [3; 32];
    let manifest = seal(
        &scope,
        NonZeroU64::MIN,
        &[3; 32],
        revision,
        UnitPosition::Manifest,
        b"next",
    )
    .unwrap();
    copy.stage(&mut store, &owner, &manifest);
    let second = copy.sign(EntryBody {
        actor: creator.device,
        operation: [3; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::new(3).unwrap(),
            previous: log.tip().1,
            head: Head::new(
                revision,
                manifest.reference,
                vec![copy.payload.reference],
                Some([1; 20]),
                [2; 20],
            )
            .unwrap(),
        },
    });
    assert_eq!(
        store.publish_v1(&owner, scope, &second).unwrap(),
        Committed(second.hash(&scope))
    );
    log.replay(&second).unwrap();
    replace(&mut store, &mut log, 4);
    replace(&mut store, &mut log, 5);
    let opening = store
        .open_v1_recovery(&candidate, scope, keys.record())
        .unwrap();
    let poll = |store: &mut Store| {
        store.read_v1_recovery_log(
            &candidate,
            scope,
            opening.challenge.id,
            Some(log.tip().1),
            1,
        )
    };
    assert!(poll(&mut store).unwrap().entries.is_empty());
    let mut pg = connect(db.url());
    for counter in 1_i64..=5 {
        let hash: Vec<u8> = pg
            .query_one(
                "SELECT entry_hash FROM workspace_log WHERE counter = $1",
                &[&counter],
            )
            .unwrap()
            .get(0);
        pg.execute(
            "UPDATE workspace_log SET entry_hash = $2 WHERE counter = $1",
            &[&counter, &[0u8; 32].as_slice()],
        )
        .unwrap();
        assert!(
            matches!(poll(&mut store), Err(Error::CorruptData)),
            "counter {counter}"
        );
        pg.execute(
            "UPDATE workspace_log SET entry_hash = $2 WHERE counter = $1",
            &[&counter, &hash],
        )
        .unwrap();
    }
    let page = store
        .read_v1_recovery_log(
            &candidate,
            scope,
            opening.challenge.id,
            Some(first.hash(&scope)),
            2,
        )
        .unwrap();
    assert_eq!(page.tip.hash, log.tip().1);
    assert_eq!(page.entries[1], (second, None));
    pg.execute(
        "DELETE FROM encrypted_objects WHERE id = $1",
        &[&copy.manifest.reference.id.as_slice()],
    )
    .unwrap();
    assert!(matches!(
        store.open_v1_recovery(&candidate, scope, keys.record()),
        Err(Error::CorruptData)
    ));
}

#[test]
fn full_stale_replacement_receipts_do_not_block_committed_transitions() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let (copy, _, original) = CopyFixture::with_recovery(&mut store, &owner, 1);
    let first = publish(&copy, &mut store, &owner);
    let Transition::Genesis { creator, .. } = copy.genesis.body().transition else {
        unreachable!()
    };
    let mut log = VerifiedLog::from_genesis(
        copy.scope,
        creator.signing_key,
        &copy.genesis,
        original.record,
    )
    .unwrap();
    log.replay(&first).unwrap();
    let (earlier, _) = request(&log, 90);
    let (stale, _) = request(&log, 91);
    let (excess, _) = request(&log, 92);
    store.replace_v1_recovery(&owner, &earlier).unwrap();
    let (entry, attachment) = earlier.submission().unwrap();
    log.replay_item(entry, Some(attachment.record)).unwrap();

    let mut pg = connect(db.url());
    pg.execute(
        "INSERT INTO operation_receipts (copy_id, device_id, action, rejection, operation, input_digest, recorded_at)
         SELECT copy_id, creator_id, 'replace', 0, decode(lpad(to_hex(n), 64, '0'), 'hex'), decode(repeat('00', 32), 'hex'),
                (SELECT clock_floor FROM service_state WHERE id = 1)
           FROM workspaces CROSS JOIN generate_series(1, 8253) n", &[],
    ).unwrap();
    let stale_outcome = EntryReceipt::Rejected(ReservationRejection::StaleState);
    assert_eq!(
        store.replace_v1_recovery(&owner, &stale).unwrap(),
        stale_outcome
    );

    let (fresh, _) = request(&log, 93);
    let (entry, attachment) = fresh.submission().unwrap();
    let committed = store.replace_v1_recovery(&owner, &fresh).unwrap();
    assert_eq!(
        committed,
        EntryReceipt::Committed {
            entry_hash: entry.hash(&copy.scope)
        }
    );
    log.replay_item(entry, Some(attachment.record)).unwrap();
    let revision = [94; 32];
    let manifest = seal(
        &copy.scope,
        NonZeroU64::MIN,
        &[3; 32],
        revision,
        UnitPosition::Manifest,
        b"next inventory",
    )
    .unwrap();
    copy.stage(&mut store, &owner, &manifest);
    let following = copy.sign(EntryBody {
        actor: creator.device,
        operation: [95; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::new(4).unwrap(),
            previous: entry.hash(&copy.scope),
            head: Head::new(
                revision,
                manifest.reference,
                vec![copy.payload.reference],
                Some([1; 20]),
                [2; 20],
            )
            .unwrap(),
        },
    });
    assert_eq!(
        store.publish_v1(&owner, copy.scope, &following).unwrap(),
        Committed(following.hash(&copy.scope))
    );
    assert!(matches!(
        store.replace_v1_recovery(&owner, &excess),
        Err(Error::Capacity(_))
    ));
    let lookup = RecoveryReplacementRequest::read_receipt(copy.scope, excess.operation());
    assert_eq!(
        store
            .v1_recovery_replacement_receipt(&owner, &lookup)
            .unwrap(),
        EntryReceipt::NotRecorded
    );
    assert_eq!(
        store.replace_v1_recovery(&owner, &fresh).unwrap(),
        committed
    );
    assert_eq!(
        store.replace_v1_recovery(&owner, &stale).unwrap(),
        stale_outcome
    );
    let retained = pg
        .query_one(
            "SELECT count(*) FROM operation_receipts WHERE action = 'replace'",
            &[],
        )
        .unwrap();
    assert_eq!(retained.get::<_, i64>(0), 8_254);
}

#[test]
fn replacement_replay_and_exact_retry_survive_reopen_and_mixed_transitions() {
    let db = TestDatabase::new();
    let mut store = Store::open(db.url(), true).unwrap();
    let owner = support::register(&mut store, OWNER);
    let member = sign_in(&db, &mut store, &support::fresh_device());
    let candidate = sign_in(&db, &mut store, &support::fresh_device());
    let follower = sign_in(&db, &mut store, &support::fresh_device());
    let (member_signer, member_keys) = recipient(&member, 8);
    let (candidate_signer, candidate_keys) = recipient(&candidate, 9);
    let (_, follower_keys) = recipient(&follower, 10);
    let (copy, old_key, original) = CopyFixture::with_recovery(&mut store, &owner, 1);
    let scope = copy.scope;
    let Transition::Genesis { creator, .. } = copy.genesis.body().transition else {
        unreachable!()
    };
    let mut log =
        VerifiedLog::from_genesis(scope, creator.signing_key, &copy.genesis, original.record)
            .unwrap();
    let (unpublished, _) = request(&log, 32);
    assert!(matches!(
        store.replace_v1_recovery(&owner, &unpublished),
        Err(Error::Denied)
    ));
    let first = publish(&copy, &mut store, &owner);
    log.replay(&first).unwrap();
    let opened = store
        .open_v1_recovery(&member, scope, member_keys.record())
        .unwrap();
    let joined = admission_at(
        &log,
        &opened,
        &old_key,
        &member_signer,
        &member_keys,
        [11; 32],
    );
    store.admit_v1_recovery(&member, scope, &joined).unwrap();
    log.replay(&joined).unwrap();
    let previous_opening = store
        .open_v1_recovery(&candidate, scope, candidate_keys.record())
        .unwrap();
    let stale_admission = admission_at(
        &log,
        &previous_opening,
        &old_key,
        &candidate_signer,
        &candidate_keys,
        [12; 32],
    );
    let (winner, new_key) = request(&log, 40);
    let (loser, _) = request(&log, 41);
    let (changed, _) = request(&log, 40);
    let (entry, attachment) = winner.submission().unwrap();
    let committed = EntryReceipt::Committed {
        entry_hash: entry.hash(&scope),
    };
    let lookup = RecoveryReplacementRequest::read_receipt(scope, winner.operation());
    assert_eq!(
        store
            .v1_recovery_replacement_receipt(&owner, &lookup)
            .unwrap(),
        EntryReceipt::NotRecorded
    );
    let mut pg = connect(db.url());
    pg.batch_execute(
        "ALTER TABLE workspace_log ADD CONSTRAINT refuse_commit CHECK (counter IS NULL) NOT VALID",
    )
    .unwrap();
    assert!(matches!(
        store.replace_v1_recovery(&owner, &winner),
        Err(Error::Database(_))
    ));
    pg.batch_execute("ALTER TABLE workspace_log DROP CONSTRAINT refuse_commit")
        .unwrap();
    assert_eq!(
        store
            .open_v1_recovery(&candidate, scope, candidate_keys.record())
            .unwrap(),
        previous_opening
    );
    assert_eq!(
        store.replace_v1_recovery(&owner, &winner).unwrap(),
        committed
    );
    log.replay_item(entry, Some(attachment.record)).unwrap();
    let stale = EntryReceipt::Rejected(ReservationRejection::StaleState);
    assert_eq!(store.replace_v1_recovery(&owner, &loser).unwrap(), stale);
    assert!(matches!(
        store.replace_v1_recovery(&owner, &changed),
        Err(Error::Conflict)
    ));
    assert_eq!(
        store
            .admit_v1_recovery(&candidate, scope, &stale_admission)
            .unwrap(),
        EntryReceipt::Rejected(ReservationRejection::UnusableProof)
    );

    let opening = store
        .open_v1_recovery(&candidate, scope, candidate_keys.record())
        .unwrap();
    assert_eq!(opening.record, attachment.record);
    assert_ne!(opening.challenge.id, previous_opening.challenge.id);
    assert!(
        open_recovery(
            &scope,
            &old_key,
            attach(&RecoveryEnvelope {
                record: opening.record,
                ciphertext: opening.ciphertext
            })
        )
        .is_err()
    );
    let joined_after = admission_at(
        &log,
        &opening,
        &new_key,
        &candidate_signer,
        &candidate_keys,
        [12; 32],
    );
    store
        .admit_v1_recovery(&candidate, scope, &joined_after)
        .unwrap();
    log.replay(&joined_after).unwrap();
    let revision = [80; 32];
    let manifest = seal(
        &scope,
        NonZeroU64::MIN,
        &[3; 32],
        revision,
        UnitPosition::Manifest,
        b"next inventory",
    )
    .unwrap();
    let following = copy.sign(EntryBody {
        actor: creator.device,
        operation: [13; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::new(log.tip().0 + 1).unwrap(),
            previous: log.tip().1,
            head: Head::new(
                revision,
                manifest.reference,
                vec![copy.payload.reference],
                Some([1; 20]),
                [2; 20],
            )
            .unwrap(),
        },
    });
    copy.stage(&mut store, &owner, &manifest);
    store.publish_v1(&owner, scope, &following).unwrap();
    log.replay(&following).unwrap();
    let (latest, latest_key) = request_as(&log, 42, member_keys.record().device, &member_signer);
    let (latest_entry, latest_attachment) = latest.submission().unwrap();
    store.replace_v1_recovery(&member, &latest).unwrap();
    drop(store);
    let mut store = Store::open(db.url(), false).unwrap();
    assert_eq!(
        store.replace_v1_recovery(&owner, &winner).unwrap(),
        committed
    );
    assert_eq!(store.replace_v1_recovery(&owner, &loser).unwrap(), stale);
    assert_eq!(
        store
            .v1_recovery_replacement_receipt(&owner, &lookup)
            .unwrap(),
        committed
    );
    assert_eq!(
        store
            .v1_recovery_replacement_receipt(&member, &lookup)
            .unwrap(),
        EntryReceipt::NotRecorded
    );
    assert!(matches!(
        store.v1_recovery_replacement_receipt(&follower, &lookup),
        Err(Error::Denied)
    ));
    assert_eq!(
        store
            .install_v1_genesis(&owner, scope, &copy.genesis, attach(&original))
            .unwrap(),
        situate_backend::V1GenesisOutcome::Committed(copy.genesis.hash(&scope))
    );
    let final_opening = store
        .open_v1_recovery(&follower, scope, follower_keys.record())
        .unwrap();
    assert_eq!(final_opening.ciphertext, *latest_attachment.ciphertext);
    assert_eq!(
        *open_recovery(&scope, &latest_key, latest_attachment)
            .unwrap()
            .content_key,
        [3; 32]
    );
    let public = store.read_v1_member_log(&member, scope, None, 128).unwrap();
    assert_eq!(public.tip.hash, latest_entry.hash(&scope));
    assert_eq!(
        public.entries,
        vec![
            (copy.genesis, Some(original.record)),
            (first, None),
            (joined, None),
            (entry.clone(), Some(attachment.record)),
            (joined_after, None),
            (following, None),
            (latest_entry.clone(), Some(latest_attachment.record)),
        ]
    );
    let stored = pg
        .query_one("SELECT recovery_attachment, record FROM workspaces JOIN workspace_log USING (copy_id) WHERE counter = 0", &[])
        .unwrap();
    assert_eq!(stored.get::<_, &[u8]>(0), latest_attachment.encode());
    assert_eq!(stored.get::<_, &[u8]>(1), original.record.encode());
    store.sign_out(&owner).unwrap();
    assert!(matches!(
        store.replace_v1_recovery(&owner, &winner),
        Err(Error::Denied)
    ));
    assert!(matches!(
        store.v1_recovery_replacement_receipt(&owner, &lookup),
        Err(Error::Denied)
    ));
    pg.execute(
        "UPDATE workspaces SET recovery_attachment = $1",
        &[&attachment.encode()],
    )
    .unwrap();
    assert!(matches!(
        store.read_v1_member_log(&member, scope, None, 128),
        Err(Error::CorruptData)
    ));
}
