use std::num::NonZeroU64;

use postgres::Transaction;
use situate_sync_protocol::{ParsedUnit, Scope, UnitRef};

use crate::{
    Digest, Error, Result, Session, Store, genesis::OrdinaryReservation, read_digest,
    reservations::observe_time, units::charge_staging,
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
            "SELECT byte_length, digest, pg_catalog.sha256(unit) = digest FROM v1_staged_units
             WHERE copy_id = $1 AND id = $2 AND expires_at > $3 AND unit IS NOT NULL",
            &[&reservation.copy, &unit_id.as_slice(), &now],
        )?;
        let reference = row
            .map(|row| {
                if !row.try_get::<_, bool>(2)? {
                    return Err(Error::CorruptData);
                }
                UnitRef::new(
                    unit_id,
                    row.try_get::<_, i32>(0)? as usize,
                    read_digest(&row, 1)?,
                )
                .map_err(|_| Error::CorruptData)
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
        if reservation.expires_at <= now {
            tx.commit()?;
            return Err(Error::Denied);
        }
        reservation.require_verified_genesis(&mut tx)?;
        Ok((tx, reservation, now))
    }
}

pub(crate) fn expire(tx: &mut Transaction<'_>, batch: i64) -> Result<(i64, i64)> {
    let now = observe_time(tx)?;
    // Clearing bytes leaves the immutable reference bound to this copy and ID.
    let row = tx.query_one(
        "WITH expired AS (
            SELECT copy_id, id FROM v1_staged_units WHERE unit IS NOT NULL AND expires_at <= $1
            ORDER BY expires_at, copy_id, id LIMIT $2
         ), cleared AS (
            UPDATE v1_staged_units u SET unit = NULL FROM expired e
            WHERE u.copy_id = e.copy_id AND u.id = e.id RETURNING u.byte_length
         ) SELECT count(*), coalesce(sum(byte_length), 0) FROM cleared",
        &[&now, &batch],
    )?;
    Ok((row.try_get(0)?, row.try_get(1)?))
}
