use std::{io::ErrorKind, time::Duration};

use situate_core::diagnostics::{EventInput, Level};
use tauri::{AppHandle, Runtime};

use super::{
    DownloadError, ExchangeError, PrepareError, PublicationError, RecordError, RecoveryError,
};

#[derive(Clone, Copy)]
pub(super) struct Failure {
    stage: &'static str,
    code: &'static str,
    http_status: Option<u16>,
    pub(super) retryable: bool,
}

impl Failure {
    pub(super) const fn new(stage: &'static str, code: &'static str) -> Self {
        Self {
            stage,
            code,
            http_status: None,
            retryable: false,
        }
    }

    pub(super) fn io(stage: &'static str, kind: ErrorKind) -> Self {
        let code = match kind {
            ErrorKind::WouldBlock => "contention",
            ErrorKind::PermissionDenied => "permission_denied",
            ErrorKind::NotFound => "not_found",
            ErrorKind::InvalidData | ErrorKind::InvalidInput => "invalid_input",
            ErrorKind::TimedOut => "timeout",
            ErrorKind::StorageFull => "storage_full",
            _ => "io",
        };
        Self {
            retryable: kind == ErrorKind::WouldBlock,
            ..Self::new(stage, code)
        }
    }

    fn record(stage: &'static str, error: RecordError) -> Self {
        let (code, http_status) = error.diagnostic();
        let retryable = matches!(
            error,
            RecordError::ReadTimeout
                | RecordError::ReadConnectionFailed
                | RecordError::SessionReadTimeout
                | RecordError::Rejected(reqwest::StatusCode::SERVICE_UNAVAILABLE)
        );
        Self {
            retryable,
            http_status,
            ..Self::new(stage, code)
        }
    }

    pub(super) fn exchange(error: &ExchangeError) -> Self {
        match error {
            ExchangeError::Records(error) => Self::record("sync_session", *error),
            ExchangeError::AccountChanged => Self::new("sync_session", "client_mismatch"),
            ExchangeError::AccessUnknown(error) => Self::record("sync_log", *error),
            ExchangeError::Recovery(RecoveryError::Transport(error)) => {
                Self::record("sync_log", *error)
            }
            ExchangeError::Recovery(RecoveryError::Storage(error)) => {
                Self::io("sync_log", error.kind())
            }
            ExchangeError::Recovery(RecoveryError::KeyStorageTimeout) => Self {
                retryable: true,
                ..Self::new("sync_log", "key_storage_timeout")
            },
            ExchangeError::Recovery(_) | ExchangeError::RemoteHeadMissing => {
                Self::new("sync_log", "unavailable")
            }
            ExchangeError::Storage(error) => Self::io("sync_checkpoint", error.kind()),
            ExchangeError::Capture(
                PrepareError::Storage(error)
                | PrepareError::Content(super::ContentError::Io(error)),
            ) => Self::io("sync_capture", error.kind()),
            ExchangeError::Capture(PrepareError::SourceBusy) => {
                Self::io("sync_capture", ErrorKind::WouldBlock)
            }
            ExchangeError::Capture(PrepareError::SourceChanged) => Self {
                retryable: true,
                ..Self::new("sync_capture", "changed")
            },
            ExchangeError::Capture(PrepareError::Capacity | PrepareError::ProcessingLimit) => {
                Self::new("sync_capture", "snapshot_limit")
            }
            ExchangeError::Capture(_) => Self::new("sync_capture", "preparation"),
            ExchangeError::Download(
                DownloadError::Transport(error)
                | DownloadError::Recovery(RecoveryError::Transport(error)),
            ) => Self::record("sync_download", *error),
            ExchangeError::Download(
                DownloadError::Staging(error)
                | DownloadError::Assembly(situate_sync_protocol::assembly::AssemblyError::Staging(
                    error,
                )),
            ) => Self::io("sync_download", error.kind()),
            ExchangeError::Download(DownloadError::RevisionChanged) => Self {
                retryable: true,
                ..Self::new("sync_download", "changed")
            },
            ExchangeError::Download(_) => Self::new("sync_download", "response_invalid"),
            ExchangeError::Reconstruction(_) => Self::new("sync_reconstruct", "preparation"),
            ExchangeError::Publication(error) => Self {
                retryable: false,
                ..match error {
                    PublicationError::Transport(error) => Self::record("sync_publish", *error),
                    PublicationError::Storage(error) => Self::io("sync_publish", error.kind()),
                    PublicationError::Rejected(reason) => Self::new(
                        "sync_publish",
                        match reason {
                            super::ReservationRejection::StaleState => "conflict",
                            super::ReservationRejection::UnusableProof => "permission_denied",
                            super::ReservationRejection::MissingMaterial => "not_found",
                            super::ReservationRejection::Capacity => "storage_full",
                            super::ReservationRejection::InvalidTransition => "invalid_input",
                        },
                    ),
                    _ => Self::new("sync_publish", "outcome_unknown"),
                }
            },
            ExchangeError::ApplyInterrupted => Self::new("sync_apply", "interrupted"),
            ExchangeError::Apply(_) => Self::new("sync_apply", "conflict"),
            ExchangeError::Closed | ExchangeError::NotLinked => {
                Self::new("sync_admission", "cancelled")
            }
            ExchangeError::SigningKey => Self::new("sync_publish", "credential_unavailable"),
            ExchangeError::WorkspaceMismatch => Self::new("sync_admission", "scope_invalid"),
        }
    }
}

pub(super) fn record<R: Runtime>(
    app: &AppHandle<R>,
    failure: Option<Failure>,
    duration: Duration,
    attempt: u8,
    retrying: bool,
) {
    crate::diagnostics::application_event(app, event(failure, duration, attempt, retrying));
}

fn event(failure: Option<Failure>, duration: Duration, attempt: u8, retrying: bool) -> EventInput {
    use serde_json::json;
    let mut attributes = serde_json::Map::from_iter([
        ("attempt".into(), json!(attempt)),
        (
            "duration_ms".into(),
            json!(duration.as_millis().min(86_400_000) as u64),
        ),
        (
            "outcome".into(),
            json!(if failure.is_some() {
                "failure"
            } else {
                "success"
            }),
        ),
    ]);
    if let Some(failure) = failure {
        attributes.insert("stage".into(), json!(failure.stage));
        attributes.insert("error_code".into(), json!(failure.code));
        if let Some(status) = failure.http_status {
            attributes.insert("http_status".into(), json!(status));
        }
    }
    crate::diagnostics::event(
        if retrying {
            "operation.retry"
        } else {
            "sync.finished"
        },
        "sync",
        if failure.is_some() {
            Level::Warn
        } else {
            Level::Info
        },
        0,
        None,
        attributes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_editor_keeps_synchronization_checking() {
        use crate::sync_account::upload::capture_open_workspace;
        use crate::workspaces::sync_capture_tests::{Source, WINDOW};

        let source = Source::new();
        let capture = || {
            capture_open_workspace(
                &source.state,
                WINDOW,
                &source.authorization,
                || false,
                source.data.path(),
            )
        };
        let (_, files) = source.authorization.file_context();
        let failure = crate::files::with_test_editor_lock(&files, || capture().err().unwrap());
        let error = ExchangeError::Capture(failure);
        let failure = Failure::exchange(&error);
        let record = event(Some(failure), Duration::ZERO, 1, true);
        assert!(record.is_valid());
        assert_eq!(record.attributes["stage"], "sync_capture");
        assert_eq!(record.attributes["error_code"], "contention");
        assert!(failure.retryable);
        assert!(matches!(
            super::super::classify(&error),
            super::super::Phase::Checking
        ));
        assert!(capture().is_ok());
    }

    #[test]
    fn retry_event_contains_only_the_admitted_failure_category() {
        let error = ExchangeError::Storage(std::io::Error::new(
            ErrorKind::WouldBlock,
            "private payload",
        ));
        let failure = Failure::exchange(&error);
        assert!(failure.retryable);
        let entry = event(Some(failure), Duration::from_millis(45), 1, true);
        assert!(entry.is_valid());
        assert_eq!(entry.event, "operation.retry");
        assert_eq!(
            serde_json::Value::Object(entry.attributes),
            serde_json::json!({
                "attempt": 1,
                "duration_ms": 45,
                "outcome": "failure",
                "stage": "sync_checkpoint",
                "error_code": "contention"
            })
        );
    }

    #[test]
    fn a_lost_publication_reply_is_logged_but_not_automatically_retried() {
        let failure = Failure::exchange(&ExchangeError::Publication(PublicationError::Transport(
            RecordError::Indeterminate,
        )));
        assert!(!failure.retryable);
        let entry = event(Some(failure), Duration::ZERO, 1, false);
        assert!(entry.is_valid());
        assert_eq!(entry.event, "sync.finished");
        assert_eq!(entry.attributes["stage"], "sync_publish");
        assert_eq!(entry.attributes["error_code"], "outcome_unknown");
    }
}
