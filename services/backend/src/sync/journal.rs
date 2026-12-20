use postgres::Transaction;
use situate_sync_protocol::{SignedEntry, Transition};

use super::restart::copy_text;
use crate::{Digest, Error, Result, read_digest};

pub(super) fn append(
    tx: &mut Transaction<'_>,
    copy: &str,
    entry: &SignedEntry,
    hash: Digest,
    encoded: &[u8],
    record: Option<&[u8]>,
) -> Result<()> {
    let body = entry.body();
    let (kind, attempt, challenge) = match &body.transition {
        Transition::Genesis { .. } => ("genesis", None, None),
        Transition::Publication { .. } => ("publish", None, None),
        Transition::RecoveryReplacement { .. } => ("replace", None, None),
        Transition::PairingAdmission { approval, .. } => {
            ("pair", Some(approval.context().attempt), None)
        }
        Transition::RecoveryAdmission { challenge, .. } => ("recover", None, Some(challenge.id)),
    };
    let counter = i64::try_from(body.counter()).map_err(|_| Error::CorruptData)?;
    tx.execute(
        "INSERT INTO workspace_log
            (copy_id, counter, kind, device_id, operation, entry_hash, entry, record, attempt_id, challenge_id)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
        &[&copy, &counter, &kind, &copy_text(body.actor), &body.operation.as_slice(), &hash.as_slice(),
          &encoded, &record, &attempt.as_ref().map(Digest::as_slice), &challenge.as_ref().map(Digest::as_slice)],
    )?;
    Ok(())
}

/// The admission window moves with the durable service clock. The receipts
/// themselves remain available for exact retries after the window closes.
pub(super) fn recent_rejections(
    tx: &mut Transaction<'_>,
    copy: &str,
    action: &str,
    device: Option<&str>,
) -> Result<i64> {
    Ok(tx
        .query_one(
            "SELECT count(*) FROM operation_receipts
         WHERE copy_id = $1 AND action = $2 AND rejection IS NOT NULL
           AND recorded_at > (SELECT clock_floor - 3600 FROM service_state WHERE id = 1)
           AND ($3::text IS NULL OR device_id = $3)",
            &[&copy, &action, &device],
        )?
        .try_get(0)?)
}

pub(super) fn save_receipt(
    tx: &mut Transaction<'_>,
    copy: &str,
    device: &str,
    action: &str,
    operation: Digest,
    digest: Digest,
    rejection: Option<i16>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO operation_receipts (copy_id, device_id, action, operation, input_digest, rejection, recorded_at)
         VALUES ($1,$2,$3,$4,$5,$6,(SELECT clock_floor FROM service_state WHERE id = 1))",
        &[&copy, &device, &action, &operation.as_slice(), &digest.as_slice(), &rejection],
    )?;
    Ok(())
}

pub(super) fn receipt(
    tx: &mut Transaction<'_>,
    copy: &str,
    device: &str,
    action: &str,
    operation: Digest,
) -> Result<Option<(Digest, Option<i16>)>> {
    // Callers verify the signed state and current access before consulting this index.
    let rows = tx.query(
        "SELECT entry_hash, NULL::smallint FROM workspace_log
         WHERE copy_id = $1 AND device_id = $2 AND kind = $3 AND operation = $4
         UNION ALL
         SELECT input_digest, rejection FROM operation_receipts
         WHERE copy_id = $1 AND device_id = $2 AND operation = $4
           AND (action = $3 OR ($3 = 'publish' AND action = 'first_publish'))",
        &[&copy, &device, &action, &operation.as_slice()],
    )?;
    match rows.as_slice() {
        [] => Ok(None),
        [row] => Ok(Some((read_digest(row, 0)?, row.try_get(1)?))),
        _ => Err(Error::CorruptData),
    }
}
