use std::time::Duration;

use axum::{
    body::Body,
    http::{Request, Uri, header},
};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::TokioExecutor,
};
use serde_json::{Value, json};
use situate_backend::AnalyticsEvent;
use tokio::{runtime::Runtime, sync::mpsc, time::timeout};

use super::reservations::rejection_code;

const CAPTURE: &str = "https://eu.i.posthog.com/i/v0/e/";

pub(super) fn start(runtime: &Runtime, token: String) -> mpsc::Sender<AnalyticsEvent> {
    let (sender, receiver) = mpsc::channel(128);
    let https = HttpsConnectorBuilder::new()
        .with_webpki_roots()
        .https_only()
        .enable_http1()
        .build();
    runtime.spawn(forward(receiver, token, Uri::from_static(CAPTURE), https));
    sender
}

async fn forward(
    mut receiver: mpsc::Receiver<AnalyticsEvent>,
    token: String,
    endpoint: Uri,
    connector: HttpsConnector<HttpConnector>,
) {
    let client = Client::builder(TokioExecutor::new())
        .retry_canceled_requests(false)
        .build(connector);
    while let Some(event) = receiver.recv().await {
        let request = Request::post(&endpoint)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(payload(&token, event).to_string()))
            .expect("fixed PostHog request headers and URI");
        let result = timeout(Duration::from_secs(3), client.request(request)).await;
        if !matches!(result, Ok(Ok(response)) if response.status().is_success()) {
            tracing::warn!(event = "posthog_delivery_failed");
        }
    }
}

fn payload(token: &str, event: AnalyticsEvent) -> Value {
    let mut properties = json!({
        "$process_person_profile": false,
        "$geoip_disable": true,
    });
    let name = match event {
        AnalyticsEvent::AccountCreated => "sync_account_created",
        AnalyticsEvent::CopyPublished => "sync_copy_published",
        AnalyticsEvent::DeviceAdmitted => "sync_device_admitted",
        AnalyticsEvent::PairingRejected(reason) => {
            properties["reason"] = rejection_code(reason).into();
            "sync_pairing_rejected"
        }
        AnalyticsEvent::PublicationRejected { first, reason } => {
            properties["phase"] = if first { "initial" } else { "update" }.into();
            properties["reason"] = rejection_code(reason).into();
            "sync_publication_rejected"
        }
    };
    json!({
        "api_key": token,
        "event": name,
        "distinct_id": "situate-sync-service",
        "properties": properties,
    })
}

#[cfg(test)]
mod tests;
