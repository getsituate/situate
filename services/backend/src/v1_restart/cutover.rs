use postgres::Transaction;
use ring::signature::{ED25519, UnparsedPublicKey};
use situate_sync_protocol::{
    PublicationByteBudget, PublicationRoute, ReservationRejection, RestartBinding, RestartReceipt,
    RestartRequest, Scope, Transition,
};

use super::{
    authorize_restart, copy_text, copy_uuid, drop_verifier, published_old, strict_restart_time,
};
use crate::{
    Digest, Error, Result, Session, Store,
    genesis::OrdinaryReservation,
    read_digest,
    units::account_usage,
    v1_publication::{V1PublicationRejection, admit, retain},
    v1_recovery::PublishedCopy,
};

impl Store {
    pub fn commit_v1_restart(
        &mut self,
        session: &Session,
        request: &RestartRequest,
    ) -> Result<RestartReceipt> {
        let RestartRequest::Cutover {
            scope,
            operation,
            old_tip,
            successor,
            verification,
            entry,
        } = request
        else {
            return Err(Error::Invalid("restart cutover request"));
        };
        let namespace = self.namespace;
        let limits = self.limits;
        let mut tx = self.write()?;
        authorize_restart(&mut tx, session, *scope, namespace)?;
        let actor = copy_uuid(&session.device)?;
        let input_digest = request.input_digest(actor).ok_or(Error::CorruptData)?;
        if let Some((digest, receipt)) = cutover_receipt(&mut tx, session, *scope, *operation)? {
            return if digest == input_digest {
                Ok(receipt)
            } else {
                Err(Error::Conflict)
            };
        }
        let old_copy = copy_text(scope.copy);
        let successor_copy = copy_text(*successor);
        let reservation = tx
            .query_opt(
                "SELECT successor_id, old_tip, cancelled FROM v1_restarts
             WHERE old_copy_id = $1 AND account_id = $2 AND caller_id = $3 AND cutover = $4",
                &[
                    &old_copy,
                    &session.account,
                    &session.device,
                    &&operation[..],
                ],
            )?
            .ok_or(Error::Denied)?;
        if reservation.try_get::<_, &str>(0)? != successor_copy
            || read_digest(&reservation, 1)? != *old_tip
        {
            return Err(Error::Conflict);
        }
        let cancelled: bool = reservation.try_get(2)?;
        let proof = tx.query_opt(
            "SELECT first_entry_hash, expires_at, delivered AND verified AND verifier IS NOT NULL
             FROM v1_restart_verifications WHERE successor_id = $1 AND id = $2",
            &[&successor_copy, &&verification[..]],
        )?.ok_or(Error::Denied)?;
        let successor_scope = Scope {
            copy: *successor,
            ..*scope
        };
        let first_hash = entry.hash(&successor_scope);
        if read_digest(&proof, 0)? != first_hash || entry.body().actor != actor {
            return Err(Error::Denied);
        }
        let Transition::Publication { head, .. } = &entry.body().transition else {
            return Err(Error::Invalid("restart publication"));
        };
        let copy = OrdinaryReservation::load(&mut tx, session, successor_scope, namespace)?;
        if copy.is_published(&mut tx)? {
            return Err(Error::CorruptData);
        }
        let mut log = copy.verified_genesis(&mut tx)?;
        let binding = RestartBinding {
            old_copy: scope.copy,
            old_tip: *old_tip,
            cutover_operation: *operation,
        };
        if log.restart() != Some(binding) {
            return Err(Error::CorruptData);
        }
        UnparsedPublicKey::new(&ED25519, log.creator().signing_key)
            .verify(
                &entry.body().signing_bytes(&successor_scope),
                entry.signature(),
            )
            .map_err(|_| Error::Invalid("restart publication signature"))?;
        let proof_expires: i64 = proof.try_get(1)?;
        let deadline = copy.expires_at.min(proof_expires);
        let old = match published_old(&mut tx, *scope) {
            Ok(old) if old.log.tip().1 == *old_tip => Some(old),
            Ok(_) | Err(Error::Denied) => None,
            Err(error) => return Err(error),
        };
        let now = strict_restart_time(&mut tx)?;
        let mut material_deadline = i64::MAX;
        let mut reason = if old.is_none() {
            Some(ReservationRejection::StaleState)
        } else if cancelled || deadline <= now || !proof.try_get::<_, bool>(2)? {
            Some(ReservationRejection::UnusableProof)
        } else {
            admit(
                &mut tx,
                &copy,
                &mut log,
                entry,
                (
                    PublicationRoute::RestartCutover(binding),
                    PublicationByteBudget::new(limits.account_bytes as u64),
                ),
                now,
                &mut material_deadline,
            )?
            .map(publication_rejection)
        };
        if reason.is_none() {
            let (_, total, staged) = account_usage(&mut tx, &session.account, Some(&old_copy))?;
            let head_bytes: i64 = std::iter::once(head.manifest())
                .chain(head.payload())
                .map(|r| r.byte_length() as i64)
                .sum();
            let remaining_staging = staged
                .checked_sub(head_bytes)
                .filter(|bytes| *bytes >= 0)
                .ok_or(Error::CorruptData)?;
            if total > limits.account_bytes || remaining_staging > limits.staging_bytes {
                reason = Some(ReservationRejection::Capacity);
            }
        }
        let now = strict_restart_time(&mut tx)?;
        if reason.is_none() {
            if deadline <= now {
                reason = Some(ReservationRejection::UnusableProof);
            } else if material_deadline <= now {
                reason = Some(ReservationRejection::MissingMaterial);
            }
        }
        let receipt = if let Some(reason) = reason {
            tx.execute(
                "INSERT INTO v1_restart_cutovers (successor_id, old_copy_id, input_digest, rejection)
                 VALUES ($1, $2, $3, $4)",
                &[&successor_copy, &old_copy, &&input_digest[..], &(reason as i16)],
            )?;
            tx.execute(
                "UPDATE v1_restarts SET cancelled = TRUE WHERE successor_id = $1",
                &[&successor_copy],
            )?;
            drop_verifier(&mut tx, &successor_copy)?;
            RestartReceipt::Rejected(reason)
        } else {
            let old = old.ok_or(Error::CorruptData)?;
            retain(&mut tx, &successor_copy, head, now)?;
            tx.execute(
                "INSERT INTO v1_first_publications (copy_id, operation, input_digest, entry) VALUES ($1, $2, $3, $4)",
                &[&successor_copy, &&entry.body().operation[..], &&first_hash[..], &entry.encode()],
            )?;
            tx.execute(
                "INSERT INTO v1_restart_cutovers (successor_id, old_copy_id, input_digest, entry_hash, old_record)
                 VALUES ($1, $2, $3, $4, $5)",
                &[&successor_copy, &old_copy, &&input_digest[..], &&first_hash[..], &old.log.record().encode()],
            )?;
            retire_old(&mut tx, &session.account, &old_copy, &successor_copy, &old)?;
            tx.execute(
                "DELETE FROM v1_deletion_verifications WHERE copy_id = $1",
                &[&old_copy],
            )?;
            drop_verifier(&mut tx, &successor_copy)?;
            RestartReceipt::Committed {
                successor: *successor,
                entry_hash: first_hash,
            }
        };
        tx.commit()?;
        Ok(receipt)
    }
}

fn retire_old(
    tx: &mut Transaction<'_>,
    account: &str,
    old_copy: &str,
    successor: &str,
    old: &PublishedCopy,
) -> Result<()> {
    let roster: Vec<_> = old
        .log
        .roster()
        .iter()
        .map(|member| copy_text(member.device))
        .collect();
    tx.execute(
        "INSERT INTO v1_restart_supersession_members (successor_id, device_id)
         SELECT $1, d.id FROM devices d WHERE d.account_id = $2 AND d.id = ANY($4)
           AND NOT EXISTS (SELECT 1 FROM v1_device_fences f WHERE f.copy_id = $3 AND f.device_id = d.id)",
        &[&successor, &account, &old_copy, &roster],
    )?;
    crate::v1_pairing::invalidate_pairing(tx, Some(old_copy))?;
    tx.execute(
        "DELETE FROM v1_recovery_challenges WHERE copy_id = $1",
        &[&old_copy],
    )?;
    if tx.execute(
        "UPDATE v1_genesis SET attachment = NULL WHERE copy_id = $1 AND attachment IS NOT NULL",
        &[&old_copy],
    )? != 1
    {
        return Err(Error::CorruptData);
    }
    let released: i64 = tx.query_one(
        "WITH discarded AS (DELETE FROM v1_staged_units WHERE copy_id = $1 RETURNING byte_length, unit IS NOT NULL AS charged)
         SELECT coalesce(sum(byte_length) FILTER (WHERE charged),0) FROM discarded", &[&old_copy],
    )?.try_get(0)?;
    if tx.execute("UPDATE limits SET ciphertext_bytes = ciphertext_bytes - $1 WHERE id = 1 AND ciphertext_bytes >= $1", &[&released])? != 1 {
        return Err(Error::CorruptData);
    }
    Ok(())
}

pub(super) fn cutover_receipt(
    tx: &mut Transaction<'_>,
    session: &Session,
    scope: Scope,
    operation: Digest,
) -> Result<Option<(Digest, RestartReceipt)>> {
    tx.query_opt(
        "SELECT c.input_digest, c.rejection, c.successor_id, c.entry_hash, p.input_digest
           FROM v1_restart_cutovers c JOIN v1_restarts s USING (successor_id)
           LEFT JOIN v1_first_publications p ON p.copy_id = c.successor_id AND p.rejection IS NULL
          WHERE c.old_copy_id = $1 AND s.account_id = $2 AND s.caller_id = $3 AND s.cutover = $4
            AND NOT EXISTS (SELECT 1 FROM v1_deleted_copies WHERE copy_id = c.successor_id)",
        &[
            &copy_text(scope.copy),
            &session.account,
            &session.device,
            &&operation[..],
        ],
    )?
    .map(|row| {
        let receipt = if let Some(reason) = row.try_get::<_, Option<i16>>(1)? {
            RestartReceipt::Rejected(match reason {
                0 => ReservationRejection::StaleState,
                1 => ReservationRejection::UnusableProof,
                2 => ReservationRejection::MissingMaterial,
                3 => ReservationRejection::Capacity,
                4 => ReservationRejection::InvalidTransition,
                _ => return Err(Error::CorruptData),
            })
        } else {
            let entry_hash = read_digest(&row, 3)?;
            if entry_hash != read_digest(&row, 4)? {
                return Err(Error::CorruptData);
            }
            RestartReceipt::Committed {
                successor: copy_uuid(row.try_get(2)?)?,
                entry_hash,
            }
        };
        Ok((read_digest(&row, 0)?, receipt))
    })
    .transpose()
}

fn publication_rejection(reason: V1PublicationRejection) -> ReservationRejection {
    match reason {
        V1PublicationRejection::StaleState => ReservationRejection::StaleState,
        V1PublicationRejection::MissingMaterial => ReservationRejection::MissingMaterial,
        V1PublicationRejection::Capacity => ReservationRejection::Capacity,
        V1PublicationRejection::InvalidTransition => ReservationRejection::InvalidTransition,
    }
}
