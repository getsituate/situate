use std::num::NonZeroU64;

use postgres::Transaction;
use situate_sync_protocol::{ParsedUnit, Scope, SignedEntry, Transition, UnitRef};

use crate::{
    Digest, Error, Result, Session, Store, genesis::OrdinaryReservation, read_digest,
    reservations::observe_time, units::charge_staging, v1_publication::head_references,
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

    /// Returns only metadata for live staging, never the transfer bytes.
    pub fn inspect_v1_unit(
        &mut self,
        session: &Session,
        scope: Scope,
        unit_id: Digest,
    ) -> Result<Option<UnitRef>> {
        let (mut tx, reservation, now) = self.provisional_staging(session, scope)?;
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

pub(crate) fn expire(tx: &mut Transaction<'_>, batch: i64) -> Result<(i64, i64)> {
    let now = observe_time(tx)?;
    // An ordinary copy permanently closes staging at first publication. A profile that
    // opens staging after publication must preserve retired ID bindings before doing so.
    let rows = tx.query(
        "WITH tombstones AS MATERIALIZED (
            SELECT u.copy_id, u.id, 0 AS released
            FROM v1_reservations r JOIN v1_staged_units u USING (copy_id)
            WHERE NOT u.retained AND u.unit IS NULL AND (r.expires_at <= $1 OR EXISTS (
                SELECT 1 FROM v1_first_publications p WHERE p.copy_id = r.copy_id AND p.rejection IS NULL
            ))
            ORDER BY r.expires_at, r.copy_id, u.id LIMIT $2::bigint / 2
         ), expiring AS MATERIALIZED (
            SELECT u.copy_id, u.id, u.byte_length AS released,
                r.expires_at <= $1 OR EXISTS (
                    SELECT 1 FROM v1_first_publications p WHERE p.copy_id = u.copy_id AND p.rejection IS NULL
                ) AS discard
            FROM v1_staged_units u JOIN v1_reservations r USING (copy_id)
            WHERE NOT u.retained AND u.unit IS NOT NULL AND u.expires_at <= $1
            ORDER BY u.expires_at, u.copy_id, u.id LIMIT $2 - (SELECT count(*) FROM tombstones)
         ), discarded AS (
            DELETE FROM v1_staged_units u USING (
                SELECT copy_id, id, released FROM tombstones
                UNION ALL SELECT copy_id, id, released FROM expiring WHERE discard
            ) d WHERE u.copy_id = d.copy_id AND u.id = d.id RETURNING d.copy_id, d.id, d.released
         ), cleared AS (
            UPDATE v1_staged_units u SET unit = NULL FROM expiring e
            WHERE u.copy_id = e.copy_id AND u.id = e.id AND NOT e.discard RETURNING e.copy_id, e.id, e.released
         ) SELECT c.id, c.released, p.entry
         FROM (SELECT * FROM discarded UNION ALL SELECT * FROM cleared) AS c
         LEFT JOIN v1_first_publications p ON p.copy_id = c.copy_id AND p.rejection IS NULL",
        &[&now, &batch],
    )?;
    let mut released = 0;
    for row in &rows {
        if let Some(encoded) = row.try_get::<_, Option<&[u8]>>(2)? {
            let entry = SignedEntry::decode(encoded).map_err(|_| Error::CorruptData)?;
            let Transition::Publication { head, .. } = &entry.body().transition else {
                return Err(Error::CorruptData);
            };
            let id = read_digest(row, 0)?;
            // Roll back cleanup if a corrupt retention flag made a signed reference eligible.
            if head_references(head).any(|unit| unit.id == id) {
                return Err(Error::CorruptData);
            }
        }
        released += i64::from(row.try_get::<_, i32>(1)?);
    }
    Ok((rows.len() as i64, released))
}
