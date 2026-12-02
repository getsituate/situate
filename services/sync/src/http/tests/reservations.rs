use situate_sync_protocol::{
    AccountScope, ReservationReceipt, ReservationRequest, ReservationResponse,
};

use super::{workspace::sign_in, *};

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
            call_records(&app, None, CBOR, vec![0; 129]).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
        empty(
            call_records(&app, Some(&owner), CBOR, vec![0; 129]).await,
            StatusCode::PAYLOAD_TOO_LARGE,
        )
        .await;
    });
}
