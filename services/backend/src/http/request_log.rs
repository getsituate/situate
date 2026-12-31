use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

use axum::{
    extract::{MatchedPath, Request},
    http::Method,
    middleware::Next,
    response::Response,
};
use situate_sync_protocol::PairingPhase;
use tracing::{Instrument, Span, field::Empty};

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

pub(super) async fn observe(request: Request, next: Next) -> Response {
    let route = request.extensions().get::<MatchedPath>();
    let routine = route.is_none_or(|path| matches!(path.as_str(), "/healthz" | "/readyz"));
    let method = match *request.method() {
        Method::GET => "GET",
        Method::POST => "POST",
        Method::DELETE => "DELETE",
        Method::HEAD => "HEAD",
        Method::PUT => "PUT",
        _ => "OTHER",
    };
    let span = tracing::info_span!(
        "http_request",
        request_id = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed),
        route = route.map_or("unmatched", MatchedPath::as_str),
        method,
        operation = Empty,
        report_key_id = Empty,
        outcome = Empty,
        reason = Empty,
        phase = Empty,
    );
    async move {
        let started = Instant::now();
        let response = next.run(request).await;
        let status_code = response.status().as_u16();
        let elapsed_ms = started.elapsed().as_millis() as u64;
        if response.status().is_server_error() || status_code == 408 {
            tracing::warn!(event = "http_request_completed", status_code, elapsed_ms);
        } else if routine {
            tracing::debug!(event = "http_request_completed", status_code, elapsed_ms);
        } else {
            tracing::info!(event = "http_request_completed", status_code, elapsed_ms);
        }
        response
    }
    .instrument(span)
    .await
}

pub(super) fn operation(name: &'static str) {
    Span::current().record("operation", name);
}

pub(super) fn outcome(value: &'static str) {
    Span::current().record("outcome", value);
}

pub(super) fn reason(code: &'static str) {
    Span::current().record("reason", code);
}

pub(super) fn pairing_phase(phase: PairingPhase) {
    Span::current().record(
        "phase",
        match phase {
            PairingPhase::ApproverCommitment => "approver_commitment",
            PairingPhase::RecipientCommitment => "recipient_commitment",
            PairingPhase::ApproverSalt => "approver_salt",
            PairingPhase::RecipientSalt => "recipient_salt",
            PairingPhase::Confirmation => "confirmation",
            PairingPhase::Grant => "grant",
        },
    );
}

#[cfg(test)]
mod tests;
