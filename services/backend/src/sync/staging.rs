use postgres::Transaction;
use situate_sync_protocol::{ParsedUnit, Scope, UnitRef};

use crate::{
    Digest, Error, Result, Session, Store, read_digest, sync::genesis::OrdinaryReservation,
    sync::quota::charge_staging, sync::recovery::member, sync::reservations::observe_time,
};

const LIFETIME_SECONDS: i64 = 24 * 60 * 60;
// Unpublished bindings still consume a slot after their ciphertext expires.
const MAX_STAGED_BINDINGS_PER_ACCOUNT: i64 = 65_536;
const EXPIRY_BATCH_UNITS: i64 = 64;

impl Store {
    /// Accepts complete bytes for a live ordinary reservation or a signed-in member.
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
        let limits = self.limits;
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let reservation = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        let now = observe_time(&mut tx)?;
        let (epoch, deadline) = if reservation.is_published(&mut tx)? {
            let published = member::authorized(&mut tx, &reservation, session)?;
            (published.log.record().epoch, i64::MAX)
        } else {
            if reservation.creator != session.device.parse().map_err(|_| Error::CorruptData)?
                || !reservation.live(&mut tx, now)?
            {
                tx.commit()?;
                return Err(Error::Denied);
            }
            (
                reservation.verified_genesis(&mut tx)?.record().epoch,
                reservation.expires_at,
            )
        };
        let reference = ParsedUnit::parse(bytes, epoch, id)
            .map_err(|_| Error::Invalid("v1 unit"))?
            .reference();
        let copy = reservation.copy;
        let id = reference.id.as_slice();
        let length = reference.byte_length() as i32;
        let digest = reference.digest.as_slice();
        let existing = tx.query_opt(
            "SELECT byte_length = $3 AND digest = $4, expires_at, unit = $5, retained
             FROM encrypted_objects WHERE copy_id = $1 AND id = $2",
            &[&copy, &id, &length, &digest, &bytes],
        )?;
        let mut charged = false;
        if let Some(row) = existing {
            let matches_bytes: Option<bool> = row.try_get(2)?;
            if !row.try_get::<_, bool>(0)? || matches_bytes == Some(false) {
                return Err(Error::Conflict);
            }
            charged = matches_bytes.is_some();
            let retained: bool = row.try_get(3)?;
            if retained && !charged {
                return Err(Error::Conflict);
            }
            if charged && (retained || row.try_get::<_, i64>(1)? > now) {
                tx.commit()?;
                return Ok(reference);
            }
        } else {
            let count: i64 = tx
                .query_one(
                    "SELECT count(*) FROM workspaces r JOIN encrypted_objects u USING (copy_id)
                     WHERE r.account_id = $1 AND NOT u.retained",
                    &[&session.account],
                )?
                .try_get(0)?;
            if count >= MAX_STAGED_BINDINGS_PER_ACCOUNT {
                return Err(Error::Capacity("v1 unit bindings"));
            }
        }
        if !charged {
            charge_staging(&mut tx, limits, &session.account, &copy, length)?;
        }
        let expires_at = deadline.min(
            now.checked_add(LIFETIME_SECONDS)
                .ok_or(Error::InvalidClock)?,
        );
        tx.execute(
            "INSERT INTO encrypted_objects (copy_id, id, byte_length, digest, expires_at, unit, uploader_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (copy_id, id) DO UPDATE SET expires_at = $5, unit = $6",
            &[&copy, &id, &length, &digest, &expires_at, &bytes, &session.device],
        )?;
        tx.commit()?;
        Ok(reference)
    }

    /// Members can inspect retained references; only the original uploader can inspect live staging.
    pub fn inspect_v1_unit(
        &mut self,
        session: &Session,
        scope: Scope,
        unit_id: Digest,
    ) -> Result<Option<UnitRef>> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let reservation = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        let creator =
            reservation.creator == session.device.parse().map_err(|_| Error::CorruptData)?;
        let now = observe_time(&mut tx)?;
        let epoch = if reservation.is_published(&mut tx)? {
            let published = member::authorized(&mut tx, &reservation, session)?;
            if let Some((reference, ..)) = published.log.retained_reference(unit_id) {
                let length = reference.byte_length() as i32;
                let row = tx
                    .query_opt(
                        "SELECT unit IS NOT NULL, retired_at FROM encrypted_objects
                         WHERE copy_id = $1 AND id = $2 AND retained AND byte_length = $3 AND digest = $4",
                        &[
                            &reservation.copy,
                            &unit_id.as_slice(),
                            &length,
                            &reference.digest.as_slice(),
                        ],
                    )?
                    .ok_or(Error::CorruptData)?;
                if row.try_get::<_, bool>(0)? {
                    return Ok(Some(reference));
                }
                if row.try_get::<_, Option<i64>>(1)?.is_some() {
                    return Ok(None);
                }
                return Err(Error::CorruptData);
            }
            published.log.record().epoch
        } else {
            if !creator || !reservation.live(&mut tx, now)? {
                tx.commit()?;
                return Err(Error::Denied);
            }
            reservation.verified_genesis(&mut tx)?.record().epoch
        };
        let row = tx.query_opt(
            "SELECT byte_length, digest, unit FROM encrypted_objects
             WHERE copy_id = $1 AND id = $2 AND expires_at > $3 AND NOT retained AND unit IS NOT NULL
               AND uploader_id = $4",
            &[&reservation.copy, &unit_id.as_slice(), &now, &session.device],
        )?;
        let reference = row
            .map(|row| {
                let reference = UnitRef::new(
                    unit_id,
                    row.try_get::<_, i32>(0)? as usize,
                    read_digest(&row, 1)?,
                )
                .map_err(|_| Error::CorruptData)?;
                ParsedUnit::parse(row.try_get(2)?, epoch, unit_id)
                    .and_then(|unit| unit.verify_reference(&reference))
                    .map_err(|_| Error::CorruptData)?;
                Ok::<_, Error>(reference)
            })
            .transpose()?;
        tx.commit()?;
        Ok(reference)
    }

    /// Cleans up a bounded batch of expired staging and releases any discarded byte charges.
    pub fn expire_staged_batch(&mut self) -> Result<i64> {
        let namespace = self.namespace;
        let mut published_after = self.published_cleanup_after.clone();
        // Keep cleanup from waiting indefinitely while it holds the shared writer lock.
        let mut tx = self.write_with_timeout(Some("1s"))?;
        let (count, released) =
            expire(&mut tx, namespace, &mut published_after, EXPIRY_BATCH_UNITS)?;
        super::quota::release(&mut tx, released)?;
        tx.commit()?;
        self.published_cleanup_after = published_after;
        Ok(count)
    }
}

fn expire(
    tx: &mut Transaction<'_>,
    namespace: Digest,
    published_after: &mut String,
    batch: i64,
) -> Result<(i64, i64)> {
    let now = observe_time(tx)?;
    tx.execute(
        "UPDATE restart_verifications SET verifier = NULL, attempts_left = 0
        WHERE expires_at <= $1 AND verifier IS NOT NULL",
        &[&now],
    )?;
    let (published_count, published_bytes) =
        expire_published(tx, namespace, published_after, now, batch / 2)?;
    let row = tx.query_one(
        "WITH tombstones AS MATERIALIZED (
            SELECT u.copy_id, u.id, 0 AS released
            FROM workspaces r JOIN encrypted_objects u USING (copy_id)
            LEFT JOIN restarts s ON s.successor_id = r.copy_id
            WHERE (r.reservation_expires_at <= $1 OR s.cancelled) AND NOT u.retained AND u.unit IS NULL
              AND NOT EXISTS (SELECT 1 FROM workspace_log p WHERE p.copy_id = r.copy_id AND p.counter = 1)
            ORDER BY r.reservation_expires_at, r.copy_id, u.id LIMIT $2::bigint / 2
         ), expiring AS MATERIALIZED (
            SELECT u.copy_id, u.id, u.byte_length AS released,
                   (r.reservation_expires_at <= $1 OR coalesce(s.cancelled,FALSE)) AS discard
            FROM encrypted_objects u JOIN workspaces r USING (copy_id)
            LEFT JOIN restarts s ON s.successor_id = r.copy_id
            WHERE NOT u.retained AND u.unit IS NOT NULL AND (u.expires_at <= $1 OR s.cancelled)
              AND NOT EXISTS (SELECT 1 FROM workspace_log p WHERE p.copy_id = r.copy_id AND p.counter = 1)
            ORDER BY u.expires_at, u.copy_id, u.id LIMIT $2 - (SELECT count(*) FROM tombstones)
         ), discarded AS (
            DELETE FROM encrypted_objects u USING (
                SELECT copy_id, id, released FROM tombstones
                UNION ALL SELECT copy_id, id, released FROM expiring WHERE discard
            ) d WHERE u.copy_id = d.copy_id AND u.id = d.id RETURNING d.released
         ), cleared AS (
            UPDATE encrypted_objects u SET unit = NULL FROM expiring e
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
    let candidates: Vec<(_, _)> = tx
        .query(
            "SELECT u.copy_id, u.id FROM workspace_log p JOIN encrypted_objects u USING (copy_id)
         WHERE p.counter = 1 AND p.copy_id > $1 AND NOT u.retained
           AND u.unit IS NOT NULL AND u.expires_at <= $2
         ORDER BY p.copy_id, u.id LIMIT $3 FOR UPDATE OF u",
            &[after, &now, &batch],
        )?
        .into_iter()
        .map(|row| Ok::<_, Error>((row.try_get::<_, String>(0)?, row.try_get::<_, Vec<u8>>(1)?)))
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
        let published = match OrdinaryReservation::published_for_cleanup(tx, namespace, copy) {
            Ok(published) => published,
            Err(Error::CorruptData) => continue,
            Err(error) => return Err(error),
        };
        let ids: Vec<_> = group
            .iter()
            .filter_map(|(_, id)| {
                let digest: Digest = id.as_slice().try_into().ok()?;
                published
                    .log
                    .retained_reference(digest)
                    .is_none()
                    .then_some(id.as_slice())
            })
            .collect();
        // Keep the length, digest and uploader even after releasing expired bytes.
        let row = tx.query_one(
            "WITH cleared AS (
                UPDATE encrypted_objects SET unit = NULL WHERE copy_id = $1 AND id = ANY($2) AND NOT retained
                RETURNING byte_length
             ) SELECT count(*), coalesce(sum(byte_length), 0) FROM cleared",
            &[copy, &ids],
        )?;
        count += row.try_get::<_, i64>(0)?;
        released += row.try_get::<_, i64>(1)?;
    }
    Ok((count, released))
}
