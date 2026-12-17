use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, RwLock, TryLockError},
    time::{Duration, Instant},
};

use super::*;
use crate::MemberLogPoll;

// Keep replay state only for hot copies. Sessions and response bytes always come
// from the request's snapshot, never from a previous reader.
pub(crate) struct Index {
    pub(crate) log: VerifiedLog,
    pages: Pages,
}

type Item = (SignedEntry, Option<RecoveryRecord>);

#[derive(Default)]
struct Pages {
    positions: HashMap<Digest, i64>,
    sizes: Vec<usize>,
    admissions: Vec<SignedEntry>,
    latest_publication: i64,
    records: HashMap<i64, RecoveryRecord>,
    latest_record: i64,
}

#[derive(Default)]
struct Cache {
    ready: RwLock<Option<Arc<Index>>>,
    // Only HTTP polls take this lock. Writers never wait for a replay slice or see its prefix.
    replay: Mutex<Option<Resume>>,
}

struct Resume {
    prefix: Index,
    original: LogPin,
    target: LogPin,
}

type Slot = Arc<Cache>;

fn slot(scope: Scope) -> Result<Slot> {
    static HOT: Mutex<VecDeque<(Scope, Slot)>> = Mutex::new(VecDeque::new());
    let mut hot = HOT.lock().map_err(|_| Error::CorruptData)?;
    let slot = hot
        .iter()
        .position(|(key, _)| *key == scope)
        .and_then(|i| hot.remove(i))
        .map(|(_, slot)| slot)
        .unwrap_or_default();
    hot.push_front((scope, slot.clone()));
    hot.truncate(4);
    Ok(slot)
}

fn available<T>(lock: std::sync::TryLockResult<T>) -> Result<Option<T>> {
    match lock {
        Ok(guard) => Ok(Some(guard)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Poisoned(_)) => Err(Error::CorruptData),
    }
}

pub(super) fn poll(
    tx: &mut Transaction<'_>,
    copy: &OrdinaryReservation,
    session: &Session,
    anchor: Option<Digest>,
    limit: usize,
) -> Result<MemberLogPoll> {
    // A non-creator needs an admission even to schedule replay. Only the signed roster grants access.
    if device(session)? != copy.creator && tx.query_opt(
        "SELECT 1 FROM workspace_log WHERE copy_id = $1 AND device_id = $2 AND kind IN ('pair','recover')",
        &[&copy.copy, &session.device],
    )?.is_none() {
        return Err(Error::Denied);
    }
    let cache = slot(copy.scope)?;
    let tip = tx.query_opt(
        "SELECT counter, device_id, coalesce(challenge_id, attempt_id), operation, entry_hash,
                CASE WHEN octet_length(entry) <= $2 THEN entry END, kind, record
         FROM workspace_log WHERE copy_id = $1 AND counter > 0 ORDER BY counter DESC LIMIT 1",
        &[&copy.copy, &(MAX_RECOVERY_LOG_BYTES as i32)],
    )?;
    let Some(mut pending) = available(cache.replay.try_lock())? else {
        return Ok(MemberLogPoll::Verifying);
    };
    let Some(row) = tip else {
        let Some(ready) = available(cache.ready.try_read())? else {
            return Ok(MemberLogPoll::Verifying);
        };
        return if pending.is_some() || ready.is_some() {
            Err(Error::CorruptData)
        } else {
            Ok(MemberLogPoll::Provisional)
        };
    };
    let target = LogPin {
        counter: row.try_get::<_, i64>(0)? as u64,
        hash: read_digest(&row, 4)?,
    };
    let original = if let Some(resume) = pending.as_ref() {
        resume.check_target(tx, copy, target)?;
        resume.original
    } else {
        target
    };
    let Some(mut ready) = available(cache.ready.try_write())? else {
        return Ok(MemberLogPoll::Verifying);
    };
    if let Some(index) = ready.as_ref() {
        if index.log.tip().0 > target.counter {
            return Err(Error::CorruptData);
        }
        if index.log.tip().0 == target.counter {
            if index.log.tip().1 != target.hash {
                return Err(Error::CorruptData);
            }
            let index = Arc::clone(index);
            drop(ready);
            if original != target {
                index.checked_entry(tx, copy, original.hash)?;
            }
            *pending = None;
            drop(pending);
            require_member(&index.log, session)?;
            return index
                .page(tx, copy, anchor, limit)
                .map(MemberLogPoll::Ready);
        }
    }
    decode_item(&row, &copy.scope)?;
    // Never discard a shared verified prefix to start another replay from genesis.
    let prefix = match ready.take().map(Arc::try_unwrap) {
        Some(Ok(index)) => Some(index),
        Some(Err(shared)) => {
            *ready = Some(shared);
            return Ok(MemberLogPoll::Verifying);
        }
        None => pending.take().map(|resume| resume.prefix),
    };
    drop(ready);
    let mut index = match prefix {
        Some(index) => {
            index.check_extension_base(tx, copy)?;
            index
        }
        None => Index::first(tx, copy)?,
    };
    index.advance(tx, copy, target)?;
    if index.log.tip().0 < target.counter {
        *pending = Some(Resume {
            prefix: index,
            original,
            target,
        });
        return Ok(MemberLogPoll::Verifying);
    }
    if index.log.tip() != (target.counter, target.hash) {
        return Err(Error::CorruptData);
    }
    if original != target {
        index.checked_entry(tx, copy, original.hash)?;
    }
    index.check(tx, copy, Vec::new())?;
    verify_retained_metadata(tx, &copy.copy, index.log.head().ok_or(Error::CorruptData)?)?;
    let index = Arc::new(index);
    let Some(mut ready) = available(cache.ready.try_write())? else {
        return Ok(MemberLogPoll::Verifying);
    };
    if let Some(other) = ready.as_ref() {
        let (counter, hash) = other.log.tip();
        if index.pages.positions.get(&hash) != Some(&(counter as i64)) {
            return Err(Error::CorruptData);
        }
    }
    *ready = Some(index.clone());
    *pending = None;
    drop(ready);
    drop(pending);
    require_member(&index.log, session)?;
    index
        .page(tx, copy, anchor, limit)
        .map(MemberLogPoll::Ready)
}

impl Resume {
    fn check_target(
        &self,
        tx: &mut Transaction<'_>,
        copy: &OrdinaryReservation,
        target: LogPin,
    ) -> Result<()> {
        if self.target == target {
            return Ok(());
        }
        if target.counter <= self.target.counter {
            return Err(Error::CorruptData);
        }
        let row = tx
            .query_opt(
                "SELECT entry_hash FROM workspace_log WHERE copy_id = $1 AND counter = $2",
                &[&copy.copy, &(self.target.counter as i64)],
            )?
            .ok_or(Error::CorruptData)?;
        if read_digest(&row, 0)? != self.target.hash {
            return Err(Error::CorruptData);
        }
        Ok(())
    }
}

pub(super) fn read(
    tx: &mut Transaction<'_>,
    copy: &OrdinaryReservation,
    session: &Session,
    anchor: Option<Digest>,
    limit: usize,
) -> Result<V1RecoveryLogPage> {
    let index = snapshot(tx, copy)?;
    require_member(&index.log, session)?;
    index.page(tx, copy, anchor, limit)
}

pub(crate) fn current(tx: &mut Transaction<'_>, copy: &OrdinaryReservation) -> Result<Arc<Index>> {
    Ok(current_with_ciphertext(tx, copy)?.0)
}

pub(super) fn current_with_ciphertext(
    tx: &mut Transaction<'_>,
    copy: &OrdinaryReservation,
) -> Result<(Arc<Index>, [u8; RECOVERY_CIPHERTEXT_BYTES])> {
    if !copy.is_published(tx)? {
        return Err(Error::Denied);
    }
    let index = snapshot(tx, copy)?;
    let (mut genesis, _) = index.check(tx, copy, Vec::new())?;
    if index.pages.latest_publication > 1 {
        committed_entry(tx, copy, &mut genesis.verified)?;
    }
    verify_retained_metadata(tx, &copy.copy, index.log.head().ok_or(Error::CorruptData)?)?;
    Ok((index, genesis.ciphertext))
}

pub(crate) fn authorized(
    tx: &mut Transaction<'_>,
    copy: &OrdinaryReservation,
    session: &Session,
) -> Result<Arc<Index>> {
    let index = current(tx, copy)?;
    require_member(&index.log, session)?;
    Ok(index)
}

fn snapshot(tx: &mut Transaction<'_>, copy: &OrdinaryReservation) -> Result<Arc<Index>> {
    let tip: i64 = tx
        .query_one(
            "SELECT counter FROM workspace_log WHERE copy_id = $1 ORDER BY counter DESC LIMIT 1",
            &[&copy.copy],
        )?
        .try_get(0)?;
    let cache = slot(copy.scope)?;
    let slot = &cache.ready;
    {
        let cached = slot.read().map_err(|_| Error::CorruptData)?;
        if let Some(index) = cached.as_ref()
            && index.counter() == tip
        {
            return Ok(Arc::clone(index));
        }
    }
    let mut cached = slot.write().map_err(|_| Error::CorruptData)?;
    // Never replace a newer snapshot with an older one. A reader can keep
    // using the old prefix while the next committed extension is verified.
    if let Some(index) = cached.as_ref() {
        if index.counter() == tip {
            return Ok(Arc::clone(index));
        }
        if index.counter() > tip {
            // A serialized writer cannot predate an already committed extension.
            if !tx
                .query_one(
                    "SELECT current_setting('transaction_read_only')::boolean",
                    &[],
                )?
                .try_get::<_, bool>(0)?
            {
                return Err(Error::CorruptData);
            }
            let prefix = Index::load(tx, copy)?;
            if index.pages.positions.get(&prefix.log.tip().1) != Some(&tip) {
                return Err(Error::CorruptData);
            }
            return Ok(Arc::new(prefix));
        }
    }
    let index = if let Some(mut index) = cached.take().and_then(Arc::into_inner) {
        index.check_extension_base(tx, copy)?;
        index.extend(tx, copy)?;
        index
    } else {
        Index::load(tx, copy)?
    };
    if index.counter() != tip {
        return Err(Error::CorruptData);
    }
    let index = Arc::new(index);
    *cached = Some(index.clone());
    Ok(index)
}

impl Index {
    pub(crate) fn admissions(&self) -> impl Iterator<Item = &SignedEntry> {
        self.pages.admissions.iter()
    }

    pub(crate) fn require_following_slot(&self) -> Result<()> {
        if self.log.tip().0 >= MAX_LOG_COUNTER {
            return Err(Error::Capacity("v1 following log"));
        }
        Ok(())
    }

    pub(crate) fn verify_at(
        &self,
        tx: &mut Transaction<'_>,
        copy: &OrdinaryReservation,
        entry: &SignedEntry,
        descriptor: Option<RecoveryRecord>,
        invalid: &'static str,
    ) -> Result<()> {
        let predecessor = entry.body().previous().ok_or(Error::Invalid(invalid))?;
        let through = *self
            .pages
            .positions
            .get(&predecessor)
            .ok_or(Error::Invalid(invalid))?;
        let mut prefix = copy.committed(tx)?.ok_or(Error::CorruptData)?.verified;
        following(tx, copy, &mut prefix, through, |_, _| true)?;
        if prefix.tip().1 != predecessor {
            return Err(Error::CorruptData);
        }
        prefix
            .replay_item(entry, descriptor)
            .map_err(|_| Error::Invalid(invalid))
    }

    fn counter(&self) -> i64 {
        self.log.tip().0 as i64
    }

    fn load(tx: &mut Transaction<'_>, copy: &OrdinaryReservation) -> Result<Self> {
        let mut index = Self::first(tx, copy)?;
        index.extend(tx, copy)?;
        Ok(index)
    }

    fn first(tx: &mut Transaction<'_>, copy: &OrdinaryReservation) -> Result<Self> {
        let mut genesis = copy.committed(tx)?.ok_or(Error::CorruptData)?;
        let first = committed_entry(tx, copy, &mut genesis.verified)?;
        let mut index = Self {
            log: genesis.verified,
            pages: Pages::default(),
        };
        index
            .pages
            .insert(&copy.scope, &genesis.log.entry, Some(genesis.log.record));
        index.pages.insert(&copy.scope, &first, None);
        Ok(index)
    }

    fn advance(
        &mut self,
        tx: &mut Transaction<'_>,
        copy: &OrdinaryReservation,
        target: LogPin,
    ) -> Result<()> {
        let start = Instant::now();
        let mut bytes = 0;
        let mut paused = false;
        let through = self
            .counter()
            .saturating_add(if self.counter() == 1 { 2047 } else { 2048 })
            .min(target.counter as i64);
        following(tx, copy, &mut self.log, through, |entry, record| {
            bytes += self.pages.insert(&copy.scope, &entry, record);
            paused = bytes >= 4 * 1024 * 1024 || start.elapsed() >= Duration::from_secs(1);
            !paused
        })?;
        if !paused && self.counter() != through {
            return Err(Error::CorruptData);
        }
        Ok(())
    }

    fn extend(&mut self, tx: &mut Transaction<'_>, copy: &OrdinaryReservation) -> Result<()> {
        following(tx, copy, &mut self.log, i64::MAX, |entry, record| {
            self.pages.insert(&copy.scope, &entry, record);
            true
        })?;
        verify_retained_metadata(tx, &copy.copy, self.log.head().ok_or(Error::CorruptData)?)
    }

    pub(crate) fn page(
        &self,
        tx: &mut Transaction<'_>,
        copy: &OrdinaryReservation,
        anchor: Option<Digest>,
        limit: usize,
    ) -> Result<V1RecoveryLogPage> {
        if !(1..=128).contains(&limit) {
            return Err(Error::Invalid("v1 log page limit"));
        }
        let start = match anchor {
            Some(hash) => self.pages.positions.get(&hash).ok_or(Error::NotFound)? + 1,
            None => 0,
        };
        let count = page_count(self.pages.sizes[start as usize..].iter().copied(), limit);
        if count == 0 && start <= self.counter() {
            return Err(Error::CorruptData);
        }
        let end = start + count as i64;
        let (genesis, items) = self.check(tx, copy, ((start - 1).max(1)..end).collect())?;
        let mut entries = Vec::new();
        if start == 0 {
            entries.push((genesis.log.entry, Some(genesis.log.record)));
        }
        for item in items {
            if (start..end).contains(&(item.0.body().counter() as i64)) {
                entries.push(item);
            }
        }
        let (counter, hash) = self.log.tip();
        Ok(V1RecoveryLogPage {
            tip: LogPin { counter, hash },
            entries,
        })
    }

    fn check(
        &self,
        tx: &mut Transaction<'_>,
        copy: &OrdinaryReservation,
        mut counters: Vec<i64>,
    ) -> Result<(crate::sync::genesis::RecordedGenesis, Vec<Item>)> {
        let genesis = copy.committed(tx)?.ok_or(Error::CorruptData)?;
        if self.pages.positions.get(&genesis.verified.tip().1) != Some(&0)
            || self.log.record() != &genesis.current_record
        {
            return Err(Error::CorruptData);
        }
        for entry in self.admissions() {
            let counter = entry.body().counter() as i64;
            counters.extend([counter - 1, counter]);
        }
        counters.extend(self.extension_base());
        counters.push(1);
        counters.sort_unstable();
        counters.dedup();
        Ok((genesis, self.checked_rows(tx, copy, &counters)?))
    }

    fn extension_base(&self) -> [i64; 5] {
        let published = self.pages.latest_publication;
        [
            self.pages.latest_record.max(1),
            (published - 1).max(1),
            published,
            (self.counter() - 1).max(1),
            self.counter(),
        ]
    }

    fn check_extension_base(
        &self,
        tx: &mut Transaction<'_>,
        copy: &OrdinaryReservation,
    ) -> Result<()> {
        let mut counters = self.extension_base().to_vec();
        counters.sort_unstable();
        counters.dedup();
        self.checked_rows(tx, copy, &counters)?;
        Ok(())
    }

    pub(crate) fn checked_entry(
        &self,
        tx: &mut Transaction<'_>,
        copy: &OrdinaryReservation,
        hash: Digest,
    ) -> Result<SignedEntry> {
        let counter = self.pages.positions.get(&hash).ok_or(Error::CorruptData)?;
        let (entry, _) = self
            .checked_rows(tx, copy, &[*counter])?
            .pop()
            .ok_or(Error::CorruptData)?;
        Ok(entry)
    }

    fn checked_rows(
        &self,
        tx: &mut Transaction<'_>,
        copy: &OrdinaryReservation,
        counters: &[i64],
    ) -> Result<Vec<Item>> {
        let rows = tx.query(
            "SELECT counter, device_id, coalesce(challenge_id, attempt_id), operation, entry_hash, entry, kind, record
             FROM workspace_log WHERE copy_id = $1 AND counter = ANY($2)
             AND octet_length(entry) <= $3 ORDER BY counter",
            &[&copy.copy, &counters, &(MAX_RECOVERY_LOG_BYTES as i32)],
        )?;
        if rows.len() != counters.len() {
            return Err(Error::CorruptData);
        }
        rows.iter()
            .zip(counters)
            .map(|(row, counter)| {
                let (entry, record) = decode_item(row, &copy.scope)?;
                if self.pages.positions.get(&read_digest(row, 4)?) != Some(counter)
                    || self.pages.records.get(counter) != record.as_ref()
                {
                    return Err(Error::CorruptData);
                }
                Ok((entry, record))
            })
            .collect()
    }
}

impl Pages {
    fn insert(
        &mut self,
        scope: &Scope,
        entry: &SignedEntry,
        record: Option<RecoveryRecord>,
    ) -> usize {
        let counter = entry.body().counter() as i64;
        self.positions.insert(entry.hash(scope), counter);
        let size = item_size(entry, record);
        self.sizes.push(size);
        if matches!(
            entry.body().transition,
            Transition::RecoveryAdmission { .. } | Transition::PairingAdmission { .. }
        ) {
            self.admissions.push(entry.clone());
        } else if matches!(entry.body().transition, Transition::Publication { .. }) {
            self.latest_publication = counter;
        }
        if let Some(record) = record {
            self.records.insert(counter, record);
            self.latest_record = counter;
        }
        size
    }
}
