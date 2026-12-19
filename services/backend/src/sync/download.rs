use postgres::Transaction;
use situate_sync_protocol::{DownloadLease, DownloadLeaseRequest, Head};

use crate::{
    Error, Result, Session, Store, sync::genesis::OrdinaryReservation, sync::recovery::member,
    sync::reservations::observe_time,
};

const LIFETIME_SECONDS: i64 = 15 * 60;
const MAX_LEASES_PER_DEVICE: i64 = 16;
const SWEEP_BATCH: i64 = 64;

impl Store {
    /// A new reader must take the current head. Only an unexpired lease may renew an older head.
    pub fn v1_download_lease(
        &mut self,
        session: &Session,
        request: DownloadLeaseRequest,
    ) -> Result<()> {
        let lease = match request {
            DownloadLeaseRequest::Protect(lease) | DownloadLeaseRequest::Release(lease) => lease,
        };
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let reservation =
            OrdinaryReservation::load_scoped(&mut tx, session, lease.scope, namespace)?;
        let published = member::authorized(&mut tx, &reservation, session)?;
        let copy = reservation.copy;
        match request {
            DownloadLeaseRequest::Protect(lease) => {
                protect(
                    &mut tx,
                    &copy,
                    session,
                    lease,
                    published.log.head().ok_or(Error::CorruptData)?,
                )?;
            }
            DownloadLeaseRequest::Release(lease) => {
                tx.execute(
                    "DELETE FROM download_leases WHERE copy_id = $1 AND lease = $2 AND device_id = $3 AND revision = $4",
                    &[&copy, &lease.id.as_slice(), &session.device, &lease.revision.as_slice()],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Releases unneeded ciphertext without discarding the signed history or unit bindings.
    pub fn collect_v1_retired_payloads(&mut self) -> Result<u64> {
        let namespace = self.namespace;
        let mut after = self.retired_cleanup_after.clone();
        let mut tx = self.write()?;
        let now = observe_time(&mut tx)?;
        tx.execute(
            "WITH expired AS (SELECT copy_id, lease FROM download_leases WHERE expires_at <= $1
                ORDER BY expires_at, copy_id, lease LIMIT $2)
             DELETE FROM download_leases l USING expired e WHERE l.copy_id = e.copy_id AND l.lease = e.lease",
            &[&now, &SWEEP_BATCH],
        )?;
        let candidates: Vec<_> = tx.query(
            "SELECT u.copy_id, u.id FROM encrypted_objects u
             WHERE u.copy_id > $3 AND u.retired_at IS NOT NULL AND u.unit IS NOT NULL AND NOT EXISTS (
                 SELECT 1 FROM download_leases l WHERE l.copy_id = u.copy_id
                   AND l.expires_at > $1 AND u.id = ANY(l.units)
             ) ORDER BY u.copy_id, u.id LIMIT $2",
            &[&now, &SWEEP_BATCH, &after],
        )?.into_iter().map(|row| Ok::<_, Error>((row.try_get::<_, String>(0)?, crate::read_digest(&row, 1)?)))
            .collect::<Result<_>>()?;
        if candidates.len() < SWEEP_BATCH as usize {
            after.clear();
        } else if let Some((copy, _)) = candidates.last() {
            after.clone_from(copy);
        }
        let mut removed = 0;
        let mut released = 0;
        for group in candidates.chunk_by(|a, b| a.0 == b.0) {
            let copy = &group[0].0;
            let published =
                match OrdinaryReservation::published_for_cleanup(&mut tx, namespace, copy) {
                    Ok(published) => published,
                    Err(Error::CorruptData) => continue,
                    Err(error) => return Err(error),
                };
            let head = published.log.head().ok_or(Error::CorruptData)?;
            let ids: Vec<_> = group
                .iter()
                .filter_map(|(_, id)| {
                    (head
                        .payload()
                        .binary_search_by_key(id, |unit| unit.id)
                        .is_err()
                        && published
                            .log
                            .retained_reference(*id)
                            .is_some_and(|(_, _, manifest)| !manifest))
                    .then_some(id.as_slice())
                })
                .collect();
            for row in tx.query(
                "UPDATE encrypted_objects SET unit = NULL WHERE copy_id = $1 AND id = ANY($2)
                 AND retired_at IS NOT NULL AND unit IS NOT NULL RETURNING byte_length",
                &[copy, &ids],
            )? {
                removed += 1;
                released += i64::from(row.try_get::<_, i32>(0)?);
            }
        }
        super::quota::release(&mut tx, released)?;
        tx.commit()?;
        self.retired_cleanup_after = after;
        Ok(removed)
    }
}

fn protect(
    tx: &mut Transaction<'_>,
    copy: &str,
    session: &Session,
    lease: DownloadLease,
    head: &Head,
) -> Result<()> {
    let now = observe_time(tx)?;
    let deadline = now
        .checked_add(LIFETIME_SECONDS)
        .ok_or(Error::InvalidClock)?;
    let id = lease.id.as_slice();
    let revision = lease.revision.as_slice();
    if let Some(row) = tx.query_opt(
        "SELECT device_id = $3 AND revision = $4, expires_at FROM download_leases WHERE copy_id = $1 AND lease = $2",
        &[&copy, &id, &session.device, &revision],
    )? {
        if !row.try_get::<_, bool>(0)? {
            return Err(Error::Denied);
        }
        if row.try_get::<_, i64>(1)? > now {
            tx.execute("UPDATE download_leases SET expires_at = $3 WHERE copy_id = $1 AND lease = $2", &[&copy, &id, &deadline])?;
            return Ok(());
        }
    }
    if head.revision() != lease.revision {
        return Err(Error::Conflict);
    }
    let row = tx.query_one(
        "SELECT count(*) FROM download_leases WHERE copy_id = $1 AND device_id = $2 AND expires_at > $3",
        &[&copy, &session.device, &now],
    )?;
    if row.try_get::<_, i64>(0)? >= MAX_LEASES_PER_DEVICE {
        return Err(Error::Capacity("download leases"));
    }
    let units: Vec<_> = head
        .payload()
        .iter()
        .map(|unit| unit.id.as_slice())
        .collect();
    tx.execute(
        "INSERT INTO download_leases (copy_id, lease, device_id, revision, units, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (copy_id, lease) DO UPDATE SET expires_at = $6",
        &[&copy, &id, &session.device, &revision, &units, &deadline],
    )?;
    Ok(())
}
