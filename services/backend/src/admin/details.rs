use serde::{Deserialize, Serialize};
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Details {
    app_version: String,
    platform: String,
    platform_version: String,
    architecture: String,
    events: Vec<Event>,
    incidents: Vec<Incident>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Incident {
    occurred_at: u64,
    source: String,
    code: String,
    count: u32,
    app_version: String,
    events: Vec<Event>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    occurred_at: u64,
    event: String,
    level: String,
    category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    component: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    script_line: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    script_column: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    http_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage: Option<String>,
}
