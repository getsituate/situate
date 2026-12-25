use super::*;
use serde_json::{Value, json};
use situate_core::diagnostics::{Destination, FileDestination};

fn failure(sequence: u64) -> Value {
    json!({
        "schema_version": 1,
        "event": "operation.finished",
        "level": "error",
        "category": "storage",
        "timestamp_ms": 600,
        "sequence": 0,
        "attributes": {"component": "conversation", "action": "save", "outcome": "failure", "error_code": "io"},
        "origin": "native",
        "workspace_id": "11111111-1111-4111-8111-111111111111",
        "device_id": "22222222-2222-4222-8222-222222222222",
        "session_id": "33333333-3333-4333-8333-333333333333",
        "producer_id": "44444444-4444-4444-8444-444444444444",
        "app_version": "0.1.6",
        "platform": "macos",
        "platform_version": "25.1",
        "collector_sequence": sequence,
        "received_at_ms": 600 + sequence,
    })
}

fn append(writer: &mut FileDestination, value: &Value) {
    let mut record = serde_json::to_vec(value).unwrap();
    record.push(b'\n');
    writer.write(&record).unwrap();
}

#[test]
fn preference_and_seen_state_are_independent_from_retained_incidents() {
    let root = tempfile::tempdir().unwrap();
    let preference = root.path().join("data").join(PREFERENCE);
    let logs = root.path().join("logs").join("diagnostics");
    let mut writer = FileDestination::open(&logs).unwrap();
    let mut start = failure(0);
    start["event"] = json!("app.started");
    start["level"] = json!("info");
    start["category"] = json!("app");
    start["attributes"] = json!({});
    append(&mut writer, &start);
    let mut state = State::default();
    let snapshot = serde_json::to_value(state.snapshot(&logs, &preference).unwrap()).unwrap();
    assert_eq!(
        snapshot,
        json!({"indicatorEnabled": false, "truncated": false, "incidents": []})
    );
    append(&mut writer, &failure(1));
    let snapshot = serde_json::to_value(state.snapshot(&logs, &preference).unwrap()).unwrap();
    let item = &snapshot["incidents"][0];
    let id = item["id"].as_str().unwrap();
    let first = item["latestOccurrenceId"].as_str().unwrap();
    assert_eq!(
        item,
        &json!({
            "id": id, "latestOccurrenceId": first, "latestOccurrenceSeen": false,
            "occurredAt": 601, "firstOccurredAt": 601, "count": 1,
            "source": "conversation", "code": "io", "appVersion": "0.1.6",
            "events": [{"occurredAt": 601, "event": "operation.finished", "level": "error", "category": "storage", "component": "conversation",
                "action": "save", "outcome": "failure", "code": "io"}]
        })
    );

    assert!(set_indicator(&preference, true).unwrap());
    let mut reopened = State::default();
    assert!(
        reopened
            .snapshot(&logs, &preference)
            .unwrap()
            .indicator_enabled
    );
    state.mark_seen(first);
    assert!(state.snapshot(&logs, &preference).unwrap().incidents[0].latest_occurrence_seen);
    assert!(!reopened.snapshot(&logs, &preference).unwrap().incidents[0].latest_occurrence_seen);

    append(&mut writer, &failure(2));
    let updated = serde_json::to_value(state.snapshot(&logs, &preference).unwrap()).unwrap();
    let latest = &updated["incidents"][0];
    assert_eq!(latest["id"], id);
    assert_ne!(latest["latestOccurrenceId"], first);
    assert_eq!(latest["count"], 2);
    assert_eq!(latest["latestOccurrenceSeen"], false);
    state.mark_seen(first);
    assert!(!state.snapshot(&logs, &preference).unwrap().incidents[0].latest_occurrence_seen);

    assert!(!set_indicator(&preference, false).unwrap());
    let off: Value =
        serde_json::to_value(State::default().snapshot(&logs, &preference).unwrap()).unwrap();
    assert_eq!(off["indicatorEnabled"], false);
    assert_eq!(off["incidents"], updated["incidents"]);
}

#[test]
fn unavailable_history_does_not_prevent_saving_the_preference() {
    let root = tempfile::tempdir().unwrap();
    let preference = root.path().join(PREFERENCE);
    assert!(set_indicator(&preference, true).unwrap());
    let mut state = State::default();
    assert!(
        state
            .snapshot(&root.path().join("unavailable"), &preference)
            .is_err()
    );
    assert!(indicator_enabled(&preference).unwrap());
    fs::write(&preference, b"PRIVATE_SENTINEL").unwrap();
    assert_eq!(
        indicator_enabled(&preference).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
}
