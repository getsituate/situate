mod cutover;

use std::num::NonZeroU64;

use postgres::Transaction;
use situate_sync_protocol::{
    ReservationRejection, RestartAction, RestartBinding, RestartReceipt, RestartRequest, Scope,
    UuidV4,
};

use crate::{
    Digest, Error, Result, Session, Store, read_digest,
    sync::allocate_copy_id,
    sync::genesis::OrdinaryReservation,
    sync::recovery::member,
    sync::reservations::{V1AccountScope, authorize},
};

const LIFETIME_SECONDS: i64 = 24 * 60 * 60;
const MAX_BINDINGS: i64 = 8192;
pub(crate) const MAX_ALLOWANCE: i64 = 1_000_000_000;

pub(crate) fn copy_text(id: UuidV4) -> String {
    uuid::Uuid::from_bytes(*id.as_bytes()).to_string()
}

fn copy_uuid(value: &str) -> Result<UuidV4> {
    value.parse().map_err(|_| Error::CorruptData)
}

impl Store {
    pub fn reserve_v1_restart(
        &mut self,
        session: &Session,
        scope: Scope,
        operation: Digest,
        old_tip: Digest,
        cutover: Digest,
    ) -> Result<RestartReceipt> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        authorize_restart(&mut tx, session, scope, namespace)?;
        let actor = copy_uuid(&session.device)?;
        let input = RestartRequest::Reserve {
            scope,
            operation,
            old_tip,
            cutover,
        };
        let input_digest = input.input_digest(actor).ok_or(Error::CorruptData)?;
        let old_copy = copy_text(scope.copy);
        if let Some((digest, receipt)) = reservation_receipt(&mut tx, session, scope, operation)? {
            return if digest == input_digest {
                Ok(receipt)
            } else {
                Err(Error::Conflict)
            };
        }
        let tip = published_old(&mut tx, scope)?.log.tip().1;
        if tx
            .query_opt(
                "SELECT 1 FROM restarts WHERE account_id = $1 AND cutover = $2",
                &[&session.account, &&cutover[..]],
            )?
            .is_some()
        {
            return Err(Error::Conflict);
        }
        let now = strict_restart_time(&mut tx)?;
        let bindings: i64 = tx
            .query_one(
                "SELECT
            (SELECT count(*) FROM workspaces WHERE account_id = $1) +
            (SELECT count(*) FROM operation_receipts x JOIN workspaces r USING (copy_id)
             WHERE r.account_id = $1 AND x.action = 'restart')",
                &[&session.account],
            )?
            .try_get(0)?;
        if bindings >= MAX_BINDINGS {
            tx.commit()?;
            return Err(Error::Capacity("restart bindings"));
        }
        if tip != old_tip {
            super::journal::save_receipt(
                &mut tx,
                &old_copy,
                &session.device,
                "restart",
                operation,
                input_digest,
                Some(0),
            )?;
            tx.commit()?;
            return Ok(RestartReceipt::Rejected(ReservationRejection::StaleState));
        }
        if tx.query_opt(
                "SELECT 1 FROM restarts s JOIN workspaces r ON r.copy_id = s.successor_id
                 WHERE s.account_id = $1 AND ((NOT s.cancelled AND r.reservation_expires_at > $2)
                    OR EXISTS (SELECT 1 FROM encrypted_objects u WHERE u.copy_id = r.copy_id AND u.unit IS NOT NULL))
                    AND s.entry_hash IS NULL",
                &[&session.account, &now],
            )?.is_some()
        {
            tx.commit()?;
            return Err(Error::Capacity("restart reservations"));
        }
        let allowance: i64 = tx
            .query_one(
                "SELECT least(coalesce(sum(byte_length),0), $2) FROM encrypted_objects
              WHERE copy_id = $1 AND retained AND unit IS NOT NULL",
                &[&old_copy, &MAX_ALLOWANCE],
            )?
            .try_get(0)?;
        let mut internal_id: Digest = [0; 32];
        getrandom::fill(&mut internal_id).map_err(|_| Error::RandomUnavailable)?;
        let successor = allocate_copy_id(&mut tx)?.to_string();
        let expires = now
            .checked_add(LIFETIME_SECONDS)
            .ok_or(Error::InvalidClock)?;
        tx.execute(
            "INSERT INTO workspaces (copy_id, account_id, creator_id, creation_id, reservation_expires_at, workspace_name)
             SELECT $1, $2, $3, $4, $5, workspace_name FROM workspaces WHERE copy_id = $6",
            &[
                &successor,
                &session.account,
                &session.device,
                &&internal_id[..],
                &expires,
                &old_copy,
            ],
        )?;
        tx.execute(
            "INSERT INTO restarts (successor_id, old_copy_id, account_id, caller_id, reservation_operation, old_tip, cutover, allowance)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[&successor, &old_copy, &session.account, &session.device, &&operation[..], &&old_tip[..], &&cutover[..], &allowance],
        )?;
        tx.commit()?;
        reserved(copy_uuid(&successor)?, expires)
    }

    pub fn v1_restart_receipt(
        &mut self,
        session: &Session,
        scope: Scope,
        action: RestartAction,
        operation: Digest,
    ) -> Result<RestartReceipt> {
        let namespace = self.namespace;
        let mut tx = self.read()?;
        authorize_restart(&mut tx, session, scope, namespace)?;
        let receipt = match action {
            RestartAction::Reserve => reservation_receipt(&mut tx, session, scope, operation)?,
            RestartAction::Cutover => cutover::cutover_receipt(&mut tx, session, scope, operation)?,
        };
        if let Some((_, receipt)) = receipt {
            return Ok(receipt);
        }
        published_old(&mut tx, scope)?;
        Ok(RestartReceipt::NotRecorded)
    }

    pub fn cancel_v1_restart(
        &mut self,
        session: &Session,
        scope: Scope,
        binding: RestartBinding,
        successor: UuidV4,
    ) -> Result<()> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        authorize_restart(&mut tx, session, scope, namespace)?;
        if binding.old_copy != scope.copy
            || tx.execute(
                "UPDATE restarts SET cancelled = TRUE
             WHERE old_copy_id = $1 AND old_tip = $2 AND cutover = $3 AND successor_id = $4
               AND account_id = $5 AND caller_id = $6
               AND entry_hash IS NULL",
                &[
                    &copy_text(scope.copy),
                    &&binding.old_tip[..],
                    &&binding.cutover_operation[..],
                    &copy_text(successor),
                    &session.account,
                    &session.device,
                ],
            )? != 1
        {
            return Err(Error::Denied);
        }
        drop_verifier(&mut tx, &copy_text(successor))?;
        tx.commit()?;
        Ok(())
    }
}

pub(crate) fn authorize_restart(
    tx: &mut Transaction<'_>,
    session: &Session,
    scope: Scope,
    namespace: Digest,
) -> Result<()> {
    authorize(
        tx,
        session,
        V1AccountScope {
            service: scope.service,
            account: *scope.account.as_bytes(),
        },
        namespace,
    )?;
    if tx
        .query_opt(
            "SELECT 1 FROM workspaces WHERE copy_id = $1 AND account_id = $2
               AND NOT deleted",
            &[&copy_text(scope.copy), &session.account],
        )?
        .is_none()
    {
        return Err(Error::Denied);
    }
    Ok(())
}

pub(crate) fn current_tip(tx: &mut Transaction<'_>, scope: Scope, tip: Digest) -> Result<bool> {
    match published_old(tx, scope) {
        Ok(published) => Ok(published.log.tip().1 == tip),
        Err(Error::Denied) => Ok(false),
        Err(error) => Err(error),
    }
}

fn published_old(tx: &mut Transaction<'_>, scope: Scope) -> Result<std::sync::Arc<member::Index>> {
    let published =
        OrdinaryReservation::published_for_cleanup(tx, scope.service, &copy_text(scope.copy))?;
    if published.log.scope() != &scope {
        return Err(Error::CorruptData);
    }
    Ok(published)
}

pub(crate) fn strict_restart_time(tx: &mut Transaction<'_>) -> Result<i64> {
    let floors = tx.query_one(
        "SELECT clock_floor, auth_floor FROM service_state WHERE id = 1 FOR UPDATE",
        &[],
    )?;
    let now: i64 = tx
        .query_one(
            "SELECT floor(extract(epoch FROM clock_timestamp()))::bigint",
            &[],
        )?
        .try_get(0)?;
    if now < floors.try_get::<_, i64>(0)? || now < floors.try_get::<_, i64>(1)? {
        return Err(Error::InvalidClock);
    }
    tx.execute(
        "UPDATE service_state SET clock_floor = $1 WHERE id = 1",
        &[&now],
    )?;
    Ok(now)
}

pub(crate) fn require_active_copy(tx: &mut Transaction<'_>, copy: &str) -> Result<()> {
    if tx
        .query_opt(
            "SELECT 1 FROM workspaces WHERE copy_id = $1 AND deleted
             UNION ALL SELECT 1 FROM restarts WHERE old_copy_id = $1 AND entry_hash IS NOT NULL
             UNION ALL SELECT 1 FROM restarts s JOIN workspaces d ON d.copy_id = s.old_copy_id
                       WHERE s.successor_id = $1 AND s.cancelled AND d.deleted
                       LIMIT 1",
            &[&copy],
        )?
        .is_some()
    {
        return Err(Error::Denied);
    }
    Ok(())
}

fn reserved(successor: UuidV4, expires: i64) -> Result<RestartReceipt> {
    let expires = u64::try_from(expires)
        .ok()
        .and_then(NonZeroU64::new)
        .ok_or(Error::CorruptData)?;
    Ok(RestartReceipt::Reserved { successor, expires })
}

fn reservation_receipt(
    tx: &mut Transaction<'_>,
    session: &Session,
    scope: Scope,
    operation: Digest,
) -> Result<Option<(Digest, RestartReceipt)>> {
    let copy = copy_text(scope.copy);
    let actor = copy_uuid(&session.device)?;
    let rejected = super::journal::receipt(tx, &copy, &session.device, "restart", operation)?;
    if let Some(row) = tx.query_opt(
        "SELECT s.successor_id, r.reservation_expires_at, s.old_tip, s.cutover FROM restarts s
         JOIN workspaces r ON r.copy_id = s.successor_id
         WHERE s.old_copy_id = $1 AND s.caller_id = $2 AND s.reservation_operation = $3",
        &[&copy, &session.device, &&operation[..]],
    )? {
        if rejected.is_some() {
            return Err(Error::CorruptData);
        }
        let input = RestartRequest::Reserve {
            scope,
            operation,
            old_tip: read_digest(&row, 2)?,
            cutover: read_digest(&row, 3)?,
        };
        return Ok(Some((
            input.input_digest(actor).ok_or(Error::CorruptData)?,
            reserved(copy_uuid(row.try_get(0)?)?, row.try_get(1)?)?,
        )));
    }
    Ok(rejected.map(|(digest, _)| {
        (
            digest,
            RestartReceipt::Rejected(ReservationRejection::StaleState),
        )
    }))
}

pub(crate) fn invalidate_for_changed_tip(tx: &mut Transaction<'_>, old_copy: &str) -> Result<()> {
    if let Some(row) = tx.query_opt(
        "UPDATE restarts SET cancelled = TRUE WHERE old_copy_id = $1 AND NOT cancelled
           AND successor_id IN (SELECT copy_id FROM workspaces WHERE reservation_expires_at >
               (SELECT clock_floor FROM service_state WHERE id = 1))
           AND entry_hash IS NULL
           RETURNING successor_id",
        &[&old_copy],
    )? {
        drop_verifier(tx, row.try_get(0)?)?;
    }
    Ok(())
}

pub(crate) fn drop_verifier(tx: &mut Transaction<'_>, successor: &str) -> Result<()> {
    tx.execute(
        "UPDATE restart_verifications SET verifier = NULL, attempts_left = 0
        WHERE successor_id = $1 AND verifier IS NOT NULL",
        &[&successor],
    )?;
    Ok(())
}
