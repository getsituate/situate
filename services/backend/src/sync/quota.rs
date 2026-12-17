use postgres::Transaction;

use crate::sync::restart_capacity::{RestartUsage, check_staging};
use crate::{Error, Result};

const MAX_STORE_CIPHERTEXT_BYTES: i64 = 8 * 1024 * 1024 * 1024;

pub(super) fn discard_units(tx: &mut Transaction<'_>, copies: &[String]) -> Result<()> {
    let released = tx
        .query_one(
            "WITH removed AS (
             DELETE FROM encrypted_objects WHERE copy_id = ANY($1)
             RETURNING byte_length, unit IS NOT NULL AS charged
         ) SELECT coalesce(sum(byte_length), 0) FROM removed WHERE charged",
            &[&copies],
        )?
        .try_get(0)?;
    release(tx, released)
}

pub(super) fn release(tx: &mut Transaction<'_>, bytes: i64) -> Result<()> {
    if bytes == 0 {
        return Ok(());
    }
    if tx.execute(
        "UPDATE service_state SET ciphertext_bytes = ciphertext_bytes - $1
         WHERE id = 1 AND ciphertext_bytes >= $1",
        &[&bytes],
    )? != 1
    {
        return Err(Error::CorruptData);
    }
    Ok(())
}

pub(crate) fn account_usage(
    tx: &mut Transaction<'_>,
    account: &str,
    exclude_copy: Option<&str>,
) -> Result<(i64, i64)> {
    let usage = tx.query_one(
        "SELECT coalesce(sum(byte_length), 0),
                coalesce(sum(byte_length) FILTER (WHERE NOT retained), 0)
         FROM workspaces r JOIN encrypted_objects u USING (copy_id)
         WHERE r.account_id = $1 AND u.unit IS NOT NULL AND r.copy_id IS DISTINCT FROM $2",
        &[&account, &exclude_copy],
    )?;
    Ok((usage.try_get(0)?, usage.try_get(1)?))
}

pub(crate) fn charge_staging(
    tx: &mut Transaction<'_>,
    limits: crate::Limits,
    account: &str,
    target: &str,
    length: i32,
) -> Result<()> {
    let (total, staged) = account_usage(tx, account, None)?;
    let restart = tx.query_opt(
        "SELECT s.allowance, coalesce(sum(u.byte_length),0), s.successor_id = $2
           FROM restarts s LEFT JOIN encrypted_objects u ON u.copy_id = s.successor_id
                AND NOT u.retained AND u.unit IS NOT NULL
          WHERE s.account_id = $1 AND s.entry_hash IS NULL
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
        "UPDATE service_state SET ciphertext_bytes = ciphertext_bytes + $1
         WHERE id = 1 AND ciphertext_bytes <= $2",
        &[&size, &(MAX_STORE_CIPHERTEXT_BYTES - size)],
    )? != 1
    {
        return Err(Error::Capacity("store ciphertext"));
    }
    Ok(())
}
