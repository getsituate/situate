mod cutover;

use std::num::NonZeroU64;

use postgres::Transaction;
use situate_sync_protocol::{
    ReservationRejection, RestartAction, RestartBinding, RestartReceipt, RestartRequest, Scope,
    UuidV4,
};

use crate::{
    Digest, Error, Result, Session, Store, allocate_copy_id,
    genesis::OrdinaryReservation,
    read_digest,
    reservations::{V1AccountScope, authorize},
    v1_recovery::PublishedCopy,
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
                "SELECT 1 FROM v1_restarts WHERE account_id = $1 AND cutover = $2",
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
            (SELECT count(*) FROM v1_reservations WHERE account_id = $1) +
            (SELECT count(*) FROM v1_restart_reservation_rejections x JOIN v1_reservations r
                 ON r.copy_id = x.old_copy_id WHERE r.account_id = $1)",
                &[&session.account],
            )?
            .try_get(0)?;
        if bindings >= MAX_BINDINGS {
            tx.commit()?;
            return Err(Error::Capacity("restart bindings"));
        }
        if tip != old_tip {
            tx.execute(
                "INSERT INTO v1_restart_reservation_rejections VALUES ($1, $2, $3, $4)",
                &[
                    &old_copy,
                    &session.device,
                    &&operation[..],
                    &&input_digest[..],
                ],
            )?;
            tx.commit()?;
            return Ok(RestartReceipt::Rejected(ReservationRejection::StaleState));
        }
        if tx.query_opt(
                "SELECT 1 FROM v1_restarts s JOIN v1_reservations r ON r.copy_id = s.successor_id
                 WHERE s.account_id = $1 AND ((NOT s.cancelled AND r.expires_at > $2)
                    OR EXISTS (SELECT 1 FROM v1_staged_units u WHERE u.copy_id = r.copy_id AND u.unit IS NOT NULL))
                    AND NOT EXISTS (SELECT 1 FROM v1_restart_cutovers c WHERE c.successor_id = r.copy_id AND c.rejection IS NULL)",
                &[&session.account, &now],
            )?.is_some()
        {
            tx.commit()?;
            return Err(Error::Capacity("restart reservations"));
        }
        let allowance: i64 = tx
            .query_one(
                "SELECT least(coalesce(sum(byte_length),0), $2) FROM v1_staged_units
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
            "INSERT INTO v1_reservations (copy_id, account_id, creator_id, creation_id, expires_at)
             VALUES ($1, $2, $3, $4, $5)",
            &[
                &successor,
                &session.account,
                &session.device,
                &&internal_id[..],
                &expires,
            ],
        )?;
        tx.execute(
            "INSERT INTO v1_workspace_names (copy_id, name)
             SELECT $1, name FROM v1_workspace_names WHERE copy_id = $2",
            &[&successor, &old_copy],
        )?;
        tx.execute(
            "INSERT INTO v1_restarts (successor_id, old_copy_id, account_id, caller_id, reservation_operation, old_tip, cutover, allowance)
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
                "UPDATE v1_restarts SET cancelled = TRUE
             WHERE old_copy_id = $1 AND old_tip = $2 AND cutover = $3 AND successor_id = $4
               AND account_id = $5 AND caller_id = $6
               AND NOT EXISTS (SELECT 1 FROM v1_restart_cutovers c WHERE c.successor_id = $4 AND c.rejection IS NULL)",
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
            "SELECT 1 FROM v1_reservations WHERE copy_id = $1 AND account_id = $2
               AND NOT EXISTS (SELECT 1 FROM v1_deleted_copies WHERE copy_id = $1)",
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

fn published_old(tx: &mut Transaction<'_>, scope: Scope) -> Result<PublishedCopy> {
    let published =
        OrdinaryReservation::published_for_cleanup(tx, scope.service, &copy_text(scope.copy))?;
    if published.log.scope() != &scope {
        return Err(Error::CorruptData);
    }
    Ok(published)
}

pub(crate) fn strict_restart_time(tx: &mut Transaction<'_>) -> Result<i64> {
    let floors = tx.query_one(
        "SELECT d.clock_floor, a.floor FROM v1_deployment d CROSS JOIN auth_clock a
         WHERE d.id = 1 AND a.id = 1 FOR UPDATE OF d",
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
        "UPDATE v1_deployment SET clock_floor = $1 WHERE id = 1",
        &[&now],
    )?;
    Ok(now)
}

pub(crate) fn require_active_copy(tx: &mut Transaction<'_>, copy: &str) -> Result<()> {
    if tx
        .query_opt(
            "SELECT 1 FROM v1_deleted_copies WHERE copy_id = $1
             UNION ALL SELECT 1 FROM v1_restart_cutovers WHERE old_copy_id = $1 AND rejection IS NULL
             UNION ALL SELECT 1 FROM v1_restarts s JOIN v1_deleted_copies d ON d.copy_id = s.old_copy_id
                       WHERE s.successor_id = $1 AND s.cancelled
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
    if let Some(row) = tx.query_opt(
        "SELECT s.successor_id, r.expires_at, s.old_tip, s.cutover FROM v1_restarts s
         JOIN v1_reservations r ON r.copy_id = s.successor_id
         WHERE s.old_copy_id = $1 AND s.caller_id = $2 AND s.reservation_operation = $3",
        &[&copy, &session.device, &&operation[..]],
    )? {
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
    tx.query_opt(
        "SELECT input_digest FROM v1_restart_reservation_rejections
        WHERE old_copy_id = $1 AND caller_id = $2 AND operation = $3",
        &[&copy, &session.device, &&operation[..]],
    )?
    .map(|row| {
        Ok((
            read_digest(&row, 0)?,
            RestartReceipt::Rejected(ReservationRejection::StaleState),
        ))
    })
    .transpose()
}

pub(crate) fn invalidate_for_changed_tip(tx: &mut Transaction<'_>, old_copy: &str) -> Result<()> {
    if let Some(row) = tx.query_opt(
        "UPDATE v1_restarts SET cancelled = TRUE WHERE old_copy_id = $1 AND NOT cancelled
           AND successor_id IN (SELECT copy_id FROM v1_reservations WHERE expires_at >
               (SELECT clock_floor FROM v1_deployment WHERE id = 1))
           AND NOT EXISTS (SELECT 1 FROM v1_restart_cutovers c WHERE c.successor_id = v1_restarts.successor_id AND c.rejection IS NULL)
           RETURNING successor_id",
        &[&old_copy],
    )? {
        drop_verifier(tx, row.try_get(0)?)?;
    }
    Ok(())
}

pub(crate) fn drop_verifier(tx: &mut Transaction<'_>, successor: &str) -> Result<()> {
    tx.execute(
        "UPDATE v1_restart_verifications SET verifier = NULL, attempts_left = 0
        WHERE successor_id = $1 AND verifier IS NOT NULL",
        &[&successor],
    )?;
    Ok(())
}
