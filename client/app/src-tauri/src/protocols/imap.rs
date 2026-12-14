mod session;
#[cfg(test)]
mod tests;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use imap_codec::imap_types::{
    fetch::MessageDataItem, flag::FlagFetch, mailbox::Mailbox, response::Data,
};
use serde::Deserialize;
use serde_json::{Value, json};
use session::Session;
use std::num::NonZeroU32;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::rustls::pki_types::ServerName;

const FAILED: &str = "native.plugins.imapFailed";
const CHANGED: &str = "native.plugins.imapIdentityChanged";
const AUTH: &str = "native.plugins.imapAuthFailed";
const TLS: &str = "native.plugins.tlsFailed";
const LIMIT: &str = "native.plugins.networkLimit";
const MAX_RAW: usize = 1_048_576;
type Result<T> = std::result::Result<T, String>;

#[derive(Default)]
pub(super) struct State;

#[derive(Deserialize)]
#[serde(
    tag = "action",
    content = "input",
    rename_all = "camelCase",
    deny_unknown_fields
)]
enum Request {
    ListMailboxes {
        connection: Connection,
    },
    Search {
        connection: Connection,
        query: Query,
    },
    FetchMetadata {
        connection: Connection,
        message: Message,
    },
    FetchRaw {
        connection: Connection,
        message: Message,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Connection {
    host: String,
    port: std::num::NonZeroU16,
    security: Security,
    username: String,
    credential: String,
    #[serde(default)]
    auth: Auth,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Security {
    Tls,
    StartTls,
}

use super::MailAuth as Auth;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    mailbox: String,
    limit: usize,
    #[serde(default)]
    unseen: bool,
    subject: Option<String>,
    from: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Message {
    mailbox: String,
    uid_validity: NonZeroU32,
    uid: NonZeroU32,
}

fn quoted(value: &str) -> Result<String> {
    if value.is_empty()
        || value.len() > 1024
        || !value.is_ascii()
        || value.contains(char::is_control)
    {
        return Err(FAILED.into());
    }
    Ok(format!(
        "\"{}\"",
        value.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

impl Request {
    fn validate(&self) -> Result<(&Connection, &'static str)> {
        let (connection, key) = match self {
            Self::ListMailboxes { connection } => (connection, "imap.listMailboxes"),
            Self::Search { connection, query } => {
                if !(1..=100).contains(&query.limit) {
                    return Err(LIMIT.into());
                }
                quoted(&query.mailbox)?;
                for field in [&query.subject, &query.from].into_iter().flatten() {
                    quoted(field)?;
                }
                (connection, "imap.search")
            }
            Self::FetchMetadata {
                connection,
                message,
            } => {
                quoted(&message.mailbox)?;
                (connection, "imap.fetchMetadata")
            }
            Self::FetchRaw {
                connection,
                message,
            } => {
                quoted(&message.mailbox)?;
                (connection, "imap.fetchRaw")
            }
        };
        ServerName::try_from(connection.host.as_str()).map_err(|_| TLS)?;
        if connection.username.is_empty()
            || connection.username.len() > 1024
            || connection.username.contains(char::is_control)
            || crate::plugin_host::identifier(&connection.credential).is_err()
        {
            return Err(FAILED.into());
        }
        Ok((connection, key))
    }

    async fn read<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        mut session: Session<S>,
    ) -> Result<Value> {
        match self {
            Self::ListMailboxes { .. } => {
                let mut mailboxes = Vec::new();
                session
                    .command("L LIST \"\" \"*\"", |data| {
                        if let Data::List { items, mailbox, .. } = data {
                            if mailboxes.len() >= 512 {
                                return Err(LIMIT.into());
                            }
                            let name = match &mailbox {
                                Mailbox::Inbox => "INBOX",
                                Mailbox::Other(name) => {
                                    std::str::from_utf8(name.as_ref()).map_err(|_| FAILED)?
                                }
                            };
                            quoted(name)?;
                            let attributes: Vec<_> =
                                items.iter().map(ToString::to_string).collect();
                            mailboxes.push(json!({"name":name,"attributes":attributes}));
                        }
                        Ok(())
                    })
                    .await?;
                Ok(Value::Array(mailboxes))
            }
            Self::Search { query, .. } => {
                let validity = session.examine(&query.mailbox).await?;
                let mut command = String::from("S UID SEARCH ALL");
                if query.unseen {
                    command.push_str(" UNSEEN");
                }
                for (key, value) in [(" SUBJECT ", &query.subject), (" FROM ", &query.from)] {
                    if let Some(value) = value {
                        command.push_str(key);
                        command.push_str(&quoted(value)?);
                    }
                }
                let mut matches = None;
                session
                    .command(&command, |data| {
                        if let Data::Search(uids) = data
                            && matches.replace(uids).is_some()
                        {
                            return Err(FAILED.into());
                        }
                        Ok(())
                    })
                    .await?;
                let mut uids = matches.ok_or(FAILED)?;
                uids.sort_unstable_by(|a, b| b.cmp(a));
                uids.dedup();
                let truncated = uids.len() > query.limit;
                uids.truncate(query.limit);
                Ok(json!({"uidValidity":validity,"uids":uids,"truncated":truncated}))
            }
            Self::FetchMetadata { message, .. } | Self::FetchRaw { message, .. } => {
                if session.examine(&message.mailbox).await? != message.uid_validity {
                    return Err(CHANGED.into());
                }
                let raw = matches!(self, Self::FetchRaw { .. });
                let fields = if raw {
                    "BODY.PEEK[]"
                } else {
                    "FLAGS RFC822.SIZE INTERNALDATE"
                };
                let mut result = None;
                session
                    .command(
                        &format!("F UID FETCH {} (UID {fields})", message.uid),
                        |data| {
                            if let Data::Fetch { items, .. } = data
                                && let Some(value) = fetch(items.into_iter(), message.uid, raw)?
                                && result.replace(value).is_some()
                            {
                                return Err(FAILED.into());
                            }
                            Ok(())
                        },
                    )
                    .await?;
                result.ok_or_else(|| FAILED.into())
            }
        }
    }
}

fn fetch<'a>(
    items: impl Iterator<Item = MessageDataItem<'a>>,
    expected: NonZeroU32,
    raw: bool,
) -> Result<Option<Value>> {
    let (mut uid, mut size, mut date, mut flags, mut body) = (None, None, None, None, None);
    for item in items {
        match item {
            MessageDataItem::Uid(value) if uid.is_none() => uid = Some(value),
            MessageDataItem::Rfc822Size(value) if size.is_none() => size = Some(value),
            MessageDataItem::InternalDate(value) if date.is_none() => {
                date = Some(value.as_ref().to_rfc3339())
            }
            MessageDataItem::Flags(values) if flags.is_none() => {
                flags = Some(
                    values
                        .iter()
                        .map(|flag| match flag {
                            FlagFetch::Recent => "\\Recent".to_owned(),
                            FlagFetch::Flag(f) => f.to_string(),
                        })
                        .collect::<Vec<_>>(),
                )
            }
            MessageDataItem::BodyExt {
                section: None,
                origin: None,
                data,
            } if body.is_none() => body = Some(data.0.ok_or(FAILED)?),
            _ => return Err(FAILED.into()),
        }
    }
    // Servers may send unsolicited flag updates even during a UID FETCH.
    if size.is_none() && date.is_none() && body.is_none() {
        return Ok(None);
    }
    if uid != Some(expected) {
        return Err(CHANGED.into());
    }
    if raw {
        let bytes = body.ok_or(FAILED)?;
        if bytes.as_ref().len() > MAX_RAW {
            return Err(LIMIT.into());
        }
        Ok(Some(json!({"dataBase64":STANDARD.encode(bytes.as_ref())})))
    } else {
        Ok(Some(
            json!({"size":size.ok_or(FAILED)?,"internalDate":date.ok_or(FAILED)?,"flags":flags.ok_or(FAILED)?}),
        ))
    }
}

impl State {
    pub(super) async fn execute(
        &self,
        request: Value,
        access: &super::Access<'_>,
    ) -> Result<Value> {
        let request: Request = serde_json::from_value(request).map_err(|_| FAILED)?;
        let (connection, key) = request.validate()?;
        let security = match connection.security {
            Security::Tls => "tls",
            Security::StartTls => "starttls",
        };
        let credential = || {
            connection.auth.secret(
                access,
                &connection.credential,
                "imap",
                &connection.host,
                connection.port.get(),
                security,
            )
        };

        if let Some(responses) = access.responses {
            let response = responses
                .get(key)
                .ok_or("native.plugins.testNetworkBlocked")?;
            if response.status != 200 {
                return Err(FAILED.into());
            }
            if matches!(connection.auth, Auth::Oauth) {
                credential().await?;
            }
            return request
                .read(Session::new(tokio::io::join(
                    response.body.as_bytes(),
                    tokio::io::sink(),
                )))
                .await;
        }
        let secret = credential().await?;
        let session = session::connect(connection, &secret).await?;
        request.read(session).await
    }
}
