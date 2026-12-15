use super::super::{FAILED, INVALID, MAX_RECIPIENTS, address, field};
use serde::Deserialize;
use std::{collections::HashSet, fmt::Write};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parameter {
    name: String,
    value: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Notify {
    Never(Never),
    Events(Vec<String>),
}

#[derive(Deserialize)]
enum Never {
    #[serde(rename = "NEVER")]
    Never,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields, rename_all_fields = "camelCase")]
enum Recipient {
    Simple(String),
    Detailed {
        address: String,
        notify: Option<Notify>,
        original_recipient: Option<String>,
        #[serde(default)]
        parameters: Vec<Parameter>,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ReversePath {
    Mailbox(String),
    Null,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(in super::super::super) struct Envelope {
    from: ReversePath,
    to: Vec<Recipient>,
    return_content: Option<String>,
    envelope_id: Option<String>,
    #[serde(default)]
    size: bool,
    #[serde(default)]
    smtp_utf8: bool,
    #[serde(default)]
    parameters: Vec<Parameter>,
    #[serde(default)]
    pub(super) allow_partial: bool,
}

pub(super) struct Commands<'a> {
    pub mail: String,
    pub recipients: Vec<(&'a str, String)>,
}

fn xtext(input: &str, max: usize) -> Result<String, String> {
    field(input, max)?;
    if input.is_empty() {
        return Err(INVALID.into());
    }
    let mut encoded = String::new();
    for b in input.bytes() {
        if b.is_ascii_graphic() && !matches!(b, b'+' | b'=') {
            encoded.push(char::from(b));
        } else {
            write!(encoded, "+{b:02X}").unwrap();
        }
    }
    if encoded.len() > max {
        return Err(INVALID.into());
    }
    Ok(encoded)
}

fn complete(mut line: String, parameters: &[Parameter]) -> Result<String, String> {
    let mut used = HashSet::new();
    for parameter in parameters {
        let name = parameter.name.to_ascii_uppercase();
        if !name.starts_with(|c: char| c.is_ascii_alphanumeric())
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || matches!(
                name.as_str(),
                "BODY" | "SIZE" | "SMTPUTF8" | "RET" | "ENVID" | "NOTIFY" | "ORCPT"
            )
            || !used.insert(name.clone())
        {
            return Err(INVALID.into());
        }
        write!(line, " {name}").unwrap();
        if let Some(value) = &parameter.value {
            if value.is_empty() || !value.bytes().all(|b| b.is_ascii_graphic() && b != b'=') {
                return Err(INVALID.into());
            }
            write!(line, "={value}").unwrap();
        }
    }
    if line.len() > 998 {
        return Err(INVALID.into());
    }
    Ok(line)
}

impl Envelope {
    pub(super) fn commands(
        &self,
        capabilities: &[String],
        size: u64,
        eight_bit: bool,
        utf8: bool,
    ) -> Result<Commands<'_>, String> {
        let require = |name: &str| {
            if capabilities.iter().any(|line| {
                line.split_ascii_whitespace()
                    .next()
                    .is_some_and(|key| key.eq_ignore_ascii_case(name))
            }) {
                Ok(())
            } else {
                Err(FAILED.to_owned())
            }
        };
        if self.to.is_empty() || self.to.len() > MAX_RECIPIENTS {
            return Err(INVALID.into());
        }
        let mut mail = match &self.from {
            ReversePath::Mailbox(sender) => format!("MAIL FROM:<{}>", address(sender)?),
            ReversePath::Null => "MAIL FROM:<>".to_owned(),
        };
        if eight_bit {
            require("8BITMIME")?;
            mail.push_str(" BODY=8BITMIME");
        }
        if utf8 || self.smtp_utf8 {
            require("SMTPUTF8")?;
            mail.push_str(" SMTPUTF8");
        }
        if self.size {
            require("SIZE")?;
            write!(mail, " SIZE={size}").unwrap();
        }
        if let Some(ret) = &self.return_content {
            if !matches!(ret.as_str(), "FULL" | "HDRS") {
                return Err(INVALID.into());
            }
            require("DSN")?;
            write!(mail, " RET={ret}").unwrap();
        }
        if let Some(id) = &self.envelope_id {
            require("DSN")?;
            write!(mail, " ENVID={}", xtext(id, 100)?).unwrap();
        }
        let mail = complete(mail, &self.parameters)?;
        let mut recipients = Vec::new();
        for recipient in &self.to {
            let (target, notify, original, parameters) = match recipient {
                Recipient::Simple(target) => (target, None, None, &[][..]),
                Recipient::Detailed {
                    address,
                    notify,
                    original_recipient,
                    parameters,
                } => (
                    address,
                    notify.as_ref(),
                    original_recipient.as_ref(),
                    parameters.as_slice(),
                ),
            };
            let mut line = format!("RCPT TO:<{}>", address(target)?);
            if let Some(notify) = notify {
                require("DSN")?;
                match notify {
                    Notify::Never(_) => line.push_str(" NOTIFY=NEVER"),
                    Notify::Events(events) => {
                        let mut seen = HashSet::new();
                        if events.is_empty()
                            || events.iter().any(|e| {
                                !matches!(e.as_str(), "SUCCESS" | "FAILURE" | "DELAY")
                                    || !seen.insert(e)
                            })
                        {
                            return Err(INVALID.into());
                        }
                        write!(line, " NOTIFY={}", events.join(",")).unwrap();
                    }
                }
            }
            if let Some(original) = original {
                require("DSN")?;
                address(original)?;
                write!(line, " ORCPT=rfc822;{}", xtext(original, 500)?).unwrap();
            }
            recipients.push((target.as_str(), complete(line, parameters)?));
        }
        Ok(Commands { mail, recipients })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn negotiates_body_utf8_and_size_before_starting_the_transaction() {
        let envelope: Envelope = serde_json::from_value(
            json!({"from":"s@example.test","to":["a@example.test"],"size":true}),
        )
        .unwrap();
        let caps = [
            "8BITMIME".to_string(),
            "SMTPUTF8".to_string(),
            "SIZE 5000".to_string(),
        ];
        assert_eq!(
            envelope
                .commands(&caps[..2], 256, true, true)
                .err()
                .unwrap(),
            FAILED
        );
        assert_eq!(
            envelope.commands(&caps, 256, true, true).unwrap().mail,
            "MAIL FROM:<s@example.test> BODY=8BITMIME SMTPUTF8 SIZE=256"
        );
    }

    #[test]
    fn null_reverse_path_must_be_explicit() {
        let mut input = json!({"to":["a@example.test"]});
        assert!(serde_json::from_value::<Envelope>(input.clone()).is_err());
        input["from"] = json!(false);
        assert!(serde_json::from_value::<Envelope>(input.clone()).is_err());
        input["from"] = json!(null);
        let envelope: Envelope = serde_json::from_value(input).unwrap();
        assert_eq!(
            envelope.commands(&[], 256, false, false).unwrap().mail,
            "MAIL FROM:<>"
        );
    }
}
