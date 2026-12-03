use postgres::Transaction;
use sha2::{Digest as _, Sha256};

use crate::restart_capacity::{RestartUsage, check_staging};
use crate::{Error, Result, Session, Store, check_grant, check_id, read_digest};

pub type Digest = [u8; 32];

pub const MAX_UNIT_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const STAGING_GRACE_SECONDS: i64 = 7 * 24 * 60 * 60;
const MAX_UNITS_PER_ACCOUNT: i64 = 65_536;
const MAX_STORE_CIPHERTEXT_BYTES: i64 = 8 * 1024 * 1024 * 1024;
const EXPIRY_BATCH_UNITS: i64 = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitInfo {
    pub byte_length: usize,
    pub digest: Digest,
}

#[derive(Clone, Copy, Debug)]
pub struct StagedUnit<'a> {
    pub id: &'a str,
    pub info: UnitInfo,
    pub ciphertext: &'a [u8],
}

impl Store {
    pub fn stage_unit(
        &mut self,
        session: &Session,
        copy: &str,
        unit: StagedUnit<'_>,
    ) -> Result<()> {
        check_id(copy)?;
        check_id(unit.id)?;
        validate_length(unit.info, unit.ciphertext)?;
        if digest(unit.ciphertext) != unit.info.digest {
            return Err(Error::Invalid("ciphertext digest"));
        }
        let limits = self.limits;
        let length = unit.info.byte_length as i32;
        let mut tx = self.write()?;
        check_grant(&mut tx, session, copy)?;
        let id = unit.id.as_bytes();
        let digest = unit.info.digest.as_slice();
        let unit_values: &[&(dyn postgres::types::ToSql + Sync)] =
            &[&copy, &id, &length, &digest, &unit.ciphertext];
        let existing = tx.query_opt(
            "SELECT byte_length = $3 AND digest = $4 AND ciphertext = $5, retained
             FROM units WHERE copy_id = $1 AND id = $2",
            unit_values,
        )?;
        if let Some(row) = existing {
            if !row.try_get::<_, bool>(0)? {
                return Err(Error::Conflict);
            }
            if !row.try_get::<_, bool>(1)? {
                tx.execute(
                    "UPDATE units SET expires_at = greatest(expires_at,
                        statement_timestamp() + make_interval(secs => $3::bigint))
                     WHERE copy_id = $1 AND id = $2",
                    &[&copy, &id, &STAGING_GRACE_SECONDS],
                )?;
                tx.commit()?;
            }
            return Ok(());
        }
        charge_staging(&mut tx, limits, &session.account, None, length)?;
        tx.execute(
            "INSERT INTO units (copy_id, id, byte_length, digest, ciphertext, retained, expires_at)
             VALUES ($1, $2, $3, $4, $5, FALSE, statement_timestamp() + make_interval(secs => $6::bigint))",
            &[&copy, &id, &length, &digest, &unit.ciphertext, &STAGING_GRACE_SECONDS],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Cleans up a bounded batch of expired staging and releases any discarded byte charges.
    pub fn expire_staged_batch(&mut self) -> Result<i64> {
        let namespace = self.namespace;
        let mut published_after = self.published_cleanup_after.clone();
        // Keep cleanup from waiting indefinitely while it holds the shared writer lock.
        let mut tx = self.write_with_timeout(Some("1s"))?;
        // Leave room for both formats when both have a backlog.
        let (legacy_count, legacy_bytes) = expire_legacy(&mut tx, EXPIRY_BATCH_UNITS / 2)?;
        let (v1_count, v1_bytes) = crate::v1_staging::expire(
            &mut tx,
            namespace,
            &mut published_after,
            EXPIRY_BATCH_UNITS - legacy_count,
        )?;
        let mut count = legacy_count + v1_count;
        let mut released = legacy_bytes + v1_bytes;
        if count < EXPIRY_BATCH_UNITS && legacy_count == EXPIRY_BATCH_UNITS / 2 {
            let (extra_count, extra_bytes) = expire_legacy(&mut tx, EXPIRY_BATCH_UNITS - count)?;
            count += extra_count;
            released += extra_bytes;
        }
        if count > 0
            && tx.execute(
                "UPDATE limits SET ciphertext_bytes = ciphertext_bytes - $1
                 WHERE id = 1 AND ciphertext_bytes >= $1",
                &[&released],
            )? != 1
        {
            return Err(Error::CorruptData);
        }
        tx.commit()?;
        self.published_cleanup_after = published_after;
        Ok(count)
    }

    pub fn unit_info(
        &mut self,
        session: &Session,
        copy: &str,
        unit_id: &str,
    ) -> Result<Option<UnitInfo>> {
        check_id(copy)?;
        check_id(unit_id)?;
        let mut tx = self.read()?;
        check_grant(&mut tx, session, copy)?;
        tx.query_opt(
            "SELECT byte_length, digest FROM units WHERE copy_id = $1 AND id = $2",
            &[&copy, &unit_id.as_bytes()],
        )?
        .map(|row| {
            let length = row.try_get::<_, i32>(0)?;
            if !(1..=MAX_UNIT_BYTES as i32).contains(&length) {
                return Err(Error::CorruptData);
            }
            Ok(UnitInfo {
                byte_length: length as usize,
                digest: read_digest(&row, 1)?,
            })
        })
        .transpose()
    }

    pub fn read_unit(
        &mut self,
        session: &Session,
        copy: &str,
        unit_id: &str,
    ) -> Result<Option<Vec<u8>>> {
        check_id(copy)?;
        check_id(unit_id)?;
        let mut tx = self.read()?;
        check_grant(&mut tx, session, copy)?;
        read_verified_unit(&mut tx, copy, unit_id, true)
    }
}

fn expire_legacy(tx: &mut Transaction<'_>, batch: i64) -> Result<(i64, i64)> {
    let row = tx.query_one(
        "WITH expired AS (
            SELECT copy_id, id FROM units WHERE NOT retained AND expires_at <= statement_timestamp()
            ORDER BY expires_at, copy_id, id LIMIT $1
         ), removed AS (
            DELETE FROM units u USING expired e WHERE u.copy_id = e.copy_id AND u.id = e.id
            RETURNING u.byte_length
         )
         SELECT count(*), coalesce(sum(byte_length), 0) FROM removed",
        &[&batch],
    )?;
    Ok((row.try_get(0)?, row.try_get(1)?))
}

pub(crate) fn account_usage(
    tx: &mut Transaction<'_>,
    account: &str,
    exclude_v1_copy: Option<&str>,
) -> Result<(i64, i64, i64)> {
    let usage = tx.query_one(
        "SELECT count(*), coalesce(sum(byte_length), 0),
                coalesce(sum(byte_length) FILTER (WHERE NOT retained), 0)
         FROM (
            SELECT u.byte_length, u.retained
            FROM copies c JOIN units u ON u.copy_id = c.id WHERE c.account_id = $1
            UNION ALL
            SELECT u.byte_length, u.retained
            FROM v1_reservations r JOIN v1_staged_units u ON u.copy_id = r.copy_id
            WHERE r.account_id = $1 AND u.unit IS NOT NULL AND r.copy_id IS DISTINCT FROM $2
         ) AS usage",
        &[&account, &exclude_v1_copy],
    )?;
    Ok((usage.try_get(0)?, usage.try_get(1)?, usage.try_get(2)?))
}

pub(crate) fn charge_staging(
    tx: &mut Transaction<'_>,
    limits: crate::Limits,
    account: &str,
    target: Option<&str>,
    length: i32,
) -> Result<()> {
    let (count, total, staged) = account_usage(tx, account, None)?;
    if count >= MAX_UNITS_PER_ACCOUNT {
        return Err(Error::Capacity("account ciphertext"));
    }
    let restart = tx.query_opt(
        "SELECT s.allowance, coalesce(sum(u.byte_length),0), coalesce(s.successor_id = $2, FALSE)
           FROM v1_restarts s LEFT JOIN v1_staged_units u ON u.copy_id = s.successor_id
                AND NOT u.retained AND u.unit IS NOT NULL
          WHERE s.account_id = $1 AND NOT EXISTS (SELECT 1 FROM v1_restart_cutovers c
              WHERE c.successor_id = s.successor_id AND c.rejection IS NULL)
          GROUP BY s.successor_id
         HAVING count(u.id) > 0 OR s.successor_id = $2 LIMIT 2",
        &[&account, &target],
    )?;
    let (restart, target_is_successor) = if let Some(row) = restart {
        (
            RestartUsage {
                old_retained: row.try_get(0)?,
                successor_staged: row.try_get(1)?,
            },
            row.try_get(2)?,
        )
    } else {
        (RestartUsage::default(), false)
    };
    let size = i64::from(length);
    check_staging(limits, total, staged, size, restart, target_is_successor)?;
    if tx.execute(
        "UPDATE limits SET ciphertext_bytes = ciphertext_bytes + $1
         WHERE id = 1 AND ciphertext_bytes <= $2",
        &[&size, &(MAX_STORE_CIPHERTEXT_BYTES - size)],
    )? != 1
    {
        return Err(Error::Capacity("store ciphertext"));
    }
    Ok(())
}

pub(crate) fn read_verified_unit(
    tx: &mut Transaction<'_>,
    copy: &str,
    unit_id: &str,
    retained: bool,
) -> Result<Option<Vec<u8>>> {
    let unit = tx.query_opt(
        "SELECT digest, CASE WHEN byte_length BETWEEN 1 AND $4 AND length(ciphertext) = byte_length
                                THEN ciphertext END
         FROM units WHERE copy_id = $1 AND id = $2 AND retained = $3",
        &[
            &copy,
            &unit_id.as_bytes(),
            &retained,
            &(MAX_UNIT_BYTES as i32),
        ],
    )?;
    let Some(row) = unit else {
        return Ok(None);
    };
    let expected_digest = read_digest(&row, 0)?;
    let ciphertext: Vec<u8> = row.try_get::<_, Option<_>>(1)?.ok_or(Error::CorruptData)?;
    if digest(&ciphertext) != expected_digest {
        return Err(Error::CorruptData);
    }
    Ok(Some(ciphertext))
}

fn validate_length(info: UnitInfo, ciphertext: &[u8]) -> Result<()> {
    if info.byte_length == 0
        || info.byte_length > MAX_UNIT_BYTES
        || info.byte_length != ciphertext.len()
    {
        return Err(Error::Invalid("ciphertext length"));
    }
    Ok(())
}

fn digest(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}
