use std::time::Duration;

use situate_backend::{Result, Store};

pub(crate) const SWEEP_INTERVAL: Duration = Duration::from_secs(60);

pub(crate) fn sweep(store: &mut Store) {
    report("admission", store.expire_admission());
    report(
        "deletion_verifications",
        store.expire_v1_deletion_verifications(),
    );
    match store.expire_staged_batch() {
        Ok(removed) if removed > 0 => tracing::info!(event = "uploads_expired", removed),
        result => report("staged_uploads", result.map(drop)),
    }
    report("diagnostic_reports", store.expire_reports());
    report("pairing_attempts", store.expire_pairing_batch());
    match store.collect_v1_retired_payloads() {
        Ok(removed) if removed > 0 => {
            tracing::info!(event = "superseded_payloads_collected", removed)
        }
        result => report("superseded_payloads", result.map(drop)),
    }
}

pub(crate) fn report(task: &'static str, result: Result<()>) {
    match result {
        Ok(()) => tracing::debug!(event = "retention_sweep_completed", task),
        Err(error) => tracing::warn!(
            event = "retention_sweep_failed",
            task,
            reason = error.diagnostic_code()
        ),
    }
}
