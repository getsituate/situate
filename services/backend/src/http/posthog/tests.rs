use axum::{Json, Router, http::StatusCode, routing::post};
use situate_sync_protocol::ReservationRejection::{MissingMaterial, StaleState, UnusableProof};

use super::{AnalyticsEvent::*, *};

#[test]
fn capture_contains_only_service_counts_and_bounded_rejection_categories() {
    assert_eq!(CAPTURE, "https://eu.i.posthog.com/i/v0/e/");
    for (event, name, extra) in [
        (AccountCreated, "sync_account_created", json!({})),
        (CopyPublished, "sync_copy_published", json!({})),
        (DeviceAdmitted, "sync_device_admitted", json!({})),
        (
            PairingRejected(UnusableProof),
            "sync_pairing_rejected",
            json!({"reason": "unusable_proof"}),
        ),
        (
            PublicationRejected {
                first: true,
                reason: MissingMaterial,
            },
            "sync_publication_rejected",
            json!({"phase": "initial", "reason": "missing_material"}),
        ),
        (
            PublicationRejected {
                first: false,
                reason: StaleState,
            },
            "sync_publication_rejected",
            json!({"phase": "update", "reason": "stale_state"}),
        ),
    ] {
        let mut properties = extra;
        properties["$process_person_profile"] = json!(false);
        properties["$geoip_disable"] = json!(true);
        assert_eq!(
            payload("synthetic", event),
            json!({
                "api_key": "synthetic",
                "distinct_id": "situate-sync-service",
                "event": name,
                "properties": properties,
            })
        );
    }
}

#[tokio::test]
async fn delivery_continues_after_a_failed_post_without_retrying_it() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/i/v0/e/", listener.local_addr().unwrap())
        .parse()
        .unwrap();
    let (observed, mut requests) = mpsc::channel(4);
    let app = Router::new().route(
        "/i/v0/e/",
        post(move |Json(body): Json<Value>| async move {
            observed.try_send(body).unwrap();
            StatusCode::SERVICE_UNAVAILABLE
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let connector = HttpsConnectorBuilder::new()
        .with_webpki_roots()
        .https_or_http()
        .enable_http1()
        .build();
    let (sender, receiver) = mpsc::channel(2);
    sender.try_send(AccountCreated).unwrap();
    sender.try_send(CopyPublished).unwrap();
    drop(sender);
    timeout(
        Duration::from_secs(5),
        forward(receiver, "synthetic".into(), endpoint, connector),
    )
    .await
    .unwrap();
    server.abort();
    assert_eq!(
        requests.try_recv().unwrap()["event"],
        "sync_account_created"
    );
    assert_eq!(requests.try_recv().unwrap()["event"], "sync_copy_published");
    assert!(requests.is_empty());
}
