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
    Digest, Error, Result, Session, Store, read_digest,
    sync::genesis::OrdinaryReservation,
    sync::publication::{V1PublicationRejection, admit, retain},
    sync::quota::account_usage,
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
                "SELECT successor_id, old_tip, cancelled FROM restarts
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
             FROM restart_verifications WHERE successor_id = $1 AND id = $2",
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
        let log = copy.verified_genesis(&mut tx)?;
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
                &log,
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
            let (total, staged) = account_usage(&mut tx, &session.account, Some(&old_copy))?;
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
            tx.query_one(
                "UPDATE restarts SET input_digest = $3, rejection = $4, cancelled = TRUE
                 WHERE successor_id = $1 AND old_copy_id = $2 AND input_digest IS NULL RETURNING successor_id",
                &[&successor_copy, &old_copy, &&input_digest[..], &(reason as i16)],
            )?;
            drop_verifier(&mut tx, &successor_copy)?;
            RestartReceipt::Rejected(reason)
        } else {
            let old = old.ok_or(Error::CorruptData)?;
            retain(&mut tx, &successor_copy, head, now)?;
            crate::sync::journal::append(
                &mut tx,
                &successor_copy,
                entry,
                first_hash,
                &entry.encode(),
                None,
            )?;
            tx.query_one(
                "UPDATE restarts SET input_digest = $3, entry_hash = $4
                 WHERE successor_id = $1 AND old_copy_id = $2 AND input_digest IS NULL RETURNING successor_id",
                &[&successor_copy, &old_copy, &&input_digest[..], &&first_hash[..]],
            )?;
            retire_old(&mut tx, &session.account, &old_copy, &successor_copy, &old)?;
            tx.execute(
                "DELETE FROM deletion_verifications WHERE copy_id = $1",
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
    old: &crate::sync::recovery::member::Index,
) -> Result<()> {
    let roster: Vec<_> = old
        .log
        .roster()
        .iter()
        .map(|member| copy_text(member.device))
        .collect();
    if tx.execute(
        "INSERT INTO restart_members (successor_id, device_id)
         SELECT $1, d.id FROM devices d WHERE d.account_id = $2 AND d.id = ANY($3)",
        &[&successor, &account, &roster],
    )? != roster.len() as u64
    {
        return Err(Error::CorruptData);
    }
    crate::sync::pairing::invalidate_pairing(tx, Some(old_copy))?;
    tx.execute(
        "DELETE FROM recovery_challenges WHERE copy_id = $1",
        &[&old_copy],
    )?;
    if tx.execute(
        "UPDATE workspaces SET recovery_attachment = NULL WHERE copy_id = $1 AND recovery_attachment IS NOT NULL",
        &[&old_copy],
    )? != 1
    {
        return Err(Error::CorruptData);
    }
    crate::sync::quota::discard_units(tx, &[old_copy.to_owned()])
}

pub(super) fn cutover_receipt(
    tx: &mut Transaction<'_>,
    session: &Session,
    scope: Scope,
    operation: Digest,
) -> Result<Option<(Digest, RestartReceipt)>> {
    tx.query_opt(
        "SELECT s.input_digest, s.rejection, s.successor_id, s.entry_hash, p.entry_hash
           FROM restarts s JOIN workspaces w ON w.copy_id = s.successor_id
           LEFT JOIN workspace_log p ON p.copy_id = s.successor_id AND p.counter = 1
          WHERE s.old_copy_id = $1 AND s.account_id = $2 AND s.caller_id = $3 AND s.cutover = $4
            AND s.input_digest IS NOT NULL AND NOT w.deleted",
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
