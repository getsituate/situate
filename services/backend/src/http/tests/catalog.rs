use situate_sync_protocol::{AccountScope, CopyCatalogPage, CopyCatalogRequest};

use super::*;

#[test]
fn catalog_routes_only_authenticated_canonical_account_requests() {
    fixture(async |state| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        let other = sign_in(&app, &state, "other@example.test", 2).await;
        let service = state.lock().await.store.v1_service_namespace();
        let ReservationResponse::Identity(identity) =
            reply(&app, &owner, ReservationRequest::Identify { service }).await
        else {
            panic!("expected authenticated identity");
        };
        let scope = AccountScope {
            service,
            account: identity.account,
        };
        let request = CopyCatalogRequest::new(scope, None, 2).unwrap();
        let response = call_records(&app, Some(&owner), CBOR, request.encode()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], CBOR);
        let bytes = to_bytes(response.into_body(), 128).await.unwrap();
        assert!(
            CopyCatalogPage::decode(request, &bytes)
                .unwrap()
                .rows
                .is_empty()
        );

        empty(
            call_records(&app, Some(&other), CBOR, request.encode()).await,
            StatusCode::FORBIDDEN,
        )
        .await;
        let wrong_deployment = CopyCatalogRequest::new(
            AccountScope {
                service: [0; 32],
                ..scope
            },
            None,
            2,
        )
        .unwrap();
        empty(
            call_records(&app, Some(&owner), CBOR, wrong_deployment.encode()).await,
            StatusCode::BAD_REQUEST,
        )
        .await;
        let mut malformed = request.encode();
        *malformed.last_mut().unwrap() = 0;
        empty(
            call_records(&app, None, CBOR, malformed.clone()).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
        empty(
            call_records(&app, Some(&owner), CBOR, malformed).await,
            StatusCode::BAD_REQUEST,
        )
        .await;

        empty(
            sign_out(&app, Some(&format!("Bearer {owner}"))).await,
            StatusCode::NO_CONTENT,
        )
        .await;
        empty(
            call_records(&app, Some(&owner), CBOR, request.encode()).await,
            StatusCode::UNAUTHORIZED,
        )
        .await;
    });
}
