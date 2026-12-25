use super::*;
use crate::diagnostics::{BoundContext, Destination, FileDestination, Record};
use serde_json::{Value, json};
use std::{fs, io::Write};
use uuid::Uuid;

fn id(value: u128) -> String {
    Uuid::from_u128(value).to_string()
}

fn record(seq: u64, origin: Origin, event: &str, category: &str, attrs: Value) -> Record {
    let level = if event == "runtime.failed" || attrs["outcome"] == "failure" {
        Level::Error
    } else {
        Level::Info
    };
    Record {
        input: EventInput {
            schema_version: 1,
            event: event.into(),
            category: category.into(),
            level,
            timestamp_ms: 99_999,
            sequence: seq,
            context: None,
            attributes: attrs.as_object().unwrap().clone(),
        },
        identity: HostIdentity {
            device_id: id(1),
            session_id: id(2),
            app_version: "0.1.6".into(),
            platform: "macos".into(),
            platform_version: "25.1".into(),
        },
        bound: BoundContext {
            origin,
            workspace_id: None,
        },
        producer_id: id(3),
        collector_sequence: seq,
        received_at_ms: 1_000 + seq,
    }
}

fn script(seq: u64) -> Record {
    record(
        seq,
        Origin::Frontend,
        "runtime.failed",
        "app",
        json!({
            "boundary": "script", "error_code": "unknown",
        }),
    )
}

fn conversation(
    seq: u64,
    event: &str,
    action: &str,
    outcome: &str,
    code: Option<&str>,
    workspace: u128,
) -> Record {
    let mut attrs = json!({"component": "conversation", "action": action, "outcome": outcome});
    if let Some(code) = code {
        attrs["error_code"] = json!(code);
    }
    let mut record = record(seq, Origin::Native, event, "storage", attrs);
    record.bound.workspace_id = Some(id(workspace));
    record
}

fn correlate(record: &mut Record, span: u128, parent: Option<u128>) {
    record.input.context = Some(crate::diagnostics::OperationContext {
        trace_id: id(100),
        span_id: id(span),
        parent_span_id: parent.map(id),
        initiator: "user".into(),
    });
}

fn line(record: &Record) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(record).unwrap();
    bytes.push(b'\n');
    bytes
}

#[test]
fn unexpected_findings_exclude_expected_and_recovered_operations() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("diagnostics");
    let mut writer = FileDestination::open(&dir).unwrap();
    let background = record(
        5,
        Origin::Native,
        "runtime.failed",
        "app",
        json!({
            "boundary": "task", "error_code": "io",
        }),
    );
    let mut interrupted = background.clone();
    interrupted.input.level = Level::Warn;
    interrupted.input.attributes["error_code"] = json!("interrupted");
    let mut plugin = script(6);
    plugin.bound.origin = Origin::Plugin;
    let mut retry = conversation(
        1,
        "operation.retry",
        "save",
        "success",
        Some("contention"),
        4,
    );
    retry.input.level = Level::Debug;
    let mut recovered = conversation(2, "operation.finished", "save", "success", None, 4);
    correlate(&mut retry, 1, None);
    correlate(&mut recovered, 1, None);
    let mut rejected = conversation(
        3,
        "operation.finished",
        "read",
        "rejected",
        Some("conflict"),
        4,
    );
    rejected.input.level = Level::Error;
    let mut cancelled = conversation(
        4,
        "operation.finished",
        "save",
        "cancelled",
        Some("cancelled"),
        4,
    );
    cancelled.input.level = Level::Error;
    for input in [
        retry,
        recovered,
        rejected,
        cancelled,
        background,
        interrupted,
        plugin,
        script(7),
        script(8),
        conversation(
            9,
            "operation.finished",
            "save",
            "failure",
            Some("unknown"),
            4,
        ),
    ] {
        assert!(input.input.is_valid());
        writer.write(&line(&input)).unwrap();
    }
    let mut reader = IncidentReader::default();
    let history = reader.snapshot(&dir).unwrap();
    let findings: Vec<_> = history
        .incidents
        .iter()
        .map(|item| {
            json!({
                "source": item.source,
                "code": item.code,
                "correlation": item.latest_occurrence_id,
                "occurrences": item.count,
            })
        })
        .collect();
    println!(
        "SITUATE_DIAGNOSTIC_FINDINGS {}",
        json!({"unexpected": findings})
    );
    assert!(!history.truncated);
    assert_eq!(
        history
            .incidents
            .iter()
            .map(|item| (item.source, item.code, item.count))
            .collect::<Vec<_>>(),
        [
            ("script", "unknown", 1),
            ("script", "unknown", 1),
            ("task", "io", 1),
        ]
    );
    assert_ne!(history.incidents[0].id, history.incidents[1].id);
}

#[test]
fn grouping_and_related_evidence_require_distinct_bindings_and_causal_links() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("diagnostics");
    let mut writer = FileDestination::open(&dir).unwrap();
    let first = conversation(1, "operation.finished", "save", "failure", Some("io"), 4);
    let mut parent = conversation(2, "operation.started", "save", "success", None, 4);
    let mut own = conversation(3, "operation.started", "save", "success", None, 4);
    let mut sibling = conversation(4, "operation.started", "read", "success", None, 4);
    let mut other_launch = conversation(5, "operation.started", "read", "success", None, 4);
    let mut other_workspace = conversation(6, "operation.started", "read", "success", None, 5);
    let mut newest = conversation(7, "operation.finished", "save", "failure", Some("io"), 4);
    let mut child = conversation(8, "operation.finished", "read", "success", None, 4);
    let other = conversation(9, "operation.finished", "save", "failure", Some("io"), 5);
    let different_code = conversation(
        10,
        "operation.finished",
        "save",
        "failure",
        Some("contention"),
        4,
    );
    let different_action = conversation(11, "operation.finished", "read", "failure", Some("io"), 4);
    correlate(&mut parent, 10, None);
    correlate(&mut own, 11, Some(10));
    correlate(&mut sibling, 12, Some(10));
    correlate(&mut other_launch, 11, Some(10));
    other_launch.identity.session_id = id(101);
    correlate(&mut other_workspace, 11, Some(10));
    correlate(&mut newest, 11, Some(10));
    correlate(&mut child, 13, Some(11));
    let mut reader = IncidentReader::default();
    writer.write(&line(&first)).unwrap();
    let initial = reader.snapshot(&dir).unwrap().incidents[0].clone();
    for input in [
        parent,
        own,
        sibling,
        other_launch,
        other_workspace,
        newest,
        child,
        other,
        different_code,
        different_action,
    ] {
        writer.write(&line(&input)).unwrap();
    }
    let history = reader.snapshot(&dir).unwrap();
    assert_eq!(
        history
            .incidents
            .iter()
            .map(|item| (item.occurred_at, item.count))
            .collect::<Vec<_>>(),
        [(1011, 1), (1010, 1), (1009, 1), (1007, 2),]
    );
    let grouped = &history.incidents[3];
    assert_eq!(grouped.id, initial.id);
    assert_ne!(grouped.latest_occurrence_id, initial.latest_occurrence_id);
    assert_eq!(grouped.first_occurred_at, 1001);
    assert_eq!(
        grouped
            .events
            .iter()
            .map(|event| event.occurred_at)
            .collect::<Vec<_>>(),
        [1002, 1003, 1007, 1008]
    );
    drop(writer);
    let mut reopened = IncidentReader::default();
    assert_eq!(
        reopened.snapshot(&dir).unwrap().incidents[3].latest_occurrence_id,
        grouped.latest_occurrence_id
    );
}

#[test]
fn projects_only_safe_fields_from_complete_supported_records() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("diagnostics");
    let mut writer = FileDestination::with_limits(&dir, 4096, 800).unwrap();
    let mut safe = script(1);
    safe.input.attributes.extend([
        ("error_type".into(), json!("type_error")),
        ("script_line".into(), json!(408)),
        ("script_column".into(), json!(12)),
    ]);
    safe.identity.app_version = "PRIVATE_VERSION_SENTINEL".into();
    correlate(&mut safe, 110, Some(111));
    safe.bound.workspace_id = Some(id(112));
    let mut unknown_schema = script(2);
    unknown_schema.input.schema_version = 2;
    writer.write(&line(&safe)).unwrap();
    writer.write(&line(&unknown_schema)).unwrap();
    let mut unsafe_record = serde_json::to_value(script(3)).unwrap();
    unsafe_record["attributes"]["stack"] = json!("PRIVATE_STACK_SENTINEL /private/path/token");
    let mut bytes = serde_json::to_vec(&unsafe_record).unwrap();
    bytes.push(b'\n');
    writer.write(&bytes).unwrap();
    drop(writer);
    let latest = dir.join("segment-00000000000000000004.jsonl");
    let mut partial = line(&script(4));
    partial.pop();
    fs::write(latest, partial).unwrap();
    let mut reader = IncidentReader::default();
    let history = reader.snapshot(&dir).unwrap();
    assert!(history.truncated);
    assert_eq!(history.incidents.len(), 1);
    let view = serde_json::to_value(&history.incidents[0]).unwrap();
    assert_eq!(view["appVersion"], "unknown");
    assert_eq!(
        view["events"],
        json!([{
            "event": "runtime.failed", "code": "unknown", "occurredAt": 1001,
            "level": "error", "category": "app",
            "errorType": "type_error", "scriptLine": 408, "scriptColumn": 12,
        }])
    );
    let report = serde_json::to_value(ReportLog::read(&dir).unwrap()).unwrap();
    assert_eq!(report["incidents"][0]["events"], view["events"]);
    assert_eq!(report["events"], view["events"]);
    let serialized = report.to_string();
    for private in [
        "PRIVATE_",
        "/private/",
        "00000000-",
        &history.incidents[0].id,
        "latestOccurrenceId",
    ] {
        assert!(!serialized.contains(private));
    }
    let output = view.to_string();
    assert!(!output.contains("PRIVATE_"));
    assert!(!output.contains("/private/"));
    assert!(!output.contains("00000000-"));
    assert_eq!(output.matches("unknown").count(), 3);

    let mut writer = FileDestination::with_limits(&dir, 4096, 800).unwrap();
    writer.write(&line(&script(5))).unwrap();
    assert_eq!(
        reader.snapshot(&dir).unwrap().incidents[0].occurred_at,
        1005
    );
}

#[test]
fn report_keeps_older_errors_and_excludes_plugin_records() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("diagnostics");
    let mut writer = FileDestination::open(&dir).unwrap();
    for i in 1..=20 {
        writer.write(&line(&script(i))).unwrap();
    }
    for i in 21..=80 {
        writer
            .write(&line(&record(
                i,
                Origin::Native,
                "app.started",
                "app",
                json!({}),
            )))
            .unwrap();
    }
    let mut plugin = script(81);
    plugin.bound.origin = Origin::Plugin;
    writer.write(&line(&plugin)).unwrap();
    let report = ReportLog::read(&dir).unwrap();
    assert_eq!(report.events.len(), 64);
    assert_eq!(report.events[0].occurred_at, 1080);
    assert_eq!(report.events[48].occurred_at, 1020);
    assert_eq!(report.incidents.len(), 8);
    assert_eq!(report.incidents[0].occurred_at, 1020);
}

#[test]
fn masked_script_failures_are_incidents_but_layout_warnings_are_not() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("diagnostics");
    let mut writer = FileDestination::open(&dir).unwrap();
    let mut masked = script(1);
    masked.input.attributes["error_code"] = json!("script_details_unavailable");
    writer.write(&line(&masked)).unwrap();
    let mut warning = script(2);
    warning.input.level = Level::Warn;
    warning.input.attributes["error_code"] = json!("resize_observer_deferred");
    writer.write(&line(&warning)).unwrap();

    let mut reader = IncidentReader::default();
    let history = reader.snapshot(&dir).unwrap();
    assert_eq!(history.incidents.len(), 1);
    assert_eq!(history.incidents[0].source, "script");
    assert_eq!(history.incidents[0].code, "script_details_unavailable");
}

#[test]
fn unavailable_history_is_not_empty_and_rotated_records_are_not_resurrected_from_cache() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("diagnostics");
    let mut reader = IncidentReader::default();
    assert!(reader.snapshot(&dir).is_err());
    fs::create_dir(&dir).unwrap();
    assert!(reader.snapshot(&dir).is_err());
    let mut writer = FileDestination::with_limits(&dir, 600, 600).unwrap();
    assert!(reader.snapshot(&dir).is_err());
    let normal = record(0, Origin::Native, "app.started", "app", json!({}));
    writer.write(&line(&normal)).unwrap();
    assert!(reader.snapshot(&dir).unwrap().incidents.is_empty());
    writer.write(&line(&script(1))).unwrap();
    assert_eq!(
        reader.snapshot(&dir).unwrap().incidents[0].occurred_at,
        1001
    );
    writer.write(&line(&script(2))).unwrap();
    let history = reader.snapshot(&dir).unwrap();
    assert_eq!(history.incidents.len(), 1);
    assert_eq!(history.incidents[0].occurred_at, 1002);
    assert!(history.truncated);
    let segment = dir.join("segment-00000000000000000003.jsonl");
    drop(writer);
    fs::remove_file(&segment).unwrap();
    fs::create_dir(&segment).unwrap();
    assert!(reader.snapshot(&dir).is_err());
}

#[test]
fn lookback_and_projection_are_bounded() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("diagnostics");
    let mut writer = FileDestination::open(&dir).unwrap();
    for seq in 0..70 {
        writer.write(&line(&script(seq))).unwrap();
    }
    let mut reader = IncidentReader::default();
    let history = reader.snapshot(&dir).unwrap();
    assert!(history.truncated);
    assert_eq!(history.incidents.len(), 64);
    assert_eq!(history.incidents[63].occurred_at, 1006);
    drop(writer);
    let segment = dir.join("segment-00000000000000000002.jsonl");
    let mut file = fs::File::create(segment).unwrap();
    file.write_all(&line(&script(70))).unwrap();
    for _ in 0..2048 {
        file.write_all(b"{}\n").unwrap();
    }
    file.write_all(&line(&script(71))).unwrap();
    let history = reader.snapshot(&dir).unwrap();
    assert!(history.truncated);
    assert_eq!(history.incidents.len(), 1);
    assert_eq!(history.incidents[0].occurred_at, 1071);
    file.write_all(&vec![b' '; 1024 * 1024]).unwrap();
    file.write_all(b"\n").unwrap();
    file.write_all(&line(&script(72))).unwrap();
    let history = reader.snapshot(&dir).unwrap();
    assert!(history.truncated);
    assert_eq!(history.incidents.len(), 1);
    assert_eq!(history.incidents[0].occurred_at, 1072);
}

#[test]
fn evidence_limit_preserves_the_failure_itself() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("diagnostics");
    let mut writer = FileDestination::open(&dir).unwrap();
    let mut failure = script(1);
    correlate(&mut failure, 1, None);
    writer.write(&line(&failure)).unwrap();
    for seq in 2..12 {
        let mut related = record(
            seq,
            Origin::Frontend,
            "ui.action",
            "ui",
            json!({"action": "open"}),
        );
        correlate(&mut related, seq as u128, Some(1));
        writer.write(&line(&related)).unwrap();
    }
    let mut reader = IncidentReader::default();
    let history = reader.snapshot(&dir).unwrap();
    assert!(history.truncated);
    let events = &history.incidents[0].events;
    assert_eq!(events.len(), 8);
    assert_eq!(events[0].event, "runtime.failed");
}

#[cfg(unix)]
#[test]
fn segment_links_are_rejected_without_following_them() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("diagnostics");
    fs::create_dir(&dir).unwrap();
    let foreign = temp.path().join("foreign");
    fs::write(&foreign, line(&script(1))).unwrap();
    let segment = dir.join("segment-00000000000000000001.jsonl");
    std::os::unix::fs::symlink(&foreign, &segment).unwrap();
    let mut reader = IncidentReader::default();
    assert!(reader.snapshot(&dir).is_err());
    fs::remove_file(&segment).unwrap();
    fs::hard_link(&foreign, &segment).unwrap();
    assert!(reader.snapshot(&dir).is_err());
}
