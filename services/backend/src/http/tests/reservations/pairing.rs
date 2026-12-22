use std::time::Instant;

use situate_sync_protocol::{
    PairingAction as Action, PairingCancellationReceipt, PairingContext, PairingLogRequest,
    PairingPhase as Phase, PairingRequest, PairingResponse as Reply, PairingRole,
    PairingTranscript, PairingValue as Value, PairingView, RestartReceipt, RestartRequest,
    SessionIdentity, VerifiedLog,
    pairing_envelope::{
        LocalPairingConfirmation, PairingEpochKey, open_pairing_candidate, seal_pairing_envelope,
        sign_pairing_confirmation,
    },
};

use super::*;

const CONTENT_KEY: [u8; 32] = [6; 32];
const APPROVER_HPKE: [u8; 32] = [3; 32];
const RECIPIENT_HPKE: [u8; 32] = [4; 32];

struct CopyFixture {
    app: Router,
    owner: String,
    candidate: String,
    outsider: String,
    owner_identity: SessionIdentity,
    scope: Scope,
    approver: Ed25519KeyPair,
    recipient: Ed25519KeyPair,
    recipient_record: DeviceRecord,
    first: SignedEntry,
    manifest: UnitRef,
}

impl CopyFixture {
    async fn publish(state: &AccountState<Inbox>, url: &str) -> Self {
        let app = local_router(state.clone());
        let owner = sign_in(&app, state, EMAIL, 1).await;
        end_email_cooldown(state, url, EMAIL).await;
        let candidate = sign_in(&app, state, EMAIL, 2).await;
        let outsider = sign_in(&app, state, "outsider@example.test", 3).await;
        let service = state.lock().await.store.v1_service_namespace();
        let identify = ReservationRequest::Identify { service };
        let ReservationResponse::Identity(owner_identity) = reply(&app, &owner, identify).await
        else {
            panic!()
        };
        let ReservationResponse::Identity(receiver) = reply(&app, &candidate, identify).await
        else {
            panic!()
        };
        assert_eq!(owner_identity.account, receiver.account);
        let ReservationResponse::Receipt(ReservationReceipt::Committed { copy }) = reply(
            &app,
            &owner,
            ReservationRequest::Reserve {
                scope: AccountScope {
                    service,
                    account: owner_identity.account,
                },
                operation: [1; 32],
            },
        )
        .await
        else {
            panic!()
        };
        let scope = Scope {
            service,
            account: owner_identity.account,
            copy,
        };
        let approver = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
        let recipient = Ed25519KeyPair::from_seed_unchecked(&[8; 32]).unwrap();
        let creator = LocalRecoveryRecipient::from_local_keys(
            owner_identity.device,
            &approver,
            &APPROVER_HPKE,
        )
        .unwrap()
        .record();
        let recipient_record =
            LocalRecoveryRecipient::from_local_keys(receiver.device, &recipient, &RECIPIENT_HPKE)
                .unwrap()
                .record();
        let (_, sealed) = create_recovery(
            &scope,
            NonZeroU64::MIN,
            NonZeroU64::MIN,
            &CONTENT_KEY,
            &creator.signing_key,
        )
        .unwrap();
        let genesis = EntryBody {
            actor: creator.device,
            operation: [2; 32],
            transition: Transition::Genesis {
                creator,
                record_hash: sealed.record.hash(&scope),
                restart: None,
            },
        }
        .sign(&scope, &approver)
        .unwrap();
        let attachment = GenesisAttachment {
            record: sealed.record,
            ciphertext: &sealed.ciphertext,
        };
        let submitted = GenesisRequest::Submit(Box::new(
            GenesisSubmission::new(scope, genesis.clone(), attachment).unwrap(),
        ));
        assert!(matches!(
            genesis_reply(&app, &owner, &submitted).await,
            EntryReceipt::Committed { .. }
        ));
        let revision = [3; 32];
        let unit = seal(
            &scope,
            NonZeroU64::MIN,
            &CONTENT_KEY,
            revision,
            UnitPosition::Manifest,
            b"inventory",
        )
        .unwrap();
        let put = StagedUnitRequest::Put {
            scope,
            id: unit.reference.id,
            bytes: &unit.bytes,
        };
        let response = call_records(&app, Some(&owner), CBOR, put.encode().unwrap()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let manifest = unit.reference;
        let first = EntryBody {
            actor: creator.device,
            operation: [3; 32],
            transition: Transition::Publication {
                counter: NonZeroU64::MIN,
                previous: genesis.hash(&scope),
                head: Head::new(revision, manifest, vec![], None, [1; 20]).unwrap(),
            },
        }
        .sign(&scope, &approver)
        .unwrap();
        let req = PublicationRequest::publish(scope, first.clone()).unwrap();
        assert_eq!(
            publication_reply(&app, &owner, &req).await,
            EntryReceipt::Committed {
                entry_hash: first.hash(&scope)
            }
        );
        Self {
            app,
            owner,
            candidate,
            outsider,
            owner_identity,
            scope,
            approver,
            recipient,
            recipient_record,
            first,
            manifest,
        }
    }

    fn access(&self) -> RetainedUnitRequest {
        RetainedUnitRequest {
            scope: self.scope,
            id: self.manifest.id,
        }
    }

    fn open_request(&self) -> Action {
        Action::Open {
            approver: self.owner_identity.device,
            recipient: self.recipient_record,
        }
    }

    async fn open(&self) -> PairingView {
        let Reply::Opened(context) =
            pairing_reply(&self.app, &self.candidate, self.scope, self.open_request()).await
        else {
            panic!()
        };
        PairingView {
            scope: self.scope,
            context,
        }
    }

    async fn candidate_log(&self, view: &PairingView) -> RecoveryLogPage {
        let request = PairingLogRequest::new(self.scope, None, 128, view.context.attempt).unwrap();
        let response = call_records(&self.app, Some(&self.candidate), CBOR, request.encode()).await;
        assert_eq!(response.status(), StatusCode::OK);
        request
            .decode_page(
                view,
                &to_bytes(response.into_body(), MAX_RECOVERY_LOG_BYTES)
                    .await
                    .unwrap(),
            )
            .unwrap()
    }

    async fn prepare_admission(&self, view: PairingView) -> (SignedEntry, Action) {
        let mut transcript = PairingTranscript::new(view).unwrap();
        let salts = [[14; 32], [15; 32]];
        for (role, session, phase, actor) in [
            (
                PairingRole::Approver,
                &self.owner,
                Phase::ApproverCommitment,
                view.context.approver.device,
            ),
            (
                PairingRole::Recipient,
                &self.candidate,
                Phase::RecipientCommitment,
                view.context.recipient.device,
            ),
        ] {
            let commitment = view.salt_commitment(role, &salts[role as usize]);
            let action = write_phase(view.context, phase, Value::Commitment(commitment));
            assert_eq!(
                pairing_reply(&self.app, session, self.scope, action.clone()).await,
                Reply::Written
            );
            assert_eq!(
                pairing_reply(&self.app, session, self.scope, action).await,
                Reply::Written
            );
            transcript
                .record_commitment(&view, role, actor, commitment)
                .unwrap();
        }
        for (role, session, phase, actor) in [
            (
                PairingRole::Approver,
                &self.owner,
                Phase::ApproverSalt,
                view.context.approver.device,
            ),
            (
                PairingRole::Recipient,
                &self.candidate,
                Phase::RecipientSalt,
                view.context.recipient.device,
            ),
        ] {
            let salt = salts[role as usize];
            assert_eq!(
                pairing_reply(
                    &self.app,
                    session,
                    self.scope,
                    write_phase(view.context, phase, Value::Salt(salt))
                )
                .await,
                Reply::Written
            );
            transcript.record_opening(&view, role, actor, salt).unwrap();
        }
        let comparison = transcript.comparison().unwrap();
        let confirmation = sign_pairing_confirmation(&comparison, &self.recipient).unwrap();
        assert_eq!(
            pairing_reply(
                &self.app,
                &self.candidate,
                self.scope,
                write_phase(
                    view.context,
                    Phase::Confirmation,
                    Value::Confirmation(confirmation)
                )
            )
            .await,
            Reply::Written
        );
        let page = self.candidate_log(&view).await;
        let approver_log = page
            .verify_complete(self.scope, view.context.approver.signing_key, None)
            .unwrap();
        let local =
            LocalPairingConfirmation::record_after_user_comparison(&comparison, Instant::now())
                .unwrap();
        let envelope = seal_pairing_envelope(
            &comparison,
            local,
            confirmation,
            &approver_log,
            &self.approver,
            &APPROVER_HPKE,
            PairingEpochKey {
                scope: &view.scope,
                epoch: view.context.epoch,
                content_key: &CONTENT_KEY,
            },
        )
        .unwrap();
        assert_eq!(
            pairing_reply(
                &self.app,
                &self.owner,
                self.scope,
                write_phase(view.context, Phase::Grant, Value::Grant(Box::new(envelope)))
            )
            .await,
            Reply::Written
        );
        let read = Action::Read {
            attempt: view.context.attempt,
            phase: Phase::Grant,
        };
        let Reply::Phase(Some(Value::Grant(envelope))) =
            pairing_reply(&self.app, &self.candidate, self.scope, read.clone()).await
        else {
            panic!()
        };
        let opened =
            open_pairing_candidate(&comparison, &confirmation, &RECIPIENT_HPKE, &envelope).unwrap();
        assert_eq!(*opened.content_key, CONTENT_KEY);
        let verified = page
            .verify_complete(self.scope, opened.genesis_signing_key, None)
            .unwrap();
        let admission = opened
            .sign_admission(&verified, [0x55; 32], &self.recipient)
            .unwrap();
        (admission, read)
    }

    async fn refuse_unit(&self) {
        empty(
            call_records(
                &self.app,
                Some(&self.candidate),
                CBOR,
                self.access().encode(),
            )
            .await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let inspect = StagedUnitRequest::Inspect {
            scope: self.scope,
            id: self.manifest.id,
        };
        empty(
            call_records(
                &self.app,
                Some(&self.candidate),
                CBOR,
                inspect.encode().unwrap(),
            )
            .await,
            StatusCode::FORBIDDEN,
        )
        .await;
    }

    async fn advance_after(&self, previous: &SignedEntry) -> SignedEntry {
        let base = match &previous.body().transition {
            Transition::Publication { head, .. } => head.git_target(),
            Transition::PairingAdmission { .. } => [1; 20],
            _ => panic!("unexpected predecessor"),
        };
        let counter = previous.body().counter() + 1;
        let revision = previous.hash(&self.scope);
        let unit = seal(
            &self.scope,
            NonZeroU64::MIN,
            &CONTENT_KEY,
            revision,
            UnitPosition::Manifest,
            b"a later inventory",
        )
        .unwrap();
        let put = StagedUnitRequest::Put {
            scope: self.scope,
            id: unit.reference.id,
            bytes: &unit.bytes,
        };
        assert_eq!(
            call_records(&self.app, Some(&self.owner), CBOR, put.encode().unwrap())
                .await
                .status(),
            StatusCode::OK
        );
        let entry = EntryBody {
            actor: self.owner_identity.device,
            operation: revision,
            transition: Transition::Publication {
                counter: counter.try_into().unwrap(),
                previous: previous.hash(&self.scope),
                head: Head::new(
                    revision,
                    unit.reference,
                    vec![],
                    Some(base),
                    revision[..20].try_into().unwrap(),
                )
                .unwrap(),
            },
        }
        .sign(&self.scope, &self.approver)
        .unwrap();
        let req = PublicationRequest::publish(self.scope, entry.clone()).unwrap();
        assert_eq!(
            publication_reply(&self.app, &self.owner, &req).await,
            EntryReceipt::Committed {
                entry_hash: entry.hash(&self.scope)
            }
        );
        entry
    }
}

pub(super) fn write_phase(context: PairingContext, phase: Phase, value: Value) -> Action {
    Action::Write {
        attempt: context.attempt,
        phase,
        value,
    }
}

pub(super) async fn pairing_call(
    app: &Router,
    caller: &str,
    scope: Scope,
    action: Action,
) -> Response {
    let input = PairingRequest { scope, action };
    call_records(app, Some(caller), CBOR, input.encode().unwrap()).await
}

pub(super) async fn pairing_reply(
    app: &Router,
    caller: &str,
    scope: Scope,
    action: Action,
) -> Reply {
    let input = PairingRequest { scope, action };
    let response = call_records(app, Some(caller), CBOR, input.encode().unwrap()).await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "action {}",
        input.action_number()
    );
    input
        .decode_response(&to_bytes(response.into_body(), 48 * 1024).await.unwrap())
        .unwrap()
}

async fn reopen(state: &AccountState<Inbox>, url: &str) {
    let url = url.to_owned();
    blocking(state.clone(), move |account| {
        account.store = Store::open(&url, false).unwrap();
        Ok(())
    })
    .await
    .unwrap();
}

#[test]
fn analytics_counts_new_account_copy_and_pairing_outcomes_but_not_replays() {
    use situate_backend::AnalyticsEvent::*;
    for stale in [false, true] {
        fixture_with_limits(Limits::default(), async |state, url| {
            let (sender, mut events) = tokio::sync::mpsc::channel(16);
            state.lock().await.store.set_analytics(sender);
            let copy = CopyFixture::publish(&state, url).await;
            let replay = PublicationRequest::publish(copy.scope, copy.first.clone()).unwrap();
            let receipt = PublicationRequest::read_receipt(copy.scope, replay.operation());
            for request in [replay, receipt] {
                assert!(matches!(
                    publication_reply(&copy.app, &copy.owner, &request).await,
                    EntryReceipt::Committed { .. }
                ));
            }
            // The owner and candidate share an account; the outsider has a separate one.
            for expected in [AccountCreated, AccountCreated, CopyPublished] {
                assert_eq!(events.try_recv().unwrap(), expected);
            }

            let (entry, _) = copy.prepare_admission(copy.open().await).await;
            if stale {
                copy.advance_after(&copy.first).await;
            }
            let admit = Action::Admit(Box::new(entry.clone()));
            let lookup = Action::AdmissionReceipt {
                operation: entry.body().operation,
            };
            for action in [admit.clone(), admit, lookup] {
                let reply = pairing_reply(&copy.app, &copy.candidate, copy.scope, action).await;
                let expected = if stale {
                    EntryReceipt::Rejected(ReservationRejection::StaleState)
                } else {
                    EntryReceipt::Committed {
                        entry_hash: entry.hash(&copy.scope),
                    }
                };
                assert_eq!(reply, Reply::Admission(expected));
            }
            let expected = if stale {
                PairingRejected(ReservationRejection::StaleState)
            } else {
                DeviceAdmitted
            };
            assert_eq!(events.try_recv().unwrap(), expected);
            assert!(events.is_empty());
        });
    }
}

#[test]
fn events_wake_only_current_peers_for_a_newly_committed_publication() {
    use futures_util::{FutureExt, StreamExt};
    fixture_with_limits(Limits::default(), async |state, url| {
        let copy = CopyFixture::publish(&state, url).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let unpaired = sign_in(&copy.app, &state, EMAIL, 4).await;
        let mut publisher = events::listen(&copy.app, &copy.owner).await;
        let mut peer = events::listen(&copy.app, &copy.candidate).await;
        let mut stranger = events::listen(&copy.app, &copy.outsider).await;
        let mut account_only = events::listen(&copy.app, &unpaired).await;

        let (admission, _) = copy.prepare_admission(copy.open().await).await;
        let reply = pairing_reply(
            &copy.app,
            &copy.candidate,
            copy.scope,
            Action::Admit(Box::new(admission.clone())),
        )
        .await;
        assert!(matches!(
            reply,
            Reply::Admission(EntryReceipt::Committed { .. })
        ));
        assert!(peer.next().now_or_never().is_none());

        let entry = copy.advance_after(&admission).await;
        events::frame(&mut peer, b"event: changed\ndata: 1\n\n");
        let replay = PublicationRequest::publish(copy.scope, entry.clone()).unwrap();
        let receipt = PublicationRequest::read_receipt(copy.scope, replay.operation());
        for request in [replay, receipt] {
            assert!(matches!(
                publication_reply(&copy.app, &copy.owner, &request).await,
                EntryReceipt::Committed { .. }
            ));
        }
        let mut stale = entry.body().clone();
        stale.operation = [0x67; 32];
        let request = PublicationRequest::publish(
            copy.scope,
            stale.sign(&copy.scope, &copy.approver).unwrap(),
        )
        .unwrap();
        assert_eq!(
            publication_reply(&copy.app, &copy.owner, &request).await,
            EntryReceipt::Rejected(ReservationRejection::StaleState)
        );
        for listener in [&mut publisher, &mut peer, &mut stranger, &mut account_only] {
            assert!(listener.next().now_or_never().is_none());
        }

        // Replace the session outside the HTTP hooks to exercise the publication-time check.
        let device = uuid::Uuid::from_bytes(*copy.recipient_record.device.as_bytes()).to_string();
        let url = url.to_owned();
        tokio::task::spawn_blocking(move || {
            assert_eq!(
                fixture_database::connect(&url)
                    .execute(
                        "UPDATE sessions SET digest = $1 WHERE device_id = $2",
                        &[&&[0x76u8; 32][..], &device],
                    )
                    .unwrap(),
                1
            );
        })
        .await
        .unwrap();
        copy.advance_after(&entry).await;
        events::closed(&mut peer);
    });
}

#[test]
fn pairing_routes_keep_payload_private_until_exact_recipient_proof_commits() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let copy = CopyFixture::publish(&state, url).await;
        let view = copy.open().await;
        assert_eq!(copy.open().await, view);
        assert_eq!(view.context.pin, copy.first.hash(&copy.scope));
        let joined = copy.candidate_log(&view).await;
        assert_eq!(joined.entries.len(), 2);
        assert!(joined.entries[0].1.is_some() && joined.entries[1].1.is_none());
        let inbox = Action::Inbox {
            after: None,
            limit: 128,
        };
        assert_eq!(
            pairing_reply(&copy.app, &copy.owner, copy.scope, inbox.clone()).await,
            Reply::Inbox(vec![view.context])
        );
        for caller in [&copy.candidate, &copy.outsider] {
            empty(
                pairing_call(&copy.app, caller, copy.scope, inbox.clone()).await,
                StatusCode::FORBIDDEN,
            )
            .await;
        }
        let log = PairingLogRequest::new(copy.scope, None, 128, view.context.attempt).unwrap();
        for caller in [&copy.owner, &copy.outsider] {
            empty(
                call_records(&copy.app, Some(caller), CBOR, log.encode()).await,
                StatusCode::FORBIDDEN,
            )
            .await;
        }
        let salt = write_phase(view.context, Phase::ApproverSalt, Value::Salt([0; 32]));
        empty(
            pairing_call(&copy.app, &copy.candidate, copy.scope, salt.clone()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        empty(
            pairing_call(&copy.app, &copy.owner, copy.scope, salt).await,
            StatusCode::BAD_REQUEST,
        )
        .await;
        copy.refuse_unit().await;
        let (entry, read) = copy.prepare_admission(view).await;
        reopen(&state, url).await;
        copy.refuse_unit().await;
        for caller in [&copy.owner, &copy.outsider] {
            empty(
                pairing_call(&copy.app, caller, copy.scope, read.clone()).await,
                StatusCode::FORBIDDEN,
            )
            .await;
        }
        let mut body = entry.body().clone();
        let Transition::PairingAdmission { proof, .. } = &mut body.transition else {
            panic!()
        };
        proof.token[0] ^= 1;
        let bad = body.sign(&copy.scope, &copy.recipient).unwrap();
        empty(
            pairing_call(
                &copy.app,
                &copy.candidate,
                copy.scope,
                Action::Admit(Box::new(bad)),
            )
            .await,
            StatusCode::BAD_REQUEST,
        )
        .await;
        copy.refuse_unit().await;
        let lookup = Action::AdmissionReceipt {
            operation: entry.body().operation,
        };
        assert_eq!(
            pairing_reply(&copy.app, &copy.candidate, copy.scope, lookup.clone()).await,
            Reply::Admission(EntryReceipt::NotRecorded)
        );
        let reserve = RestartRequest::Reserve {
            scope: copy.scope,
            operation: [0x61; 32],
            old_tip: view.context.pin,
            cutover: [0x62; 32],
        };
        let response = call_records(&copy.app, Some(&copy.owner), CBOR, reserve.encode()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let RestartReceipt::Reserved { successor, .. } = reserve
            .decode_receipt(&to_bytes(response.into_body(), 256).await.unwrap())
            .unwrap()
        else {
            panic!()
        };
        let admit = Action::Admit(Box::new(entry.clone()));
        empty(
            pairing_call(&copy.app, &copy.owner, copy.scope, admit.clone()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let receipt = Reply::Admission(EntryReceipt::Committed {
            entry_hash: entry.hash(&copy.scope),
        });
        assert_eq!(
            pairing_reply(&copy.app, &copy.candidate, copy.scope, admit.clone()).await,
            receipt
        );
        reopen(&state, url).await;
        assert_eq!(
            pairing_reply(&copy.app, &copy.candidate, copy.scope, admit).await,
            receipt
        );
        assert_eq!(
            pairing_reply(&copy.app, &copy.candidate, copy.scope, lookup.clone()).await,
            receipt
        );
        assert_eq!(
            pairing_reply(&copy.app, &copy.owner, copy.scope, lookup).await,
            Reply::Admission(EntryReceipt::NotRecorded)
        );
        let mut changed = entry.body().clone();
        if let Transition::PairingAdmission { proof, .. } = &mut changed.transition {
            proof.token[0] ^= 1;
        }
        let changed = changed.sign(&copy.scope, &copy.recipient).unwrap();
        empty(
            pairing_call(
                &copy.app,
                &copy.candidate,
                copy.scope,
                Action::Admit(Box::new(changed.clone())),
            )
            .await,
            StatusCode::CONFLICT,
        )
        .await;
        assert_eq!(
            call_records(
                &copy.app,
                Some(&copy.candidate),
                CBOR,
                copy.access().encode()
            )
            .await
            .status(),
            StatusCode::OK
        );
        empty(
            pairing_call(&copy.app, &copy.candidate, copy.scope, read).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let member = RecoveryLogRequest::new(copy.scope, None, 128, None).unwrap();
        let response = call_records(&copy.app, Some(&copy.candidate), CBOR, member.encode()).await;
        let member_page = RecoveryLogPage::decode(
            member,
            &to_bytes(response.into_body(), MAX_RECOVERY_LOG_BYTES)
                .await
                .unwrap(),
            None,
        )
        .unwrap();
        let log: VerifiedLog = member_page
            .verify_complete(copy.scope, view.context.approver.signing_key, None)
            .unwrap();
        assert_eq!(log.tip(), (2, entry.hash(&copy.scope)));
        assert_eq!(
            log.device(copy.recipient_record.device),
            Some(&copy.recipient_record)
        );
        assert!(member_page.entries[2].1.is_none());

        // A stored hash matching the bytes does not make an invalid proof a grant.
        let hash = changed.hash(&copy.scope);
        let url = url.to_owned();
        blocking(state.clone(), move |_| {
            let mut db = fixture_database::connect(&url);
            assert!(
                db.query_one(
                    "SELECT cancelled FROM restarts WHERE successor_id = $1",
                    &[&uuid::Uuid::from_bytes(*successor.as_bytes()).to_string()],
                )
                .unwrap()
                .get::<_, bool>(0)
            );
            let count = db
                .execute(
                    "UPDATE workspace_log SET entry_hash = $1, entry = $2 WHERE kind = 'pair'",
                    &[&&hash[..], &changed.encode()],
                )
                .unwrap();
            assert_eq!(count, 1);
            Ok(())
        })
        .await
        .unwrap();
        empty(
            call_records(
                &copy.app,
                Some(&copy.candidate),
                CBOR,
                copy.access().encode(),
            )
            .await,
            StatusCode::INTERNAL_SERVER_ERROR,
        )
        .await;
    });
}

#[test]
fn pairing_attempts_do_not_survive_publication_conflict_cancellation_or_clock_rollback() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let copy = CopyFixture::publish(&state, url).await;
        let prior = copy.open().await;
        let (entry, read) = copy.prepare_admission(prior).await;
        let advanced = copy.advance_after(&copy.first).await;
        empty(
            pairing_call(&copy.app, &copy.candidate, copy.scope, read).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let log = PairingLogRequest::new(copy.scope, None, 128, prior.context.attempt).unwrap();
        empty(
            call_records(&copy.app, Some(&copy.candidate), CBOR, log.encode()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let receipt = Reply::Admission(EntryReceipt::Rejected(ReservationRejection::StaleState));
        assert_eq!(
            pairing_reply(
                &copy.app,
                &copy.candidate,
                copy.scope,
                Action::Admit(Box::new(entry.clone()))
            )
            .await,
            receipt
        );
        reopen(&state, url).await;
        assert_eq!(
            pairing_reply(
                &copy.app,
                &copy.candidate,
                copy.scope,
                Action::AdmissionReceipt {
                    operation: entry.body().operation
                }
            )
            .await,
            receipt
        );
        copy.refuse_unit().await;

        let poisoned = copy.open().await;
        assert_eq!(poisoned.context.pin, advanced.hash(&copy.scope));
        assert_ne!(poisoned.context.attempt, prior.context.attempt);
        let commitment = |byte| {
            write_phase(
                poisoned.context,
                Phase::ApproverCommitment,
                Value::Commitment([byte; 32]),
            )
        };
        assert_eq!(
            pairing_reply(&copy.app, &copy.owner, copy.scope, commitment(1)).await,
            Reply::Written
        );
        empty(
            pairing_call(&copy.app, &copy.owner, copy.scope, commitment(2)).await,
            StatusCode::CONFLICT,
        )
        .await;
        reopen(&state, url).await;
        empty(
            pairing_call(&copy.app, &copy.owner, copy.scope, commitment(1)).await,
            StatusCode::FORBIDDEN,
        )
        .await;

        let cancelled = copy.open().await;
        let operation = [0x45; 32];
        let cancel = Action::Cancel {
            operation,
            attempt: cancelled.context.attempt,
        };
        let expected = Reply::Cancellation(PairingCancellationReceipt::Committed);
        empty(
            pairing_call(&copy.app, &copy.outsider, copy.scope, cancel.clone()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        assert_eq!(
            pairing_reply(&copy.app, &copy.owner, copy.scope, cancel.clone()).await,
            expected
        );
        assert_eq!(
            pairing_reply(&copy.app, &copy.owner, copy.scope, cancel).await,
            expected
        );
        assert_eq!(
            pairing_reply(
                &copy.app,
                &copy.owner,
                copy.scope,
                Action::CancellationReceipt { operation }
            )
            .await,
            expected
        );
        assert_eq!(
            pairing_reply(
                &copy.app,
                &copy.candidate,
                copy.scope,
                Action::CancellationReceipt { operation }
            )
            .await,
            Reply::Cancellation(PairingCancellationReceipt::NotRecorded)
        );

        let rollback = copy.open().await;
        let commitment = write_phase(
            rollback.context,
            Phase::ApproverCommitment,
            Value::Commitment([5; 32]),
        );
        assert_eq!(
            pairing_reply(&copy.app, &copy.owner, copy.scope, commitment.clone()).await,
            Reply::Written
        );
        let adjust = |delta: i64| {
            let url = url.to_owned();
            blocking(state.clone(), move |_| {
                fixture_database::connect(&url).execute(
                    "UPDATE service_state SET clock_floor = floor(extract(epoch FROM clock_timestamp()))::bigint + $1",
                    &[&delta],
                ).unwrap();
                Ok(())
            })
        };
        adjust(1000).await.unwrap();
        empty(
            pairing_call(&copy.app, &copy.owner, copy.scope, commitment.clone()).await,
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await;
        adjust(0).await.unwrap();
        empty(
            pairing_call(&copy.app, &copy.owner, copy.scope, commitment).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let replacement = copy.open().await;
        assert_ne!(replacement.context.attempt, rollback.context.attempt);
        let phase = Phase::ApproverCommitment;
        assert_eq!(
            pairing_reply(
                &copy.app,
                &copy.owner,
                copy.scope,
                write_phase(replacement.context, phase, Value::Commitment([6; 32]))
            )
            .await,
            Reply::Written
        );
        let mut expired = replacement.context;
        expired.expires = 600;
        let db_url = url.to_owned();
        blocking(state.clone(), move |account| {
            let mut db = fixture_database::connect(&db_url);
            db.execute("UPDATE pairing_attempts SET expires_at = 600, context = $1 WHERE id = $2",
                &[&expired.encode(), &&expired.attempt[..]],
            ).unwrap();
            account.store.expire_pairing_batch().unwrap();
            let row = db.query_one(
                "SELECT context IS NULL, NOT EXISTS (SELECT 1 FROM pairing_messages p WHERE p.attempt_id = a.id)
                 FROM pairing_attempts a WHERE id = $1", &[&&expired.attempt[..]],
            ).unwrap();
            assert!(row.get::<_, bool>(0) && row.get::<_, bool>(1));
            Ok(())
        }).await.unwrap();
        empty(
            pairing_call(
                &copy.app,
                &copy.candidate,
                copy.scope,
                Action::Read {
                    attempt: expired.attempt,
                    phase,
                },
            )
            .await,
            StatusCode::FORBIDDEN,
        )
        .await;
        assert_ne!(copy.open().await.context.attempt, expired.attempt);
    });
}

#[test]
fn pairing_requires_signed_in_peers_but_sign_out_does_not_change_the_attempt() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let mut copy = CopyFixture::publish(&state, url).await;
        let view = copy.open().await;
        empty(
            sign_out_at(
                &copy.app,
                "/v1/account/sign-out",
                Some(&format!("Bearer {}", copy.candidate)),
            )
            .await,
            StatusCode::NO_CONTENT,
        )
        .await;
        let inbox = Action::Inbox {
            after: None,
            limit: 128,
        };
        assert_eq!(
            pairing_reply(&copy.app, &copy.owner, copy.scope, inbox).await,
            Reply::Inbox(vec![])
        );
        end_email_cooldown(&state, url, EMAIL).await;
        copy.candidate = sign_in(&copy.app, &state, EMAIL, 2).await;
        let (entry, _) = copy.prepare_admission(view).await;
        empty(
            sign_out_at(
                &copy.app,
                "/v1/account/sign-out",
                Some(&format!("Bearer {}", copy.owner)),
            )
            .await,
            StatusCode::NO_CONTENT,
        )
        .await;
        let expected = EntryReceipt::Committed {
            entry_hash: entry.hash(&copy.scope),
        };
        let admit = Action::Admit(Box::new(entry));
        for action in [copy.open_request(), admit.clone()] {
            empty(
                pairing_call(&copy.app, &copy.candidate, copy.scope, action).await,
                StatusCode::FORBIDDEN,
            )
            .await;
        }
        copy.refuse_unit().await;
        end_email_cooldown(&state, url, EMAIL).await;
        sign_in(&copy.app, &state, EMAIL, 1).await;
        assert_eq!(
            pairing_reply(&copy.app, &copy.candidate, copy.scope, admit).await,
            Reply::Admission(expected)
        );
    });
}

#[test]
fn expiry_at_admission_write_rolls_back_membership_and_keeps_the_clock_floor() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let copy = CopyFixture::publish(&state, url).await;
        let view = copy.open().await;
        let (entry, _) = copy.prepare_admission(view).await;
        let database = url.to_owned();
        blocking(state.clone(), move |_| {
            fixture_database::connect(&database)
                .batch_execute(
                    "CREATE SCHEMA admission_clock;
                 CREATE FUNCTION admission_clock.clock_timestamp() RETURNS timestamptz LANGUAGE sql
                   AS $$ SELECT to_timestamp(4102444800) $$;
                 CREATE FUNCTION advance_admission_clock() RETURNS trigger LANGUAGE plpgsql
                   AS $$ BEGIN
                     PERFORM set_config('search_path', 'admission_clock, pg_catalog, account, sync, public', true);
                     RETURN NEW;
                   END $$;
                 CREATE TRIGGER advance_admission_clock BEFORE INSERT ON workspace_log
                   FOR EACH ROW WHEN (NEW.kind = 'pair') EXECUTE FUNCTION advance_admission_clock()",
                )
                .unwrap();
            Ok(())
        })
        .await
        .unwrap();

        let expected =
            Reply::Admission(EntryReceipt::Rejected(ReservationRejection::UnusableProof));
        let lookup = Action::AdmissionReceipt {
            operation: entry.body().operation,
        };
        assert_eq!(
            pairing_reply(
                &copy.app,
                &copy.candidate,
                copy.scope,
                Action::Admit(Box::new(entry))
            )
            .await,
            expected
        );
        assert_eq!(
            pairing_reply(&copy.app, &copy.candidate, copy.scope, lookup).await,
            expected
        );
        copy.refuse_unit().await;
        let database = url.to_owned();
        blocking(state.clone(), move |_| {
            let row = fixture_database::connect(&database)
                .query_one(
                    "SELECT clock_floor, NOT EXISTS (SELECT 1 FROM workspace_log WHERE kind = 'pair'),
                        (SELECT context IS NULL FROM pairing_attempts WHERE id = $1),
                        NOT EXISTS (SELECT 1 FROM pairing_messages WHERE attempt_id = $1)
                 FROM service_state WHERE id = 1",
                    &[&view.context.attempt.as_slice()],
                )
                .unwrap();
            assert_eq!(row.get::<_, i64>(0), 4_102_444_800);
            assert!(row.get::<_, bool>(1));
            assert!(row.get::<_, bool>(2));
            assert!(row.get::<_, bool>(3));
            Ok(())
        })
        .await
        .unwrap();
    });
}
