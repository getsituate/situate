use sha2::{Digest, Sha256};
use situate_backend::{Publication, PublicationOutcome, StagedUnit, UnitInfo, V1AccountScope};
use situate_sync_protocol::{RestartBinding, RestartReceipt};

use super::{management::published_copy, restart::install_and_stage, *};

const START_CODE: &str = "/v1/account/deletion/email-code";
const VERIFY_CODE: &str = "/v1/account/deletion/verify-code";
const CONFIRM_DELETION: &str = "/v1/account/deletion/confirm";

async fn deletion_request(app: &Router, path: &str, bearer: &str, body: Value) -> Response {
    let response = app
        .clone()
        .oneshot(
            post(path)
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    response
}

async fn database(url: &str, check: impl FnOnce(&mut postgres::Client) + Send + 'static) {
    let url = url.to_owned();
    tokio::task::spawn_blocking(move || check(&mut fixture_database::connect(&url)))
        .await
        .unwrap();
}

fn charge(pg: &mut postgres::Client) -> i64 {
    pg.query_one("SELECT ciphertext_bytes FROM limits", &[])
        .unwrap()
        .get(0)
}

#[test]
fn account_deletion_atomically_erases_copies_credentials_and_charges() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let second = sign_in(&app, &state, EMAIL, 2).await;
        let other = sign_in(&app, &state, "other@example.test", 3).await;
        let (scope, first, manifest, creator) =
            published_copy(&state, &app, &owner, [32; 32]).await;
        let (old_receipt, tip, _) =
            super::replacement::replace_after_first_publication(&app, &owner, scope, &first).await;
        let (other_scope, _, other_manifest, _) =
            published_copy(&state, &app, &other, [33; 32]).await;
        let account_id = uuid::Uuid::from_bytes(*scope.account.as_bytes()).to_string();
        let other_id = uuid::Uuid::from_bytes(*other_scope.account.as_bytes()).to_string();
        let (stale_session, successor, restart_unit, legacy, reserved, first) =
            blocking(state.clone(), {
                let owner = owner.clone();
                move |account| {
                    let store = &mut account.store;
                    let session = store.authenticate(&owner).unwrap();
                    let legacy = store.create_copy(&session, "legacy", b"recovery").unwrap();
                    for (id, bytes) in [("manifest", &b"abc"[..]), ("staged", &b"new"[..])] {
                        store
                            .stage_unit(
                                &session,
                                &legacy,
                                StagedUnit {
                                    id,
                                    info: UnitInfo {
                                        byte_length: 3,
                                        digest: Sha256::digest(bytes).into(),
                                    },
                                    ciphertext: bytes,
                                },
                            )
                            .unwrap();
                    }
                    assert!(matches!(
                        store
                            .publish(
                                &session,
                                &legacy,
                                Publication {
                                    id: "legacy-first",
                                    expected_head: None,
                                    manifest: "manifest",
                                    payloads: &[],
                                }
                            )
                            .unwrap(),
                        PublicationOutcome::Committed { .. }
                    ));
                    let reserved = store
                        .reserve_v1_copy(
                            &session,
                            V1AccountScope {
                                service: scope.service,
                                account: *scope.account.as_bytes(),
                            },
                            [34; 32],
                        )
                        .unwrap();
                    let binding = RestartBinding {
                        old_copy: scope.copy,
                        old_tip: tip,
                        cutover_operation: [35; 32],
                    };
                    let RestartReceipt::Reserved { successor, .. } = store
                        .reserve_v1_restart(
                            &session,
                            scope,
                            [36; 32],
                            binding.old_tip,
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
                    Ok((session, successor, unit, legacy, reserved, first))
                }
            })
            .await
            .unwrap();

        let copy = uuid::Uuid::from_bytes(*scope.copy.as_bytes()).to_string();
        let successor_id = uuid::Uuid::from_bytes(*successor.copy.as_bytes()).to_string();
        let reserved_id = uuid::Uuid::from_bytes(reserved).to_string();
        let copies = vec![legacy.clone(), copy, successor_id, reserved_id];
        let expected_remaining = other_manifest.byte_length() as i64;
        let expected_total =
            expected_remaining + (manifest.byte_length() + restart_unit.byte_length()) as i64 + 6;
        let live_copy = copies[1].clone();
        database(url, move |pg| {
            pg.execute(
                "INSERT INTO v1_staged_units (copy_id, id, byte_length, digest, expires_at, unit)
             VALUES ($1, $2, 1000, $2, 1, NULL)",
                &[&live_copy, &&[99_u8; 32][..]],
            )
            .unwrap();
            assert_eq!(charge(pg), expected_total);
        })
        .await;

        empty(
            call(&app, START_CODE, json!({"accountId": account_id})).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
        empty(
            deletion_request(&app, START_CODE, &owner, json!({"accountId": other_id})).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        end_email_cooldown(&state, url, EMAIL).await;
        let issued = object(
            deletion_request(&app, START_CODE, &owner, json!({"accountId": account_id})).await,
        )
        .await;
        let id = issued["challengeId"].as_str().unwrap();
        let (recipient, code) = state.lock().await.mail.delivery.take().unwrap();
        assert_eq!(recipient, EMAIL);
        let confirmation = json!({"accountId": account_id, "challengeId": id});
        empty(
            deletion_request(&app, CONFIRM_DELETION, &owner, confirmation.clone()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let verification = json!({"accountId": account_id, "challengeId": id, "code": code});
        empty(
            deletion_request(&app, VERIFY_CODE, &second, verification.clone()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        empty(
            deletion_request(&app, VERIFY_CODE, &owner, verification).await,
            StatusCode::NO_CONTENT,
        )
        .await;
        empty(
            deletion_request(&app, CONFIRM_DELETION, &second, confirmation.clone()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        database(url, move |pg| assert_eq!(charge(pg), expected_total)).await;

        end_email_cooldown(&state, url, EMAIL).await;
        let old_login = object(call(&app, EMAIL_CODE, json!({"email": EMAIL})).await).await;
        let (_, old_code) = state.lock().await.mail.delivery.take().unwrap();
        let old_ticket = "aa".repeat(32);
        let ticket_digest = Sha256::digest(hex::decode(&old_ticket).unwrap());
        database(url, move |pg| {
            pg.execute(
                "INSERT INTO creation_tickets VALUES ($1, $2, $3, $4)",
                &[
                    &EMAIL,
                    &ticket_digest.as_slice(),
                    &&[41_u8; 32][..],
                    &i64::MAX,
                ],
            )
            .unwrap();

            pg.execute("UPDATE limits SET ciphertext_bytes = 0", &[])
                .unwrap();
        })
        .await;
        empty(
            deletion_request(&app, CONFIRM_DELETION, &owner, confirmation.clone()).await,
            StatusCode::INTERNAL_SERVER_ERROR,
        )
        .await;
        database(url, move |pg| {
            assert_eq!(
                pg.query_one("SELECT count(*) FROM deleted_accounts", &[])
                    .unwrap()
                    .get::<_, i64>(0),
                0
            );
            assert!(
                pg.query_one(
                    "SELECT head IS NOT NULL FROM copies WHERE id = $1",
                    &[&legacy]
                )
                .unwrap()
                .get::<_, bool>(0)
            );
            pg.execute(
                "UPDATE limits SET ciphertext_bytes = $1",
                &[&expected_total],
            )
            .unwrap();
        })
        .await;

        let response = deletion_request(&app, CONFIRM_DELETION, &owner, confirmation.clone()).await;
        // The caller cannot obtain this success again after losing the original response.
        empty(response, StatusCode::NO_CONTENT).await;
        empty(
            deletion_request(&app, CONFIRM_DELETION, &owner, confirmation).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
        empty(
            sign_out(&app, Some(&format!("Bearer {second}"))).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
        empty(
            call_records(&app, Some(&owner), CBOR, old_receipt.encode()).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
        empty(
            call(
                &app,
                VERIFY,
                json!({"email": EMAIL, "challengeId": old_login["challengeId"], "code": old_code,
            "deviceCredential": "01".repeat(32)}),
            )
            .await,
            StatusCode::FORBIDDEN,
        )
        .await;
        database(url, move |pg| {
            assert_eq!(charge(pg), expected_remaining);
            assert_eq!(
                pg.query_one("SELECT id FROM deleted_accounts", &[])
                    .unwrap()
                    .get::<_, String>(0),
                account_id
            );
            assert_eq!(
                pg.query_one(
                    "SELECT count(*) FROM account_deleted_copies WHERE id = ANY($1)",
                    &[&copies]
                )
                .unwrap()
                .get::<_, i64>(0),
                4
            );
            for (table, column) in [
                ("account_emails", "account_id"),
                ("devices", "account_id"),
                ("sessions", "account_id"),
                ("v1_reservations", "account_id"),
                ("accounts", "id"),
                ("copies", "account_id"),
                ("account_deletion_challenges", "account_id"),
                ("v1_restarts", "account_id"),
            ] {
                assert_eq!(
                    pg.query_one(
                        &format!("SELECT count(*) FROM {table} WHERE {column} = $1"),
                        &[&account_id]
                    )
                    .unwrap()
                    .get::<_, i64>(0),
                    0,
                    "{table}"
                );
            }
            for table in ["email_challenges", "creation_tickets", "email_requests"] {
                assert_eq!(
                    pg.query_one(
                        &format!("SELECT count(*) FROM {table} WHERE email = $1"),
                        &[&EMAIL]
                    )
                    .unwrap()
                    .get::<_, i64>(0),
                    0,
                    "{table}"
                );
            }
            for table in [
                "units",
                "revision_units",
                "publications",
                "v1_genesis",
                "v1_genesis_recovery_records",
                "v1_recovery_replacements",
                "v1_staged_units",
                "v1_first_publications",
            ] {
                assert_eq!(
                    pg.query_one(
                        &format!("SELECT count(*) FROM {table} WHERE copy_id = ANY($1)"),
                        &[&copies]
                    )
                    .unwrap()
                    .get::<_, i64>(0),
                    0,
                    "{table}"
                );
            }
        })
        .await;
        blocking(state.clone(), move |account| {
            assert!(matches!(
                account.store.publish_v1(&stale_session, scope, &first),
                Err(Error::Denied)
            ));
            let session = account.store.authenticate(&other).unwrap();
            assert!(
                account
                    .store
                    .read_v1_retained_unit(&session, other_scope, other_manifest.id)
                    .unwrap()
                    .is_some()
            );
            Ok(())
        })
        .await
        .unwrap();
    });
}
