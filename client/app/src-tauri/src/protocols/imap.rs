mod exchange;
mod session;
mod stream;
#[cfg(test)]
mod tests;

use base64::engine::general_purpose::STANDARD;
use imap_codec::imap_types::{
    fetch::MessageDataItem, flag::FlagFetch, mailbox::Mailbox, response::Data,
};
use serde::Deserialize;
use serde_json::{Value, json};
use session::Session;
use std::num::NonZeroU32;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::rustls::pki_types::ServerName;
use uuid::Uuid;

const FAILED: &str = "native.plugins.imapFailed";
const CHANGED: &str = "native.plugins.imapIdentityChanged";
const AUTH: &str = "native.plugins.imapAuthFailed";
const TLS: &str = "native.plugins.tlsFailed";
const LIMIT: &str = "native.plugins.networkLimit";
pub(super) const SLOTS: usize = 2;
const MAX_RAW: usize = 1_048_576;
const TIMEOUT: &str = "native.plugins.protocolTimeout";
const IDLE: std::time::Duration = std::time::Duration::from_secs(60);
type Result<T> = std::result::Result<T, String>;

async fn bounded<T>(operation: impl Future<Output = T>) -> Result<T> {
    tokio::time::timeout(IDLE, operation)
        .await
        .map_err(|_| TIMEOUT.into())
}

#[derive(Default)]
pub(super) struct State {
    streams: stream::Streams,
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    content = "input",
    rename_all = "camelCase",
    deny_unknown_fields
)]
enum Request {
    Connect {
        connection: Connection,
    },
    Stage {
        id: Uuid,
        index: usize,
        start: bool,
        data: String,
    },
    Command {
        id: Uuid,
        command: exchange::Command,
    },
    ListMailboxes {
        id: Uuid,
    },
    Search {
        id: Uuid,
        query: Filters,
    },
    FetchMetadata {
        id: Uuid,
        message: Message,
    },
    FetchRaw {
        id: Uuid,
        message: Message,
    },
    Next {
        id: Uuid,
    },
    Release {
        id: Uuid,
    },
    Close {
        id: Uuid,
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
    #[serde(rename = "idleTimeoutMs")]
    idle_timeout_ms: Option<u64>,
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
struct Filters {
    mailbox: String,
    #[serde(default)]
    unseen: bool,
    subject: Option<String>,
    from: Option<String>,
    to: Option<String>,
    cc: Option<String>,
    bcc: Option<String>,
    body: Option<String>,
    text: Option<String>,
    before: Option<String>,
    since: Option<String>,
    smaller: Option<u32>,
    larger: Option<u32>,
    flagged: Option<bool>,
    deleted: Option<bool>,
    answered: Option<bool>,
    draft: Option<bool>,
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

impl Filters {
    fn validate(&self) -> Result<()> {
        quoted(&self.mailbox)?;
        self.criteria()?;
        Ok(())
    }

    fn criteria(&self) -> Result<String> {
        let mut command = String::new();
        if self.unseen {
            command.push_str(" UNSEEN");
        }
        for (key, value) in [
            (" SUBJECT ", &self.subject),
            (" FROM ", &self.from),
            (" TO ", &self.to),
            (" CC ", &self.cc),
            (" BCC ", &self.bcc),
            (" BODY ", &self.body),
            (" TEXT ", &self.text),
            (" BEFORE ", &self.before),
            (" SINCE ", &self.since),
        ] {
            if let Some(value) = value {
                command.push_str(key);
                command.push_str(&quoted(value)?);
            }
        }
        for (key, size) in [("SMALLER", self.smaller), ("LARGER", self.larger)] {
            if let Some(size) = size {
                command.push_str(&format!(" {key} {size}"));
            }
        }
        for (key, flag) in [
            ("FLAGGED", self.flagged),
            ("DELETED", self.deleted),
            ("ANSWERED", self.answered),
            ("DRAFT", self.draft),
        ] {
            if let Some(set) = flag {
                command.push_str(if set { " " } else { " UN" });
                command.push_str(key);
            }
        }
        Ok(command)
    }

    async fn search<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        session: &mut Session<S>,
        low: u32,
        high: u32,
    ) -> Result<Vec<NonZeroU32>> {
        let command = format!("S UID SEARCH {low}:{high}{}", self.criteria()?);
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

        Ok(uids)
    }
}

impl Connection {
    fn validate(&self) -> Result<()> {
        ServerName::try_from(self.host.as_str()).map_err(|_| TLS)?;
        if self
            .idle_timeout_ms
            .is_some_and(|ms| !(1..=1_800_000).contains(&ms))
        {
            return Err(LIMIT.into());
        }
        if self.username.is_empty()
            || self.username.len() > 1024
            || self.username.contains(char::is_control)
            || crate::plugin_host::identifier(&self.credential).is_err()
        {
            return Err(FAILED.into());
        }
        Ok(())
    }
}

async fn list(session: &mut Session<session::Stream>) -> Result<Value> {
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
                let attributes: Vec<_> = items.iter().map(ToString::to_string).collect();
                mailboxes.push(json!({"name":name,"attributes":attributes}));
            }
            Ok(())
        })
        .await?;
    Ok(Value::Array(mailboxes))
}

async fn metadata(session: &mut Session<session::Stream>, message: Message) -> Result<Value> {
    let mut result = None;
    session
        .command(
            &format!(
                "F UID FETCH {} (UID FLAGS RFC822.SIZE INTERNALDATE)",
                message.uid
            ),
            |data| {
                if let Data::Fetch { items, .. } = data
                    && let Some(value) = fetch(items.into_iter(), message.uid)?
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

fn fetch<'a>(
    items: impl Iterator<Item = MessageDataItem<'a>>,
    expected: NonZeroU32,
) -> Result<Option<Value>> {
    let (mut uid, mut size, mut date, mut flags) = (None, None, None, None);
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
            _ => return Err(FAILED.into()),
        }
    }
    // Servers may send unsolicited flag updates even during a UID FETCH.
    if size.is_none() && date.is_none() {
        return Ok(None);
    }
    if uid != Some(expected) {
        return Err(CHANGED.into());
    }
    Ok(Some(
        json!({"size":size.ok_or(FAILED)?,"internalDate":date.ok_or(FAILED)?,"flags":flags.ok_or(FAILED)?}),
    ))
}

impl State {
    pub(super) fn write_pending(&self) -> bool {
        self.streams.write_pending()
    }

    pub(super) fn stop(&self) -> bool {
        self.streams.stop()
    }

    pub(super) async fn execute(
        &self,
        request: Value,
        access: &super::Access<'_>,
    ) -> Result<Value> {
        let request: Request = serde_json::from_value(request).map_err(|_| FAILED)?;
        let check = access.responses.is_some();
        let connection = match request {
            Request::Connect { connection } => connection,
            other => return self.streams.execute(other, check).await,
        };
        connection.validate()?;
        let permit = self.streams.reserve()?;
        let timeout = connection
            .idle_timeout_ms
            .map_or(IDLE, std::time::Duration::from_millis);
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
                .get("imap.connect")
                .ok_or("native.plugins.testNetworkBlocked")?;
            if response.status != 200 {
                return Err(FAILED.into());
            }
            if matches!(connection.auth, Auth::Oauth) {
                bounded(credential()).await??;
            }
            let io = tokio::io::join(
                std::io::Cursor::new(response.body.clone().into_bytes()),
                tokio::io::sink(),
            );
            return self
                .streams
                .open(Session::new(Box::new(io)), true, permit, timeout);
        }
        let secret = bounded(credential()).await??;
        let session = session::connect(&connection, &secret).await?;
        self.streams.open(session, false, permit, timeout)
    }
}
