pub(super) mod member;

use postgres::{Row, Transaction};
use situate_sync_protocol::{
    DeviceRecord, EntryReceipt, Error as ProtocolError, LogPin, MAX_LOG_COUNTER,
    MAX_RECOVERY_LOG_BYTES, OperationBinding, RECOVERY_CIPHERTEXT_BYTES, RecoveryAdmissionContext,
    RecoveryChallenge, RecoveryRecord, ReservationRejection, Scope, SessionIdentity, SignedEntry,
    Transition, UuidV4, VerifiedLog,
};

use crate::{
    Digest, Error, Result, Session, Store, read_digest,
    sync::genesis::OrdinaryReservation,
    sync::pairing::invalidate_pairing,
    sync::publication::{committed_entry, verify_retained_metadata},
    sync::reservations::observe_time,
};

const CHALLENGE_SECONDS: i64 = 300;
const MAX_PENDING_PER_COPY: i64 = 64;
#[derive(Debug, PartialEq, Eq)]
pub struct V1RecoveryOpening {
    pub challenge: RecoveryChallenge,
    pub record: RecoveryRecord,
    pub ciphertext: [u8; RECOVERY_CIPHERTEXT_BYTES],
}

#[derive(Debug, PartialEq, Eq)]
pub struct V1RecoveryLogPage {
    pub tip: LogPin,
    pub entries: Vec<(SignedEntry, Option<RecoveryRecord>)>,
}

impl Store {
    pub fn open_v1_recovery(
        &mut self,
        session: &Session,
        scope: Scope,
        recipient: DeviceRecord,
    ) -> Result<V1RecoveryOpening> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let copy = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        if recipient.device != device(session)? {
            return Err(Error::Denied);
        }
        let (published, ciphertext) = member::current_with_ciphertext(&mut tx, &copy)?;
        require_candidate(&published.log, &recipient)?;
        let Some(now) = proof_time(&mut tx)? else {
            tx.commit()?;
            return Err(Error::InvalidClock);
        };
        tx.execute(
            "DELETE FROM recovery_challenges WHERE copy_id = $1 AND expires_at <= $2",
            &[&copy.copy, &now],
        )?;
        let record = *published.log.record();
        if let Some(row) = tx.query_opt(
            "SELECT id FROM recovery_challenges WHERE copy_id = $1 AND device_id = $2
             ORDER BY expires_at, id LIMIT 1",
            &[&copy.copy, &session.device],
        )? {
            let challenge = pending(&mut tx, &copy, session, read_digest(&row, 0)?)?
                .ok_or(Error::CorruptData)?;
            if !challenge_current(&published.log, &challenge) {
                return Err(Error::CorruptData);
            }
            tx.commit()?;
            if challenge.recipient != recipient {
                return Err(Error::Conflict);
            }
            return Ok(V1RecoveryOpening {
                challenge,
                record,
                ciphertext,
            });
        }
        let count: i64 = tx
            .query_one(
                "SELECT count(*) FROM recovery_challenges WHERE copy_id = $1",
                &[&copy.copy],
            )?
            .try_get(0)?;
        if count >= MAX_PENDING_PER_COPY {
            tx.commit()?;
            return Err(Error::Capacity("v1 recovery challenges"));
        }
        let expires_at = now
            .checked_add(CHALLENGE_SECONDS)
            .ok_or(Error::InvalidClock)?;
        let mut id = [0; 32];
        getrandom::fill(&mut id).map_err(|_| Error::RandomUnavailable)?;
        let challenge = RecoveryChallenge {
            id,
            expires: expires_at as u64,
            pin: published.log.tip().1,
            epoch: record.epoch,
            generation: record.generation,
            record_hash: record.hash(&scope),
            recipient,
        };
        if tx.execute(
            "INSERT INTO recovery_challenges (copy_id, device_id, id, expires_at, challenge)
             SELECT $1, $2, $3, $4, $5 WHERE NOT EXISTS (
                 SELECT 1 FROM workspace_log WHERE copy_id = $1 AND challenge_id = $3)
             ON CONFLICT DO NOTHING",
            &[
                &copy.copy,
                &session.device,
                &id.as_slice(),
                &expires_at,
                &challenge.encode(),
            ],
        )? != 1
        {
            tx.commit()?;
            return Err(Error::Conflict);
        }
        tx.commit()?;
        Ok(V1RecoveryOpening {
            challenge,
            record,
            ciphertext,
        })
    }

    /// Reads only the public chain at the candidate's live recovery challenge.
    pub fn read_v1_recovery_log(
        &mut self,
        session: &Session,
        scope: Scope,
        challenge_id: Digest,
        anchor: Option<Digest>,
        limit: usize,
    ) -> Result<V1RecoveryLogPage> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let copy = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        let published = member::current(&mut tx, &copy)?;
        let challenge = pending(&mut tx, &copy, session, challenge_id)?;
        let now = proof_time(&mut tx)?;
        let result = match (challenge, now) {
            (Some(challenge), Some(now))
                if (now as u64) < challenge.expires
                    && challenge_current(&published.log, &challenge) =>
            {
                require_candidate(&published.log, &challenge.recipient)
                    .and_then(|()| published.page(&mut tx, &copy, anchor, limit))
            }
            _ => Err(Error::Denied),
        };
        tx.commit()?;
        result
    }

    pub fn poll_published_member_log(
        &mut self,
        session: &Session,
        scope: Scope,
        anchor: Option<Digest>,
        limit: usize,
    ) -> Result<crate::MemberLogPoll> {
        let namespace = self.namespace;
        let mut tx = self.read()?;
        let copy = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        let result = member::poll(&mut tx, &copy, session, anchor, limit)?;
        tx.commit()?;
        Ok(result)
    }

    /// Unpublished reservations require a clock check on the writer connection.
    pub fn read_published_member_log(
        &mut self,
        session: &Session,
        scope: Scope,
        anchor: Option<Digest>,
        limit: usize,
    ) -> Result<Option<V1RecoveryLogPage>> {
        let namespace = self.namespace;
        let mut tx = self.read()?;
        let copy = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        let page = if copy.is_published(&mut tx)? {
            Some(member::read(&mut tx, &copy, session, anchor, limit)?)
        } else {
            None
        };
        tx.commit()?;
        Ok(page)
    }

    /// Before publication only the reservation's creator can read genesis metadata.
    /// A committed ordinary genesis remains readable for receipt reconciliation.
    pub fn read_v1_member_log(
        &mut self,
        session: &Session,
        scope: Scope,
        anchor: Option<Digest>,
        limit: usize,
    ) -> Result<V1RecoveryLogPage> {
        loop {
            if let Some(page) = self.read_published_member_log(session, scope, anchor, limit)? {
                return Ok(page);
            }
            if let Some(page) = self.read_provisional_member_log(session, scope, anchor, limit)? {
                return Ok(page);
            }
        }
    }

    /// None means publication won the race with the provisional read.
    pub fn read_provisional_member_log(
        &mut self,
        session: &Session,
        scope: Scope,
        anchor: Option<Digest>,
        limit: usize,
    ) -> Result<Option<V1RecoveryLogPage>> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let copy = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        if copy.is_published(&mut tx)? {
            return Ok(None);
        }
        if copy.creator != device(session)? {
            return Err(Error::Denied);
        }
        let now = observe_time(&mut tx)?;
        let live = copy.live(&mut tx, now)?;
        let genesis = if live || copy.restart.is_none() {
            copy.committed(&mut tx)?
        } else {
            None
        };
        tx.commit()?;
        let genesis = genesis.ok_or(if live { Error::NotFound } else { Error::Denied })?;
        page(
            scope,
            &genesis.verified,
            vec![(genesis.log.entry, Some(genesis.log.record))],
            anchor,
            limit,
        )
        .map(Some)
    }

    pub fn admit_v1_recovery(
        &mut self,
        session: &Session,
        scope: Scope,
        entry: &SignedEntry,
    ) -> Result<EntryReceipt> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let copy = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        let actor = device(session)?;
        let Transition::RecoveryAdmission {
            challenge,
            recipient,
            previous,
            ..
        } = &entry.body().transition
        else {
            return Err(Error::Invalid("v1 recovery admission"));
        };
        if entry.body().actor != actor || recipient.device != actor {
            return Err(Error::Denied);
        }
        let published = member::current(&mut tx, &copy)?;
        let operation = entry.body().operation;
        if let Some(saved) = admission_receipt(&published, actor, operation) {
            return if saved == entry {
                Ok(EntryReceipt::Committed {
                    entry_hash: saved.hash(&scope),
                })
            } else {
                Err(Error::Conflict)
            };
        }
        let stored = pending(&mut tx, &copy, session, challenge.id)?;
        let Some(now) = proof_time(&mut tx)? else {
            tx.commit()?;
            return Err(Error::Denied);
        };
        if stored.is_some_and(|stored| stored != *challenge) {
            tx.commit()?;
            return Err(Error::Denied);
        }
        if now as u64 >= challenge.expires || published.log.tip().1 != *previous {
            // Commit the clock floor before replying: the deadline cannot become live again.
            published.verify_at(&mut tx, &copy, entry, None, "v1 recovery proof or entry")?;
            tx.commit()?;
            return Ok(EntryReceipt::Rejected(ReservationRejection::UnusableProof));
        }
        require_candidate(&published.log, recipient)?;
        let Some(stored_challenge) = stored else {
            tx.commit()?;
            return Err(Error::Denied);
        };
        published.require_following_slot()?;
        let admitted = published.log.verify_recovery(
            entry,
            RecoveryAdmissionContext {
                caller: SessionIdentity {
                    account: scope.account,
                    device: actor,
                },
                operation: OperationBinding::Unused,
                stored_challenge,
                now: now as u64,
                copy_current: true,
                cut_open: false,
                candidate_eligible: true,
            },
        );
        if admitted.is_err() {
            tx.commit()?;
            return Err(Error::Invalid("v1 recovery proof or entry"));
        }
        let Some(now) = proof_time(&mut tx)? else {
            tx.commit()?;
            return Err(Error::Denied);
        };
        if now as u64 >= challenge.expires {
            tx.commit()?;
            return Ok(EntryReceipt::Rejected(ReservationRejection::UnusableProof));
        }
        let hash = entry.hash(&scope);
        super::journal::append(&mut tx, &copy.copy, entry, hash, &entry.encode(), None)?;
        crate::sync::restart::invalidate_for_changed_tip(&mut tx, &copy.copy)?;
        // Every pending proof on this copy is bound to the predecessor just replaced.
        invalidate_pairing(&mut tx, Some(&copy.copy))?;
        tx.execute(
            "DELETE FROM recovery_challenges WHERE copy_id = $1",
            &[&copy.copy],
        )?;
        tx.commit()?;
        Ok(EntryReceipt::Committed { entry_hash: hash })
    }

    pub fn v1_recovery_receipt(
        &mut self,
        session: &Session,
        scope: Scope,
        operation: Digest,
    ) -> Result<Option<Digest>> {
        let namespace = self.namespace;
        let mut tx = self.read()?;
        let copy = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        let published = member::current(&mut tx, &copy)?;
        Ok(admission_receipt(&published, device(session)?, operation)
            .map(|entry| entry.hash(&scope)))
    }
}

fn following(
    tx: &mut Transaction<'_>,
    copy: &OrdinaryReservation,
    log: &mut VerifiedLog,
    through: i64,
    mut observe: impl FnMut(SignedEntry, Option<RecoveryRecord>) -> bool,
) -> Result<()> {
    // Limit each read independently of the age of the copy.
    loop {
        let rows = tx.query(
            "SELECT counter, device_id, coalesce(challenge_id, attempt_id), operation, entry_hash,
                    CASE WHEN octet_length(entry) <= $3 THEN entry END, kind, record
             FROM workspace_log WHERE copy_id = $1 AND counter > $2 AND counter <= $4
             ORDER BY counter LIMIT 128",
            &[
                &copy.copy,
                &(log.tip().0 as i64),
                &(MAX_RECOVERY_LOG_BYTES as i32),
                &through,
            ],
        )?;
        let last = rows.len() < 128;
        for row in rows {
            let (entry, descriptor) = decode_item(&row, log.scope())?;
            log.replay_item(&entry, descriptor)
                .map_err(|_| Error::CorruptData)?;
            if !observe(entry, descriptor) {
                return Ok(());
            }
        }
        if last {
            return Ok(());
        }
    }
}

fn decode_item(row: &Row, scope: &Scope) -> Result<(SignedEntry, Option<RecoveryRecord>)> {
    let entry = SignedEntry::decode(
        row.try_get::<_, Option<&[u8]>>(5)?
            .ok_or(Error::CorruptData)?,
    )
    .map_err(|_| Error::CorruptData)?;
    let proof_id: Option<&[u8]> = row.try_get(2)?;
    let kind: &str = row.try_get(6)?;
    match (&entry.body().transition, kind) {
        (Transition::PairingAdmission { approval, .. }, "pair")
            if proof_id == Some(approval.context().attempt.as_slice()) => {}
        (Transition::RecoveryAdmission { challenge, .. }, "recover")
            if proof_id == Some(challenge.id.as_slice()) => {}
        (Transition::Publication { .. }, "publish")
        | (Transition::RecoveryReplacement { .. }, "replace") => {}
        _ => return Err(Error::CorruptData),
    }
    let descriptor = row
        .try_get::<_, Option<&[u8]>>(7)?
        .map(RecoveryRecord::decode)
        .transpose()
        .map_err(|_| Error::CorruptData)?;
    let actor: UuidV4 = row
        .try_get::<_, &str>(1)?
        .parse()
        .map_err(|_| Error::CorruptData)?;
    if entry.body().counter() != row.try_get::<_, i64>(0)? as u64
        || entry.body().actor != actor
        || entry.body().operation != read_digest(row, 3)?
        || entry.hash(scope) != read_digest(row, 4)?
    {
        return Err(Error::CorruptData);
    }

    Ok((entry, descriptor))
}

fn device(session: &Session) -> Result<UuidV4> {
    session.device.parse().map_err(|_| Error::CorruptData)
}

fn require_member(log: &VerifiedLog, session: &Session) -> Result<()> {
    let device = device(session)?;
    if log.roster().iter().any(|member| member.device == device) {
        Ok(())
    } else {
        Err(Error::Denied)
    }
}

fn require_candidate(log: &VerifiedLog, recipient: &DeviceRecord) -> Result<()> {
    log.check_recovery_candidate(recipient)
        .map_err(|error| match error {
            ProtocolError::InvalidPublicKey => Error::Invalid("v1 recovery candidate keys"),
            ProtocolError::LogCapacityExceeded => Error::Capacity("v1 recovery roster"),
            _ => Error::Denied,
        })
}

fn admission_receipt(
    published: &member::Index,
    actor: UuidV4,
    operation: Digest,
) -> Option<&SignedEntry> {
    published.admissions().find(|entry| {
        matches!(
            entry.body().transition,
            Transition::RecoveryAdmission { .. }
        ) && entry.body().actor == actor
            && entry.body().operation == operation
    })
}

fn pending(
    tx: &mut Transaction<'_>,
    copy: &OrdinaryReservation,
    session: &Session,
    id: Digest,
) -> Result<Option<RecoveryChallenge>> {
    tx.query_opt(
        "SELECT expires_at, challenge FROM recovery_challenges
         WHERE copy_id = $1 AND device_id = $2 AND id = $3",
        &[&copy.copy, &session.device, &id.as_slice()],
    )?
    .map(|row| {
        let challenge =
            RecoveryChallenge::decode(row.try_get(1)?).map_err(|_| Error::CorruptData)?;
        if challenge.expires != row.try_get::<_, i64>(0)? as u64
            || challenge.id != id
            || challenge.recipient.device != device(session)?
        {
            return Err(Error::CorruptData);
        }
        Ok(challenge)
    })
    .transpose()
}

fn challenge_current(log: &VerifiedLog, challenge: &RecoveryChallenge) -> bool {
    let record = log.record();
    challenge.pin == log.tip().1
        && challenge.epoch == record.epoch
        && challenge.generation == record.generation
        && challenge.record_hash == record.hash(log.scope())
}

pub(crate) fn proof_time(tx: &mut Transaction<'_>) -> Result<Option<i64>> {
    tx.query_one("SELECT id FROM service_state WHERE id = 1 FOR UPDATE", &[])?;
    let row = tx.query_one(
        "WITH sample AS MATERIALIZED (SELECT floor(extract(epoch FROM clock_timestamp()))::bigint AS wall)
         UPDATE service_state SET clock_floor = greatest(clock_floor, sample.wall) FROM sample
         WHERE id = 1 RETURNING sample.wall, clock_floor",
        &[],
    )?;
    let now: i64 = row.try_get(0)?;
    let floor: i64 = row.try_get(1)?;
    if now < floor {
        // After observed rollback, catching up to the floor must not reactivate a proof.
        tx.execute("DELETE FROM recovery_challenges", &[])?;
        invalidate_pairing(tx, None)?;
        return Ok(None);
    }
    Ok(Some(now))
}

fn page(
    scope: Scope,
    log: &VerifiedLog,
    mut entries: Vec<(SignedEntry, Option<RecoveryRecord>)>,
    anchor: Option<Digest>,
    limit: usize,
) -> Result<V1RecoveryLogPage> {
    if !(1..=128).contains(&limit) {
        return Err(Error::Invalid("v1 log page limit"));
    }
    let start = match anchor {
        None => 0,
        Some(anchor) => {
            entries
                .iter()
                .position(|(entry, _)| entry.hash(&scope) == anchor)
                .ok_or(Error::NotFound)?
                + 1
        }
    };
    let sizes = entries[start..]
        .iter()
        .map(|(entry, record)| item_size(entry, *record));
    entries.truncate(start + page_count(sizes, limit));
    let (counter, hash) = log.tip();
    Ok(V1RecoveryLogPage {
        tip: LogPin { counter, hash },
        entries: entries.split_off(start),
    })
}

fn item_size(entry: &SignedEntry, record: Option<RecoveryRecord>) -> usize {
    1 + entry.encode().len() + record.map_or(1, |record| record.encode().len())
}

fn page_count(sizes: impl Iterator<Item = usize>, limit: usize) -> usize {
    // Allow room for the envelope, tip and array header before counting complete items.
    let mut bytes = 128;
    sizes
        .take(limit)
        .take_while(|size| {
            bytes += size;
            bytes <= MAX_RECOVERY_LOG_BYTES
        })
        .count()
}
