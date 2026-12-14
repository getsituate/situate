use super::{INVALID, LIMIT, MAX_BYTES, MAX_DEPTH, Result};
use ical_vcard::{Contentline, Identifier, ParamValue, Parser};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_LINES: usize = 16_384;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Component {
    name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    properties: Vec<Property>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    components: Vec<Component>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Property {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    group: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parameters: Vec<Parameter>,
    value: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Parameter {
    name: String,
    values: Vec<String>,
}

fn identifier(name: &str) -> Result<String> {
    Identifier::new(name).map_err(|_| INVALID)?;
    Ok(name.to_ascii_uppercase())
}

pub(super) fn parse(source: &str, format: &str) -> Result<Value> {
    let mut stack: Vec<Component> = Vec::new();
    let mut root = None;
    for (index, line) in Parser::new(source.as_bytes())
        .max_line_length(MAX_BYTES)
        .enumerate()
    {
        if index >= MAX_LINES {
            return Err(LIMIT);
        }
        if root.is_some() {
            return Err(INVALID);
        }
        let line = line.map_err(|_| INVALID)?;
        if line
            .params()
            .iter()
            .map(|p| p.values().len())
            .sum::<usize>()
            > 256
        {
            return Err(LIMIT);
        }
        let name = line.name().to_ascii_uppercase();
        if matches!(name.as_str(), "BEGIN" | "END") {
            if line.group().is_some() || !line.params().is_empty() {
                return Err(INVALID);
            }
            let component = identifier(line.value())?;
            if name == "BEGIN" {
                check_component(&component, format, stack.len())?;
                stack.push(Component {
                    name: component,
                    ..Default::default()
                });
            } else {
                let closed = stack.pop().ok_or(INVALID)?;
                if closed.name != component {
                    return Err(INVALID);
                }
                if let Some(parent) = stack.last_mut() {
                    parent.components.push(closed);
                } else {
                    root = Some(closed);
                }
            }
        } else {
            let parent = stack.last_mut().ok_or(INVALID)?;
            let mut property = Property {
                name,
                group: line.group().map(str::to_ascii_uppercase),
                parameters: line
                    .params()
                    .iter()
                    .map(|param| Parameter {
                        name: param.name().to_ascii_uppercase(),
                        values: param
                            .values()
                            .iter()
                            .map(|v| v.as_str().to_owned())
                            .collect(),
                    })
                    .collect(),
                value: line.value().to_owned(),
            };
            if property.text() {
                property.value = unescape(&property.value)?;
            }
            parent.properties.push(property);
        }
    }
    let document = root.ok_or(INVALID)?;
    document.check_version(format)?;
    serde_json::to_value(document).map_err(|_| INVALID)
}

fn check_component(name: &str, format: &str, depth: usize) -> Result<()> {
    if depth >= MAX_DEPTH {
        return Err(LIMIT);
    }
    if (depth == 0 && name != format)
        || (depth > 0 && (format == "VCARD" || matches!(name, "VCARD" | "VCALENDAR")))
    {
        return Err(INVALID);
    }
    Ok(())
}

impl Component {
    fn check_version(&self, format: &str) -> Result<()> {
        let mut versions = self
            .properties
            .iter()
            .filter(|p| p.name.eq_ignore_ascii_case("VERSION") && p.group.is_none());
        let version = &versions.next().ok_or(INVALID)?.value;
        if versions.next().is_some()
            || !matches!(
                (format, version.as_str()),
                ("VCALENDAR", "2.0") | ("VCARD", "3.0" | "4.0")
            )
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn write(self, format: &str, depth: usize, output: &mut Output) -> Result<()> {
        let name = identifier(&self.name)?;
        check_component(&name, format, depth)?;
        output.line(&format!("BEGIN:{name}"))?;
        for property in self.properties {
            output.line(&property.line()?)?;
        }
        for component in self.components {
            component.write(format, depth + 1, output)?;
        }
        output.line(&format!("END:{name}"))
    }
}

impl Property {
    // Structured, list and extension values retain their own delimiter syntax.
    fn text(&self) -> bool {
        let scalar = matches!(
            self.name.as_str(),
            "FN" | "NOTE"
                | "TITLE"
                | "ROLE"
                | "SUMMARY"
                | "DESCRIPTION"
                | "LOCATION"
                | "COMMENT"
                | "CONTACT"
                | "TZNAME"
        );
        self.parameters
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case("VALUE"))
            .map_or(scalar, |p| {
                (scalar || self.name.starts_with("X-"))
                    && p.values
                        .first()
                        .is_some_and(|v| v.eq_ignore_ascii_case("TEXT"))
            })
    }

    fn line(mut self) -> Result<String> {
        if self
            .parameters
            .iter()
            .map(|p| p.values.len())
            .sum::<usize>()
            > 256
        {
            return Err(LIMIT);
        }
        self.name = identifier(&self.name)?;
        if matches!(self.name.as_str(), "BEGIN" | "END") {
            return Err(INVALID);
        }
        let value = if self.text() {
            self.value
                .replace('\\', "\\\\")
                .replace('\n', "\\n")
                .replace(';', "\\;")
                .replace(',', "\\,")
        } else {
            self.value
        };
        let mut line = Contentline::try_new(&self.name, value).map_err(|_| INVALID)?;
        if let Some(group) = self.group {
            line = line.try_set_group(group).map_err(|_| INVALID)?;
        }
        let mut output = String::new();
        if let Some(group) = line.group() {
            output.push_str(&group.to_ascii_uppercase());
            output.push('.');
        }
        output.push_str(line.name());
        for parameter in self.parameters {
            parameter.write(&mut output)?;
        }
        output.push(':');
        output.push_str(line.value());
        Ok(output)
    }
}

impl Parameter {
    // ical_vcard 0.5.1 does not quote commas in individual parameter values.
    fn write(self, output: &mut String) -> Result<()> {
        if self.values.is_empty() {
            return Err(INVALID);
        }
        output.push(';');
        output.push_str(&identifier(&self.name)?);
        output.push('=');
        for (index, value) in self.values.into_iter().enumerate() {
            ParamValue::new(&value).map_err(|_| INVALID)?;
            if index != 0 {
                output.push(',');
            }
            let quote = value.contains([',', ';', ':']);
            if quote {
                output.push('"');
            }
            output.push_str(
                &value
                    .replace('^', "^^")
                    .replace('\n', "^n")
                    .replace('"', "^'"),
            );
            if quote {
                output.push('"');
            }
        }
        Ok(())
    }
}

fn unescape(value: &str) -> Result<String> {
    let mut text = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            text.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => text.push('\n'),
            Some(c @ ('\\' | ';' | ',')) => text.push(c),
            _ => return Err(INVALID),
        }
    }
    Ok(text)
}

#[derive(Default)]
struct Output {
    source: String,
    lines: usize,
}

impl Output {
    fn line(&mut self, mut line: &str) -> Result<()> {
        self.lines += 1;
        if self.lines > MAX_LINES {
            return Err(LIMIT);
        }
        let mut width = 75;
        while line.len() > width {
            let split = line.floor_char_boundary(width);
            self.source.push_str(&line[..split]);
            self.source.push_str("\r\n ");
            line = &line[split..];
            width = 74;
        }
        self.source.push_str(line);
        self.source.push_str("\r\n");
        if self.source.len() > MAX_BYTES {
            return Err(LIMIT);
        }
        Ok(())
    }
}

pub(super) fn stringify(document: Component, format: &str) -> Result<String> {
    document.check_version(format)?;
    let mut output = Output::default();
    document.write(format, 0, &mut output)?;
    Ok(output.source)
}
