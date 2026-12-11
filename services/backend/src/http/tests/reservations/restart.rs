use situate_sync_protocol::{
    ManagementCode, RestartAction, RestartBinding, RestartReceipt, RestartRequest, RestartTarget,
    RestartVerificationReply as Reply, RestartVerificationRequest as Request, VerificationState,
};

use super::*;

mod cutover;

async fn clock_fixture(
    state: &AccountState<Inbox>,
    url: &str,
    table: &'static str,
    column: &'static str,
    seconds: i64,
) {
    let url = url.to_owned();
    blocking(state.clone(), move |_| {
        set_clock(&url, table, column, seconds);
        Ok(())
    })
    .await
    .unwrap();
}

fn set_clock(url: &str, table: &str, column: &str, seconds: i64) {
    fixture_database::connect(url).execute(
        &format!("UPDATE {table} SET {column} = floor(extract(epoch FROM clock_timestamp()))::bigint + $1"),
        &[&seconds],
    ).unwrap();
}

async fn verification(app: &Router, caller: &str, request: &Request) -> Reply {
    let response = call_records(app, Some(caller), CBOR, request.encode().unwrap()).await;
    assert_eq!(response.status(), StatusCode::OK);
    Reply::decode(request, &to_bytes(response.into_body(), 256).await.unwrap()).unwrap()
}

pub(super) fn install_and_stage(
    store: &mut Store,
    session: &situate_backend::Session,
    scope: Scope,
    actor: situate_sync_protocol::UuidV4,
    restart: Option<RestartBinding>,
) -> (SignedEntry, UnitRef, RecoveryKey) {
    let seed = if restart.is_some() { [3; 32] } else { [1; 32] };
    let key = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
    let signing_key = key.public_key().as_ref().try_into().unwrap();
    let (recovery_key, sealed) = create_recovery(
        &scope,
        NonZeroU64::MIN,
        NonZeroU64::MIN,
        &seed,
        &signing_key,
    )
    .unwrap();
    let attachment = GenesisAttachment {
        record: sealed.record,
        ciphertext: &sealed.ciphertext,
    };
    let genesis = |restart| {
        EntryBody {
            actor,
            operation: [1; 32],
            transition: Transition::Genesis {
                creator: DeviceRecord {
                    device: actor,
                    signing_key,
                    hpke_key: x25519_public(),
                },
                record_hash: sealed.record.hash(&scope),
                restart,
            },
        }
        .sign(&scope, &key)
        .unwrap()
    };
    if let Some(binding) = restart {
        assert!(matches!(
            store.install_v1_genesis(session, scope, &genesis(None), attachment),
            Err(situate_backend::Error::Invalid(_))
        ));
        let wrong = RestartBinding {
            old_tip: [0; 32],
            ..binding
        };
        assert!(matches!(
            store.install_v1_genesis(session, scope, &genesis(Some(wrong)), attachment),
            Err(situate_backend::Error::Invalid(_))
        ));
    }
    let genesis = genesis(restart);
    store
        .install_v1_genesis(session, scope, &genesis, attachment)
        .unwrap();
    let revision = [5; 32];
    let manifest = seal(
        &scope,
        NonZeroU64::MIN,
        &seed,
        revision,
        UnitPosition::Manifest,
        b"inventory",
    )
    .unwrap();
    let reference = store
        .put_v1_unit(session, scope, None, manifest.reference.id, &manifest.bytes)
        .unwrap();
    let publication = EntryBody {
        actor,
        operation: [2; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::new(1).unwrap(),
            previous: genesis.hash(&scope),
            head: Head::new(revision, reference, vec![]).unwrap(),
        },
    }
    .sign(&scope, &key)
    .unwrap();
    (publication, reference, recovery_key)
}

fn x25519_public() -> [u8; 32] {
    let mut key = [0; 32];
    key[0] = 9;
    key
}

#[test]
fn restart_verification_is_exact_and_never_switches_the_current_copy() {
    let limits = Limits {
        account_bytes: 100,
        staging_bytes: 100,
    };
    fixture_with_limits(limits, async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let second = sign_in(&app, &state, EMAIL, 2).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let service = state.lock().await.store.v1_service_namespace();
        let ReservationResponse::Identity(identity) =
            reply(&app, &owner, ReservationRequest::Identify { service }).await
        else {
            panic!()
        };
        let account_scope = AccountScope {
            service,
            account: identity.account,
        };
        let ReservationResponse::Receipt(ReservationReceipt::Committed { copy }) = reply(
            &app,
            &owner,
            ReservationRequest::Reserve {
                scope: account_scope,
                operation: [3; 32],
            },
        )
        .await
        else {
            panic!()
        };
        let scope = Scope {
            service,
            account: identity.account,
            copy,
        };
        let bearer = owner.clone();
        let (target, old, binding) = blocking(state.clone(), move |account| {
            let store = &mut account.store;
            let session = store.authenticate(&bearer).unwrap();
            let (entry, old, _) = install_and_stage(store, &session, scope, identity.device, None);
            let old_tip = entry.hash(&scope);
            assert_eq!(
                store.publish_v1(&session, scope, &entry).unwrap(),
                situate_backend::V1PublicationOutcome::Committed(old_tip)
            );
            let cutover = [4; 32];
            let reservation = store
                .reserve_v1_restart(&session, scope, [5; 32], old_tip, cutover)
                .unwrap();
            assert_eq!(
                store
                    .reserve_v1_restart(&session, scope, [5; 32], old_tip, cutover)
                    .unwrap(),
                reservation
            );
            assert!(matches!(
                store.reserve_v1_restart(&session, scope, [5; 32], [0; 32], cutover),
                Err(situate_backend::Error::Conflict)
            ));
            assert!(matches!(
                store.reserve_v1_restart(&session, scope, [6; 32], old_tip, [7; 32]),
                Err(situate_backend::Error::Capacity(_))
            ));
            let RestartReceipt::Reserved { successor, .. } = reservation else {
                panic!()
            };
            let successor_scope = Scope {
                copy: successor,
                ..scope
            };
            let binding = RestartBinding {
                old_copy: copy,
                old_tip,
                cutover_operation: cutover,
            };
            let (first, _, _) = install_and_stage(
                store,
                &session,
                successor_scope,
                identity.device,
                Some(binding),
            );
            assert!(matches!(
                store.publish_v1(&session, successor_scope, &first),
                Err(situate_backend::Error::Denied)
            ));
            let unrelated = seal(
                &scope,
                NonZeroU64::MIN,
                &[1; 32],
                [9; 32],
                UnitPosition::Manifest,
                b"x",
            )
            .unwrap();
            assert!(matches!(
                store.put_v1_unit(
                    &session,
                    scope,
                    None,
                    unrelated.reference.id,
                    &unrelated.bytes
                ),
                Err(situate_backend::Error::Capacity(_))
            ));
            account.mail.delivery = None;
            Ok((
                RestartTarget {
                    old_scope: scope,
                    cutover,
                    successor,
                    first_entry_hash: first.hash(&successor_scope),
                },
                old,
                binding,
            ))
        })
        .await
        .unwrap();
        let status = Request::Status(target);
        let start = Request::Start(target);
        assert_eq!(
            verification(&app, &owner, &status).await,
            Reply::NotRecorded
        );
        let Reply::Issued(deadline) = verification(&app, &owner, &start).await else {
            panic!()
        };
        let (to, code) = state.lock().await.mail.delivery.take().unwrap();
        assert_eq!(to, EMAIL);
        let reopen = url.to_owned();
        blocking(state.clone(), move |account| {
            account.store = Store::open(&reopen, false).unwrap();
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(
            verification(&app, &owner, &start).await,
            Reply::Issued(deadline)
        );
        assert_eq!(
            verification(&app, &owner, &status).await,
            Reply::Recorded {
                deadline,
                state: VerificationState::Pending
            }
        );
        assert!(state.lock().await.mail.delivery.is_none());
        for request in [&start, &status] {
            empty(
                call_records(&app, Some(&second), CBOR, request.encode().unwrap()).await,
                StatusCode::FORBIDDEN,
            )
            .await;
        }
        let mismatch = RestartTarget {
            first_entry_hash: [0; 32],
            ..target
        };
        for mismatched in [Request::Status(mismatch), Request::Start(mismatch)] {
            empty(
                call_records(&app, Some(&owner), CBOR, mismatched.encode().unwrap()).await,
                StatusCode::CONFLICT,
            )
            .await;
        }
        let check = |digits| Request::Verify {
            scope,
            transaction: deadline.transaction,
            code: ManagementCode::from_bytes(digits).unwrap(),
        };
        let mut wrong: [u8; 6] = code.as_bytes().try_into().unwrap();
        wrong[0] = if wrong[0] == b'0' { b'1' } else { b'0' };
        empty(
            call_records(&app, Some(&owner), CBOR, check(wrong).encode().unwrap()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let correct = check(code.as_bytes().try_into().unwrap());
        empty(
            call_records(&app, Some(&second), CBOR, correct.encode().unwrap()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        for (table, column) in [("auth_clock", "floor"), ("v1_deployment", "clock_floor")] {
            clock_fixture(&state, url, table, column, 30).await;
            empty(
                call_records(&app, Some(&owner), CBOR, correct.encode().unwrap()).await,
                StatusCode::SERVICE_UNAVAILABLE,
            )
            .await;
            clock_fixture(&state, url, table, column, 0).await;
        }
        assert_eq!(verification(&app, &owner, &correct).await, Reply::Checked);
        assert_eq!(verification(&app, &owner, &correct).await, Reply::Checked);
        assert_eq!(
            verification(&app, &owner, &status).await,
            Reply::Recorded {
                deadline,
                state: VerificationState::Verified
            }
        );
        let bearer = owner.clone();
        let next = blocking(state.clone(), move |account| {
            let store = &mut account.store;
            let session = store.authenticate(&bearer).unwrap();
            store
                .cancel_v1_restart(&session, scope, binding, target.successor)
                .unwrap();
            let cancelled_scope = Scope {
                copy: target.successor,
                ..scope
            };
            assert!(matches!(
                store.read_v1_member_log(&session, cancelled_scope, None, 1),
                Err(situate_backend::Error::Denied)
            ));
            assert!(matches!(
                store.reserve_v1_restart(&session, scope, [6; 32], binding.old_tip, [7; 32]),
                Err(situate_backend::Error::Capacity(_))
            ));
            assert_eq!(store.expire_staged_batch().unwrap(), 1);
            let RestartReceipt::Reserved { successor, .. } = store
                .reserve_v1_restart(&session, scope, [6; 32], binding.old_tip, [7; 32])
                .unwrap()
            else {
                panic!()
            };
            assert_ne!(successor, target.successor);
            let next_scope = Scope {
                copy: successor,
                ..scope
            };
            let next_binding = RestartBinding {
                cutover_operation: [7; 32],
                ..binding
            };
            let (entry, _, _) = install_and_stage(
                store,
                &session,
                next_scope,
                identity.device,
                Some(next_binding),
            );
            Ok(RestartTarget {
                old_scope: scope,
                cutover: [7; 32],
                successor,
                first_entry_hash: entry.hash(&next_scope),
            })
        })
        .await
        .unwrap();
        assert_eq!(
            verification(&app, &owner, &status).await,
            Reply::Recorded {
                deadline,
                state: VerificationState::Unusable
            }
        );
        assert_eq!(
            verification(&app, &owner, &start).await,
            Reply::Issued(deadline)
        );
        empty(
            call_records(&app, Some(&owner), CBOR, correct.encode().unwrap()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let response = call_records(
            &app,
            Some(&owner),
            CBOR,
            RetainedUnitRequest { scope, id: old.id }.encode(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(state.lock().await.mail.delivery.is_none());

        end_email_cooldown(&state, url, EMAIL).await;
        let next_start = Request::Start(next);
        let db_url = url.to_owned();
        state.lock().await.mail.after_restart_delivery = Some(Box::new(move || {
            set_clock(&db_url, "v1_deployment", "clock_floor", 30);
        }));
        empty(
            call_records(&app, Some(&owner), CBOR, next_start.encode().unwrap()).await,
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await;
        let (_, next_code) = state.lock().await.mail.delivery.take().unwrap();
        clock_fixture(&state, url, "v1_deployment", "clock_floor", 0).await;
        let Reply::Recorded {
            deadline: next_deadline,
            state: VerificationState::Unusable,
        } = verification(&app, &owner, &Request::Status(next)).await
        else {
            panic!("interrupted delivery must be unusable")
        };
        let next_check = Request::Verify {
            scope,
            transaction: next_deadline.transaction,
            code: ManagementCode::from_bytes(next_code.as_bytes().try_into().unwrap()).unwrap(),
        };
        empty(
            call_records(&app, Some(&owner), CBOR, next_check.encode().unwrap()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        assert_eq!(
            verification(&app, &owner, &Request::Status(next)).await,
            Reply::Recorded {
                deadline: next_deadline,
                state: VerificationState::Unusable
            }
        );
        assert_eq!(
            verification(&app, &owner, &next_start).await,
            Reply::Issued(next_deadline)
        );
        assert!(state.lock().await.mail.delivery.is_none());
    });
}
