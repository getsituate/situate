use postgres::Transaction;
use situate_sync_protocol::{
    DeviceRecord, EntryReceipt, Error as ProtocolError, LogPin, MAX_LOG_COUNTER,
    MAX_RECOVERY_LOG_BYTES, OperationBinding, RECOVERY_CIPHERTEXT_BYTES, RecoveryAdmissionContext,
    RecoveryChallenge, RecoveryRecord, ReservationRejection, Scope, SessionIdentity, SignedEntry,
    Transition, UnitRef, UuidV4, VerifiedLog,
};

use crate::{
    Digest, Error, Result, Session, Store,
    genesis::OrdinaryReservation,
    read_digest,
    reservations::observe_time,
    v1_pairing::invalidate_pairing,
    v1_publication::{committed_entry, verify_retained_metadata},
};

const CHALLENGE_SECONDS: i64 = 300;
const MAX_PENDING_PER_COPY: i64 = 64;
// The store replays the complete signed history to authorize requests.
pub(crate) const MAX_FOLLOWING_LOG_BYTES: i64 = 16 * 1024 * 1024;
const MAX_FOLLOWING_ROWS: i64 = MAX_LOG_COUNTER as i64 - 1;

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
        let published = PublishedCopy::load(&mut tx, &copy)?;
        require_candidate(&published.log, &recipient)?;
        let Some(now) = proof_time(&mut tx)? else {
            tx.commit()?;
            return Err(Error::InvalidClock);
        };
        tx.execute(
            "DELETE FROM v1_recovery_challenges WHERE copy_id = $1 AND expires_at <= $2",
            &[&copy.copy, &now],
        )?;
        let record = *published.log.record();
        if let Some(row) = tx.query_opt(
            "SELECT id FROM v1_recovery_challenges WHERE copy_id = $1 AND device_id = $2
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
                ciphertext: published.ciphertext,
            });
        }
        let count: i64 = tx
            .query_one(
                "SELECT count(*) FROM v1_recovery_challenges WHERE copy_id = $1",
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
            "INSERT INTO v1_recovery_challenges (copy_id, device_id, id, expires_at, challenge)
             SELECT $1, $2, $3, $4, $5 WHERE NOT EXISTS (
                 SELECT 1 FROM v1_recovery_admissions WHERE copy_id = $1 AND challenge_id = $3)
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
            ciphertext: published.ciphertext,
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
        let published = PublishedCopy::load(&mut tx, &copy)?;
        let challenge = pending(&mut tx, &copy, session, challenge_id)?;
        let now = proof_time(&mut tx)?;
        tx.commit()?;
        let (Some(challenge), Some(now)) = (challenge, now) else {
            return Err(Error::Denied);
        };
        if now as u64 >= challenge.expires || !challenge_current(&published.log, &challenge) {
            return Err(Error::Denied);
        }
        require_candidate(&published.log, &challenge.recipient)?;
        page(scope, &published.log, published.entries, anchor, limit)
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
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let copy = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        if copy.is_published(&mut tx)? {
            let published = PublishedCopy::load(&mut tx, &copy)?;
            require_member(&published.log, session)?;
            tx.commit()?;
            return page(scope, &published.log, published.entries, anchor, limit);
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
            counter,
            previous,
            ..
        } = &entry.body().transition
        else {
            return Err(Error::Invalid("v1 recovery admission"));
        };
        if entry.body().actor != actor || recipient.device != actor {
            return Err(Error::Denied);
        }
        let mut published = PublishedCopy::load(&mut tx, &copy)?;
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
            published.verify_at(entry, None, *previous, "v1 recovery proof or entry")?;
            tx.commit()?;
            return Ok(EntryReceipt::Rejected(ReservationRejection::UnusableProof));
        }
        require_candidate(&published.log, recipient)?;
        let Some(stored_challenge) = stored else {
            tx.commit()?;
            return Err(Error::Denied);
        };
        published.require_following_slot()?;
        let admitted = published.log.admit_recovery(
            entry,
            RecoveryAdmissionContext {
                caller: SessionIdentity {
                    account: scope.account,
                    device: actor,
                },
                operation: OperationBinding::Unused,
                stored_challenge,
                now: now as u64,
                // PublishedCopy loads only ordinary published state. This store has no cut or supersession transitions.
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
        let hash = published.log.tip().1;
        let counter = i64::try_from(counter.get()).map_err(|_| Error::CorruptData)?;
        tx.execute(
            "INSERT INTO v1_recovery_admissions (copy_id, counter, device_id, challenge_id, operation, entry_hash, entry)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
            &[&copy.copy, &counter, &session.device, &challenge.id.as_slice(), &operation.as_slice(), &hash.as_slice(), &entry.encode()],
        )?;
        crate::v1_restart::invalidate_for_changed_tip(&mut tx, &copy.copy)?;
        // Every pending proof on this copy is bound to the predecessor just replaced.
        invalidate_pairing(&mut tx, Some(&copy.copy))?;
        tx.execute(
            "DELETE FROM v1_recovery_challenges WHERE copy_id = $1",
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
        let published = PublishedCopy::load(&mut tx, &copy)?;
        Ok(admission_receipt(&published, device(session)?, operation)
            .map(|entry| entry.hash(&scope)))
    }
}

pub(crate) struct PublishedCopy {
    pub(crate) log: VerifiedLog,
    pub(crate) entries: Vec<(SignedEntry, Option<RecoveryRecord>)>,
    pub(crate) following_bytes: i64,
    following_rows: i64,
    ciphertext: [u8; RECOVERY_CIPHERTEXT_BYTES],
}

impl PublishedCopy {
    pub(crate) fn require_following_slot(&self) -> Result<()> {
        if self.following_rows >= MAX_FOLLOWING_ROWS {
            return Err(Error::Capacity("v1 following log"));
        }
        Ok(())
    }

    pub(crate) fn load_member(
        tx: &mut Transaction<'_>,
        copy: &OrdinaryReservation,
        session: &Session,
    ) -> Result<Self> {
        let published = Self::load(tx, copy)?;
        require_member(&published.log, session)?;
        Ok(published)
    }

    pub(crate) fn retained_reference(&self, id: Digest) -> Option<(UnitRef, Digest, bool)> {
        // Reused payloads keep the origin of their first signed reference.
        self.entries.iter().find_map(|(entry, _)| {
            let Transition::Publication { head, .. } = &entry.body().transition else {
                return None;
            };
            if head.manifest().id == id {
                Some((*head.manifest(), head.revision(), true))
            } else {
                let index = head
                    .payload()
                    .binary_search_by_key(&id, |unit| unit.id)
                    .ok()?;
                Some((head.payload()[index], head.revision(), false))
            }
        })
    }

    pub(crate) fn verify_at(
        &mut self,
        entry: &SignedEntry,
        descriptor: Option<RecoveryRecord>,
        predecessor: Digest,
        invalid: &'static str,
    ) -> Result<()> {
        if self.log.tip().1 == predecessor {
            return self
                .log
                .replay_item(entry, descriptor)
                .map_err(|_| Error::Invalid(invalid));
        }
        let Some(((genesis, Some(record)), following)) = self.entries.split_first() else {
            return Err(Error::CorruptData);
        };
        let Transition::Genesis { creator, .. } = &genesis.body().transition else {
            return Err(Error::CorruptData);
        };
        let mut prefix =
            VerifiedLog::from_genesis(*self.log.scope(), creator.signing_key, genesis, *record)
                .map_err(|_| Error::CorruptData)?;
        for (next, record) in following {
            if prefix.tip().1 == predecessor {
                break;
            }
            prefix
                .replay_item(next, *record)
                .map_err(|_| Error::CorruptData)?;
        }
        prefix
            .replay_item(entry, descriptor)
            .map_err(|_| Error::Invalid(invalid))
    }

    pub(crate) fn load(tx: &mut Transaction<'_>, copy: &OrdinaryReservation) -> Result<Self> {
        if !copy.is_published(tx)? {
            return Err(Error::Denied);
        }
        let mut genesis = copy.committed(tx)?.ok_or(Error::CorruptData)?;
        let first = committed_entry(tx, copy, &mut genesis.verified)?;
        let mut entries = vec![(genesis.log.entry, Some(genesis.log.record)), (first, None)];
        let rejections_and_bytes = tx.query_one(
            "SELECT count(*) FILTER (WHERE counter IS NULL),
                    coalesce(sum(octet_length(entry) + octet_length(record)), 0)
               FROM v1_recovery_replacements WHERE copy_id = $1",
            &[&copy.copy],
        )?;
        let rejected: i64 = rejections_and_bytes.try_get(0)?;
        let replacement_bytes: i64 = rejections_and_bytes.try_get(1)?;
        let publication_bytes: i64 = tx
            .query_one(
                "SELECT coalesce(sum(octet_length(entry)), 0) FROM v1_following_publications
             WHERE copy_id = $1 AND counter IS NOT NULL",
                &[&copy.copy],
            )?
            .try_get(0)?;
        let following_bytes = publication_bytes
            .checked_add(replacement_bytes)
            .ok_or(Error::CorruptData)?;
        if following_bytes > MAX_FOLLOWING_LOG_BYTES || rejected > MAX_FOLLOWING_ROWS {
            return Err(Error::CorruptData);
        }
        let rows = tx.query(
            "SELECT counter, device_id, challenge_id, operation, entry_hash, entry, 2 AS kind, NULL::bytea AS record
               FROM v1_recovery_admissions WHERE copy_id = $1
             UNION ALL
             SELECT counter, device_id, attempt_id, operation, entry_hash, entry, 1, NULL
               FROM v1_pairing_admissions WHERE copy_id = $1
             UNION ALL
             SELECT counter, device_id, NULL, operation, input_digest, entry, 4, NULL
               FROM v1_following_publications WHERE copy_id = $1 AND counter IS NOT NULL
             UNION ALL
             SELECT counter, device_id, NULL, operation, input_digest, entry, 3, record
               FROM v1_recovery_replacements WHERE copy_id = $1 AND counter IS NOT NULL
             ORDER BY counter LIMIT $2",
            &[&copy.copy, &(MAX_FOLLOWING_ROWS - rejected + 1)],
        )?;
        let following_rows = rejected + rows.len() as i64;
        if following_rows > MAX_FOLLOWING_ROWS {
            return Err(Error::CorruptData);
        }
        for row in rows {
            let entry = SignedEntry::decode(row.try_get(5)?).map_err(|_| Error::CorruptData)?;
            let proof_id: Option<&[u8]> = row.try_get(2)?;
            let kind: i32 = row.try_get(6)?;
            match (&entry.body().transition, kind) {
                (Transition::PairingAdmission { approval, .. }, 1)
                    if proof_id == Some(approval.context().attempt.as_slice()) => {}
                (Transition::RecoveryAdmission { challenge, .. }, 2)
                    if proof_id == Some(challenge.id.as_slice()) => {}
                (Transition::Publication { .. }, 4) if proof_id.is_none() => {}
                (Transition::RecoveryReplacement { .. }, 3) if proof_id.is_none() => {}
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
                || entry.body().operation != read_digest(&row, 3)?
                || entry.hash(genesis.verified.scope()) != read_digest(&row, 4)?
            {
                return Err(Error::CorruptData);
            }
            genesis
                .verified
                .replay_item(&entry, descriptor)
                .map_err(|_| Error::CorruptData)?;
            entries.push((entry, descriptor));
        }
        if genesis.verified.record() != &genesis.current_record {
            return Err(Error::CorruptData);
        }
        if publication_bytes != 0 {
            verify_retained_metadata(
                tx,
                &copy.copy,
                genesis.verified.head().ok_or(Error::CorruptData)?,
            )?;
        }
        Ok(Self {
            log: genesis.verified,
            entries,
            following_bytes,
            following_rows,
            ciphertext: genesis.ciphertext,
        })
    }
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
    published: &PublishedCopy,
    actor: UuidV4,
    operation: Digest,
) -> Option<&SignedEntry> {
    published
        .entries
        .iter()
        .skip(2)
        .map(|(entry, _)| entry)
        .find(|entry| {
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
        "SELECT expires_at, challenge FROM v1_recovery_challenges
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
    tx.query_one("SELECT id FROM v1_deployment WHERE id = 1 FOR UPDATE", &[])?;
    let row = tx.query_one(
        "WITH sample AS MATERIALIZED (SELECT floor(extract(epoch FROM clock_timestamp()))::bigint AS wall)
         UPDATE v1_deployment SET clock_floor = greatest(clock_floor, sample.wall) FROM sample
         WHERE id = 1 RETURNING sample.wall, clock_floor",
        &[],
    )?;
    let now: i64 = row.try_get(0)?;
    let floor: i64 = row.try_get(1)?;
    if now < floor {
        // After observed rollback, catching up to the floor must not reactivate a proof.
        tx.execute("DELETE FROM v1_recovery_challenges", &[])?;
        invalidate_pairing(tx, None)?;
        return Ok(None);
    }
    Ok(Some(now))
}

pub(crate) fn page(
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
    let (counter, hash) = log.tip();
    // Allow room for the envelope, tip and array header before counting complete items.
    let mut bytes = 128;
    let count = entries
        .iter()
        .skip(start)
        .take(limit)
        .take_while(|(entry, record)| {
            bytes += 1 + entry.encode().len() + record.map_or(1, |record| record.encode().len());
            bytes <= MAX_RECOVERY_LOG_BYTES
        })
        .count();
    entries.truncate(start + count);
    Ok(V1RecoveryLogPage {
        tip: LogPin { counter, hash },
        entries: entries.split_off(start),
    })
}
