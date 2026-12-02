use std::num::NonZeroU64;

use ring::signature::{Ed25519KeyPair, KeyPair};
use situate_sync_protocol::{
    AccountScope, DeviceRecord, EntryBody, GenesisAttachment, GenesisReceipt, GenesisRequest,
    GenesisSubmission, MAX_GENESIS_REQUEST_BYTES, MAX_STAGED_UNIT_REQUEST_BYTES,
    ProvisionalLogPage, ProvisionalLogRequest, ReservationReceipt, ReservationRejection,
    ReservationRequest, ReservationResponse, Scope, SignedEntry, StagedUnitRequest, Transition,
    UnitPosition, create_recovery, seal,
};

use super::{
    workspace::{end_email_cooldown, sign_in},
    *,
};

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
        empty(legacy, StatusCode::FORBIDDEN).await;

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

#[test]
fn accepts_only_the_reservation_creators_genesis_and_reads_its_exact_result() {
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
        let (_, sealed) = create_recovery(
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
        for (request, genesis) in [(read, Some((entry, sealed.record))), (after, None)] {
            let response = call_records(&app, Some(&owner), CBOR, request.encode()).await;
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), MAX_GENESIS_REQUEST_BYTES)
                .await
                .unwrap();
            assert_eq!(
                ProvisionalLogPage::decode(request, &bytes).unwrap(),
                ProvisionalLogPage { tip: hash, genesis }
            );
        }
        let absent_anchor = ProvisionalLogRequest::new(scope, Some([0x42; 32]), 1).unwrap();
        empty(
            call_records(&app, Some(&owner), CBOR, absent_anchor.encode()).await,
            StatusCode::NOT_FOUND,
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
