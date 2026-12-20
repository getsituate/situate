use std::num::NonZeroU64;

use ring::signature::{Ed25519KeyPair, KeyPair};
use situate_sync_protocol::{
    AccountScope, CreatorLogPage, DeviceRecord, EntryBody, EntryReceipt, GenesisAttachment,
    GenesisReceipt, GenesisRequest, GenesisSubmission, Head, LocalRecoveryRecipient,
    MAX_CREATOR_LOG_PAGE_BYTES, MAX_GENESIS_REQUEST_BYTES, MAX_RECOVERY_LOG_BYTES,
    MAX_RECOVERY_OPENING_BYTES, MAX_RETAINED_UNIT_RESPONSE_BYTES, MAX_STAGED_UNIT_REQUEST_BYTES,
    OpenRecoveryRequest, ProvisionalLogRequest, PublicationRequest, ReceivedRecoveryChallenge,
    RecoveryAdmissionRequest, RecoveryKey, RecoveryLogPage, RecoveryLogRequest, RecoveryOpening,
    ReservationReceipt, ReservationRejection, ReservationRequest, ReservationResponse,
    RetainedUnitRequest, Scope, SignedEntry, StagedUnitRequest, Transition, UnitPosition, UnitRef,
    create_recovery, open_recovery, seal,
};

use super::*;

mod account_deletion;
#[path = "catalog.rs"]
mod catalog;
mod management;
mod member_reads;
mod pairing;
mod replacement;
mod restart;

const RECORDS: &str = "/v1/sync/records";
const CBOR: &str = "application/vnd.situate.sync+cbor";

async fn call_records(
    app: &Router,
    bearer: Option<&str>,
    content_type: &str,
    body: Vec<u8>,
) -> Response {
    let mut request = Request::post(RECORDS).header(header::CONTENT_TYPE, content_type);
    if let Some(bearer) = bearer {
        request = request.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    response
}

async fn reply(app: &Router, bearer: &str, input: ReservationRequest) -> ReservationResponse {
    let response = call_records(app, Some(bearer), CBOR, input.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], CBOR);
    let bytes = to_bytes(response.into_body(), 128).await.unwrap();
    ReservationResponse::decode(input, &bytes).unwrap()
}

#[test]
fn reserves_only_for_the_authenticated_account_and_resolves_exact_retries() {
    fixture(async |state| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let other = sign_in(&app, &state, "other@example.test", 2).await;
        let service = state.lock().await.store.v1_service_namespace();
        let identify = ReservationRequest::Identify { service };
        let ReservationResponse::Identity(identity) = reply(&app, &owner, identify).await else {
            panic!("expected authenticated identity")
        };
        let ReservationResponse::Identity(other_identity) = reply(&app, &other, identify).await
        else {
            panic!("expected authenticated identity")
        };
        assert_ne!(identity.account, other_identity.account);
        assert_ne!(identity.device, other_identity.device);
        let scope = AccountScope {
            service,
            account: identity.account,
        };
        let operation = [0x62; 32];
        let reserve = ReservationRequest::Reserve { scope, operation };
        let lookup = ReservationRequest::ReadReceipt { scope, operation };
        for input in [reserve, lookup] {
            empty(
                call_records(&app, Some(&other), CBOR, input.encode()).await,
                StatusCode::FORBIDDEN,
            )
            .await;
        }
        assert_eq!(
            reply(&app, &owner, lookup).await,
            ReservationResponse::Receipt(ReservationReceipt::NotRecorded)
        );
        let first = reply(&app, &owner, reserve).await;
        let ReservationResponse::Receipt(ReservationReceipt::Committed { copy }) = first else {
            panic!("expected copy reservation")
        };
        assert_eq!(reply(&app, &owner, reserve).await, first);
        assert_eq!(reply(&app, &owner, lookup).await, first);
        let copy = uuid::Uuid::from_bytes(*copy.as_bytes());
        let path = format!("/v1/copies/{copy}/head");
        let legacy = app
            .clone()
            .oneshot(
                Request::get(path)
                    .header(header::AUTHORIZATION, format!("Bearer {owner}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        empty(legacy, StatusCode::NOT_FOUND).await;

        empty(
            sign_out(&app, Some(&format!("Bearer {owner}"))).await,
            StatusCode::NO_CONTENT,
        )
        .await;
        let revoked = call_records(&app, Some(&owner), CBOR, lookup.encode()).await;
        assert_eq!(revoked.headers()[header::WWW_AUTHENTICATE], "Bearer");
        empty(revoked, StatusCode::UNAUTHORIZED).await;
    });
}

async fn genesis_reply(app: &Router, owner: &str, request: &GenesisRequest<'_>) -> GenesisReceipt {
    let response = call_records(app, Some(owner), CBOR, request.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], CBOR);
    let bytes = to_bytes(response.into_body(), MAX_GENESIS_REQUEST_BYTES)
        .await
        .unwrap();
    GenesisReceipt::decode(request, &bytes).unwrap()
}

async fn publication_reply(
    app: &Router,
    caller: &str,
    request: &PublicationRequest,
) -> EntryReceipt {
    let response = call_records(app, Some(caller), CBOR, request.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), MAX_GENESIS_REQUEST_BYTES)
        .await
        .unwrap();
    request.decode_receipt(&bytes).unwrap()
}

async fn log_page(app: &Router, caller: &str, request: ProvisionalLogRequest) -> CreatorLogPage {
    let response = call_records(app, Some(caller), CBOR, request.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), MAX_CREATOR_LOG_PAGE_BYTES)
        .await
        .unwrap();
    CreatorLogPage::decode(request, &bytes).unwrap()
}

async fn recover_device(
    app: &Router,
    scope: Scope,
    candidate: &str,
    outsider: &str,
    key: &RecoveryKey,
    published_tip: [u8; 32],
    unit: UnitRef,
) {
    let identify = ReservationRequest::Identify {
        service: scope.service,
    };
    let ReservationResponse::Identity(identity) = reply(app, candidate, identify).await else {
        panic!("expected authenticated identity")
    };
    let signing = Ed25519KeyPair::from_seed_unchecked(&[0x72; 32]).unwrap();
    let local =
        LocalRecoveryRecipient::from_local_keys(identity.device, &signing, &[0x59; 32]).unwrap();
    let open = OpenRecoveryRequest {
        scope,
        recipient: local.record(),
    };
    empty(
        call_records(app, Some(outsider), CBOR, open.encode()).await,
        StatusCode::FORBIDDEN,
    )
    .await;
    let response = call_records(app, Some(candidate), CBOR, open.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), MAX_RECOVERY_OPENING_BYTES)
        .await
        .unwrap();
    let opening = RecoveryOpening::decode(open, &bytes).unwrap();
    let received_at = std::time::Instant::now();
    assert_eq!(opening.challenge.pin, published_tip);
    let download = RetainedUnitRequest { scope, id: unit.id };
    let inspect = StagedUnitRequest::Inspect { scope, id: unit.id };
    for request in [download.encode(), inspect.encode().unwrap()] {
        empty(
            call_records(app, Some(candidate), CBOR, request).await,
            StatusCode::FORBIDDEN,
        )
        .await;
    }
    let candidate_log =
        RecoveryLogRequest::new(scope, None, 128, Some(opening.challenge.id)).unwrap();
    let response = call_records(app, Some(candidate), CBOR, candidate_log.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let page = to_bytes(response.into_body(), MAX_RECOVERY_LOG_BYTES)
        .await
        .unwrap();
    let page = RecoveryLogPage::decode(candidate_log, &page, Some(opening.challenge.pin)).unwrap();
    let opened = open_recovery(&scope, key, opening.attachment).unwrap();
    let log = page
        .verify_complete(scope, opened.genesis_signing_key, None)
        .unwrap();
    let operation = [0x53; 32];
    let proof = ReceivedRecoveryChallenge::new(scope, opening.challenge, received_at)
        .sign_proof(
            &log,
            &local,
            key,
            opening.attachment,
            &operation,
            std::time::Instant::now(),
        )
        .unwrap();
    let admission = EntryBody {
        actor: identity.device,
        operation,
        transition: Transition::RecoveryAdmission {
            counter: NonZeroU64::new(log.tip().0 + 1).unwrap(),
            previous: log.tip().1,
            challenge: opening.challenge,
            proof,
            recipient: local.record(),
        },
    }
    .sign(&scope, &signing)
    .unwrap();
    let expected_tip = admission.hash(&scope);
    let submit = RecoveryAdmissionRequest::admit(scope, admission).unwrap();
    empty(
        call_records(app, Some(outsider), CBOR, submit.encode()).await,
        StatusCode::FORBIDDEN,
    )
    .await;
    let lookup = RecoveryAdmissionRequest::read_receipt(scope, operation);
    for request in [&submit, &submit, &lookup] {
        let response = call_records(app, Some(candidate), CBOR, request.encode()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), MAX_GENESIS_REQUEST_BYTES)
            .await
            .unwrap();
        assert_eq!(
            request.decode_receipt(&bytes).unwrap(),
            EntryReceipt::Committed {
                entry_hash: expected_tip
            }
        );
    }
    let member_log = RecoveryLogRequest::new(scope, None, 128, None).unwrap();
    let response = call_records(app, Some(candidate), CBOR, member_log.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), MAX_RECOVERY_LOG_BYTES)
        .await
        .unwrap();
    let page = RecoveryLogPage::decode(member_log, &bytes, None).unwrap();
    let log = page
        .verify_complete(scope, opened.genesis_signing_key, None)
        .unwrap();
    assert_eq!(log.tip(), (2, expected_tip));
    assert_eq!(log.device(identity.device), Some(&local.record()));
    empty(
        call_records(app, Some(outsider), CBOR, inspect.encode().unwrap()).await,
        StatusCode::FORBIDDEN,
    )
    .await;
    let response = call_records(app, Some(candidate), CBOR, inspect.encode().unwrap()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 256).await.unwrap();
    assert_eq!(inspect.decode_reference(&bytes).unwrap(), unit);
    let response = call_records(app, Some(candidate), CBOR, download.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), MAX_RETAINED_UNIT_RESPONSE_BYTES)
        .await
        .unwrap();
    assert!(download.decode_unit(&bytes, NonZeroU64::MIN, &unit).is_ok());

    let revision = [0x73; 32];
    let manifest = seal(
        &scope,
        NonZeroU64::MIN,
        &[3; 32],
        revision,
        UnitPosition::Manifest,
        b"next inventory",
    )
    .unwrap();
    let put = StagedUnitRequest::Put {
        scope,
        id: manifest.reference.id,
        bytes: &manifest.bytes,
    };
    assert_eq!(
        call_records(app, Some(candidate), CBOR, put.encode().unwrap())
            .await
            .status(),
        StatusCode::OK
    );
    let download_manifest = RetainedUnitRequest {
        scope,
        id: manifest.reference.id,
    };
    empty(
        call_records(app, Some(candidate), CBOR, download_manifest.encode()).await,
        StatusCode::NOT_FOUND,
    )
    .await;
    let next = EntryBody {
        actor: identity.device,
        operation: [0x53; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::new(3).unwrap(),
            previous: expected_tip,
            head: Head::new(
                revision,
                manifest.reference,
                vec![unit],
                Some([1; 20]),
                [2; 20],
            )
            .unwrap(),
        },
    }
    .sign(&scope, &signing)
    .unwrap();
    let next_tip = next.hash(&scope);
    let submit = PublicationRequest::publish(scope, next.clone()).unwrap();
    let lookup = PublicationRequest::read_receipt(scope, submit.operation());
    for input in [&submit, &lookup, &submit] {
        assert_eq!(
            publication_reply(app, candidate, input).await,
            EntryReceipt::Committed {
                entry_hash: next_tip
            }
        );
        empty(
            call_records(app, Some(outsider), CBOR, input.encode()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
    }
    let page_request = RecoveryLogRequest::new(scope, Some(expected_tip), 128, None).unwrap();
    let reply = call_records(app, Some(candidate), CBOR, page_request.encode()).await;
    assert_eq!(reply.status(), StatusCode::OK);
    let bytes = to_bytes(reply.into_body(), MAX_RECOVERY_LOG_BYTES)
        .await
        .unwrap();
    assert_eq!(
        RecoveryLogPage::decode(page_request, &bytes, None).unwrap(),
        RecoveryLogPage {
            tip: next_tip,
            entries: vec![(next, None)]
        }
    );
    for (request, reference) in [(download, unit), (download_manifest, manifest.reference)] {
        let response = call_records(app, Some(candidate), CBOR, request.encode()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), MAX_RETAINED_UNIT_RESPONSE_BYTES)
            .await
            .unwrap();
        request
            .decode_unit(&bytes, NonZeroU64::MIN, &reference)
            .unwrap();
    }
}

#[test]
fn creator_publishes_only_a_complete_first_head_and_resolves_exact_outcomes() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let second = sign_in(&app, &state, EMAIL, 2).await;
        let other = sign_in(&app, &state, "other@example.test", 3).await;
        let service = state.lock().await.store.v1_service_namespace();
        let ReservationResponse::Identity(identity) =
            reply(&app, &owner, ReservationRequest::Identify { service }).await
        else {
            panic!("expected authenticated identity")
        };
        let create = ReservationRequest::Reserve {
            scope: AccountScope {
                service,
                account: identity.account,
            },
            operation: [0x62; 32],
        };
        let ReservationResponse::Receipt(ReservationReceipt::Committed { copy }) =
            reply(&app, &owner, create).await
        else {
            panic!("expected copy reservation")
        };
        let scope = Scope {
            service,
            account: identity.account,
            copy,
        };
        let keys = Ed25519KeyPair::from_seed_unchecked(&[0x41; 32]).unwrap();
        let genesis_public: [u8; 32] = keys.public_key().as_ref().try_into().unwrap();
        let (recovery_key, sealed) = create_recovery(
            &scope,
            NonZeroU64::MIN,
            NonZeroU64::MIN,
            &[0x21; 32],
            &genesis_public,
        )
        .unwrap();
        let attachment = GenesisAttachment {
            record: sealed.record,
            ciphertext: &sealed.ciphertext,
        };
        let make_entry = |operation| {
            EntryBody {
                actor: identity.device,
                operation: [operation; 32],
                transition: Transition::Genesis {
                    creator: DeviceRecord {
                        device: identity.device,
                        signing_key: genesis_public,
                        hpke_key: [
                            9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                            0, 0, 0, 0, 0, 0, 0, 0,
                        ],
                    },
                    record_hash: sealed.record.hash(&scope),
                    restart: None,
                },
            }
            .sign(&scope, &keys)
            .unwrap()
        };
        let submit = |entry| {
            GenesisRequest::Submit(Box::new(
                GenesisSubmission::new(scope, entry, attachment).unwrap(),
            ))
        };
        let entry = make_entry(0x10);
        let read = ProvisionalLogRequest::new(scope, None, 1).unwrap();
        let genesis_lookup = GenesisRequest::ReadReceipt {
            scope,
            operation: entry.body().operation,
        };
        let unit = seal(
            &scope,
            NonZeroU64::MIN,
            &[0x21; 32],
            [0x12; 32],
            UnitPosition::Payload(0),
            b"synthetic content",
        )
        .unwrap();
        let put = StagedUnitRequest::Put {
            scope,
            id: unit.reference.id,
            bytes: &unit.bytes,
        };
        let inspect = StagedUnitRequest::Inspect {
            scope,
            id: unit.reference.id,
        };
        empty(
            call_records(&app, Some(&owner), CBOR, put.encode().unwrap()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        assert_eq!(
            genesis_reply(&app, &owner, &genesis_lookup).await,
            GenesisReceipt::NotRecorded
        );
        empty(
            call_records(&app, Some(&owner), CBOR, read.encode()).await,
            StatusCode::NOT_FOUND,
        )
        .await;
        for caller in [&second, &other] {
            for body in [
                submit(entry.clone()).encode(),
                genesis_lookup.encode(),
                read.encode(),
                put.encode().unwrap(),
                inspect.encode().unwrap(),
            ] {
                empty(
                    call_records(&app, Some(caller), CBOR, body).await,
                    StatusCode::FORBIDDEN,
                )
                .await;
            }
        }
        let forged = SignedEntry::from_parts(entry.body().clone(), [0; 64]).unwrap();
        empty(
            call_records(&app, Some(&owner), CBOR, submit(forged).encode()).await,
            StatusCode::BAD_REQUEST,
        )
        .await;
        let hash = entry.hash(&scope);
        let outcome = GenesisReceipt::Committed { entry_hash: hash };
        assert_eq!(
            genesis_reply(&app, &owner, &submit(entry.clone())).await,
            outcome
        );
        assert_eq!(genesis_reply(&app, &owner, &genesis_lookup).await, outcome);
        assert_eq!(
            genesis_reply(&app, &owner, &submit(entry.clone())).await,
            outcome
        );

        let competing = make_entry(0x11);
        let competing_lookup = GenesisRequest::ReadReceipt {
            scope,
            operation: competing.body().operation,
        };
        let refused = GenesisReceipt::Rejected(ReservationRejection::StaleState);
        assert_eq!(
            genesis_reply(&app, &owner, &submit(competing.clone())).await,
            refused
        );
        assert_eq!(
            genesis_reply(&app, &owner, &competing_lookup).await,
            refused
        );
        assert_eq!(
            genesis_reply(&app, &owner, &submit(competing)).await,
            refused
        );

        empty(
            call_records(&app, Some(&owner), CBOR, inspect.encode().unwrap()).await,
            StatusCode::NOT_FOUND,
        )
        .await;
        for request in [put, put, inspect] {
            let response = call_records(&app, Some(&owner), CBOR, request.encode().unwrap()).await;
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), MAX_GENESIS_REQUEST_BYTES)
                .await
                .unwrap();
            assert_eq!(request.decode_reference(&bytes).unwrap(), unit.reference);
        }
        let download = RetainedUnitRequest {
            scope,
            id: unit.reference.id,
        };
        empty(
            call_records(&app, Some(&owner), CBOR, download.encode()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let mut changed = unit.bytes.clone();
        *changed.last_mut().unwrap() ^= 1;
        let conflicting = StagedUnitRequest::Put {
            scope,
            id: unit.reference.id,
            bytes: &changed,
        };
        empty(
            call_records(&app, Some(&owner), CBOR, conflicting.encode().unwrap()).await,
            StatusCode::CONFLICT,
        )
        .await;
        empty(
            call_records(&app, Some(&second), CBOR, inspect.encode().unwrap()).await,
            StatusCode::FORBIDDEN,
        )
        .await;

        let after = ProvisionalLogRequest::new(scope, Some(hash), 1).unwrap();
        for (request, genesis) in [(read, Some((entry.clone(), sealed.record))), (after, None)] {
            assert_eq!(
                log_page(&app, &owner, request).await,
                CreatorLogPage {
                    tip: hash,
                    genesis,
                    publication: None
                }
            );
        }

        let manifest = seal(
            &scope,
            NonZeroU64::MIN,
            &[0x21; 32],
            unit.header.origin,
            UnitPosition::Manifest,
            b"synthetic manifest",
        )
        .unwrap();
        let head = Head::new(
            unit.header.origin,
            manifest.reference,
            vec![unit.reference],
            None,
            [1; 20],
        )
        .unwrap();
        let first = |operation| {
            EntryBody {
                actor: identity.device,
                operation: [operation; 32],
                transition: Transition::Publication {
                    counter: NonZeroU64::MIN,
                    previous: hash,
                    head: head.clone(),
                },
            }
            .sign(&scope, &keys)
            .unwrap()
        };
        let rejected = PublicationRequest::publish(scope, first(0x20)).unwrap();
        let rejected_lookup = PublicationRequest::read_receipt(scope, rejected.operation());
        let missing = EntryReceipt::Rejected(ReservationRejection::MissingMaterial);
        assert_eq!(publication_reply(&app, &owner, &rejected).await, missing);
        assert_eq!(log_page(&app, &owner, read).await.tip, hash);

        let put_manifest = StagedUnitRequest::Put {
            scope,
            id: manifest.reference.id,
            bytes: &manifest.bytes,
        };
        let response = call_records(&app, Some(&owner), CBOR, put_manifest.encode().unwrap()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(publication_reply(&app, &owner, &rejected).await, missing);
        assert_eq!(
            publication_reply(&app, &owner, &rejected_lookup).await,
            missing
        );

        let publication = first(0x21);
        let published_tip = publication.hash(&scope);
        let publish = PublicationRequest::publish(scope, publication.clone()).unwrap();
        let lookup = PublicationRequest::read_receipt(scope, publish.operation());
        for input in [&publish, &lookup] {
            empty(
                call_records(&app, Some(&second), CBOR, input.encode()).await,
                StatusCode::FORBIDDEN,
            )
            .await;
        }
        let committed = EntryReceipt::Committed {
            entry_hash: published_tip,
        };
        for input in [&publish, &lookup, &publish] {
            assert_eq!(publication_reply(&app, &owner, input).await, committed);
        }
        empty(
            call_records(&app, Some(&second), CBOR, download.encode()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let mut open_downloads = Vec::new();
        for _ in 0..4 {
            let response = call_records(&app, Some(&owner), CBOR, download.encode()).await;
            assert_eq!(response.status(), StatusCode::OK);
            open_downloads.push(response);
        }
        empty(
            call_records(&app, Some(&owner), CBOR, download.encode()).await,
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await;
        assert_eq!(publication_reply(&app, &owner, &lookup).await, committed);
        drop(open_downloads.pop());
        let response = call_records(&app, Some(&owner), CBOR, download.encode()).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), MAX_RETAINED_UNIT_RESPONSE_BYTES)
            .await
            .unwrap();
        assert_eq!(
            download
                .decode_unit(&bytes, NonZeroU64::MIN, &unit.reference)
                .unwrap(),
            unit.bytes
        );
        drop(open_downloads);

        let start = ProvisionalLogRequest::new(scope, None, 2).unwrap();
        assert_eq!(
            log_page(&app, &owner, start).await,
            CreatorLogPage {
                tip: published_tip,
                genesis: Some((entry.clone(), sealed.record)),
                publication: Some(publication.clone()),
            }
        );
        assert_eq!(
            log_page(&app, &owner, read).await,
            CreatorLogPage {
                tip: published_tip,
                genesis: Some((entry, sealed.record)),
                publication: None,
            }
        );
        assert_eq!(
            log_page(&app, &owner, after).await,
            CreatorLogPage {
                tip: published_tip,
                genesis: None,
                publication: Some(publication),
            }
        );
        let absent_anchor = ProvisionalLogRequest::new(scope, Some([0x42; 32]), 1).unwrap();
        empty(
            call_records(&app, Some(&owner), CBOR, absent_anchor.encode()).await,
            StatusCode::NOT_FOUND,
        )
        .await;
        recover_device(
            &app,
            scope,
            &second,
            &other,
            &recovery_key,
            published_tip,
            unit.reference,
        )
        .await;
        empty(
            sign_out(&app, Some(&format!("Bearer {owner}"))).await,
            StatusCode::NO_CONTENT,
        )
        .await;
        empty(
            call_records(&app, Some(&owner), CBOR, genesis_lookup.encode()).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
    });
}

#[test]
fn refuses_unknown_service_malformed_bodies_and_other_media_types() {
    fixture(async |state| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let service = state.lock().await.store.v1_service_namespace();
        let mut wrong_service = service;
        wrong_service[0] ^= 1;
        let wrong_deployment = ReservationRequest::Identify {
            service: wrong_service,
        }
        .encode();
        empty(
            call_records(&app, Some(&owner), CBOR, wrong_deployment).await,
            StatusCode::BAD_REQUEST,
        )
        .await;
        let input = ReservationRequest::Identify { service }.encode();
        empty(
            call_records(&app, Some(&owner), "application/json", input.clone()).await,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        )
        .await;
        let mut trailing = input;
        trailing.push(0);
        empty(
            call_records(&app, Some(&owner), CBOR, trailing).await,
            StatusCode::BAD_REQUEST,
        )
        .await;
        let _busy_writer = state.lock().await;
        for (bearer, status) in [
            (&owner[..], StatusCode::PAYLOAD_TOO_LARGE),
            (&"00".repeat(32), StatusCode::UNAUTHORIZED),
        ] {
            let request = Request::post(RECORDS)
                .header(header::CONTENT_TYPE, CBOR)
                .header(header::CONTENT_LENGTH, MAX_STAGED_UNIT_REQUEST_BYTES + 1)
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .body(Body::empty())
                .unwrap();
            empty(app.clone().oneshot(request).await.unwrap(), status).await;
        }
        empty(
            call_records(&app, None, CBOR, vec![0; MAX_STAGED_UNIT_REQUEST_BYTES + 1]).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
        empty(
            call_records(
                &app,
                Some(&owner),
                CBOR,
                vec![0; MAX_STAGED_UNIT_REQUEST_BYTES + 1],
            )
            .await,
            StatusCode::PAYLOAD_TOO_LARGE,
        )
        .await;
    });
}
