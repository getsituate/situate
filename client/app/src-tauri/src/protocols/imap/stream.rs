use super::{
    CHANGED, FAILED, Filters, IDLE, LIMIT, Message, MessageDataItem, NonZeroU32, Result, STANDARD,
    Session, Value, json, session::Stream,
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

pub(super) enum Cursor {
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
    pub(super) async fn raw(session: &mut Session<Stream>, message: Message) -> Result<Self> {
        if session.examine(&message.mailbox).await? != message.uid_validity {
            return Err(CHANGED.into());
        }
        Ok(Self::Raw {
            uid: message.uid,
            size: None,
            offset: 0,
        })
    }

    pub(super) async fn search(session: &mut Session<Stream>, filters: Filters) -> Result<Self> {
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
                    filters.search(session, Some((low, *high))).await?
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
    expires: Instant,
    timer: DropGuard,
    permit: OwnedSemaphorePermit,
    check: bool,
    session: Session<Stream>,
    cursor: Cursor,
}

pub(super) struct Streams {
    active: Arc<Mutex<Vec<Active>>>,
    slots: Arc<Semaphore>,
}

impl Default for Streams {
    fn default() -> Self {
        Self {
            active: Arc::default(),
            slots: Arc::new(Semaphore::new(2)),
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

    pub(super) fn stop(&self) {
        self.slots.close();
        if let Ok(mut active) = self.active.lock() {
            active.clear();
        }
    }

    fn take(&self, id: Uuid, check: bool) -> Result<Active> {
        let mut active = self.active.lock().map_err(|_| FAILED)?;
        let index = active
            .iter()
            .position(|a| a.id == id && a.check == check)
            .ok_or(FAILED)?;
        let entry = active.swap_remove(index);
        if entry.expires <= Instant::now() {
            return Err(FAILED.into());
        }
        Ok(entry)
    }

    pub(super) fn close(&self, id: Uuid, check: bool) -> Result<Value> {
        self.take(id, check)?;
        Ok(Value::Null)
    }

    pub(super) async fn next(&self, id: Uuid, check: bool) -> Result<Value> {
        let active = self.take(id, check)?;
        drop(active.timer);
        self.page(active.session, active.cursor, check, active.permit)
            .await
    }

    pub(super) async fn page(
        &self,
        mut session: Session<Stream>,
        mut cursor: Cursor,
        check: bool,
        permit: OwnedSemaphorePermit,
    ) -> Result<Value> {
        let (value, done) = cursor.read(&mut session).await?;
        let id = if done {
            None
        } else {
            let mut active = self.active.lock().map_err(|_| FAILED)?;
            if self.slots.is_closed() {
                return Err(super::super::CANCELLED.into());
            }
            let id = Uuid::new_v4();
            let expires = Instant::now() + IDLE;
            let timer = CancellationToken::new();
            active.push(Active {
                id,
                expires,
                timer: timer.clone().drop_guard(),
                permit,
                check,
                session,
                cursor,
            });
            let entries = Arc::downgrade(&self.active);
            tokio::spawn(async move {
                tokio::select! {
                    _ = timer.cancelled() => (),
                    _ = tokio::time::sleep_until(expires) => {
                        if let Some(entries) = entries.upgrade()
                            && let Ok(mut active) = entries.lock()
                        {
                            active.retain(|entry| entry.id != id);
                        }
                    }
                }
            });
            Some(id)
        };
        Ok(json!({"id":id,"value":value}))
    }
}
