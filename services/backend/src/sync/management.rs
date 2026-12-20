use postgres::Transaction;
use situate_sync_protocol::{
    CopyManagementAction, CopyManagementReply, CopyManagementRequest, ReservationRejection, Scope,
};

use crate::{
    Digest, Error, Result, Session, Store, V1AccountScope,
    sync::reservations::authorize,
    sync::restart::{copy_text, require_active_copy, strict_restart_time},
};

const MAX_RECEIPTS_PER_DEVICE: i64 = 128;
const UNUSABLE_PROOF: i16 = 1;

impl Store {
    pub fn delete_v1_copy(
        &mut self,
        session: &Session,
        request: CopyManagementRequest,
    ) -> Result<CopyManagementReply> {
        let CopyManagementRequest::Delete {
            scope,
            operation,
            verification,
        } = request
        else {
            return Err(Error::Invalid("copy deletion request"));
        };
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let copy = owned_published_copy(&mut tx, session, scope, namespace)?;
        let action = CopyManagementAction::Delete;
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
        require_active_copy(&mut tx, &copy)?;
        let mut observed = strict_restart_time(&mut tx)?;
        let deadline = tx
            .query_opt(
                "SELECT expires_at FROM deletion_verifications
             WHERE copy_id = $1 AND device_id = $2 AND id = $3 AND delivered AND verified",
                &[&copy, &session.device, &verification.as_slice()],
            )?
            .map(|row| row.try_get::<_, i64>(0))
            .transpose()?;
        if let Some(deadline) = deadline.filter(|deadline| *deadline > observed) {
            let mut deletion = tx.transaction()?;
            tombstone(&mut deletion, &copy)?;
            record(
                &mut deletion,
                session,
                &copy,
                action,
                operation,
                digest,
                None,
            )?;
            observed = strict_restart_time(&mut deletion)?;
            if observed < deadline {
                deletion.commit()?;
                tx.commit()?;
                return Ok(CopyManagementReply::Committed);
            }
            deletion.rollback()?;
            // A savepoint rollback also rolls back the clock write, not the observed expiry.
            tx.execute(
                "UPDATE service_state SET clock_floor = $1 WHERE id = 1",
                &[&observed],
            )?;
        }
        tx.execute(
            "DELETE FROM deletion_verifications WHERE copy_id = $1 AND device_id = $2
               AND id = $3 AND expires_at <= $4",
            &[&copy, &session.device, &verification.as_slice(), &observed],
        )?;
        let mut rejected = tx.transaction()?;
        let recorded =
            require_receipt_capacity(&mut rejected, session, &copy, action).and_then(|()| {
                record(
                    &mut rejected,
                    session,
                    &copy,
                    action,
                    operation,
                    digest,
                    Some(UNUSABLE_PROOF),
                )
            });
        match &recorded {
            Ok(()) => rejected.commit()?,
            Err(_) => rejected.rollback()?,
        }
        tx.commit()?;
        recorded?;
        outcome(Some(UNUSABLE_PROOF))
    }

    pub fn expire_v1_deletion_verifications(&mut self) -> Result<()> {
        let mut tx = self.write()?;
        let now = strict_restart_time(&mut tx)?;
        tx.execute(
            "DELETE FROM deletion_verifications WHERE expires_at <= $1",
            &[&now],
        )?;
        tx.commit()?;
        Ok(())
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
        if let Some((_, reply)) = receipt(&mut tx, session, &copy, action, operation)? {
            return Ok(reply);
        }
        require_active_copy(&mut tx, &copy)?;
        Ok(CopyManagementReply::NotRecorded)
    }
}

fn tombstone(tx: &mut Transaction<'_>, copy: &str) -> Result<()> {
    if tx.execute(
        "UPDATE workspaces SET deleted = TRUE, workspace_name = NULL, recovery_attachment = NULL
             WHERE copy_id = $1 AND NOT deleted AND recovery_attachment IS NOT NULL",
        &[&copy],
    )? != 1
    {
        return Err(Error::CorruptData);
    }
    crate::sync::pairing::invalidate_pairing(tx, Some(copy))?;
    tx.execute(
        "DELETE FROM recovery_challenges WHERE copy_id = $1",
        &[&copy],
    )?;
    tx.execute(
        "DELETE FROM deletion_verifications WHERE copy_id = $1",
        &[&copy],
    )?;
    let mut successors = tx
        .query(
            "UPDATE restarts s SET cancelled = TRUE WHERE old_copy_id = $1
           AND s.entry_hash IS NULL
         RETURNING successor_id",
            &[&copy],
        )?
        .into_iter()
        .map(|row| row.try_get::<_, String>(0))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    tx.execute(
        "UPDATE workspaces SET workspace_name = NULL, recovery_attachment = NULL WHERE copy_id = ANY($1)",
        &[&successors],
    )?;
    tx.execute(
        "UPDATE restart_verifications SET verifier = NULL, attempts_left = 0
         WHERE successor_id = ANY($1)",
        &[&successors],
    )?;
    successors.push(copy.to_owned());
    super::quota::discard_units(tx, &successors)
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
    if !tx
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM workspaces r JOIN workspace_log p USING (copy_id)
           WHERE r.account_id = $1 AND r.copy_id = $2 AND p.counter = 1)",
            &[&session.account, &copy],
        )?
        .try_get::<_, bool>(0)?
    {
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
    super::journal::receipt(tx, copy, &session.device, action_name(action), operation)?
        .map(|(digest, reason)| Ok((digest, outcome(reason)?)))
        .transpose()
}

fn action_name(action: CopyManagementAction) -> &'static str {
    match action {
        CopyManagementAction::Delete => "delete",
    }
}

fn require_receipt_capacity(
    tx: &mut Transaction<'_>,
    session: &Session,
    copy: &str,
    action: CopyManagementAction,
) -> Result<()> {
    let count =
        super::journal::recent_rejections(tx, copy, action_name(action), Some(&session.device))?;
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
    super::journal::save_receipt(
        tx,
        copy,
        &session.device,
        action_name(action),
        operation,
        digest,
        rejection,
    )
}

fn outcome(rejection: Option<i16>) -> Result<CopyManagementReply> {
    Ok(match rejection {
        None => CopyManagementReply::Committed,
        Some(0) => CopyManagementReply::Rejected(ReservationRejection::StaleState),
        Some(UNUSABLE_PROOF) => CopyManagementReply::Rejected(ReservationRejection::UnusableProof),
        Some(4) => CopyManagementReply::Rejected(ReservationRejection::InvalidTransition),
        _ => return Err(Error::CorruptData),
    })
}
