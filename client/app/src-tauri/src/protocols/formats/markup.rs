use super::{INVALID, LIMIT, MAX_BYTES, MAX_DEPTH, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use xml::{
    Encoding, ParserConfig,
    common::{is_name_char, is_name_start_char, is_xml10_char},
    escape::escape_str_attribute,
    namespace::{NS_XML_URI, NS_XMLNS_URI},
    reader::XmlEvent,
};

const MAX_ATTRIBUTES: usize = 128;
const MAX_NAME: usize = 1024;
const MAX_ATTRIBUTE_VALUE: usize = 8192;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Element {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    namespace: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    attributes: Vec<Attribute>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    children: Vec<Child>,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Child {
    Text(String),
    Element(Element),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Attribute {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    namespace: Option<String>,
    value: String,
}

pub(super) fn parse(source: &str) -> Result<Value> {
    if source.contains("<!DOCTYPE") || source.contains('\0') {
        return Err(INVALID);
    }
    let reader = ParserConfig::new()
        .override_encoding(Some(Encoding::Utf8))
        .allow_multiple_root_elements(false)
        .whitespace_to_characters(true)
        .cdata_to_characters(true)
        .max_attributes(MAX_ATTRIBUTES)
        .max_attribute_length(MAX_ATTRIBUTE_VALUE)
        .max_name_length(MAX_NAME + 8)
        .create_reader(source.as_bytes());
    let mut stack: Vec<Element> = Vec::new();
    let mut root = None;
    // A short prefix can expand to a long URI at every use.
    let mut budget = MAX_BYTES;
    let mut namespace_budget = 16 * MAX_BYTES;
    for event in reader {
        match event.map_err(|_| INVALID)? {
            XmlEvent::Doctype { .. } => return Err(INVALID),
            XmlEvent::StartElement {
                name,
                attributes,
                namespace,
            } => {
                // The reader copies all in-scope bindings for each start tag.
                for (prefix, uri) in namespace.iter() {
                    namespace_budget = namespace_budget
                        .checked_sub(16 + prefix.len() + uri.len())
                        .ok_or(LIMIT)?;
                }
                if stack.len() >= MAX_DEPTH {
                    return Err(LIMIT);
                }
                let element = Element {
                    name: name.local_name,
                    namespace: name.namespace,
                    attributes: attributes
                        .into_iter()
                        .map(|a| Attribute {
                            name: a.name.local_name,
                            namespace: a.name.namespace,
                            value: a.value,
                        })
                        .collect(),
                    children: vec![],
                };
                element.validate(&mut budget)?;
                stack.push(element);
            }
            XmlEvent::Characters(text) => {
                if let Some(parent) = stack.last_mut() {
                    if let Some(Child::Text(last)) = parent.children.last_mut() {
                        last.push_str(&text);
                    } else {
                        parent.children.push(Child::Text(text));
                    }
                } else if !text.trim().is_empty() {
                    return Err(INVALID);
                }
            }
            XmlEvent::EndElement { .. } => {
                let element = stack.pop().ok_or(INVALID)?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(Child::Element(element));
                } else {
                    root = Some(element);
                }
            }
            _ => (),
        }
    }
    serde_json::to_value(root.ok_or(INVALID)?).map_err(|_| INVALID)
}

fn validate_name(name: &str, namespace: Option<&str>, budget: &mut usize) -> Result<()> {
    let uri = namespace.unwrap_or_default();
    *budget = budget
        .checked_sub(32 + name.len() + uri.len())
        .ok_or(LIMIT)?;
    if name.len() > MAX_NAME || uri.len() > MAX_ATTRIBUTE_VALUE {
        return Err(LIMIT);
    }
    if name.contains(':')
        || !name.starts_with(is_name_start_char)
        || !name.chars().all(is_name_char)
        || matches!(namespace, Some("" | NS_XMLNS_URI))
        || uri.chars().any(|c| !is_xml10_char(c) || c.is_whitespace())
    {
        return Err(INVALID);
    }
    Ok(())
}

impl Element {
    fn validate(&self, budget: &mut usize) -> Result<()> {
        validate_name(&self.name, self.namespace.as_deref(), budget)?;
        if self.attributes.len() > MAX_ATTRIBUTES {
            return Err(LIMIT);
        }
        let mut names = HashSet::new();
        for a in &self.attributes {
            validate_name(&a.name, a.namespace.as_deref(), budget)?;
            if a.value.len() > MAX_ATTRIBUTE_VALUE {
                return Err(LIMIT);
            }
            if (a.name == "xmlns" && a.namespace.is_none())
                || !a.value.chars().all(is_xml10_char)
                || !names.insert((&a.name, &a.namespace))
            {
                return Err(INVALID);
            }
        }
        Ok(())
    }

    fn write(&self, output: &mut String, depth: usize, budget: &mut usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(LIMIT);
        }
        self.validate(budget)?;
        if self.namespace.as_deref() == Some(NS_XML_URI) {
            return Err(INVALID);
        }
        let mut namespaces = Vec::new();
        let mut qualified = |name: &str, namespace: Option<&str>| match namespace {
            None => name.to_owned(),
            Some(NS_XML_URI) => format!("xml:{name}"),
            Some(uri) => {
                let index = namespaces.iter().position(|v| v == uri).unwrap_or_else(|| {
                    namespaces.push(uri.to_owned());
                    namespaces.len() - 1
                });
                format!("n{index}:{name}")
            }
        };
        let name = qualified(&self.name, self.namespace.as_deref());
        output.push('<');
        output.push_str(&name);
        for a in &self.attributes {
            let key = qualified(&a.name, a.namespace.as_deref());
            attribute(output, &key, &a.value);
        }
        for (i, uri) in namespaces.iter().enumerate() {
            attribute(output, &format!("xmlns:n{i}"), uri);
        }
        output.push('>');
        for child in &self.children {
            match child {
                Child::Element(element) => element.write(output, depth + 1, budget)?,
                Child::Text(text) if text.chars().all(is_xml10_char) => {
                    output.push_str(&escape_str_attribute(text))
                }
                Child::Text(_) => return Err(INVALID),
            }
            if output.len() > MAX_BYTES {
                return Err(LIMIT);
            }
        }
        output.push_str("</");
        output.push_str(&name);
        output.push('>');
        Ok(())
    }
}

fn attribute(output: &mut String, key: &str, value: &str) {
    output.push(' ');
    output.push_str(key);
    output.push_str("=\"");
    output.push_str(&escape_str_attribute(value).replace('\t', "&#x9;"));
    output.push('"');
}

pub(super) fn stringify(root: Element) -> Result<String> {
    let mut output = String::new();
    let mut budget = MAX_BYTES;
    root.write(&mut output, 1, &mut budget)?;
    Ok(output)
}
