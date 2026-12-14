use super::{INVALID, LIMIT, MALFORMED, MAX_BYTES, MAX_RECIPIENTS, address, decode, field};
use base64::{Engine, engine::general_purpose::STANDARD};
use lettre::message::{Attachment, Mailbox, Message, MultiPart, SinglePart, header::ContentType};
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
struct File {
    filename: String,
    content_type: String,
    data_base64: String,
}

impl File {
    fn part(self, remaining: &mut usize) -> Result<SinglePart, String> {
        field(&self.filename, 200)?;
        field(&self.content_type, 127)?;
        if self.filename.is_empty()
            || self.filename.contains(['"', '\\', '/'])
            || self.content_type.contains([';', '*'])
        {
            return Err(INVALID.into());
        }
        let kind = ContentType::parse(&self.content_type).map_err(|_| INVALID)?;
        let bytes = decode(&self.data_base64)?;
        *remaining = remaining.checked_sub(bytes.len()).ok_or(LIMIT)?;
        Ok(Attachment::new(self.filename).body(bytes, kind))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Draft {
    from: Recipient,
    to: Vec<Recipient>,
    #[serde(default)]
    cc: Vec<Recipient>,
    reply_to: Option<Recipient>,
    subject: String,
    text: Option<String>,
    html: Option<String>,
    #[serde(default)]
    attachments: Vec<File>,
}

pub(super) fn compose(draft: Draft) -> Result<Value, String> {
    if draft.to.is_empty()
        || draft.to.len() + draft.cc.len() > MAX_RECIPIENTS
        || draft.attachments.len() > MAX_ATTACHMENTS
    {
        return Err(INVALID.into());
    }
    field(&draft.subject, 512)?;
    let mut builder = Message::builder()
        .from(draft.from.mailbox()?)
        .subject(draft.subject)
        .message_id(None);
    for recipient in draft.to {
        builder = builder.to(recipient.mailbox()?);
    }
    for recipient in draft.cc {
        builder = builder.cc(recipient.mailbox()?);
    }
    if let Some(reply) = draft.reply_to {
        builder = builder.reply_to(reply.mailbox()?);
    }
    let mut remaining = MAX_BYTES;
    for body in draft.text.iter().chain(&draft.html) {
        remaining = remaining.checked_sub(body.len()).ok_or(LIMIT)?;
    }
    let message = if draft.attachments.is_empty() {
        match (draft.text, draft.html) {
            (Some(text), Some(html)) => {
                builder.multipart(MultiPart::alternative_plain_html(text, html))
            }
            (Some(text), None) => builder.singlepart(SinglePart::plain(text)),
            (None, Some(html)) => builder.singlepart(SinglePart::html(html)),
            _ => return Err(INVALID.into()),
        }
    } else {
        let mixed = MultiPart::mixed();
        let mut parts = match (draft.text, draft.html) {
            (Some(text), Some(html)) => {
                mixed.multipart(MultiPart::alternative_plain_html(text, html))
            }
            (Some(text), None) => mixed.singlepart(SinglePart::plain(text)),
            (None, Some(html)) => mixed.singlepart(SinglePart::html(html)),
            _ => return Err(INVALID.into()),
        };
        for file in draft.attachments {
            parts = parts.singlepart(file.part(&mut remaining)?);
        }
        builder.multipart(parts)
    }
    .map_err(|_| MALFORMED)?;
    let raw = message.formatted();
    if raw.len() > MAX_BYTES {
        return Err(LIMIT.into());
    }
    validate(&raw, true)?;
    Ok(Value::String(STANDARD.encode(raw)))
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
            attachments.push(json!({"filename":part.attachment_name().unwrap_or(""),"contentType":kind,"dataBase64":STANDARD.encode(bytes)}));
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
    Ok(json!({
        "from": mailboxes(msg.all_from())?, "to": mailboxes(msg.all_to())?, "cc": mailboxes(msg.all_cc())?,
        "replyTo": mailboxes(msg.reply_to().into_iter())?, "subject": msg.subject(), "text": text, "html": html,
        "attachments": attachments,
    }))
}
