use serde_json::Value;

use super::*;

pub(crate) enum Record<'a> {
    Origin,
    Schedules,
    Progress { name: &'a str },
    Archive { progress: &'a str, index: u64 },
}

pub(crate) fn entry<'a>(parts: &[&'a str], dir: bool) -> Option<Option<Record<'a>>> {
    let run_root = |root: &str| matches!(root, "schedule-runs" | "schedule-manual-runs");
    match (parts, dir) {
        (["schedule-origins"], true) => Some(None),
        (["schedule-origins", file], false)
            if file
                .strip_suffix(".json")
                .is_some_and(super::super::super::sources::valid_revision) =>
        {
            Some(Some(Record::Origin))
        }
        (["schedules.json"], false) => Some(Some(Record::Schedules)),
        ([root], true) | ([root, "archive"], true) if run_root(root) => Some(None),
        ([root, file], false) if run_root(root) && progress_name_valid(file) => {
            Some(Some(Record::Progress { name: file }))
        }
        ([root, "archive", file], false) if run_root(root) => {
            let (progress, index) = file.strip_suffix(".json")?.rsplit_once('.')?;
            if !progress_name_valid(progress) {
                return None;
            }
            let position: u64 = index.parse().ok()?;
            (position.to_string() == index).then_some(Some(Record::Archive {
                progress,
                index: position,
            }))
        }
        _ => None,
    }
}

fn progress_name_valid(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".json") else {
        return false;
    };
    let Some((id, suffix)) = stem.split_at_checked(stem.len().saturating_sub(37)) else {
        return false;
    };
    super::super::super::valid_id(id)
        && suffix
            .strip_prefix('-')
            .is_some_and(|device| Uuid::parse_str(device).is_ok_and(|id| id.to_string() == device))
}

pub(crate) fn is_selection_change(previous: &[u8], next: &[u8]) -> io::Result<bool> {
    let mut previous: Schedules = decode(previous)?;
    let mut next: Schedules = decode(next)?;
    if previous == next {
        return Ok(false);
    }
    for schedule in previous.values_mut().chain(next.values_mut()) {
        schedule.paused = false;
        schedule.selected.clear();
    }
    Ok(previous == next)
}

pub(crate) fn validate<'data>(
    record: Record<'_>,
    bytes: &[u8],
    related: impl Fn(&str) -> Option<&'data [u8]>,
) -> io::Result<()> {
    match record {
        Record::Origin => {
            decode::<ActivationOrigin>(bytes)?;
        }
        Record::Schedules => {
            let schedules: Schedules = decode(bytes)?;
            for (id, schedule) in schedules {
                let exports = match &schedule.definition.action {
                    super::super::Action::Export { name, args } => {
                        if !args.is_null() && !args.as_object().is_some_and(|args| args.is_empty())
                        {
                            return Err(invalid());
                        }
                        vec![name.clone()]
                    }
                    super::super::Action::Agent { .. } => vec![],
                };
                if id != schedule.definition.id
                    || !schedule.definition.valid(&exports)
                    || !schedule.rule.valid()
                {
                    return Err(invalid());
                }
            }
        }
        Record::Progress { name } => {
            let state = decode::<Progress>(bytes)?;
            if state.runs.len() > RUNS_PER_ARCHIVE * 2 || state.archives > 8192 {
                return Err(invalid());
            }
            validate_runs(&state.runs)?;
            for index in 0..state.archives {
                let segment =
                    related(&format!("archive/{name}.{index}.json")).ok_or_else(invalid)?;
                let runs = decode::<Vec<Run>>(segment)?;
                if runs.len() != RUNS_PER_ARCHIVE {
                    return Err(invalid());
                }
                validate_runs(&runs)?;
            }
        }
        Record::Archive { progress, index } => {
            let state: Progress = decode(related(progress).ok_or_else(invalid)?)?;
            let runs: Vec<Run> = decode(bytes)?;
            if runs.len() != RUNS_PER_ARCHIVE
                || index > state.archives
                || (index == state.archives && !state.runs.starts_with(&runs))
            {
                return Err(invalid());
            }
            validate_runs(&runs)?;
        }
    }
    Ok(())
}

fn validate_runs(runs: &[Run]) -> io::Result<()> {
    for run in runs {
        if run
            .conversation
            .as_ref()
            .is_some_and(|id| crate::conversation_history::validate_id(id).is_err())
        {
            return Err(invalid());
        }
    }
    Ok(())
}

fn decode<T: DeserializeOwned + Serialize>(bytes: &[u8]) -> io::Result<T> {
    if bytes.len() as u64 > LIMIT {
        return Err(invalid());
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let doc: Document<T> = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    if doc.version != 1
        || !known_fields(&value, &serde_json::to_value(&doc).map_err(|_| invalid())?)
    {
        return Err(invalid());
    }
    Ok(doc.data)
}

// The runtime reader may tolerate unknown fields for mixed-version access; export cannot
// classify data it does not understand. Missing optional fields are still valid.
fn known_fields(input: &Value, schema: &Value) -> bool {
    match (input, schema) {
        (Value::Object(input), Value::Object(schema)) => input.iter().all(|(key, value)| {
            schema
                .get(key)
                .is_some_and(|expected| known_fields(value, expected))
                || (key == "withdrawn"
                    && value == &Value::Bool(false)
                    && schema.contains_key("selected")
                    && schema.contains_key("epoch"))
        }),
        (Value::Array(input), Value::Array(schema)) => {
            input.len() == schema.len()
                && input
                    .iter()
                    .zip(schema)
                    .all(|(value, expected)| known_fields(value, expected))
        }
        _ => input == schema,
    }
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid portable schedule or run history",
    )
}
