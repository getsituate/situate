use super::{INVALID, LIMIT, MALFORMED, MAX_BYTES, MAX_RECIPIENTS, address, field};
use base64::{Engine, engine::general_purpose::STANDARD};
use lettre::{
    address::Envelope,
    message::{
        Mailbox, Message, SinglePart,
        header::{HeaderName, HeaderValue, Headers},
    },
};
use mail_parser::{AddressList, MessageParser, PartKind};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_ATTACHMENTS: usize = 32;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipient {
    name: Option<String>,
    address: String,
}

impl Recipient {
    fn mailbox(self) -> Result<Mailbox, String> {
        if let Some(name) = &self.name {
            field(name, 256)?;
        }
        Ok(Mailbox::new(self.name, address(&self.address)?))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Draft {
    from: Recipient,
    #[serde(default)]
    to: Vec<Recipient>,
    #[serde(default)]
    bcc: Vec<Recipient>,
    message_id: Option<String>,
    #[serde(default)]
    in_reply_to: Vec<String>,
    #[serde(default)]
    references: Vec<String>,
    date_unix_seconds: Option<u64>,
    #[serde(default)]
    headers: Vec<Extra>,
    #[serde(default)]
    cc: Vec<Recipient>,
    reply_to: Option<Recipient>,
    subject: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extra {
    name: String,
    value: String,
}

fn id(value: &str) -> Result<String, String> {
    let (left, right) = value.split_once('@').ok_or(INVALID)?;
    if value.len() > 254
        || [left, right].iter().any(|side| {
            side.split('.').any(|atom| {
                atom.is_empty()
                    || !atom
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&b))
            })
        })
    {
        return Err(INVALID.into());
    }
    Ok(format!("<{value}>"))
}

fn ids(values: &[String]) -> Result<String, String> {
    Ok(values
        .iter()
        .map(|value| id(value))
        .collect::<Result<Vec<_>, _>>()?
        .join(" "))
}

fn extra_header(extra: Extra) -> Result<String, String> {
    let key = extra.name.to_ascii_lowercase();
    if key.is_empty()
        || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || key.starts_with("content-")
        || key.starts_with("resent-")
        || matches!(
            key.as_str(),
            "bcc"
                | "from"
                | "to"
                | "cc"
                | "reply-to"
                | "sender"
                | "message-id"
                | "references"
                | "in-reply-to"
                | "date"
                | "subject"
                | "mime-version"
                | "return-path"
                | "received"
                | "authentication-results"
                | "dkim-signature"
        )
    {
        return Err(INVALID.into());
    }
    field(&extra.value, 900)?;
    let mut headers = Headers::default();
    headers.insert_raw(HeaderValue::new(
        HeaderName::new_from_ascii(extra.name).map_err(|_| INVALID)?,
        extra.value,
    ));
    Ok(headers.to_string())
}

pub(super) fn compose_headers(draft: Draft) -> Result<Value, String> {
    if draft.to.len() + draft.cc.len() + draft.bcc.len() > MAX_RECIPIENTS
        || draft.headers.len() > 900
        || draft.references.len() + draft.in_reply_to.len() > 256
    {
        return Err(INVALID.into());
    }
    field(&draft.subject, 512)?;
    let from = draft.from.mailbox()?;
    // Only the header block is serialized. Give lettre an explicit envelope
    // so it does not infer a delivery target from an unfinished draft.
    let mut builder = Message::builder()
        .envelope(Envelope::new(None, vec![from.email.clone()]).map_err(|_| INVALID)?)
        .keep_bcc()
        .from(from)
        .subject(draft.subject)
        .message_id(draft.message_id.as_deref().map(id).transpose()?);
    if let Some(seconds) = draft.date_unix_seconds {
        if seconds > 253402300799 {
            return Err(INVALID.into());
        }
        builder = builder.date(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds));
    }
    if !draft.in_reply_to.is_empty() {
        builder = builder.in_reply_to(ids(&draft.in_reply_to)?);
    }
    if !draft.references.is_empty() {
        builder = builder.references(ids(&draft.references)?);
    }
    for recipient in draft.bcc {
        builder = builder.bcc(recipient.mailbox()?);
    }
    for recipient in draft.to {
        builder = builder.to(recipient.mailbox()?);
    }
    for recipient in draft.cc {
        builder = builder.cc(recipient.mailbox()?);
    }
    if let Some(reply) = draft.reply_to {
        builder = builder.reply_to(reply.mailbox()?);
    }
    // Lettre keeps the part's transfer encoding and content type separate from message headers.
    let message = builder
        .singlepart(SinglePart::plain(String::new()))
        .map_err(|_| MALFORMED)?;
    let mut headers = message.headers().to_string();
    for extra in draft.headers {
        headers.push_str(&extra_header(extra)?);
    }
    if headers.split("\r\n").any(|line| line.len() > 998) {
        return Err(LIMIT.into());
    }
    validate(format!("{headers}\r\n").as_bytes(), false)?;
    Ok(Value::String(headers))
}

pub(super) fn validate(raw: &[u8], sending: bool) -> Result<(), String> {
    let mut header_bytes = 0;
    let mut in_headers = true;
    for line in raw.split_inclusive(|&byte| byte == b'\n') {
        let content = line.strip_suffix(b"\r\n").unwrap_or(line);
        if sending
            && (content.len() > 998 || content.iter().any(|b| matches!(b, b'\r' | b'\n' | 0)))
        {
            return Err(MALFORMED.into());
        }
        if !in_headers {
            continue;
        }
        let header = content.strip_suffix(b"\n").unwrap_or(content);
        if header.is_empty() {
            if header_bytes == 0 {
                return Err(MALFORMED.into());
            }
            in_headers = false;
            continue;
        }
        if header_bytes == 0 || !matches!(header.first(), Some(b' ' | b'\t')) {
            let end = header.iter().position(|&b| b == b':').ok_or(MALFORMED)?;
            let name = &header[..end];
            if name.is_empty()
                || !name.iter().all(u8::is_ascii_graphic)
                || (sending
                    && (name.eq_ignore_ascii_case(b"bcc")
                        || name.eq_ignore_ascii_case(b"resent-bcc")))
            {
                return Err(MALFORMED.into());
            }
        }
        header_bytes += line.len();
        if header_bytes > 65536 {
            return Err(LIMIT.into());
        }
    }
    if in_headers {
        return Err(MALFORMED.into());
    }
    Ok(())
}

fn mailboxes<'a>(lists: impl Iterator<Item = AddressList<'a>>) -> Result<Vec<Value>, String> {
    let mut result = Vec::new();
    for item in lists.flat_map(|list| list.mailboxes()) {
        if result.len() >= MAX_RECIPIENTS {
            return Err(LIMIT.into());
        }
        let mut mailbox = json!({"address": item.address().ok_or(MALFORMED)?});
        if let Some(name) = item.name() {
            mailbox["name"] = name.into();
        }
        result.push(mailbox);
    }
    Ok(result)
}

pub(super) fn parse(raw: &[u8]) -> Result<Value, String> {
    if raw.len() > MAX_BYTES {
        return Err(LIMIT.into());
    }
    validate(raw, false)?;
    let msg = MessageParser::new()
        .max_depth(12)
        .max_parts(128)
        .parse(raw)
        .ok_or(MALFORMED)?;
    if msg.header_count() > 1024 || msg.attachments().len() > MAX_ATTACHMENTS {
        return Err(LIMIT.into());
    }
    if msg.parts().any(|part| part.has_problems()) {
        return Err(MALFORMED.into());
    }
    let mut text = None;
    let mut html = None;
    let mut attachments = Vec::new();
    for part in msg.root().parts() {
        if part.is_attachment() || matches!(part.kind(), PartKind::InlineBinary) {
            if attachments.len() >= MAX_ATTACHMENTS {
                return Err(LIMIT.into());
            }
            let (bytes, errors) = part.decoded_checked();
            if !errors.is_empty() {
                return Err(MALFORMED.into());
            }
            let kind = part
                .content_type()
                .and_then(|ct| Some(format!("{}/{}", ct.ctype(), ct.subtype()?)))
                .unwrap_or_else(|| "application/octet-stream".into());
            let mut file = json!({"filename":part.attachment_name().unwrap_or(""),"contentType":kind,"dataBase64":STANDARD.encode(bytes)});
            if let Some(cid) = part.content_id() {
                file["contentId"] = cid.into();
            }
            if part
                .content_disposition()
                .is_some_and(|d| d.ctype().eq_ignore_ascii_case("inline"))
            {
                file["disposition"] = "inline".into();
            }
            attachments.push(file);
            continue;
        }
        let target = match part.kind() {
            PartKind::Text => &mut text,
            PartKind::Html => &mut html,
            _ => continue,
        };
        let (body, errors) = part.text_checked().ok_or(MALFORMED)?;
        if !errors.is_empty() {
            return Err(MALFORMED.into());
        }
        target.get_or_insert_with(String::new).push_str(&body);
    }
    let headers: Vec<_> = msg
        .headers()
        .iter()
        .map(|header| {
            json!({
                "name":header.raw_name().to_ascii_lowercase(),
                "value":String::from_utf8_lossy(header.raw_value()).replace(['\r','\n'],"").trim()
            })
        })
        .collect();
    Ok(json!({
        "messageId": msg.message_id(), "dateUnixSeconds":msg.date().map(|d|d.to_timestamp()),
        "references":msg.references().into_iter().flat_map(|ids|ids.iter()).collect::<Vec<_>>(),
        "inReplyTo":msg.in_reply_to().into_iter().flat_map(|ids|ids.iter()).collect::<Vec<_>>(),
        "headers":headers, "bcc":mailboxes(msg.all_bcc())?,
        "from": mailboxes(msg.all_from())?, "to": mailboxes(msg.all_to())?, "cc": mailboxes(msg.all_cc())?,
        "replyTo": mailboxes(msg.reply_to().into_iter())?, "subject": msg.subject(), "text": text, "html": html,
        "attachments": attachments,
    }))
}
