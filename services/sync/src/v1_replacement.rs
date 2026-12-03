use postgres::Transaction;
use situate_sync_protocol::{
    EntryReceipt, Error as ProtocolError, OperationBinding, RecoveryReplacementContext,
    RecoveryReplacementRequest, ReservationRejection, SessionIdentity, Transition, UuidV4,
};

use crate::{
    Digest, Error, Result, Session, Store,
    genesis::OrdinaryReservation,
    read_digest,
    v1_pairing::invalidate_pairing,
    v1_recovery::{MAX_FOLLOWING_LOG_BYTES, PublishedCopy},
    v1_restart::invalidate_for_changed_tip,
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
        let mut published = PublishedCopy::load_member(&mut tx, &copy, session)?;
        let operation = request.operation();
        let digest = entry.hash(&scope);
        if let Some((saved, outcome)) = receipt(&mut tx, &copy, &session.device, operation)? {
            return if digest == saved {
                Ok(outcome)
            } else {
                Err(Error::Conflict)
            };
        }
        let Transition::RecoveryReplacement {
            counter, previous, ..
        } = entry.body().transition
        else {
            return Err(Error::Invalid(INVALID));
        };
        let stale = published.log.tip().1 != previous;
        let (counter, entry, record) = if stale {
            let count: i64 = tx.query_one(
                "SELECT count(*) FROM v1_recovery_replacements WHERE copy_id = $1 AND counter IS NULL",
                &[&copy.copy],
            )?.try_get(0)?;
            if count >= MAX_STALE_RECEIPTS_PER_COPY {
                return Err(Error::Capacity("v1 replacement receipts"));
            }
            published.verify_at(entry, Some(attachment.record), previous, INVALID)?;
            (None, None, None)
        } else {
            published.require_following_slot()?;
            let encoded = entry.encode();
            let descriptor = attachment.record.encode();
            if published.following_bytes + (encoded.len() + descriptor.len()) as i64
                > MAX_FOLLOWING_LOG_BYTES
            {
                return Err(Error::Capacity("v1 following log"));
            }
            published
                .log
                .admit_recovery_replacement(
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
                        member_unfenced: true,
                    },
                )
                .map_err(|error| match error {
                    ProtocolError::LogCapacityExceeded => Error::Capacity("v1 following log"),
                    _ => Error::Invalid(INVALID),
                })?;
            if tx.execute(
                "UPDATE v1_genesis SET attachment = $2 WHERE copy_id = $1 AND attachment IS NOT NULL",
                &[&copy.copy, &attachment.encode()],
            )? != 1 {
                return Err(Error::CorruptData);
            }
            invalidate_for_changed_tip(&mut tx, &copy.copy)?;
            invalidate_pairing(&mut tx, Some(&copy.copy))?;
            tx.execute(
                "DELETE FROM v1_recovery_challenges WHERE copy_id = $1",
                &[&copy.copy],
            )?;
            (Some(counter.get() as i64), Some(encoded), Some(descriptor))
        };
        tx.execute(
            "INSERT INTO v1_recovery_replacements (copy_id, device_id, operation, input_digest, counter, entry, record)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
            &[&copy.copy, &session.device, &operation.as_slice(), &digest.as_slice(), &counter, &entry, &record],
        )?;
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
        PublishedCopy::load_member(&mut tx, &copy, session)?;
        Ok(
            receipt(&mut tx, &copy, &session.device, request.operation())?
                .map_or(EntryReceipt::NotRecorded, |(_, outcome)| outcome),
        )
    }
}

fn receipt(
    tx: &mut Transaction<'_>,
    copy: &OrdinaryReservation,
    actor: &str,
    operation: Digest,
) -> Result<Option<(Digest, EntryReceipt)>> {
    tx.query_opt(
        "SELECT input_digest, counter IS NOT NULL FROM v1_recovery_replacements
         WHERE copy_id = $1 AND device_id = $2 AND operation = $3",
        &[&copy.copy, &actor, &operation.as_slice()],
    )?
    .map(|row| {
        let digest = read_digest(&row, 0)?;
        Ok((digest, outcome(digest, row.try_get(1)?)))
    })
    .transpose()
}

fn outcome(digest: Digest, committed: bool) -> EntryReceipt {
    if committed {
        EntryReceipt::Committed { entry_hash: digest }
    } else {
        EntryReceipt::Rejected(ReservationRejection::StaleState)
    }
}
