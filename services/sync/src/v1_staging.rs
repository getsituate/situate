use std::num::NonZeroU64;

use postgres::Transaction;
use situate_sync_protocol::{ParsedUnit, Scope, UnitRef};

use crate::{
    Digest, Error, Result, Session, Store, genesis::OrdinaryReservation, read_digest,
    reservations::observe_time, units::charge_staging, v1_publication::head_references,
    v1_recovery::published_member_log,
};

const LIFETIME_SECONDS: i64 = 24 * 60 * 60;
const MAX_BINDINGS_PER_ACCOUNT: i64 = 65_536;

impl Store {
    /// Accepts complete epoch-one bytes for a live ordinary provisional copy.
    /// Returns the reference derived from the full encoding, without authenticating the AEAD tag.
    pub fn put_v1_unit(
        &mut self,
        session: &Session,
        scope: Scope,
        cut: Option<Digest>,
        id: Digest,
        bytes: &[u8],
    ) -> Result<UnitRef> {
        if cut.is_some() {
            return Err(Error::Denied);
        }
        let reference = ParsedUnit::parse(bytes, NonZeroU64::MIN, id)
            .map_err(|_| Error::Invalid("v1 unit"))?
            .reference();

        let limits = self.limits;
        let (mut tx, reservation, now) = self.provisional_staging(session, scope)?;
        let copy = reservation.copy;
        let id = reference.id.as_slice();
        let length = reference.byte_length() as i32;
        let digest = reference.digest.as_slice();
        let existing = tx.query_opt(
            "SELECT byte_length = $3 AND digest = $4, expires_at, unit = $5
             FROM v1_staged_units WHERE copy_id = $1 AND id = $2",
            &[&copy, &id, &length, &digest, &bytes],
        )?;
        let mut charged = false;
        if let Some(row) = existing {
            let matches_bytes: Option<bool> = row.try_get(2)?;
            if !row.try_get::<_, bool>(0)? || matches_bytes == Some(false) {
                return Err(Error::Conflict);
            }
            charged = matches_bytes.is_some();
            if charged && row.try_get::<_, i64>(1)? > now {
                tx.commit()?;
                return Ok(reference);
            }
        } else {
            let count: i64 = tx
                .query_one(
                    "SELECT count(*) FROM v1_reservations r JOIN v1_staged_units u USING (copy_id)
                     WHERE r.account_id = $1",
                    &[&session.account],
                )?
                .try_get(0)?;
            if count >= MAX_BINDINGS_PER_ACCOUNT {
                return Err(Error::Capacity("v1 unit bindings"));
            }
        }
        if !charged {
            charge_staging(&mut tx, limits, &session.account, length)?;
        }
        let expires_at = reservation.expires_at.min(
            now.checked_add(LIFETIME_SECONDS)
                .ok_or(Error::InvalidClock)?,
        );
        tx.execute(
            "INSERT INTO v1_staged_units (copy_id, id, byte_length, digest, expires_at, unit)
             VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (copy_id, id) DO UPDATE SET expires_at = $5, unit = $6",
            &[&copy, &id, &length, &digest, &expires_at, &bytes],
        )?;
        tx.commit()?;
        Ok(reference)
    }

    /// Members can inspect references in the published head. Before publication,
    /// only the creator can inspect live staging.
    pub fn inspect_v1_unit(
        &mut self,
        session: &Session,
        scope: Scope,
        unit_id: Digest,
    ) -> Result<Option<UnitRef>> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let reservation = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        if reservation.is_published(&mut tx)? {
            let log = published_member_log(&mut tx, &reservation, session)?;
            let head = log.head().ok_or(Error::CorruptData)?;
            return Ok(head_references(head)
                .find(|reference| reference.id == unit_id)
                .copied());
        }
        if reservation.creator != session.device.parse().map_err(|_| Error::CorruptData)? {
            return Err(Error::Denied);
        }
        let now = observe_time(&mut tx)?;
        if reservation.expires_at <= now {
            tx.commit()?;
            return Err(Error::Denied);
        }
        reservation.verified_genesis(&mut tx)?;
        let row = tx.query_opt(
            "SELECT byte_length, digest, unit FROM v1_staged_units
             WHERE copy_id = $1 AND id = $2 AND expires_at > $3 AND NOT retained AND unit IS NOT NULL",
            &[&reservation.copy, &unit_id.as_slice(), &now],
        )?;
        let reference = row
            .map(|row| {
                let reference = UnitRef::new(
                    unit_id,
                    row.try_get::<_, i32>(0)? as usize,
                    read_digest(&row, 1)?,
                )
                .map_err(|_| Error::CorruptData)?;
                ParsedUnit::parse(row.try_get(2)?, NonZeroU64::MIN, unit_id)
                    .and_then(|unit| unit.verify_reference(&reference))
                    .map_err(|_| Error::CorruptData)?;
                Ok::<_, Error>(reference)
            })
            .transpose()?;
        tx.commit()?;
        Ok(reference)
    }

    fn provisional_staging(
        &mut self,
        session: &Session,
        scope: Scope,
    ) -> Result<(Transaction<'_>, OrdinaryReservation, i64)> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let reservation = OrdinaryReservation::load(&mut tx, session, scope, namespace)?;
        let now = observe_time(&mut tx)?;
        if reservation.expires_at <= now || reservation.is_published(&mut tx)? {
            tx.commit()?;
            return Err(Error::Denied);
        }
        reservation.verified_genesis(&mut tx)?;
        Ok((tx, reservation, now))
    }
}

pub(crate) fn expire(
    tx: &mut Transaction<'_>,
    namespace: Digest,
    published_after: &mut String,
    batch: i64,
) -> Result<(i64, i64)> {
    let now = observe_time(tx)?;
    let (published_count, published_bytes) =
        expire_published(tx, namespace, published_after, now, batch / 2)?;
    let row = tx.query_one(
        "WITH tombstones AS MATERIALIZED (
            SELECT u.copy_id, u.id, 0 AS released
            FROM v1_reservations r JOIN v1_staged_units u USING (copy_id)
            WHERE r.expires_at <= $1 AND NOT u.retained AND u.unit IS NULL
              AND NOT EXISTS (SELECT 1 FROM v1_first_publications p WHERE p.copy_id = r.copy_id AND p.rejection IS NULL)
            ORDER BY r.expires_at, r.copy_id, u.id LIMIT $2::bigint / 2
         ), expiring AS MATERIALIZED (
            SELECT u.copy_id, u.id, u.byte_length AS released, r.expires_at <= $1 AS discard
            FROM v1_staged_units u JOIN v1_reservations r USING (copy_id)
            WHERE NOT u.retained AND u.unit IS NOT NULL AND u.expires_at <= $1
              AND NOT EXISTS (SELECT 1 FROM v1_first_publications p WHERE p.copy_id = r.copy_id AND p.rejection IS NULL)
            ORDER BY u.expires_at, u.copy_id, u.id LIMIT $2 - (SELECT count(*) FROM tombstones)
         ), discarded AS (
            DELETE FROM v1_staged_units u USING (
                SELECT copy_id, id, released FROM tombstones
                UNION ALL SELECT copy_id, id, released FROM expiring WHERE discard
            ) d WHERE u.copy_id = d.copy_id AND u.id = d.id RETURNING d.released
         ), cleared AS (
            UPDATE v1_staged_units u SET unit = NULL FROM expiring e
            WHERE u.copy_id = e.copy_id AND u.id = e.id AND NOT e.discard RETURNING e.released
         ) SELECT count(*), coalesce(sum(released), 0)
         FROM (SELECT * FROM discarded UNION ALL SELECT * FROM cleared) AS cleanup",
        &[&now, &(batch - published_count)],
    )?;
    Ok((
        published_count + row.try_get::<_, i64>(0)?,
        published_bytes + row.try_get::<_, i64>(1)?,
    ))
}

fn expire_published(
    tx: &mut Transaction<'_>,
    namespace: Digest,
    after: &mut String,
    now: i64,
    batch: i64,
) -> Result<(i64, i64)> {
    // Advance past corrupt copies as well as healthy ones so a backlog cannot monopolize the scan.
    let candidates: Vec<(_, _)> = tx.query(
        "SELECT u.copy_id, u.id FROM v1_first_publications p JOIN v1_staged_units u USING (copy_id)
         WHERE p.rejection IS NULL AND p.copy_id > $1 AND NOT u.retained
           AND (u.unit IS NULL OR u.expires_at <= $2)
         ORDER BY p.copy_id, u.id LIMIT $3 FOR UPDATE OF u",
        &[after, &now, &batch],
    )?.into_iter().map(|row| Ok::<_, Error>((row.try_get::<_, String>(0)?, row.try_get::<_, Vec<u8>>(1)?)))
        .collect::<Result<_>>()?;
    if candidates.len() < batch as usize {
        after.clear();
    } else if let Some((copy, _)) = candidates.last() {
        after.clone_from(copy);
    }

    let mut count = 0;
    let mut released = 0;
    for group in candidates.chunk_by(|a, b| a.0 == b.0) {
        let copy = &group[0].0;
        if group.iter().any(|(_, id)| id.len() != size_of::<Digest>()) {
            continue;
        }
        match OrdinaryReservation::verify_published_for_cleanup(tx, namespace, copy) {
            Ok(()) => {}
            Err(Error::CorruptData) => continue,
            Err(error) => return Err(error),
        }
        // The verified first head requires every signed reference to be retained. Staging is
        // permanently closed, so the remaining expired bindings cannot be used or rebound.
        let ids: Vec<_> = group.iter().map(|(_, id)| id.as_slice()).collect();
        let row = tx.query_one(
            "WITH discarded AS (
                DELETE FROM v1_staged_units WHERE copy_id = $1 AND id = ANY($2) AND NOT retained
                RETURNING CASE WHEN unit IS NULL THEN 0 ELSE byte_length END AS released
             ) SELECT count(*), coalesce(sum(released), 0) FROM discarded",
            &[copy, &ids],
        )?;
        count += row.try_get::<_, i64>(0)?;
        released += row.try_get::<_, i64>(1)?;
    }
    Ok((count, released))
}
