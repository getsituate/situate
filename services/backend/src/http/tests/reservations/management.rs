use situate_backend::V1PublicationOutcome;
use situate_sync_protocol::{
    CopyCatalogRequest, CopyManagementAction, CopyManagementReply as Reply,
    CopyManagementRequest as Request, LabelRequest, Labels, ManagementCode, RestartBinding,
    RestartReceipt, RestartVerificationRequest, UuidV4, VerificationDeadline,
};

use super::{restart::install_and_stage, *};

async fn management(app: &Router, caller: &str, request: Request) -> Reply {
    let response = call_records(app, Some(caller), CBOR, request.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    request
        .decode_reply(&to_bytes(response.into_body(), 160).await.unwrap())
        .unwrap()
}

pub(super) async fn published_copy(
    state: &AccountState<Inbox>,
    app: &Router,
    owner: &str,
    operation: [u8; 32],
) -> (Scope, SignedEntry, UnitRef, UuidV4) {
    let service = state.lock().await.store.v1_service_namespace();
    let ReservationResponse::Identity(identity) =
        reply(app, owner, ReservationRequest::Identify { service }).await
    else {
        panic!()
    };
    let ReservationResponse::Receipt(ReservationReceipt::Committed { copy }) = reply(
        app,
        owner,
        ReservationRequest::Reserve {
            scope: AccountScope {
                service,
                account: identity.account,
            },
            operation,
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
    let bearer = owner.to_owned();
    blocking(state.clone(), move |account| {
        let store = &mut account.store;
        let session = store.authenticate(&bearer).unwrap();
        let (entry, reference, _) =
            install_and_stage(store, &session, scope, identity.device, None);
        assert_eq!(
            store.publish_v1(&session, scope, &entry).unwrap(),
            V1PublicationOutcome::Committed(entry.hash(&scope))
        );
        Ok((scope, entry, reference, identity.device))
    })
    .await
    .unwrap()
}

async fn deletion_verification(
    state: &AccountState<Inbox>,
    app: &Router,
    caller: &str,
    scope: Scope,
) -> (VerificationDeadline, [u8; 6]) {
    let Reply::VerificationIssued(deadline) =
        management(app, caller, Request::StartDeletion { scope }).await
    else {
        panic!()
    };
    let (recipient, code) = state.lock().await.mail.delivery.take().unwrap();
    assert_eq!(recipient, EMAIL);
    (deadline, code.as_bytes().try_into().unwrap())
}

fn verify_bytes(scope: Scope, transaction: [u8; 32], code: [u8; 6]) -> Vec<u8> {
    RestartVerificationRequest::Verify {
        scope,
        transaction,
        code: ManagementCode::from_bytes(code).unwrap(),
    }
    .encode()
    .unwrap()
}

async fn fixture_sql(state: &AccountState<Inbox>, url: &str, sql: &'static str) {
    let url = url.to_owned();
    blocking(state.clone(), move |_| {
        fixture_database::connect(&url).batch_execute(sql).unwrap();
        Ok(())
    })
    .await
    .unwrap();
}

const SESSIONS: &str = "/v1/account/sessions";
const SIGN_OUT_SESSION: &str = "/v1/account/sign-out-session";

async fn list_sessions(app: &Router, bearer: &str) -> Value {
    object(sign_out_at(app, SESSIONS, Some(&format!("Bearer {bearer}"))).await).await
}

async fn session_request(app: &Router, path: &str, bearer: &str, body: Value) -> Response {
    app.clone()
        .oneshot(
            post(path)
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn revoke(app: &Router, bearer: &str, id: &Value, status: StatusCode) {
    empty(
        session_request(app, SIGN_OUT_SESSION, bearer, json!({"sessionId": id})).await,
        status,
    )
    .await;
}

#[test]
fn sign_in_requires_a_nullable_hostname_and_only_session_issuance_changes_it() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let device = "01".repeat(32);
        let challenge = object(call(&app, EMAIL_CODE, json!({"email":EMAIL})).await).await;
        let (_, code) = state.lock().await.mail.delivery.take().unwrap();
        let mut body = json!({"email":EMAIL, "challengeId":challenge["challengeId"], "code":code, "deviceCredential":device});
        let hostname = "a".repeat(255);
        for route in [VERIFY, CONFIRM] {
            empty(
                call(&app, route, body.clone()).await,
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
            body["hostname"] = json!(false);
            empty(
                call(&app, route, body.clone()).await,
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await;
            for invalid in ["", "  ", "bad\nname", &"é".repeat(128)] {
                body["hostname"] = json!(invalid);
                empty(
                    call(&app, route, body.clone()).await,
                    StatusCode::BAD_REQUEST,
                )
                .await;
            }
            if route == VERIFY {
                body["hostname"] = json!("not-yet-registered");
                let ticket = object(call(&app, VERIFY, body).await).await;
                body = json!({"ticket":ticket["ticket"], "deviceCredential":device});
            }
        }
        body["hostname"] = json!(hostname);
        let created = object(call(&app, CONFIRM, body).await).await;
        let bearer = created["bearer"].as_str().unwrap();
        assert_eq!(
            list_sessions(&app, bearer).await["sessions"][0]["hostname"],
            hostname
        );

        end_email_cooldown(&state, url, EMAIL).await;
        let challenge = object(call(&app, EMAIL_CODE, json!({"email":EMAIL})).await).await;
        let (_, code) = state.lock().await.mail.delivery.take().unwrap();
        let mut login = json!({"email":EMAIL, "challengeId":challenge["challengeId"], "code":"bad", "deviceCredential":device, "hostname":"renamed.local"});
        empty(
            call(&app, VERIFY, login.clone()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        assert_eq!(
            list_sessions(&app, bearer).await["sessions"][0]["hostname"],
            hostname
        );
        login["code"] = json!(code);
        let renewed = object(call(&app, VERIFY, login).await).await;
        assert_eq!(
            list_sessions(&app, renewed["bearer"].as_str().unwrap()).await["sessions"][0]["hostname"],
            "renamed.local"
        );
        end_email_cooldown(&state, url, EMAIL).await;
        let unnamed = sign_in(&app, &state, EMAIL, 1).await;
        assert_eq!(
            list_sessions(&app, &unnamed).await["sessions"][0]["hostname"],
            Value::Null
        );
    });
}

#[test]
fn session_selection_is_private_and_bound_to_one_sign_in() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let hostname = Some("shared.local");
        let manager = sign_in_with_hostname(&app, &state, EMAIL, 1, hostname).await;
        let foreign = sign_in(&app, &state, "other@example.test", 2).await;
        let own = list_sessions(&app, &manager).await["sessions"][0]["sessionId"].clone();
        let other = list_sessions(&app, &foreign).await["sessions"][0]["sessionId"].clone();
        assert_eq!(
            list_sessions(&app, &manager).await,
            json!({"sessions":[{"sessionId":own, "hostname":hostname, "current":true}]})
        );
        empty(
            sign_out_at(&app, SESSIONS, None).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
        empty(
            call(&app, SIGN_OUT_SESSION, json!({"sessionId":own})).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
        empty(
            session_request(&app, SESSIONS, &manager, json!({})).await,
            StatusCode::BAD_REQUEST,
        )
        .await;
        for body in [
            json!({}),
            json!([own]),
            json!({"sessionId":null}),
            json!({"sessionId":own,"all":true}),
            json!({"sessionId":"aaaaaaaa-aaaa-1aaa-8aaa-aaaaaaaaaaaa"}),
            json!({"sessionId":"AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA"}),
            json!({"sessionId":"aaaaaaaa-aaaa-4aaa-0aaa-aaaaaaaaaaaa"}),
        ] {
            empty(
                session_request(&app, SIGN_OUT_SESSION, &manager, body).await,
                StatusCode::BAD_REQUEST,
            )
            .await;
        }
        for id in [&own, &other, &json!("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")] {
            revoke(&app, &manager, id, StatusCode::CONFLICT).await;
        }
        end_email_cooldown(&state, url, EMAIL).await;
        let old = sign_in(&app, &state, EMAIL, 3).await;
        let stale = list_sessions(&app, &old).await["sessions"][0]["sessionId"].clone();
        let mut old_stream = events::listen(&app, &old).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let replacement = sign_in_with_hostname(&app, &state, EMAIL, 3, hostname).await;
        events::closed(&mut old_stream);
        let mut current_stream = events::listen(&app, &replacement).await;
        let selected = list_sessions(&app, &replacement).await["sessions"][0]["sessionId"].clone();
        assert_ne!(selected, stale);
        revoke(&app, &manager, &stale, StatusCode::CONFLICT).await;
        revoke(&app, &old, &own, StatusCode::UNAUTHORIZED).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let third = sign_in_with_hostname(&app, &state, EMAIL, 4, hostname).await;
        let third_id = list_sessions(&app, &third).await["sessions"][0]["sessionId"].clone();
        let mut rows = vec![];
        for id in [&own, &selected, &third_id] {
            id.as_str().unwrap().parse::<UuidV4>().unwrap();
            rows.push(json!({"sessionId":id, "hostname":"shared.local", "current":id==&own}));
        }
        rows[1..].sort_by_key(|row| row["sessionId"].to_string());
        assert_eq!(
            list_sessions(&app, &manager).await,
            json!({"sessions":rows})
        );
        revoke(&app, &manager, &selected, StatusCode::NO_CONTENT).await;
        events::closed(&mut current_stream);
        revoke(&app, &manager, &selected, StatusCode::CONFLICT).await;
        empty(
            sign_out_at(&app, SESSIONS, Some(&format!("Bearer {replacement}"))).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
        for (bearer, id) in [(&manager, own), (&third, third_id), (&foreign, other)] {
            let list = list_sessions(&app, bearer).await;
            assert_eq!(list["sessions"][0]["sessionId"], id);
            assert!(
                !list["sessions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["sessionId"] == selected)
            );
        }
    });
}

#[test]
fn remote_sign_out_pauses_both_copies_without_changing_membership_or_receipts() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let manager = sign_in(&app, &state, EMAIL, 2).await;
        let copies = [
            published_copy(&state, &app, &owner, [31; 32]).await,
            published_copy(&state, &app, &owner, [32; 32]).await,
        ];
        let list = list_sessions(&app, &manager).await;
        revoke(
            &app,
            &manager,
            &list["sessions"][1]["sessionId"],
            StatusCode::NO_CONTENT,
        )
        .await;
        end_email_cooldown(&state, url, EMAIL).await;
        let resumed = sign_in(&app, &state, EMAIL, 1).await;
        for (scope, entry, unit, _) in copies {
            let read = RetainedUnitRequest { scope, id: unit.id };
            for (bearer, status) in [
                (&owner, StatusCode::UNAUTHORIZED),
                (&manager, StatusCode::FORBIDDEN),
                (&resumed, StatusCode::OK),
            ] {
                assert_eq!(
                    call_records(&app, Some(bearer), CBOR, read.encode())
                        .await
                        .status(),
                    status
                );
            }
            let expected = EntryReceipt::Committed {
                entry_hash: entry.hash(&scope),
            };
            assert_eq!(
                publication_reply(
                    &app,
                    &resumed,
                    &PublicationRequest::publish(scope, entry).unwrap()
                )
                .await,
                expected
            );
        }
    });
}

#[test]
fn deletion_needs_scoped_verification_and_separate_confirmation() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let manager = sign_in(&app, &state, EMAIL, 2).await;
        let (scope, publication, unit, creator) =
            published_copy(&state, &app, &owner, [41; 32]).await;
        let (replacement, old_tip, _) =
            super::replacement::replace_after_first_publication(&app, &owner, scope, &publication)
                .await;
        let (other, _, other_unit, _) = published_copy(&state, &app, &owner, [42; 32]).await;
        let account_scope = AccountScope {
            service: scope.service,
            account: scope.account,
        };
        let update = LabelRequest::Update {
            scope: account_scope,
            device: creator,
            hostname: Some("garden-mac.local".into()),
            workspace: Some((scope.copy, "Garden notes".into())),
        };
        empty(
            call_records(&app, Some(&owner), CBOR, update.encode().unwrap()).await,
            StatusCode::OK,
        )
        .await;
        let read = LabelRequest::Read {
            scope: account_scope,
            copies: vec![scope.copy],
            devices: vec![creator],
        };
        let response = call_records(&app, Some(&manager), CBOR, read.encode().unwrap()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let labels =
            Labels::decode(&read, &to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(labels.copies[&scope.copy], "Garden notes");
        assert_eq!(labels.devices[&creator], "garden-mac.local");
        let bearer = owner.clone();
        let (successor, successor_unit) = blocking(state.clone(), move |account| {
            let store = &mut account.store;
            let session = store.authenticate(&bearer).unwrap();
            let binding = RestartBinding {
                old_copy: scope.copy,
                old_tip,
                cutover_operation: [46; 32],
            };
            let RestartReceipt::Reserved { successor, .. } = store
                .reserve_v1_restart(
                    &session,
                    scope,
                    [47; 32],
                    old_tip,
                    binding.cutover_operation,
                )
                .unwrap()
            else {
                panic!("expected a pending restart reservation")
            };
            let successor = Scope {
                copy: successor,
                ..scope
            };
            let (_, unit, _) =
                install_and_stage(store, &session, successor, creator, Some(binding));
            Ok((successor, unit))
        })
        .await
        .unwrap();
        end_email_cooldown(&state, url, EMAIL).await;
        let (deadline, code) = deletion_verification(&state, &app, &manager, scope).await;
        let verification = deadline.transaction;
        let premature = Request::Delete {
            scope,
            operation: [43; 32],
            verification,
        };
        let unusable = Reply::Rejected(ReservationRejection::UnusableProof);
        assert_eq!(management(&app, &manager, premature).await, unusable);
        let verify = verify_bytes(scope, verification, code);
        empty(
            call_records(&app, Some(&owner), CBOR, verify.clone()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        empty(
            call_records(
                &app,
                Some(&manager),
                CBOR,
                verify_bytes(other, verification, code),
            )
            .await,
            StatusCode::FORBIDDEN,
        )
        .await;
        assert_eq!(
            call_records(&app, Some(&manager), CBOR, verify.clone())
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            call_records(&app, Some(&manager), CBOR, verify.clone())
                .await
                .status(),
            StatusCode::OK
        );
        end_email_cooldown(&state, url, EMAIL).await;
        assert_eq!(
            management(&app, &manager, Request::StartDeletion { scope }).await,
            Reply::VerificationIssued(deadline)
        );
        assert!(state.lock().await.mail.delivery.is_none());
        assert_eq!(management(&app, &manager, premature).await, unusable);

        let before = RetainedUnitRequest { scope, id: unit.id };
        assert_eq!(
            call_records(&app, Some(&owner), CBOR, before.encode())
                .await
                .status(),
            StatusCode::OK
        );
        let operation = [44; 32];
        let delete = Request::Delete {
            scope,
            operation,
            verification,
        };
        assert_eq!(management(&app, &owner, delete).await, unusable);
        assert_eq!(
            management(
                &app,
                &manager,
                Request::Delete {
                    scope: other,
                    operation,
                    verification
                }
            )
            .await,
            unusable
        );
        let lookup = Request::ReadReceipt {
            scope,
            action: CopyManagementAction::Delete,
            operation,
        };
        fixture_sql(
            &state,
            url,
            "CREATE FUNCTION fail_management_receipt() RETURNS trigger LANGUAGE plpgsql
             AS $$ BEGIN RAISE EXCEPTION 'fixture failure'; END; $$;
             CREATE TRIGGER reject_receipt BEFORE INSERT ON operation_receipts
             FOR EACH ROW EXECUTE FUNCTION fail_management_receipt()",
        )
        .await;
        empty(
            call_records(&app, Some(&manager), CBOR, delete.encode()).await,
            StatusCode::INTERNAL_SERVER_ERROR,
        )
        .await;
        assert_eq!(management(&app, &manager, lookup).await, Reply::NotRecorded);
        assert_eq!(
            call_records(&app, Some(&owner), CBOR, before.encode())
                .await
                .status(),
            StatusCode::OK
        );
        let bearer = owner.clone();
        blocking(state.clone(), move |account| {
            let store = &mut account.store;
            let session = store.authenticate(&bearer).unwrap();
            assert_eq!(
                store
                    .inspect_v1_unit(&session, successor, successor_unit.id)
                    .unwrap(),
                Some(successor_unit)
            );
            Ok(())
        })
        .await
        .unwrap();
        fixture_sql(&state, url, "DROP TRIGGER reject_receipt ON operation_receipts; DROP FUNCTION fail_management_receipt()").await;
        assert_eq!(management(&app, &manager, delete).await, Reply::Committed);

        let test_url = url.to_owned();
        let owner_session = owner.clone();
        blocking(state.clone(), move |account| {
            account.store = Store::open(&test_url, false).unwrap();
            let store = &mut account.store;
            let owner = store.authenticate(&owner_session).unwrap();
            assert!(matches!(store.publish_v1(&owner, scope, &publication), Err(situate_backend::Error::Denied)));
            assert!(matches!(store.replace_v1_recovery(&owner, &replacement), Err(situate_backend::Error::Denied)));
            assert!(matches!(store.read_v1_retained_unit(&owner, scope, unit.id), Err(situate_backend::Error::Denied)));
            assert!(store.read_v1_retained_unit(&owner, other, other_unit.id).unwrap().is_some());
            let catalog = store.list_v1_copies(&owner, CopyCatalogRequest::new(AccountScope { service: scope.service, account: scope.account }, None, 10).unwrap()).unwrap();
            assert_eq!(catalog.rows.iter().map(|row| row.copy).collect::<Vec<_>>(), [other.copy]);
            let mut db = fixture_database::connect(&test_url);
            assert!(matches!(store.read_v1_creator_log(&owner, successor), Err(situate_backend::Error::Denied)));
            let copy = uuid::Uuid::from_bytes(*scope.copy.as_bytes()).to_string();
            let successor = uuid::Uuid::from_bytes(*successor.copy.as_bytes()).to_string();
            assert!(db.query_one(
                "SELECT recovery_attachment IS NULL
                    AND record IS NOT NULL
                    AND EXISTS (SELECT 1 FROM workspace_log WHERE copy_id = $1 AND kind = 'replace' AND record IS NOT NULL)
                    AND deleted
                    AND NOT EXISTS (SELECT 1 FROM encrypted_objects WHERE copy_id = $1 AND unit IS NOT NULL)
                    AND NOT EXISTS (SELECT 1 FROM deletion_verifications WHERE copy_id = $1)
                    AND (SELECT ciphertext_bytes FROM service_state) = $2
                    AND (SELECT cancelled AND recovery_attachment IS NULL FROM restarts s
                         JOIN workspaces g ON g.copy_id = s.successor_id WHERE s.successor_id = $3)
                    AND NOT EXISTS (SELECT 1 FROM encrypted_objects WHERE copy_id = $3 AND unit IS NOT NULL)
                    AND NOT EXISTS (SELECT 1 FROM workspaces WHERE copy_id IN ($1, $3) AND workspace_name IS NOT NULL)
                 FROM workspaces JOIN workspace_log USING (copy_id) WHERE copy_id = $1 AND counter = 0",
                &[&copy, &(other_unit.byte_length() as i64), &successor],
            ).unwrap().get::<_, bool>(0));
            Ok(())
        }).await.unwrap();
        assert_eq!(management(&app, &manager, delete).await, Reply::Committed);
        assert_eq!(management(&app, &manager, lookup).await, Reply::Committed);
        assert_eq!(management(&app, &owner, lookup).await, unusable);
        empty(
            call_records(&app, Some(&manager), CBOR, verify).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let changed = Request::Delete {
            scope,
            operation,
            verification: [45; 32],
        };
        empty(
            call_records(&app, Some(&manager), CBOR, changed.encode()).await,
            StatusCode::CONFLICT,
        )
        .await;
    });
}

#[test]
fn expiry_at_receipt_write_rolls_back_deletion_and_persists_observed_time() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let (scope, _, unit, _) = published_copy(&state, &app, &owner, [61; 32]).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let (deadline, code) = deletion_verification(&state, &app, &owner, scope).await;
        let verify = verify_bytes(scope, deadline.transaction, code);
        assert_eq!(
            call_records(&app, Some(&owner), CBOR, verify)
                .await
                .status(),
            StatusCode::OK
        );
        fixture_sql(
            &state,
            url,
            "CREATE SCHEMA receipt_clock;
             CREATE FUNCTION receipt_clock.clock_timestamp() RETURNS timestamptz LANGUAGE sql
               AS $$ SELECT to_timestamp(4102444800) $$;
             CREATE FUNCTION advance_receipt_clock() RETURNS trigger LANGUAGE plpgsql
               AS $$ BEGIN
                 IF NEW.rejection IS NULL THEN
                   PERFORM set_config('search_path', 'receipt_clock, pg_catalog, account, sync, public', true);
                 END IF;
                 RETURN NEW;
               END $$;
             CREATE TRIGGER advance_receipt_clock BEFORE INSERT ON operation_receipts
               FOR EACH ROW EXECUTE FUNCTION advance_receipt_clock()",
        )
        .await;
        let request = Request::Delete {
            scope,
            operation: [62; 32],
            verification: deadline.transaction,
        };
        let unusable = Reply::Rejected(ReservationRejection::UnusableProof);
        assert_eq!(management(&app, &owner, request).await, unusable);
        assert_eq!(management(&app, &owner, request).await, unusable);
        let read = RetainedUnitRequest { scope, id: unit.id };
        assert_eq!(
            call_records(&app, Some(&owner), CBOR, read.encode())
                .await
                .status(),
            StatusCode::OK
        );
        let url = url.to_owned();
        blocking(state.clone(), move |_| {
            let row = fixture_database::connect(&url).query_one(
                "SELECT clock_floor, NOT EXISTS (SELECT 1 FROM deletion_verifications WHERE id = $1),
                        (SELECT count(*) FROM workspaces WHERE deleted)
                 FROM service_state WHERE id = 1", &[&deadline.transaction.as_slice()],
            ).unwrap();
            assert_eq!(row.get::<_, i64>(0), 4_102_444_800);
            assert!(row.get::<_, bool>(1));
            assert_eq!(row.get::<_, i64>(2), 0);
            Ok(())
        }).await.unwrap();
    });
}

#[test]
fn deletion_rejection_capacity_does_not_prevent_verified_confirmation() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let (scope, _, _, _) = published_copy(&state, &app, &owner, [71; 32]).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let (deadline, code) = deletion_verification(&state, &app, &owner, scope).await;
        let verification = deadline.transaction;
        let unusable = Reply::Rejected(ReservationRejection::UnusableProof);
        for byte in 0..128 {
            let request = Request::Delete {
                scope,
                operation: [byte; 32],
                verification,
            };
            assert_eq!(management(&app, &owner, request).await, unusable);
        }
        let operation = [128; 32];
        let request = Request::Delete {
            scope,
            operation,
            verification,
        };
        empty(
            call_records(&app, Some(&owner), CBOR, request.encode()).await,
            StatusCode::INSUFFICIENT_STORAGE,
        )
        .await;
        let lookup = Request::ReadReceipt {
            scope,
            action: CopyManagementAction::Delete,
            operation,
        };
        assert_eq!(management(&app, &owner, lookup).await, Reply::NotRecorded);
        let verify = verify_bytes(scope, verification, code);
        assert_eq!(
            call_records(&app, Some(&owner), CBOR, verify)
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(management(&app, &owner, request).await, Reply::Committed);
        assert_eq!(management(&app, &owner, lookup).await, Reply::Committed);
        assert_eq!(
            management(
                &app,
                &owner,
                Request::Delete {
                    scope,
                    operation: [0; 32],
                    verification
                }
            )
            .await,
            unusable
        );
    });
}

#[test]
fn verified_deletion_code_expires_before_confirmation() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let (scope, _, _, _) = published_copy(&state, &app, &owner, [51; 32]).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let (deadline, code) = deletion_verification(&state, &app, &owner, scope).await;
        let verify = verify_bytes(scope, deadline.transaction, code);
        assert_eq!(
            call_records(&app, Some(&owner), CBOR, verify.clone())
                .await
                .status(),
            StatusCode::OK
        );
        let test_url = url.to_owned();
        blocking(state.clone(), move |_| {
            fixture_database::connect(&test_url).execute(
                "UPDATE deletion_verifications SET expires_at = floor(extract(epoch FROM clock_timestamp()))::bigint WHERE id = $1",
                &[&deadline.transaction.as_slice()],
            ).unwrap();
            Ok(())
        }).await.unwrap();
        assert_eq!(
            management(
                &app,
                &owner,
                Request::Delete {
                    scope,
                    operation: [52; 32],
                    verification: deadline.transaction
                }
            )
            .await,
            Reply::Rejected(ReservationRejection::UnusableProof)
        );
        empty(
            call_records(&app, Some(&owner), CBOR, verify).await,
            StatusCode::FORBIDDEN,
        )
        .await;
    });
}
