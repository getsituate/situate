use super::storage::{MAX_FILES, is_segment, open_directory, open_read};
use super::{
    EventInput, HostIdentity, Level, MAX_EVENT_BYTES, MAX_SAFE_INTEGER, Origin, valid_uuid,
};
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use sha1collisiondetection::Sha1CD;
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    time::SystemTime,
};

const LOOKBACK_BYTES: u64 = 1024 * 1024;
const LOOKBACK_LINES: usize = 2048;
const MAX_DIRECTORY_ENTRIES: usize = 4096;
const MAX_INCIDENTS: usize = 64;
const MAX_EVIDENCE: usize = 8;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Incident {
    pub id: String,
    pub latest_occurrence_id: String,
    pub occurred_at: u64,
    pub first_occurred_at: u64,
    pub count: usize,
    pub source: &'static str,
    pub code: &'static str,
    pub app_version: String,
    pub events: Vec<IncidentEvent>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IncidentEvent {
    occurred_at: u64,
    event: String,
    level: Level,
    category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    stage: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    http_status: Option<u16>,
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
}

#[derive(Default, Serialize)]
pub struct ReportLog {
    events: Vec<IncidentEvent>,
    incidents: Vec<ReportedIncident>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReportedIncident {
    occurred_at: u64,
    source: &'static str,
    code: &'static str,
    count: usize,
    app_version: String,
    events: Vec<IncidentEvent>,
}

impl ReportLog {
    pub fn read(log_dir: &Path) -> io::Result<Self> {
        let (stamps, files, mut truncated) = recent_segments(&open_directory(log_dir)?)?;
        let mut records = read_records(&stamps, files, &mut truncated)?;
        let mut history = IncidentHistory::default();
        derive_incidents(&mut records, &mut history);
        // Keep recent failures even when routine activity has pushed them out of the tail.
        let mut events: Vec<_> = records
            .iter()
            .take(48)
            .map(StoredRecord::evidence)
            .collect();
        events.extend(
            records
                .iter()
                .skip(48)
                .filter(|record| record.input.level == Level::Error)
                .take(16)
                .map(StoredRecord::evidence),
        );
        let incidents = history
            .incidents
            .into_iter()
            .take(8)
            .map(|incident| ReportedIncident {
                occurred_at: incident.occurred_at,
                source: incident.source,
                code: incident.code,
                count: incident.count,
                app_version: incident.app_version,
                events: incident.events,
            })
            .collect();
        Ok(Self { events, incidents })
    }
}

#[derive(Default)]
pub struct IncidentHistory {
    pub truncated: bool,
    pub incidents: Vec<Incident>,
}

#[derive(Default)]
pub struct IncidentReader {
    cached: Option<(Vec<SegmentStamp>, bool, IncidentHistory)>,
}

#[derive(PartialEq, Eq)]
struct SegmentStamp {
    name: String,
    size: u64,
    modified: SystemTime,
    identity: Option<(u64, u64)>,
}

type OpenSegments = (Vec<SegmentStamp>, Vec<File>, bool);

impl IncidentReader {
    pub fn snapshot(&mut self, log_dir: &Path) -> io::Result<&IncidentHistory> {
        // A retained segment may disappear between listing and opening it during rotation.
        match self.refresh(log_dir) {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof
                ) =>
            {
                self.refresh(log_dir)?;
            }
            result => result?,
        }
        Ok(&self.cached.as_ref().ok_or(io::ErrorKind::InvalidData)?.2)
    }

    fn refresh(&mut self, log_dir: &Path) -> io::Result<()> {
        let (stamps, files, older_segments) = recent_segments(&open_directory(log_dir)?)?;
        if self
            .cached
            .as_ref()
            .is_some_and(|(previous, older, _)| *previous == stamps && *older == older_segments)
        {
            return Ok(());
        }
        let mut history = IncidentHistory {
            truncated: older_segments,
            ..Default::default()
        };
        let mut records = read_records(&stamps, files, &mut history.truncated)?;
        derive_incidents(&mut records, &mut history);
        self.cached = Some((stamps, older_segments, history));
        Ok(())
    }
}

fn recent_segments(dir: &Dir) -> io::Result<OpenSegments> {
    let mut names = Vec::new();
    for (index, entry) in dir.entries()?.enumerate() {
        if index == MAX_DIRECTORY_ENTRIES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let entry = entry?;
        if let Ok(name) = entry.file_name().into_string()
            && is_segment(&name)
        {
            names.push(name);
        }
    }
    if names.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    names.sort_unstable();
    let mut stamps = Vec::new();
    let mut files = Vec::new();
    let mut total = 0;
    for name in names.iter().rev().take(MAX_FILES) {
        let file = open_read(dir, name)?;
        let metadata = file.metadata()?;
        stamps.push(SegmentStamp {
            name: name.clone(),
            size: metadata.len(),
            modified: metadata.modified()?,
            identity: situate_host::fs::file_cache_identity(&metadata),
        });
        files.push(file);
        total = metadata.len().saturating_add(total);
        if total >= LOOKBACK_BYTES {
            break;
        }
    }
    // A fresh writer starts at 1; a higher first number indicates rotation.
    let older_segments =
        stamps.len() < names.len() || names[0] != "segment-00000000000000000001.jsonl";
    Ok((stamps, files, older_segments))
}

fn read_records(
    stamps: &[SegmentStamp],
    files: Vec<File>,
    truncated: &mut bool,
) -> io::Result<Vec<StoredRecord>> {
    let mut records = Vec::new();
    let mut bytes_remaining = LOOKBACK_BYTES;
    let mut lines_remaining = LOOKBACK_LINES;
    let mut buffer = Vec::new();
    for (stamp, mut file) in stamps.iter().zip(files) {
        let size = stamp.size.min(bytes_remaining);
        let offset = stamp.size - size;
        file.seek(SeekFrom::Start(offset))?;
        buffer.resize(size as usize, 0);
        file.read_exact(&mut buffer)?;
        bytes_remaining -= size;
        let mut lines = buffer.rsplit(|byte| *byte == b'\n').peekable();
        // Even valid JSON without its newline is an uncommitted record.
        *truncated |= lines.next().is_some_and(|tail| !tail.is_empty()) || offset > 0;
        while let Some(line) = lines.next() {
            if offset > 0 && lines.peek().is_none() {
                // The first fragment starts at the byte limit, not a known record boundary.
                break;
            }
            if lines_remaining == 0 {
                *truncated = true;
                return Ok(records);
            }
            lines_remaining -= 1;
            match StoredRecord::parse(line) {
                Some(record) if record.input.event == "diagnostics.dropped" => *truncated = true,
                Some(record) if record.origin != Origin::Plugin => records.push(record),
                Some(_) => {}
                None => *truncated = true,
            }
        }
    }
    if lines_remaining == LOOKBACK_LINES {
        // A newly allocated segment can be visible before the writer publishes its first record.
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(records)
}

#[derive(Deserialize)]
struct StoredRecord {
    device_id: String,
    session_id: String,
    app_version: String,
    platform: String,
    platform_version: String,
    origin: Origin,
    workspace_id: Option<String>,
    producer_id: String,
    collector_sequence: u64,
    received_at_ms: u64,
    #[serde(flatten)]
    input: EventInput,
}

impl StoredRecord {
    fn parse(line: &[u8]) -> Option<Self> {
        if line.len() >= MAX_EVENT_BYTES {
            return None;
        }
        let record: Self = serde_json::from_slice(line).ok()?;
        let identity = HostIdentity {
            device_id: record.device_id.clone(),
            session_id: record.session_id.clone(),
            app_version: record.app_version.clone(),
            platform: record.platform.clone(),
            platform_version: record.platform_version.clone(),
        };
        (identity.is_valid()
            && valid_uuid(&record.producer_id)
            && record.workspace_id.as_deref().is_none_or(valid_uuid)
            && record.collector_sequence <= MAX_SAFE_INTEGER
            && record.received_at_ms <= MAX_SAFE_INTEGER
            && record.input.is_valid())
        .then_some(record)
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.input.attributes.get(name)?.as_str()
    }

    fn evidence(&self) -> IncidentEvent {
        IncidentEvent {
            occurred_at: self.received_at_ms,
            event: self.input.event.clone(),
            level: self.input.level,
            category: self.input.category.clone(),
            stage: self
                .attr("stage")
                .or_else(|| self.attr("check_stage"))
                .map(str::to_owned),
            duration_ms: self
                .input
                .attributes
                .get("duration_ms")
                .and_then(|v| v.as_f64()),
            http_status: self
                .input
                .attributes
                .get("http_status")
                .and_then(|v| v.as_f64())
                .map(|v| v as u16),
            action: self.attr("action").map(str::to_owned),
            component: self.attr("component").map(str::to_owned),
            outcome: self.attr("outcome").map(str::to_owned),
            code: self
                .attr("provider_code")
                .or_else(|| self.attr("error_code"))
                .map(str::to_owned),
            error_type: self.attr("error_type").map(str::to_owned),
            script_line: self
                .input
                .attributes
                .get("script_line")
                .and_then(|value| value.as_u64()),
            script_column: self
                .input
                .attributes
                .get("script_column")
                .and_then(|value| value.as_u64()),
        }
    }
}

struct Classification {
    source: &'static str,
    code: &'static str,
    group_action: Option<&'static str>,
}

fn classify(record: &StoredRecord) -> Option<Classification> {
    if record.input.level != Level::Error {
        return None;
    }
    let code = record.attr("error_code")?;
    let (source, code, group_action) = match (
        record.origin,
        record.input.event.as_str(),
        record.input.category.as_str(),
    ) {
        (Origin::Frontend, "runtime.failed", category) => {
            match (category, record.attr("boundary")?, code) {
                ("ui", "vue", "unknown") => ("vue", "unknown", None),
                ("ui", "view", "unknown") => ("view", "unknown", None),
                ("app", "script", "unknown") => ("script", "unknown", None),
                ("app", "script", "script_details_unavailable") => {
                    ("script", "script_details_unavailable", None)
                }
                ("app", "resource", "unknown") => ("resource", "unknown", None),
                ("app", "promise", "unknown") => ("promise", "unknown", None),
                _ => return None,
            }
        }
        (Origin::Native, "runtime.failed", "app") => match (record.attr("boundary")?, code) {
            ("command", "io") => ("command", "io", None),
            ("command", "panic") => ("command", "panic", None),
            ("task", "io") => ("task", "io", None),
            _ => return None,
        },
        (Origin::Native, "operation.finished", "storage")
            if record.attr("component") == Some("conversation")
                && record.attr("outcome") == Some("failure") =>
        {
            let action = match record.attr("action")? {
                "read" => "read",
                "save" => "save",
                _ => return None,
            };
            let code = match code {
                "contention" => "contention",
                "io" => "io",
                "panic" => "panic",
                _ => return None,
            };
            ("conversation", code, Some(action))
        }
        _ => return None,
    };
    Some(Classification {
        source,
        code,
        group_action,
    })
}

fn related(anchor: &StoredRecord, candidate: &StoredRecord) -> bool {
    if anchor.session_id != candidate.session_id
        || anchor.device_id != candidate.device_id
        || anchor.workspace_id != candidate.workspace_id
        || !matches!(
            candidate.input.event.as_str(),
            "operation.started"
                | "operation.retry"
                | "operation.progress"
                | "operation.finished"
                | "ui.action"
                | "navigation.changed"
                | "runtime.failed"
        )
    {
        return false;
    }
    match (&anchor.input.context, &candidate.input.context) {
        (Some(a), Some(b)) if a.trace_id == b.trace_id => {
            a.span_id == b.span_id
                || a.parent_span_id.as_ref() == Some(&b.span_id)
                || b.parent_span_id.as_ref() == Some(&a.span_id)
        }
        _ => false,
    }
}

fn opaque_id(key: impl AsRef<[u8]>) -> String {
    let mut digest = Sha1CD::default();
    digest.update(key);
    // These are derived display identifiers, not credentials or authorization tokens.
    let mut hash = Default::default();
    let _ = digest.finalize_into_dirty_cd(&mut hash);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn derive_incidents(records: &mut [StoredRecord], history: &mut IncidentHistory) {
    records.sort_by_key(|record| std::cmp::Reverse(record.received_at_ms));
    let mut groups = HashMap::<String, usize>::new();
    for (index, record) in records.iter().enumerate() {
        let Some(class) = classify(record) else {
            continue;
        };
        let occurrence = opaque_id(format!(
            "occurrence:{}:{}:{}",
            record.device_id, record.session_id, record.collector_sequence,
        ));
        let id = match (record.workspace_id.as_deref(), class.group_action) {
            (Some(workspace), Some(action)) => opaque_id(format!(
                "incident:{}:{workspace}:{}:{action}:{}",
                record.device_id, class.source, class.code,
            )),
            _ => occurrence.clone(),
        };
        if let Some(&group) = groups.get(&id) {
            let existing = &mut history.incidents[group];
            existing.count += 1;
            existing.first_occurred_at = record.received_at_ms;
            continue;
        }
        if history.incidents.len() == MAX_INCIDENTS {
            history.truncated = true;
            continue;
        }
        let mut events = vec![record.evidence()];
        for (i, candidate) in records.iter().enumerate() {
            if index != i && related(record, candidate) {
                if events.len() == MAX_EVIDENCE {
                    history.truncated = true;
                    break;
                }
                events.push(candidate.evidence());
            }
        }
        events.sort_by_key(|event| event.occurred_at);
        groups.insert(id.clone(), history.incidents.len());
        history.incidents.push(Incident {
            id,
            latest_occurrence_id: occurrence,
            occurred_at: record.received_at_ms,
            first_occurred_at: record.received_at_ms,
            count: 1,
            source: class.source,
            code: class.code,
            app_version: if crate::application_version::version_components(&record.app_version)
                .is_some()
            {
                record.app_version.clone()
            } else {
                "unknown".into()
            },
            events,
        });
    }
}

#[cfg(test)]
mod tests;
