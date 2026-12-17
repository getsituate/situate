use situate_sync_protocol::{
    PairingAction, PairingLogRequest, PairingPhase, PairingResponse, PairingValue,
};

use super::super::pairing::{pairing_call, pairing_reply, write_phase};
use super::*;
use situate_sync_protocol::{CopyCatalogPage, CopyCatalogRequest, CopyCatalogState};

async fn catalog(app: &Router, caller: &str, request: CopyCatalogRequest) -> CopyCatalogPage {
    let response = call_records(app, Some(caller), CBOR, request.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    CopyCatalogPage::decode(
        request,
        &to_bytes(response.into_body(), 128 * 1024).await.unwrap(),
    )
    .unwrap()
}

async fn restart_record(app: &Router, caller: &str, request: &RestartRequest) -> RestartReceipt {
    let response = call_records(app, Some(caller), CBOR, request.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    request
        .decode_receipt(&to_bytes(response.into_body(), 256).await.unwrap())
        .unwrap()
}

fn lookup(action: RestartAction, scope: Scope, operation: u8) -> RestartRequest {
    RestartRequest::ReadReceipt {
        scope,
        action,
        operation: [operation; 32],
    }
}

async fn reserve_and_verify(
    app: &Router,
    state: &AccountState<Inbox>,
    owner: &str,
    scope: Scope,
    actor: situate_sync_protocol::UuidV4,
    tip: [u8; 32],
    operation: u8,
) -> (
    RestartRequest,
    RestartTarget,
    situate_sync_protocol::VerificationDeadline,
    UnitRef,
) {
    let reserve = RestartRequest::Reserve {
        scope,
        operation: [operation; 32],
        old_tip: tip,
        cutover: [operation + 1; 32],
    };
    let reserved = restart_record(app, owner, &reserve).await;
    let RestartReceipt::Reserved { successor, expires } = reserved else {
        panic!("expected a successor reservation")
    };
    assert_eq!(
        restart_record(
            app,
            owner,
            &lookup(RestartAction::Reserve, scope, operation)
        )
        .await,
        reserved
    );
    assert_eq!(restart_record(app, owner, &reserve).await, reserved);
    let successor_scope = Scope {
        copy: successor,
        ..scope
    };
    let binding = RestartBinding {
        old_copy: scope.copy,
        old_tip: tip,
        cutover_operation: [operation + 1; 32],
    };
    let bearer = owner.to_owned();
    let (entry, manifest) = blocking(state.clone(), move |account| {
        let session = account.store.authenticate(&bearer).unwrap();
        let (entry, manifest, _) = install_and_stage(
            &mut account.store,
            &session,
            successor_scope,
            actor,
            Some(binding),
        );
        Ok((entry, manifest))
    })
    .await
    .unwrap();
    let target = RestartTarget {
        old_scope: scope,
        cutover: binding.cutover_operation,
        successor,
        first_entry_hash: entry.hash(&successor_scope),
    };
    let Reply::Issued(deadline) = verification(app, owner, &Request::Start(target)).await else {
        panic!()
    };
    assert!(deadline.expires <= expires);
    let (_, code) = state.lock().await.mail.delivery.take().unwrap();
    assert_eq!(
        verification(
            app,
            owner,
            &Request::Verify {
                scope,
                transaction: deadline.transaction,
                code: ManagementCode::from_bytes(code.as_bytes().try_into().unwrap()).unwrap(),
            }
        )
        .await,
        Reply::Checked
    );
    let request = RestartRequest::Cutover {
        scope,
        operation: binding.cutover_operation,
        old_tip: tip,
        successor,
        verification: deadline.transaction,
        entry: Box::new(entry),
    };
    (request, target, deadline, manifest)
}

async fn prepare_admission(
    app: &Router,
    candidate: &str,
    device: situate_sync_protocol::UuidV4,
    scope: Scope,
    key: &RecoveryKey,
) -> (OpenRecoveryRequest, RecoveryAdmissionRequest) {
    let signing = Ed25519KeyPair::from_seed_unchecked(&[0x35; 32]).unwrap();
    let local = LocalRecoveryRecipient::from_local_keys(device, &signing, &[0x59; 32]).unwrap();
    let open = OpenRecoveryRequest {
        scope,
        recipient: local.record(),
    };
    let response = call_records(app, Some(candidate), CBOR, open.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), MAX_RECOVERY_OPENING_BYTES)
        .await
        .unwrap();
    let opening = RecoveryOpening::decode(open, &bytes).unwrap();
    let now = std::time::Instant::now();
    let pages = RecoveryLogRequest::new(scope, None, 128, Some(opening.challenge.id)).unwrap();
    let response = call_records(app, Some(candidate), CBOR, pages.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), MAX_RECOVERY_LOG_BYTES)
        .await
        .unwrap();
    let page = RecoveryLogPage::decode(pages, &bytes, Some(opening.challenge.pin)).unwrap();
    let reopened = open_recovery(&scope, key, opening.attachment).unwrap();
    let log = page
        .verify_complete(scope, reopened.genesis_signing_key, None)
        .unwrap();
    let operation = [44; 32];
    let proof = ReceivedRecoveryChallenge::new(scope, opening.challenge, now)
        .sign_proof(&log, &local, key, opening.attachment, &operation, now)
        .unwrap();
    let entry = EntryBody {
        actor: device,
        operation,
        transition: Transition::RecoveryAdmission {
            counter: NonZeroU64::new(log.tip().0 + 1).unwrap(),
            previous: log.tip().1,
            recipient: local.record(),
            challenge: opening.challenge,
            proof,
        },
    }
    .sign(&scope, &signing)
    .unwrap();
    (open, RecoveryAdmissionRequest::admit(scope, entry).unwrap())
}

#[test]
fn returning_predecessor_member_gets_a_hint_but_no_successor_access() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let (scope, first, _, _) =
            super::super::management::published_copy(&state, &app, &owner, [1; 32]).await;
        empty(
            sign_out_at(
                &app,
                "/v1/account/sign-out",
                Some(&format!("Bearer {owner}")),
            )
            .await,
            StatusCode::NO_CONTENT,
        )
        .await;
        end_email_cooldown(&state, url, EMAIL).await;
        let manager = sign_in(&app, &state, EMAIL, 2).await;
        let ReservationResponse::Identity(identity) = reply(
            &app,
            &manager,
            ReservationRequest::Identify {
                service: scope.service,
            },
        )
        .await
        else {
            panic!()
        };
        end_email_cooldown(&state, url, EMAIL).await;
        let (cutover, target, _, manifest) = reserve_and_verify(
            &app,
            &state,
            &manager,
            scope,
            identity.device,
            first.hash(&scope),
            5,
        )
        .await;
        assert!(matches!(
            restart_record(&app, &manager, &cutover).await,
            RestartReceipt::Committed { .. }
        ));
        end_email_cooldown(&state, url, EMAIL).await;
        let returning = sign_in(&app, &state, EMAIL, 1).await;
        let listing = CopyCatalogRequest::new(
            AccountScope {
                service: scope.service,
                account: scope.account,
            },
            None,
            2,
        )
        .unwrap();
        assert_eq!(catalog(&app, &manager, listing).await.rows.len(), 1);
        let rows = catalog(&app, &returning, listing).await.rows;
        assert_eq!(
            rows.iter()
                .find(|row| row.copy == scope.copy)
                .unwrap()
                .state,
            CopyCatalogState::Superseded {
                successor: target.successor
            }
        );
        let read = RetainedUnitRequest {
            scope: Scope {
                copy: target.successor,
                ..scope
            },
            id: manifest.id,
        };
        empty(
            call_records(&app, Some(&returning), CBOR, read.encode()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
    });
}

#[test]
fn cutover_rejection_and_transaction_rollback_keep_old_current_until_exact_publication() {
    fixture_with_limits(
        Limits {
            account_bytes: 191,
            staging_bytes: 191,
        },
        async |state, url| {
            let app = local_router(state.clone());
            let owner = sign_in(&app, &state, EMAIL, 1).await;
            end_email_cooldown(&state, url, EMAIL).await;
            let candidate = sign_in(&app, &state, EMAIL, 2).await;
            end_email_cooldown(&state, url, EMAIL).await;
            let service = state.lock().await.store.v1_service_namespace();
            let identify = ReservationRequest::Identify { service };
            let ReservationResponse::Identity(identity) = reply(&app, &owner, identify).await
            else {
                panic!()
            };
            let ReservationResponse::Identity(other) = reply(&app, &candidate, identify).await
            else {
                panic!()
            };
            let reserve = ReservationRequest::Reserve {
                scope: AccountScope {
                    service,
                    account: identity.account,
                },
                operation: [1; 32],
            };
            let ReservationResponse::Receipt(ReservationReceipt::Committed { copy }) =
                reply(&app, &owner, reserve).await
            else {
                panic!()
            };
            let scope = Scope {
                service,
                account: identity.account,
                copy,
            };
            let bearer = owner.clone();
            let (first, old_manifest, old_staged) = blocking(state.clone(), move |account| {
                let store = &mut account.store;
                let session = store.authenticate(&bearer).unwrap();
                let (entry, manifest, _) =
                    install_and_stage(store, &session, scope, identity.device, None);
                let tip = entry.hash(&scope);
                assert_eq!(
                    store.publish_v1(&session, scope, &entry).unwrap(),
                    situate_backend::V1PublicationOutcome::Committed(tip)
                );
                let extra = seal(
                    &scope,
                    NonZeroU64::MIN,
                    &[1; 32],
                    [10; 32],
                    UnitPosition::Manifest,
                    b"x",
                )
                .unwrap();
                store
                    .put_v1_unit(&session, scope, None, extra.reference.id, &extra.bytes)
                    .unwrap();
                Ok((entry, manifest, extra.reference))
            })
            .await
            .unwrap();
            let (replacement, old_tip, key) =
                super::super::replacement::replace_after_first_publication(
                    &app, &owner, scope, &first,
                )
                .await;
            let (recovery_open, admission) =
                prepare_admission(&app, &candidate, other.device, scope, &key).await;
            let PairingResponse::Opened(pairing) = pairing_reply(
                &app,
                &candidate,
                scope,
                PairingAction::Open {
                    approver: identity.device,
                    recipient: recovery_open.recipient,
                },
            )
            .await
            else {
                panic!()
            };
            let phase = PairingPhase::ApproverCommitment;
            let value = PairingValue::Commitment([0x50; 32]);
            assert_eq!(
                pairing_reply(
                    &app,
                    &owner,
                    scope,
                    write_phase(pairing, phase, value.clone())
                )
                .await,
                PairingResponse::Written
            );
            let pairing_read = PairingAction::Read {
                attempt: pairing.attempt,
                phase,
            };
            let old_read = RetainedUnitRequest {
                scope,
                id: old_manifest.id,
            };
            let stale = RestartRequest::Reserve {
                scope,
                operation: [3; 32],
                old_tip: [0; 32],
                cutover: [4; 32],
            };
            let stale_reply = RestartReceipt::Rejected(ReservationRejection::StaleState);
            assert_eq!(restart_record(&app, &owner, &stale).await, stale_reply);
            assert_eq!(
                restart_record(&app, &owner, &lookup(RestartAction::Reserve, scope, 3)).await,
                stale_reply
            );
            let changed = RestartRequest::Reserve {
                scope,
                operation: [3; 32],
                old_tip,
                cutover: [4; 32],
            };
            empty(
                call_records(&app, Some(&owner), CBOR, changed.encode()).await,
                StatusCode::CONFLICT,
            )
            .await;

            let (request, target, deadline, _) =
                reserve_and_verify(&app, &state, &owner, scope, identity.device, old_tip, 6).await;
            let successor = target.successor;
            let db_url = url.to_owned();
            blocking(state.clone(), move |_| {
                let mut db = fixture_database::connect(&db_url);
                let copy = uuid::Uuid::from_bytes(*successor.as_bytes()).to_string();
                let premature = db
                    .execute(
                        "INSERT INTO restart_members (successor_id, device_id)
                     SELECT successor_id, caller_id FROM restarts WHERE successor_id = $1",
                        &[&copy],
                    )
                    .unwrap_err();
                assert_eq!(
                    premature.code(),
                    Some(&postgres::error::SqlState::FOREIGN_KEY_VIOLATION)
                );
                db.execute(
                    "UPDATE encrypted_objects SET expires_at = 1 WHERE copy_id = $1",
                    &[&copy],
                )
                .unwrap();
                Ok(())
            })
            .await
            .unwrap();
            let rejection = RestartReceipt::Rejected(ReservationRejection::MissingMaterial);
            assert_eq!(restart_record(&app, &owner, &request).await, rejection);
            assert_eq!(
                pairing_reply(&app, &candidate, scope, pairing_read.clone()).await,
                PairingResponse::Phase(Some(value.clone()))
            );
            assert_eq!(
                restart_record(&app, &owner, &lookup(RestartAction::Cutover, scope, 7)).await,
                rejection
            );
            assert_eq!(restart_record(&app, &owner, &request).await, rejection);
            assert_eq!(
                verification(&app, &owner, &Request::Status(target)).await,
                Reply::Recorded {
                    deadline,
                    state: VerificationState::Unusable
                }
            );
            assert_eq!(
                call_records(&app, Some(&owner), CBOR, old_read.encode())
                    .await
                    .status(),
                StatusCode::OK
            );
            blocking(state.clone(), |account| {
                assert_eq!(account.store.expire_staged_batch().unwrap(), 1);
                Ok(())
            })
            .await
            .unwrap();
            end_email_cooldown(&state, url, EMAIL).await;
            let (request, target, deadline, manifest) =
                reserve_and_verify(&app, &state, &owner, scope, identity.device, old_tip, 8).await;
            let receipt_lookup = lookup(RestartAction::Cutover, scope, 9);
            assert_eq!(
                restart_record(&app, &owner, &receipt_lookup).await,
                RestartReceipt::NotRecorded
            );
            empty(
                call_records(&app, Some(&candidate), CBOR, request.encode()).await,
                StatusCode::FORBIDDEN,
            )
            .await;
            clock_fixture(&state, url, "auth_floor", 30).await;
            empty(
                call_records(&app, Some(&owner), CBOR, request.encode()).await,
                StatusCode::SERVICE_UNAVAILABLE,
            )
            .await;
            clock_fixture(&state, url, "auth_floor", 0).await;
            assert_eq!(
                restart_record(&app, &owner, &receipt_lookup).await,
                RestartReceipt::NotRecorded
            );

            let db_url = url.to_owned();
            blocking(state.clone(), move |_| {
            let mut db = fixture_database::connect(&db_url);
            assert_eq!(db.query_one("SELECT ciphertext_bytes FROM service_state", &[]).unwrap().get::<_, i64>(0), 291);
            db.batch_execute("CREATE FUNCTION reject_retirement() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'fixture failure'; END; $$;
                CREATE TRIGGER reject_retirement BEFORE DELETE ON encrypted_objects FOR EACH ROW EXECUTE FUNCTION reject_retirement();").unwrap();
            Ok(())
        }).await.unwrap();
            empty(
                call_records(&app, Some(&owner), CBOR, request.encode()).await,
                StatusCode::INTERNAL_SERVER_ERROR,
            )
            .await;
            assert_eq!(
                restart_record(&app, &owner, &receipt_lookup).await,
                RestartReceipt::NotRecorded
            );
            assert_eq!(
                verification(&app, &owner, &Request::Status(target)).await,
                Reply::Recorded {
                    deadline,
                    state: VerificationState::Verified
                }
            );
            assert_eq!(
                call_records(&app, Some(&owner), CBOR, old_read.encode())
                    .await
                    .status(),
                StatusCode::OK
            );
            assert_eq!(
                pairing_reply(&app, &candidate, scope, pairing_read.clone()).await,
                PairingResponse::Phase(Some(value))
            );
            let db_url = url.to_owned();
            blocking(state.clone(), move |_| {
            fixture_database::connect(&db_url).batch_execute("DROP TRIGGER reject_retirement ON encrypted_objects; DROP FUNCTION reject_retirement();").unwrap();
            Ok(())
        }).await.unwrap();

            let successor_scope = Scope {
                copy: target.successor,
                ..scope
            };
            let response = call_records(&app, Some(&owner), CBOR, request.encode()).await;
            assert_eq!(response.status(), StatusCode::OK);
            drop(response);
            empty(
                call_records(&app, Some(&owner), CBOR, replacement.encode()).await,
                StatusCode::FORBIDDEN,
            )
            .await;
            let db_url = url.to_owned();
            let old_id = uuid::Uuid::from_bytes(*scope.copy.as_bytes()).to_string();
            let successor_id = uuid::Uuid::from_bytes(*target.successor.as_bytes()).to_string();
            let old_actor = uuid::Uuid::from_bytes(*identity.device.as_bytes()).to_string();
            blocking(state.clone(), move |account| {
                account.store = Store::open(&db_url, false).unwrap();
                let row = fixture_database::connect(&db_url)
                    .query_one(
                        "SELECT ciphertext_bytes,
                  (SELECT count(*) FROM encrypted_objects WHERE copy_id = $1),
                  (SELECT count(*) FROM recovery_challenges WHERE copy_id = $1),
                  (SELECT recovery_attachment IS NULL FROM workspaces WHERE copy_id = $1),
                  (SELECT array_agg(device_id) FROM restart_members WHERE successor_id = $2),
                  (SELECT verifier IS NULL FROM restart_verifications WHERE successor_id = $2),
                  (SELECT count(*) FROM pairing_messages WHERE copy_id = $1),
                  (SELECT count(*) FROM pairing_attempts WHERE copy_id = $1 AND context IS NULL)
                 FROM service_state",
                        &[&old_id, &successor_id],
                    )
                    .unwrap();
                assert_eq!(
                    (
                        row.get::<_, i64>(0),
                        row.get::<_, i64>(1),
                        row.get::<_, i64>(2)
                    ),
                    (100, 0, 0)
                );
                assert!(row.get::<_, bool>(3) && row.get::<_, bool>(5));
                assert_eq!(row.get::<_, Vec<String>>(4), vec![old_actor]);
                assert_eq!((row.get::<_, i64>(6), row.get::<_, i64>(7)), (0, 1));
                Ok(())
            })
            .await
            .unwrap();
            empty(
                pairing_call(&app, &candidate, scope, pairing_read).await,
                StatusCode::FORBIDDEN,
            )
            .await;
            let pairing_log = PairingLogRequest::new(scope, None, 128, pairing.attempt).unwrap();
            empty(
                call_records(&app, Some(&candidate), CBOR, pairing_log.encode()).await,
                StatusCode::FORBIDDEN,
            )
            .await;
            let committed = RestartReceipt::Committed {
                successor: target.successor,
                entry_hash: target.first_entry_hash,
            };
            assert_eq!(restart_record(&app, &owner, &request).await, committed);
            assert_eq!(
                restart_record(&app, &owner, &receipt_lookup).await,
                committed
            );
            empty(
                call_records(&app, Some(&candidate), CBOR, receipt_lookup.encode()).await,
                StatusCode::FORBIDDEN,
            )
            .await;
            let RestartRequest::Cutover { entry, .. } = &request else {
                panic!()
            };
            let first = PublicationRequest::publish(successor_scope, *entry.clone()).unwrap();
            assert_eq!(
                publication_reply(&app, &owner, &first).await,
                EntryReceipt::Committed {
                    entry_hash: target.first_entry_hash
                }
            );
            let mut changed = request.clone();
            let RestartRequest::Cutover {
                verification: altered,
                ..
            } = &mut changed
            else {
                panic!()
            };
            *altered = [0; 32];
            empty(
                call_records(&app, Some(&owner), CBOR, changed.encode()).await,
                StatusCode::CONFLICT,
            )
            .await;
            assert_eq!(
                verification(&app, &owner, &Request::Status(target)).await,
                Reply::Recorded {
                    deadline,
                    state: VerificationState::Consumed
                }
            );
            assert_eq!(
                verification(&app, &owner, &Request::Start(target)).await,
                Reply::Issued(deadline)
            );
            assert!(state.lock().await.mail.delivery.is_none());
            let listing = CopyCatalogRequest::new(
                AccountScope {
                    service,
                    account: identity.account,
                },
                None,
                2,
            )
            .unwrap();
            let listed = catalog(&app, &owner, listing).await;
            assert_eq!(listed.rows.len(), 2);
            let hint = listed
                .rows
                .iter()
                .find(|row| row.copy == scope.copy)
                .unwrap();
            assert_eq!(
                hint.state,
                CopyCatalogState::Superseded {
                    successor: target.successor
                }
            );
            let active = catalog(&app, &candidate, listing).await;
            assert_eq!(active.rows.len(), 1);
            assert_eq!(active.rows[0].copy, successor_scope.copy);
            assert!(
                matches!(active.rows[0].state, CopyCatalogState::Active { tip, .. } if tip == target.first_entry_hash)
            );
            for (caller, operation) in [
                (&owner, old_read.encode()),
                (
                    &owner,
                    StagedUnitRequest::Inspect {
                        scope,
                        id: old_staged.id,
                    }
                    .encode()
                    .unwrap(),
                ),
                (&candidate, recovery_open.encode()),
                (&candidate, admission.encode()),
            ] {
                empty(
                    call_records(&app, Some(caller), CBOR, operation).await,
                    StatusCode::FORBIDDEN,
                )
                .await;
            }
            let new_read = RetainedUnitRequest {
                scope: successor_scope,
                id: manifest.id,
            };
            assert_eq!(
                call_records(&app, Some(&owner), CBOR, new_read.encode())
                    .await
                    .status(),
                StatusCode::OK
            );
            empty(
                call_records(&app, Some(&candidate), CBOR, new_read.encode()).await,
                StatusCode::FORBIDDEN,
            )
            .await;

            let db_url = url.to_owned();
            let bearer = owner.clone();
            blocking(state.clone(), move |account| {
                let mut db = fixture_database::connect(&db_url);
                let store = &mut account.store;
                let session = store.authenticate(&bearer).unwrap();
                for (revision, allowed) in [([17; 32], true), ([18; 32], false)] {
                    let extra = seal(
                        &successor_scope,
                        NonZeroU64::MIN,
                        &[3; 32],
                        revision,
                        UnitPosition::Manifest,
                        b"x",
                    )
                    .unwrap();
                    let result = store.put_v1_unit(
                        &session,
                        successor_scope,
                        None,
                        extra.reference.id,
                        &extra.bytes,
                    );
                    if allowed {
                        result.unwrap();
                        db.execute(
                            "UPDATE encrypted_objects SET expires_at = 1 WHERE id = $1",
                            &[&&extra.reference.id[..]],
                        )
                        .unwrap();
                    } else {
                        assert!(matches!(result, Err(situate_backend::Error::Capacity(_))));
                    }
                }
                assert_eq!(store.expire_staged_batch().unwrap(), 1);
                assert_eq!(
                    db.query_one("SELECT ciphertext_bytes FROM service_state", &[])
                        .unwrap()
                        .get::<_, i64>(0),
                    100
                );
                assert!(matches!(
                    store
                        .reserve_v1_restart(
                            &session,
                            successor_scope,
                            [31; 32],
                            target.first_entry_hash,
                            [32; 32]
                        )
                        .unwrap(),
                    RestartReceipt::Reserved { .. }
                ));
                Ok(())
            })
            .await
            .unwrap();
            clock_fixture(&state, url, "clock_floor", 900).await;
            assert_eq!(
                verification(&app, &owner, &Request::Status(target)).await,
                Reply::Recorded {
                    deadline,
                    state: VerificationState::Consumed
                }
            );
        },
    );
}
