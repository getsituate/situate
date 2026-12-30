use std::{
    io::ErrorKind,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use situate_core::diagnostics::{EventInput, Level, OperationContext};
use tauri::{AppHandle, Runtime};
use uuid::Uuid;

use super::{
    ApplyError, AssemblyError, Check, ContentError, DownloadError, ExchangeError, Phase,
    PrepareError, PreviousReason, PublicationError, ReconstructionError, RecordError,
    RecoveryError, ReservationRejection, invalid_plugin_manifest, required_update,
};

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Problem {
    id: Uuid,
    #[serde(flatten)]
    failure: Failure,
    first_at: u64,
    last_at: u64,
    failed_checks: u32,
    version: &'static str,
    platform: &'static str,
}

impl Problem {
    pub(super) fn phase(self) -> Phase {
        self.failure.phase
    }
}

impl Check {
    fn previous_problem(self, failure: Failure) -> Option<Problem> {
        self.previous.filter(|prior| prior.failure == failure)
    }

    fn trace_id(self, failure: Failure) -> Uuid {
        self.previous_problem(failure)
            .map_or(self.trace, |prior| prior.id)
    }

    pub(super) fn problem(self, failure: Failure) -> Problem {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let prior = self.previous_problem(failure);
        Problem {
            id: self.trace_id(failure),
            failure,
            first_at: prior.map_or(now, |p| p.first_at),
            last_at: now,
            failed_checks: prior.map_or(1, |p| p.failed_checks.saturating_add(1)),
            version: situate_core::application_version(),
            platform: std::env::consts::OS,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Failure {
    stage: &'static str,
    code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    http_status: Option<u16>,
    #[serde(skip)]
    pub(super) phase: Phase,
    #[serde(skip)]
    pub(super) reason: Option<PreviousReason>,
    #[serde(skip)]
    pub(super) retryable: bool,
}

impl Failure {
    pub(super) const fn new(stage: &'static str, code: &'static str) -> Self {
        Self {
            stage,
            code,
            http_status: None,
            phase: Phase::Unavailable,
            reason: None,
            retryable: false,
        }
    }

    pub(super) fn with_phase(self, phase: Phase) -> Self {
        Self { phase, ..self }
    }

    pub(super) fn io(stage: &'static str, kind: ErrorKind) -> Self {
        let code = match kind {
            ErrorKind::WouldBlock => "contention",
            ErrorKind::PermissionDenied => "permission_denied",
            ErrorKind::NotFound => "not_found",
            ErrorKind::InvalidData | ErrorKind::InvalidInput => "invalid_input",
            ErrorKind::TimedOut => "timeout",
            ErrorKind::StorageFull => {
                return Self::new(stage, "storage_full").with_phase(Phase::LocalStorageFull);
            }
            _ => "io",
        };
        Self {
            retryable: kind == ErrorKind::WouldBlock,
            ..Self::new(stage, code)
        }
    }

    fn record(stage: &'static str, error: RecordError) -> Self {
        use reqwest::StatusCode;
        let (code, http_status) = error.diagnostic();
        let phase = match error {
            RecordError::SessionExpired | RecordError::Rejected(StatusCode::UNAUTHORIZED) => {
                Phase::SignInRequired
            }
            RecordError::Rejected(StatusCode::INSUFFICIENT_STORAGE) => Phase::ServiceStorageFull,
            RecordError::Busy => Phase::Checking,
            RecordError::ReadTimeout | RecordError::ReadConnectionFailed => Phase::ConnectionFailed,
            RecordError::Rejected(status) if status.is_server_error() => Phase::ConnectionFailed,
            _ => Phase::Unavailable,
        };
        let retryable = matches!(
            error,
            RecordError::ReadTimeout
                | RecordError::ReadConnectionFailed
                | RecordError::SessionReadTimeout
                | RecordError::Rejected(StatusCode::SERVICE_UNAVAILABLE)
        );
        Self {
            phase,
            retryable,
            http_status,
            ..Self::new(stage, code)
        }
    }

    fn incoming(stage: &'static str, cause: &std::io::Error) -> Self {
        if required_update(cause).is_some() {
            return Self::new(stage, "update_required").with_phase(Phase::UpdateRequired);
        }
        Self::io(stage, cause.kind())
    }

    pub(super) fn exchange(error: &ExchangeError) -> Self {
        match error {
            ExchangeError::Records(error) => Self::record("sync_session", *error),
            ExchangeError::AccountChanged => Self {
                reason: Some(PreviousReason::AccountChanged),
                ..Self::new("sync_session", "client_mismatch")
            },
            ExchangeError::AccessUnknown(error) => Self {
                reason: Some(PreviousReason::AccessUnknown),
                ..Self::record("sync_log", *error)
            },
            ExchangeError::BlockedProbe(error)
            | ExchangeError::Recovery(RecoveryError::Transport(error)) => {
                Self::record("sync_log", *error)
            }
            ExchangeError::Recovery(RecoveryError::Storage(error)) => {
                Self::io("sync_log", error.kind())
            }
            ExchangeError::Recovery(RecoveryError::Pending) => {
                Self::new("sync_log", "unavailable").with_phase(Phase::Pending)
            }
            ExchangeError::Recovery(RecoveryError::KeyStorageTimeout) => Self {
                retryable: true,
                ..Self::new("sync_log", "key_storage_timeout")
            },
            ExchangeError::Recovery(_) | ExchangeError::RemoteHeadMissing => {
                Self::new("sync_log", "unavailable")
            }
            ExchangeError::Storage(error) => Self::incoming("sync_checkpoint", error),
            ExchangeError::Capture(
                PrepareError::Storage(error) | PrepareError::Content(ContentError::Io(error)),
            ) => Self::io("sync_capture", error.kind()),
            ExchangeError::Capture(PrepareError::SourceBusy) => {
                Self::io("sync_capture", ErrorKind::WouldBlock).with_phase(Phase::Checking)
            }
            ExchangeError::Capture(PrepareError::SourceChanged) => Self::changed("sync_capture"),
            ExchangeError::Capture(PrepareError::Capacity | PrepareError::ProcessingLimit) => {
                Self::new("sync_capture", "snapshot_limit").with_phase(Phase::SnapshotTooLarge)
            }
            ExchangeError::Capture(_) => Self::new("sync_capture", "preparation"),
            ExchangeError::Download(
                DownloadError::Transport(error)
                | DownloadError::Recovery(RecoveryError::Transport(error)),
            ) => Self::record("sync_download", *error),
            ExchangeError::Download(
                DownloadError::Staging(error)
                | DownloadError::Assembly(AssemblyError::Staging(error))
                | DownloadError::Recovery(RecoveryError::Storage(error)),
            ) => Self::io("sync_download", error.kind()),
            ExchangeError::Download(DownloadError::RevisionChanged) => {
                Self::changed("sync_download")
            }
            ExchangeError::Download(DownloadError::Recovery(_)) => {
                Self::new("sync_download", "unavailable")
            }
            ExchangeError::Download(_) => {
                Self::new("sync_download", "response_invalid").with_phase(Phase::DownloadInvalid)
            }
            ExchangeError::Reconstruction(
                ReconstructionError::Storage(error)
                | ReconstructionError::Content(ContentError::Io(error)),
            ) => {
                if invalid_plugin_manifest(error) {
                    Self::new("sync_reconstruct", "invalid_plugin_manifest")
                        .with_phase(Phase::PluginManifestUnreadable)
                } else {
                    Self::incoming("sync_reconstruct", error)
                }
            }
            ExchangeError::Reconstruction(_) => {
                Self::new("sync_reconstruct", "preparation").with_phase(Phase::DownloadInvalid)
            }
            ExchangeError::Publication(error) => Self {
                retryable: false,
                ..match error {
                    PublicationError::Transport(RecordError::Indeterminate)
                    | PublicationError::Unconfirmed => Self::new("sync_publish", "outcome_unknown")
                        .with_phase(Phase::UploadUnconfirmed),
                    PublicationError::Transport(error) => Self::record("sync_publish", *error),
                    PublicationError::Storage(error) => Self::io("sync_publish", error.kind()),
                    PublicationError::Rejected(reason) => Self::new(
                        "sync_publish",
                        match reason {
                            ReservationRejection::StaleState => "conflict",
                            ReservationRejection::UnusableProof => "permission_denied",
                            ReservationRejection::MissingMaterial => "not_found",
                            ReservationRejection::Capacity => {
                                return Self::new("sync_publish", "storage_full")
                                    .with_phase(Phase::ServiceStorageFull);
                            }
                            ReservationRejection::InvalidTransition => "invalid_input",
                        },
                    ),
                    _ => Self::new("sync_publish", "outcome_unknown"),
                }
            },
            ExchangeError::ApplyInterrupted => {
                Self::new("sync_apply", "interrupted").with_phase(Phase::ApplyInterrupted)
            }
            ExchangeError::Apply(ApplyError::Content(ContentError::Io(error))) => {
                Self::io("sync_apply", error.kind())
            }
            ExchangeError::Apply(_) => Self::new("sync_apply", "conflict"),
            ExchangeError::Closed | ExchangeError::NotLinked => {
                Self::new("sync_admission", "cancelled")
            }
            ExchangeError::SigningKey => Self::new("sync_publish", "credential_unavailable"),
            ExchangeError::WorkspaceMismatch => Self::new("sync_admission", "scope_invalid"),
        }
    }

    fn changed(stage: &'static str) -> Self {
        Self {
            retryable: true,
            phase: Phase::Checking,
            ..Self::new(stage, "changed")
        }
    }
}

pub(super) fn record<R: Runtime>(
    app: &AppHandle<R>,
    check: Check,
    failure: Option<Failure>,
    duration: Duration,
    attempt: u8,
    retrying: bool,
) {
    let mut entry = event(failure, duration, attempt, retrying);
    if let Some(failure) = failure {
        entry.context = Some(OperationContext {
            trace_id: check.trace_id(failure).to_string(),
            span_id: Uuid::new_v4().to_string(),
            parent_span_id: None,
            initiator: "background".into(),
        });
    }
    crate::diagnostics::application_event(app, entry);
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
    fn repeated_failed_checks_share_only_safe_diagnostics_until_recovery() {
        use super::super::{Outcome, State};
        let binding = Uuid::new_v4();
        let mut state = State::new(binding, false);
        let failure = Failure::exchange(&ExchangeError::Storage(std::io::Error::other(
            "private payload",
        )));
        let mut observe = |failure| {
            let check = state.begin().unwrap();
            let status = state.finish(check, Outcome::failed(failure)).unwrap();
            let problem = status.problem.unwrap();
            assert_eq!(problem.id, check.trace_id(failure));
            state.request(false, false).unwrap();
            assert!(state.status.problem.is_none());
            problem
        };
        let first = observe(failure);
        let next = observe(failure);
        assert_eq!(first.id, next.id);
        assert_eq!(next.failed_checks, 2);
        assert_eq!(first.first_at, next.first_at);
        let details = serde_json::to_string(&next).unwrap();
        assert!(!details.contains("private payload") && !details.contains(&binding.to_string()));
        let other = observe(Failure::exchange(&ExchangeError::Records(
            RecordError::ReadConnectionFailed,
        )));
        assert_ne!(other.id, first.id);
        assert_eq!(other.failed_checks, 1);
        let check = state.begin().unwrap();
        let status = state.finish(check, Outcome::new(Phase::Quiet)).unwrap();
        assert!(status.problem.is_none() && state.last_problem.is_none());
    }

    #[test]
    fn compatibility_failures_have_distinct_admitted_codes() {
        use situate_core::plugins::PluginError;
        let error = ExchangeError::Reconstruction(
            std::io::Error::other(PluginError::InvalidManifest).into(),
        );
        let failure = Failure::exchange(&error);
        let entry = event(Some(failure), Duration::ZERO, 1, false);
        assert!(entry.is_valid());
        assert_eq!(entry.attributes["error_code"], "invalid_plugin_manifest");
        assert_eq!(entry.attributes["stage"], "sync_reconstruct");
    }

    #[test]
    fn staging_an_incoming_package_reports_local_storage_exhaustion() {
        let error = ExchangeError::incoming(ContentError::Io(ErrorKind::StorageFull.into()));
        let failure = Failure::exchange(&error);
        let entry = event(Some(failure), Duration::ZERO, 1, false);
        assert!(entry.is_valid());
        assert_eq!(entry.attributes["stage"], "sync_reconstruct");
        assert_eq!(entry.attributes["error_code"], "storage_full");
        assert!(matches!(failure.phase, Phase::LocalStorageFull));
    }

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
        assert!(matches!(failure.phase, super::super::Phase::Checking));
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
