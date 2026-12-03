use postgres::Transaction;
use situate_sync_protocol::{
    CopyManagementAction, CopyManagementReply, CopyManagementRequest, ReservationRejection, Scope,
};

use crate::{
    Digest, Error, Result, Session, Store, V1AccountScope,
    genesis::OrdinaryReservation,
    read_digest,
    reservations::authorize,
    v1_restart::{copy_text, require_not_superseded},
};

const MAX_RECEIPTS_PER_DEVICE: i64 = 128;

impl Store {
    pub fn fence_v1_device(
        &mut self,
        session: &Session,
        request: CopyManagementRequest,
    ) -> Result<CopyManagementReply> {
        let CopyManagementRequest::Fence {
            scope,
            operation,
            target,
        } = request
        else {
            return Err(Error::Invalid("device fence request"));
        };
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let copy = owned_published_copy(&mut tx, session, scope, namespace)?;
        require_not_superseded(&mut tx, &copy)?;
        let action = CopyManagementAction::Fence;
        let digest = request
            .input_digest(session.device.parse().map_err(|_| Error::CorruptData)?)
            .ok_or(Error::CorruptData)?;
        if let Some((existing, reply)) = receipt(&mut tx, session, &copy, action, operation)? {
            return if existing == digest {
                Ok(reply)
            } else {
                Err(Error::Conflict)
            };
        }
        require_receipt_capacity(&mut tx, session, &copy, action)?;
        let published = OrdinaryReservation::published_for_cleanup(&mut tx, namespace, &copy)?;
        let rejection = if published
            .log
            .roster()
            .iter()
            .any(|device| device.device == target)
        {
            let target = copy_text(target);
            tx.execute(
                "INSERT INTO v1_device_fences (copy_id, device_id) VALUES ($1,$2) ON CONFLICT DO NOTHING",
                &[&copy, &target],
            )?;
            tx.execute(
                "DELETE FROM v1_recovery_challenges WHERE copy_id = $1 AND device_id = $2",
                &[&copy, &target],
            )?;
            tx.execute(
                "WITH ended AS (UPDATE v1_pairing_attempts SET context = NULL
                       WHERE copy_id = $1 AND context IS NOT NULL AND $2 IN (requester, approver)
                       RETURNING copy_id, id)
                 DELETE FROM v1_pairing_phases p USING ended e
                   WHERE (p.copy_id, p.attempt_id) = (e.copy_id, e.id)",
                &[&copy, &target],
            )?;
            None
        } else {
            Some(4_i16)
        };
        record(
            &mut tx, session, &copy, action, operation, digest, rejection,
        )?;
        tx.commit()?;
        outcome(rejection)
    }

    pub fn v1_management_receipt(
        &mut self,
        session: &Session,
        scope: Scope,
        action: CopyManagementAction,
        operation: Digest,
    ) -> Result<CopyManagementReply> {
        let namespace = self.namespace;
        let mut tx = self.read()?;
        let copy = owned_published_copy(&mut tx, session, scope, namespace)?;
        require_not_superseded(&mut tx, &copy)?;
        Ok(receipt(&mut tx, session, &copy, action, operation)?
            .map_or(CopyManagementReply::NotRecorded, |(_, reply)| reply))
    }
}

pub(crate) fn owned_published_copy(
    tx: &mut Transaction<'_>,
    session: &Session,
    scope: Scope,
    namespace: Digest,
) -> Result<String> {
    authorize(
        tx,
        session,
        V1AccountScope {
            service: scope.service,
            account: *scope.account.as_bytes(),
        },
        namespace,
    )?;
    let copy = copy_text(scope.copy);
    if !tx.query_one(
        "SELECT EXISTS (SELECT 1 FROM v1_reservations r JOIN v1_first_publications p USING (copy_id)
           WHERE r.account_id = $1 AND r.copy_id = $2 AND p.rejection IS NULL)",
        &[&session.account, &copy],
    )?.try_get::<_, bool>(0)? {
        return Err(Error::Denied);
    }
    Ok(copy)
}

fn receipt(
    tx: &mut Transaction<'_>,
    session: &Session,
    copy: &str,
    action: CopyManagementAction,
    operation: Digest,
) -> Result<Option<(Digest, CopyManagementReply)>> {
    tx.query_opt(
        "SELECT input_digest, rejection FROM v1_management_receipts
         WHERE copy_id = $1 AND device_id = $2 AND action = $3 AND operation = $4",
        &[
            &copy,
            &session.device,
            &(action as i16),
            &operation.as_slice(),
        ],
    )?
    .map(|row| Ok((read_digest(&row, 0)?, outcome(row.try_get(1)?)?)))
    .transpose()
}

fn require_receipt_capacity(
    tx: &mut Transaction<'_>,
    session: &Session,
    copy: &str,
    action: CopyManagementAction,
) -> Result<()> {
    let count: i64 = tx.query_one(
        "SELECT count(*) FROM v1_management_receipts WHERE copy_id = $1 AND device_id = $2 AND action = $3",
        &[&copy, &session.device, &(action as i16)],
    )?.try_get(0)?;
    if count >= MAX_RECEIPTS_PER_DEVICE {
        return Err(Error::Capacity("copy management receipts"));
    }
    Ok(())
}

fn record(
    tx: &mut Transaction<'_>,
    session: &Session,
    copy: &str,
    action: CopyManagementAction,
    operation: Digest,
    digest: Digest,
    rejection: Option<i16>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO v1_management_receipts (copy_id, device_id, action, operation, input_digest, rejection)
         VALUES ($1,$2,$3,$4,$5,$6)",
        &[&copy, &session.device, &(action as i16), &operation.as_slice(), &digest.as_slice(), &rejection],
    )?;
    Ok(())
}

fn outcome(rejection: Option<i16>) -> Result<CopyManagementReply> {
    Ok(match rejection {
        None => CopyManagementReply::Committed,
        Some(0) => CopyManagementReply::Rejected(ReservationRejection::StaleState),
        Some(1) => CopyManagementReply::Rejected(ReservationRejection::UnusableProof),
        Some(4) => CopyManagementReply::Rejected(ReservationRejection::InvalidTransition),
        _ => return Err(Error::CorruptData),
    })
}
