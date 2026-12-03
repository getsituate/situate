use situate_sync::V1PublicationOutcome;
use situate_sync_protocol::{
    CopyManagementAction, CopyManagementReply as Reply, CopyManagementRequest as Request, UuidV4,
};

use super::{restart::install_and_stage, *};

async fn management(app: &Router, caller: &str, request: Request) -> Reply {
    let response = call_records(app, Some(caller), CBOR, request.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    request
        .decode_reply(&to_bytes(response.into_body(), 160).await.unwrap())
        .unwrap()
}

async fn published_copy(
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

#[test]
fn ordinary_fence_targets_one_admitted_device_in_one_copy() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let owner = sign_in(&app, &state, EMAIL, 1).await;
        end_email_cooldown(&state, url, EMAIL).await;
        let manager = sign_in(&app, &state, EMAIL, 2).await;
        let (scope, entry, unit, target) = published_copy(&state, &app, &owner, [31; 32]).await;
        let (other, _, other_unit, manager_device) =
            published_copy(&state, &app, &manager, [32; 32]).await;
        let operation = [33; 32];
        let wrong_copy = Request::Fence {
            scope: other,
            operation,
            target,
        };
        assert_eq!(
            management(&app, &manager, wrong_copy).await,
            Reply::Rejected(ReservationRejection::InvalidTransition)
        );
        let fence = Request::Fence {
            scope,
            operation,
            target,
        };
        assert_eq!(management(&app, &manager, fence).await, Reply::Committed);
        assert_eq!(management(&app, &manager, fence).await, Reply::Committed);
        let lookup = Request::ReadReceipt {
            scope,
            action: CopyManagementAction::Fence,
            operation,
        };
        assert_eq!(management(&app, &manager, lookup).await, Reply::Committed);
        assert_eq!(management(&app, &owner, lookup).await, Reply::NotRecorded);
        assert_eq!(
            management(&app, &manager, wrong_copy).await,
            Reply::Rejected(ReservationRejection::InvalidTransition)
        );
        let changed = Request::Fence {
            scope,
            operation,
            target: manager_device,
        };
        assert_eq!(
            call_records(&app, Some(&manager), CBOR, changed.encode())
                .await
                .status(),
            StatusCode::CONFLICT
        );
        blocking(state.clone(), move |account| {
            let store = &mut account.store;
            let owner = store.authenticate(&owner).unwrap();
            let manager = store.authenticate(&manager).unwrap();
            assert!(matches!(
                store.publish_v1(&owner, scope, &entry),
                Err(situate_sync::Error::Denied)
            ));
            for session in [&owner, &manager] {
                assert!(matches!(
                    store.read_v1_retained_unit(session, scope, unit.id),
                    Err(situate_sync::Error::Denied)
                ));
            }
            assert!(
                store
                    .read_v1_retained_unit(&manager, other, other_unit.id)
                    .unwrap()
                    .is_some()
            );
            Ok(())
        })
        .await
        .unwrap();
    });
}
