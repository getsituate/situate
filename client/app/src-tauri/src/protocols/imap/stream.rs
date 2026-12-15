use super::{
    CHANGED, FAILED, Filters, LIMIT, Message, MessageDataItem, NonZeroU32, Request, Result,
    STANDARD, Session, Value,
    exchange::{Exchange, Staging, Writes},
    json,
    session::Stream,
};
use base64::Engine as _;
use imap_codec::imap_types::response::Data;
use std::sync::{Arc, Mutex};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use tokio_util::sync::{CancellationToken, DropGuard};
use uuid::Uuid;

const BLOCK: u32 = 512 * 1024;
const WINDOW: u32 = 4096;

enum Cursor {
    Exchange(Exchange),
    Raw {
        uid: NonZeroU32,
        size: Option<u32>,
        offset: u32,
    },
    Search {
        filters: Filters,
        validity: NonZeroU32,
        high: u32,
        before: Option<NonZeroU32>,
    },
}

impl Cursor {
    fn raw(message: Message) -> Self {
        Self::Raw {
            uid: message.uid,
            size: None,
            offset: 0,
        }
    }

    async fn search(session: &mut Session<Stream>, filters: Filters) -> Result<Self> {
        filters.validate()?;
        let (validity, count) = session.examine_count(&filters.mailbox).await?;
        Ok(Self::Search {
            filters,
            validity,
            high: count.ok_or(FAILED)?,
            before: None,
        })
    }

    async fn read(&mut self, session: &mut Session<Stream>) -> Result<(Value, bool)> {
        session.reset_budget();
        match self {
            Self::Exchange(exchange) => exchange.page(session).await,
            Self::Raw { uid, size, offset } => {
                let (total, bytes) = partial(session, *uid, *offset).await?;
                if size.replace(total).is_some_and(|prior| prior != total) {
                    return Err(CHANGED.into());
                }
                let expected = BLOCK.min(total.checked_sub(*offset).ok_or(CHANGED)?);
                if bytes.len() != expected as usize {
                    return Err(FAILED.into());
                }
                *offset += expected;
                Ok((Value::String(STANDARD.encode(bytes)), *offset == total))
            }
            Self::Search {
                filters,
                validity,
                high,
                before,
            } => {
                // Sequence windows bound even sparse UID sets. EXPUNGE invalidates the remaining positions.
                let remaining = high.saturating_sub(WINDOW);
                let low = remaining + 1;
                let uids = if *high == 0 {
                    Vec::new()
                } else {
                    filters.search(session, low, *high).await?
                };
                if uids.len() > (*high - remaining) as usize
                    || uids
                        .first()
                        .is_some_and(|first| before.is_some_and(|prior| *first >= prior))
                    || uids.last().is_some_and(|last| last.get() < low)
                {
                    return Err(CHANGED.into());
                }
                if let Some(last) = uids.last() {
                    *before = Some(*last);
                }
                *high = remaining;
                Ok((json!({"uidValidity":validity,"uids":uids}), *high == 0))
            }
        }
    }
}

async fn partial(
    session: &mut Session<Stream>,
    expected: NonZeroU32,
    offset: u32,
) -> Result<(u32, Vec<u8>)> {
    let command = format!("F UID FETCH {expected} (UID RFC822.SIZE BODY.PEEK[]<{offset}.{BLOCK}>)");
    let mut result = None;
    session
        .command(&command, |data| {
            let Data::Fetch { items, .. } = data else {
                return Ok(());
            };
            let (mut uid, mut size, mut body) = (None, None, None);
            for item in items {
                match item {
                    MessageDataItem::Uid(value) if uid.is_none() => uid = Some(value),
                    MessageDataItem::Rfc822Size(value) if size.is_none() => size = Some(value),
                    MessageDataItem::BodyExt {
                        section: None,
                        origin: Some(start),
                        data,
                    } if start == offset && body.is_none() => body = Some(data.0.ok_or(FAILED)?),
                    MessageDataItem::Flags(_) => (),
                    _ => return Err(FAILED.into()),
                }
            }
            if size.is_none() && body.is_none() {
                return Ok(());
            }
            if uid != Some(expected) {
                return Err(CHANGED.into());
            }
            let bytes = body.ok_or(FAILED)?;
            if result.is_some() || bytes.as_ref().len() > BLOCK as usize {
                return Err(FAILED.into());
            }
            result = Some((size.ok_or(FAILED)?, bytes.as_ref().to_vec()));
            Ok(())
        })
        .await?;
    result.ok_or_else(|| FAILED.into())
}

struct Active {
    id: Uuid,
    _permit: OwnedSemaphorePermit,
    timeout: std::time::Duration,
    check: bool,
    session: Session<Stream>,
    cursors: Vec<(Uuid, Cursor)>,
    staging: Staging,
}

impl Active {
    async fn select(&mut self, message: &Message) -> Result<()> {
        for (_, cursor) in &self.cursors {
            match cursor {
                Cursor::Search { filters, .. } if filters.mailbox == message.mailbox => (),
                _ => return Err(LIMIT.into()),
            }
        }
        if self.session.examine(&message.mailbox).await? != message.uid_validity {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    async fn page(&mut self, mut cursor: Cursor) -> Result<Value> {
        let (value, done) = cursor.read(&mut self.session).await?;
        let id = if done {
            None
        } else {
            let id = Uuid::new_v4();
            self.cursors.push((id, cursor));
            Some(id)
        };
        Ok(json!({"id":id,"value":value}))
    }
}

struct Parked {
    active: Active,
    expires: Instant,
    _timer: DropGuard,
}

pub(super) struct Streams {
    active: Arc<Mutex<Vec<Parked>>>,
    slots: Arc<Semaphore>,
    writes: Arc<Mutex<Writes>>,
}

impl Default for Streams {
    fn default() -> Self {
        Self {
            active: Arc::default(),
            slots: Arc::new(Semaphore::new(super::SLOTS)),
            writes: Arc::default(),
        }
    }
}

impl Streams {
    pub(super) fn reserve(&self) -> Result<OwnedSemaphorePermit> {
        // A caller can arrive at the deadline before the timer task has run.
        self.active
            .lock()
            .map_err(|_| FAILED)?
            .retain(|entry| entry.expires > Instant::now());
        self.slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| LIMIT.into())
    }

    pub(super) fn write_pending(&self) -> bool {
        self.writes.lock().map_or(true, |state| state.pending())
    }

    pub(super) fn stop(&self) -> bool {
        self.slots.close();
        if let Ok(mut active) = self.active.lock() {
            active.clear();
        }
        self.writes.lock().map_or(true, |mut state| state.stop())
    }

    pub(super) fn open(
        &self,
        session: Session<Stream>,
        check: bool,
        permit: OwnedSemaphorePermit,
        timeout: std::time::Duration,
    ) -> Result<Value> {
        let id = Uuid::new_v4();
        self.park(Active {
            id,
            session,
            check,
            _permit: permit,
            timeout,
            cursors: Vec::new(),
            staging: Staging::default(),
        })?;
        Ok(json!({"id":id}))
    }

    fn take(&self, check: bool, matches: impl Fn(&Active) -> bool) -> Result<Active> {
        let mut entries = self.active.lock().map_err(|_| FAILED)?;
        let index = entries
            .iter()
            .position(|entry| entry.active.check == check && matches(&entry.active))
            .ok_or(FAILED)?;
        let entry = entries.swap_remove(index);
        if entry.expires <= Instant::now() {
            return Err(FAILED.into());
        }
        Ok(entry.active)
    }

    pub(super) fn close(&self, id: Uuid, check: bool) -> Result<Value> {
        // Cleanup in a finally block must not mask a preceding protocol failure.
        self.active
            .lock()
            .map_err(|_| FAILED)?
            .retain(|entry| entry.active.id != id || entry.active.check != check);
        Ok(Value::Null)
    }

    pub(super) async fn next(&self, id: Uuid, check: bool) -> Result<Value> {
        self.advance(id, check, false).await
    }

    async fn advance(&self, id: Uuid, check: bool, release: bool) -> Result<Value> {
        let mut active = self.take(check, |entry| {
            entry.cursors.iter().any(|(key, _)| *key == id)
        })?;
        let index = active
            .cursors
            .iter()
            .position(|(key, _)| *key == id)
            .ok_or(FAILED)?;
        let (_, cursor) = active.cursors.swap_remove(index);
        if release && matches!(cursor, Cursor::Exchange(_)) {
            // An unread response may contain a literal or a tagged failure.
            return Ok(Value::Null);
        }
        let value = if release {
            Value::Null
        } else {
            active.page(cursor).await?
        };
        self.park(active)?;
        Ok(value)
    }

    pub(super) async fn execute(&self, request: Request, check: bool) -> Result<Value> {
        let id = match &request {
            Request::Connect { .. } => return Err(FAILED.into()),
            Request::Next { id } => return self.next(*id, check).await,
            Request::Release { id } => return self.advance(*id, check, true).await,
            Request::Close { id } => return self.close(*id, check),
            Request::Stage { id, .. }
            | Request::Command { id, .. }
            | Request::Search { id, .. }
            | Request::FetchRaw { id, .. }
            | Request::ListMailboxes { id }
            | Request::FetchMetadata { id, .. } => *id,
        };
        // Only a completed command can return the connection to the pool. Dropping
        // a pending read discards the socket and any remaining response bytes.
        let mut active = self.take(check, |entry| entry.id == id)?;
        active.session.reset_budget();
        if active
            .cursors
            .iter()
            .any(|(_, c)| matches!(c, Cursor::Exchange(_)))
        {
            return Err(LIMIT.into());
        }
        let value = match request {
            Request::Stage {
                index, start, data, ..
            } => {
                if !active.cursors.is_empty() {
                    return Err(LIMIT.into());
                }
                active.staging.push(index, start, data).await?;
                Value::Null
            }
            Request::Command { command, .. } => {
                if !active.cursors.is_empty() {
                    return Err(LIMIT.into());
                }
                let staging = std::mem::take(&mut active.staging);
                let exchange = command
                    .start(&mut active.session, staging, &self.writes)
                    .await?;
                active.page(Cursor::Exchange(exchange)).await?
            }
            Request::ListMailboxes { .. } => super::list(&mut active.session).await?,
            Request::Search { query, .. } => {
                if !active.cursors.is_empty() {
                    return Err(LIMIT.into());
                }
                let cursor = Cursor::search(&mut active.session, query).await?;
                active.page(cursor).await?
            }
            Request::FetchMetadata { message, .. } => {
                active.select(&message).await?;
                super::metadata(&mut active.session, message).await?
            }
            Request::FetchRaw { message, .. } => {
                active.select(&message).await?;
                active.page(Cursor::raw(message)).await?
            }
            _ => return Err(FAILED.into()),
        };
        self.park(active)?;
        Ok(value)
    }

    fn park(&self, entry: Active) -> Result<()> {
        let mut active = self.active.lock().map_err(|_| FAILED)?;
        if self.slots.is_closed() {
            return Err(super::super::CANCELLED.into());
        }
        let id = entry.id;
        let expires = Instant::now() + entry.timeout;
        let timer = CancellationToken::new();
        active.push(Parked {
            active: entry,
            expires,
            _timer: timer.clone().drop_guard(),
        });
        let entries = Arc::downgrade(&self.active);
        tokio::spawn(async move {
            tokio::select! {
                _ = timer.cancelled() => (),
                _ = tokio::time::sleep_until(expires) => {
                    if let Some(entries) = entries.upgrade()
                        && let Ok(mut active) = entries.lock()
                    {
                        active.retain(|entry| entry.active.id != id || entry.expires > Instant::now());
                    }
                }
            }
        });
        Ok(())
    }
}
