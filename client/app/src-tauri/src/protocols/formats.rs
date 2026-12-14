use serde::Deserialize;
use serde_json::Value;

mod content;
mod markup;
#[cfg(test)]
mod tests;

const MAX_BYTES: usize = 1_048_576;
const MAX_DEPTH: usize = 24;
const INVALID: &str = "native.plugins.formatInvalid";
const LIMIT: &str = "native.plugins.formatLimit";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub(super) struct State;

#[derive(Deserialize)]
#[serde(tag = "action", content = "input", deny_unknown_fields)]
enum Request {
    #[serde(rename = "xml.parse")]
    ParseXml { source: String },
    #[serde(rename = "xml.stringify")]
    WriteXml { root: markup::Element },
    #[serde(rename = "icalendar.parse")]
    ParseCalendar { source: String },
    #[serde(rename = "icalendar.stringify")]
    WriteCalendar { document: content::Component },
    #[serde(rename = "vcard.parse")]
    ParseCard { source: String },
    #[serde(rename = "vcard.stringify")]
    WriteCard { document: content::Component },
}

impl State {
    pub(super) async fn execute(
        &self,
        request: Value,
        _access: &super::Access<'_>,
    ) -> std::result::Result<Value, String> {
        process(request).map_err(str::to_owned)
    }
}

fn process(request: Value) -> Result<Value> {
    check_json(&request, 0, &mut (MAX_BYTES * 4))?;
    let result = match serde_json::from_value(request).map_err(|_| INVALID)? {
        Request::ParseXml { source } => markup::parse(&source)?,
        Request::WriteXml { root } => Value::String(markup::stringify(root)?),
        Request::ParseCalendar { source } => content::parse(&source, "VCALENDAR")?,
        Request::WriteCalendar { document } => {
            Value::String(content::stringify(document, "VCALENDAR")?)
        }
        Request::ParseCard { source } => content::parse(&source, "VCARD")?,
        Request::WriteCard { document } => Value::String(content::stringify(document, "VCARD")?),
    };
    check_json(&result, 0, &mut (MAX_BYTES * 4))?;
    Ok(result)
}

fn check_json(value: &Value, depth: usize, remaining: &mut usize) -> Result<()> {
    if depth > MAX_DEPTH * 2 + 8 {
        return Err(LIMIT);
    }
    let size = if let Value::String(s) = value {
        s.len()
    } else {
        8
    };
    if size > MAX_BYTES {
        return Err(LIMIT);
    }
    *remaining = remaining.checked_sub(size + 1).ok_or(LIMIT)?;
    match value {
        Value::Array(values) => {
            for v in values {
                check_json(v, depth + 1, remaining)?;
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                check_json(v, depth + 1, remaining)?;
            }
        }
        _ => (),
    }
    Ok(())
}
