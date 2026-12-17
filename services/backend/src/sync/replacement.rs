use postgres::Transaction;
use situate_sync_protocol::{
    EntryReceipt, Error as ProtocolError, OperationBinding, RecoveryReplacementContext,
    RecoveryReplacementRequest, ReservationRejection, SessionIdentity, Transition, UuidV4,
};

use crate::{
    Digest, Error, Result, Session, Store, sync::genesis::OrdinaryReservation,
    sync::pairing::invalidate_pairing, sync::recovery::member,
    sync::restart::invalidate_for_changed_tip,
};

const INVALID: &str = "v1 recovery replacement";
const MAX_STALE_RECEIPTS_PER_COPY: i64 = 8_254;

impl Store {
    pub fn replace_v1_recovery(
        &mut self,
        session: &Session,
        request: &RecoveryReplacementRequest,
    ) -> Result<EntryReceipt> {
        let scope = request.scope();
        let namespace = self.namespace;
        let (entry, attachment) = request.submission().ok_or(Error::Invalid(INVALID))?;
        let actor: UuidV4 = session.device.parse().map_err(|_| Error::CorruptData)?;
        if actor != entry.body().actor {
            return Err(Error::Denied);
        }
        let mut tx = self.write()?;
        let copy = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        let published = member::authorized(&mut tx, &copy, session)?;
        let operation = request.operation();
        let digest = entry.hash(&scope);
        if let Some((saved, outcome)) =
            receipt(&mut tx, &copy, &published, &session.device, operation)?
        {
            return if digest == saved {
                Ok(outcome)
            } else {
                Err(Error::Conflict)
            };
        }
        let Transition::RecoveryReplacement { previous, .. } = entry.body().transition else {
            return Err(Error::Invalid(INVALID));
        };
        let stale = published.log.tip().1 != previous;
        if stale {
            super::reservations::observe_time(&mut tx)?;
            let count = super::journal::recent_rejections(&mut tx, &copy.copy, "replace", None)?;
            if count >= MAX_STALE_RECEIPTS_PER_COPY {
                return Err(Error::Capacity("v1 replacement receipts"));
            }
            published.verify_at(&mut tx, &copy, entry, Some(attachment.record), INVALID)?;
            super::journal::save_receipt(
                &mut tx,
                &copy.copy,
                &session.device,
                "replace",
                operation,
                digest,
                Some(0),
            )?;
        } else {
            published.require_following_slot()?;
            let encoded = entry.encode();
            let descriptor = attachment.record.encode();
            published
                .log
                .verify_recovery_replacement(
                    entry,
                    attachment,
                    RecoveryReplacementContext {
                        caller: SessionIdentity {
                            account: scope.account,
                            device: actor,
                        },
                        operation: OperationBinding::Unused,
                        copy_current: true,
                        cut_open: false,
                    },
                )
                .map_err(|error| match error {
                    ProtocolError::LogCapacityExceeded => Error::Capacity("v1 following log"),
                    _ => Error::Invalid(INVALID),
                })?;
            if tx.execute(
                "UPDATE workspaces SET recovery_attachment = $2 WHERE copy_id = $1 AND recovery_attachment IS NOT NULL",
                &[&copy.copy, &attachment.encode()],
            )? != 1
            {
                return Err(Error::CorruptData);
            }
            invalidate_for_changed_tip(&mut tx, &copy.copy)?;
            invalidate_pairing(&mut tx, Some(&copy.copy))?;
            tx.execute(
                "DELETE FROM recovery_challenges WHERE copy_id = $1",
                &[&copy.copy],
            )?;
            super::journal::append(
                &mut tx,
                &copy.copy,
                entry,
                digest,
                &encoded,
                Some(&descriptor),
            )?;
        }
        tx.commit()?;
        Ok(outcome(digest, !stale))
    }

    pub fn v1_recovery_replacement_receipt(
        &mut self,
        session: &Session,
        request: &RecoveryReplacementRequest,
    ) -> Result<EntryReceipt> {
        if request.submission().is_some() {
            return Err(Error::Invalid(INVALID));
        }
        let namespace = self.namespace;
        let mut tx = self.read()?;
        let copy = OrdinaryReservation::load_scoped(&mut tx, session, request.scope(), namespace)?;
        let published = member::authorized(&mut tx, &copy, session)?;
        Ok(receipt(
            &mut tx,
            &copy,
            &published,
            &session.device,
            request.operation(),
        )?
        .map_or(EntryReceipt::NotRecorded, |(_, outcome)| outcome))
    }
}

fn receipt(
    tx: &mut Transaction<'_>,
    copy: &OrdinaryReservation,
    published: &member::Index,
    actor: &str,
    operation: Digest,
) -> Result<Option<(Digest, EntryReceipt)>> {
    let Some((digest, reason)) =
        super::journal::receipt(tx, &copy.copy, actor, "replace", operation)?
    else {
        return Ok(None);
    };
    if reason.is_none() {
        let entry = published.checked_entry(tx, copy, digest)?;
        if !matches!(
            entry.body().transition,
            Transition::RecoveryReplacement { .. }
        ) || entry.body().operation != operation
            || super::restart::copy_text(entry.body().actor) != actor
        {
            return Err(Error::CorruptData);
        }
    }
    Ok(Some((digest, outcome(digest, reason.is_none()))))
}

fn outcome(digest: Digest, committed: bool) -> EntryReceipt {
    if committed {
        EntryReceipt::Committed { entry_hash: digest }
    } else {
        EntryReceipt::Rejected(ReservationRejection::StaleState)
    }
}
