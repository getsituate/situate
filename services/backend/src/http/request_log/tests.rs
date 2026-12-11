use std::{
    io,
    sync::{Arc, Mutex},
};

use axum::{Router, body::Body, http::StatusCode, middleware, routing::get};
use serde_json::Value;
use tower::ServiceExt;
use tracing::{instrument::WithSubscriber, level_filters::LevelFilter};

use super::*;

#[derive(Clone, Default)]
struct Output(Arc<Mutex<Vec<u8>>>);

impl io::Write for Output {
    fn write(&mut self, message: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(message)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

async fn capture(level: LevelFilter) -> (String, Vec<Value>) {
    let output = Output::default();
    let subscriber = crate::logging::subscriber(level, {
        let output = output.clone();
        move || output.clone()
    });
    async {
        let router = Router::new()
            .route("/copies/{copy}", get(|| async { StatusCode::OK }))
            .route("/healthz", get(|| async { StatusCode::OK }))
            .route(
                "/records",
                get(|| async {
                    operation("stage_unit");
                    reason("capacity");
                    StatusCode::INSUFFICIENT_STORAGE
                }),
            )
            .layer(middleware::from_fn(observe));
        for (uri, status) in [
            ("/copies/private-copy?key=private-query", StatusCode::OK),
            ("/healthz", StatusCode::OK),
            ("/records", StatusCode::INSUFFICIENT_STORAGE),
        ] {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header("authorization", "Bearer private-bearer")
                        .header("x-request-id", "private-correlation")
                        .body(Body::from("private-body"))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), status);
        }
        let raw = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
        let entries = raw
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        (raw, entries)
    }
    .with_subscriber(subscriber)
    .await
}

#[tokio::test]
async fn http_logs_use_route_templates_and_server_generated_request_ids() {
    let (raw, entries) = capture(LevelFilter::INFO).await;
    assert!(!raw.contains("private-"));
    assert_eq!(entries.len(), 2);
    let copy = &entries[0];
    let record = &entries[1];
    assert_eq!(copy["event"], "http_request_completed");
    assert_eq!(copy["span"]["route"], "/copies/{copy}");
    assert_eq!(copy["span"]["method"], "GET");
    assert_eq!(copy["status_code"], 200);
    assert!(copy["elapsed_ms"].is_u64());
    assert_ne!(
        copy["span"]["request_id"].as_u64().unwrap(),
        record["span"]["request_id"].as_u64().unwrap(),
    );
    assert_eq!(record["span"]["reason"], "capacity");
    assert_eq!(record["status_code"], 507);
}

#[tokio::test]
async fn log_levels_hide_routine_events_without_losing_context_for_errors() {
    let (_, entries) = capture(LevelFilter::WARN).await;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["level"], "WARN");
    assert_eq!(entries[0]["span"]["route"], "/records");
    assert_eq!(entries[0]["span"]["operation"], "stage_unit");

    let (_, entries) = capture(LevelFilter::DEBUG).await;
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[1]["level"], "DEBUG");
    assert_eq!(entries[1]["span"]["route"], "/healthz");

    let (raw, entries) = capture(LevelFilter::OFF).await;
    assert!(raw.is_empty());
    assert!(entries.is_empty());
}
