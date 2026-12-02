use postgres::{Row, Transaction};
use ring::signature::{ED25519, UnparsedPublicKey};
use situate_sync_protocol::{
    Error as ProtocolError, Head, MAX_LOG_PUBLICATIONS, OperationBinding, ParsedUnit,
    PublicationByteBudget, PublicationRoute, Scope, SignedEntry, Transition, UnitPosition, UnitRef,
    VerifiedLog,
};

use crate::{
    Digest, Error, Result, Session, Store, genesis::OrdinaryReservation, read_digest,
    reservations::observe_time,
};

const MAX_REJECTIONS_PER_COPY: i64 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum V1FirstPublicationOutcome {
    Committed(Digest),
    Rejected(V1FirstPublicationRejection),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i16)]
pub enum V1FirstPublicationRejection {
    StaleState = 0,
    MissingMaterial = 2,
    Capacity = 3,
    InvalidTransition = 4,
}

impl Store {
    /// Reads a unit in the verified first head. The creator's reservation may have expired.
    /// This does not read unpublished staging or grant other devices access.
    pub fn read_v1_retained_unit(
        &mut self,
        session: &Session,
        scope: Scope,
        id: Digest,
    ) -> Result<Option<Vec<u8>>> {
        let namespace = self.namespace;
        let mut tx = self.read()?;
        let reservation = OrdinaryReservation::load(&mut tx, session, scope, namespace)?;
        if !reservation.is_published(&mut tx)? {
            return Err(Error::Denied);
        }
        let mut log = reservation.verified_genesis(&mut tx)?;
        committed_entry(&mut tx, &reservation, &mut log)?;
        let head = log.head().ok_or(Error::CorruptData)?;
        let Some(reference) = head_references(head).find(|reference| reference.id == id) else {
            return Ok(None);
        };
        let row = tx.query_opt(
            "SELECT unit FROM v1_staged_units WHERE copy_id = $1 AND id = $2 AND retained AND unit IS NOT NULL",
            &[&reservation.copy, &id.as_slice()],
        )?.ok_or(Error::CorruptData)?;
        let bytes: Vec<u8> = row.try_get(0)?;
        let unit =
            ParsedUnit::parse(&bytes, log.record().epoch, id).map_err(|_| Error::CorruptData)?;
        unit.verify_reference(reference)
            .map_err(|_| Error::CorruptData)?;
        let header = unit.header();
        if header.origin != head.revision()
            || (header.position == UnitPosition::Manifest) != (id == head.manifest().id)
        {
            return Err(Error::CorruptData);
        }
        Ok(Some(bytes))
    }

    /// Publishes an ordinary reservation's first signed head and pins its complete units.
    /// An exact authorized retry returns its receipt without checking the staging deadline again.
    pub fn publish_v1_first(
        &mut self,
        session: &Session,
        scope: Scope,
        entry: &SignedEntry,
    ) -> Result<V1FirstPublicationOutcome> {
        let namespace = self.namespace;
        let budget = PublicationByteBudget::new(self.limits.account_bytes as u64);
        let mut tx = self.write()?;
        let reservation = OrdinaryReservation::load(&mut tx, session, scope, namespace)?;
        if entry.body().actor != reservation.creator {
            return Err(Error::Denied);
        }
        let Transition::Publication {
            counter,
            previous,
            head,
        } = &entry.body().transition
        else {
            return Err(Error::Invalid("v1 publication entry"));
        };
        let copy = &reservation.copy;
        let operation = entry.body().operation;
        let input_digest = entry.hash(&scope);
        if let Some((saved_digest, outcome)) = receipt(&mut tx, &reservation, operation)? {
            return if input_digest == saved_digest {
                Ok(outcome)
            } else {
                Err(Error::Conflict)
            };
        }
        let now = observe_time(&mut tx)?;
        if reservation.expires_at <= now {
            tx.commit()?;
            return Err(Error::Denied);
        }
        let mut log = reservation.verified_genesis(&mut tx)?;
        let count: i64 = tx.query_one(
            "SELECT count(*) FROM v1_reservations r JOIN v1_first_publications p USING (copy_id)
             WHERE r.account_id = $1",
            &[&session.account],
        )?.try_get(0)?;
        if count >= MAX_LOG_PUBLICATIONS as i64 {
            return Err(Error::Capacity("v1 publication receipts"));
        }

        let mut units_expire_at = i64::MAX;
        let mut rejection =
            if reservation.is_published(&mut tx)? || counter.get() != 1 || *previous != log.tip().1
            {
                // A stale predecessor is rejected before signature verification by the log verifier.
                UnparsedPublicKey::new(&ED25519, log.creator().signing_key)
                    .verify(&entry.body().signing_bytes(&scope), entry.signature())
                    .map_err(|_| Error::Invalid("v1 publication signature"))?;
                Some(V1FirstPublicationRejection::StaleState)
            } else {
                admit(
                    &mut tx,
                    &reservation,
                    &mut log,
                    entry,
                    budget,
                    now,
                    &mut units_expire_at,
                )?
            };

        let now = observe_time(&mut tx)?;
        if reservation.expires_at <= now {
            tx.commit()?;
            return Err(Error::Denied);
        }
        if rejection.is_none() && units_expire_at <= now {
            rejection = Some(V1FirstPublicationRejection::MissingMaterial);
        }
        let (outcome, encoded) = if let Some(reason) = rejection {
            let count: i64 = tx.query_one(
                "SELECT count(*) FROM v1_first_publications WHERE copy_id = $1 AND rejection IS NOT NULL",
                &[copy],
            )?.try_get(0)?;
            if count >= MAX_REJECTIONS_PER_COPY {
                tx.commit()?;
                return Err(Error::Capacity("v1 publication receipts"));
            }
            (V1FirstPublicationOutcome::Rejected(reason), None)
        } else {
            retain(&mut tx, copy, head, now)?;
            (
                V1FirstPublicationOutcome::Committed(input_digest),
                Some(entry.encode()),
            )
        };
        tx.execute(
            "INSERT INTO v1_first_publications (copy_id, operation, input_digest, rejection, entry)
             VALUES ($1, $2, $3, $4, $5)",
            &[
                copy,
                &operation.as_slice(),
                &input_digest.as_slice(),
                &rejection.map(|r| r as i16),
                &encoded,
            ],
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// Returns only the originating creator's outcome, even after reservation expiry.
    pub fn v1_first_publication_receipt(
        &mut self,
        session: &Session,
        scope: Scope,
        operation: Digest,
    ) -> Result<Option<V1FirstPublicationOutcome>> {
        let namespace = self.namespace;
        let mut tx = self.read()?;
        let reservation = OrdinaryReservation::load(&mut tx, session, scope, namespace)?;
        Ok(receipt(&mut tx, &reservation, operation)?.map(|(_, outcome)| outcome))
    }
}

fn admit(
    tx: &mut Transaction<'_>,
    reservation: &OrdinaryReservation,
    log: &mut VerifiedLog,
    entry: &SignedEntry,
    budget: PublicationByteBudget,
    now: i64,
    units_expire_at: &mut i64,
) -> Result<Option<V1FirstPublicationRejection>> {
    let mut lookup_error = None;
    let mut metadata_mismatch = false;
    let admitted = log.admit_publication(
        entry,
        reservation.creator,
        OperationBinding::Unused,
        PublicationRoute::Ordinary,
        budget,
        // Ordinary staging is scoped by the authorized copy and accepts only epoch one.
        |_, _, reference: &UnitRef| {
            let mut load = || -> Result<Option<Vec<u8>>> {
                let Some(row) = tx.query_opt(
                    "SELECT unit, expires_at, byte_length, digest FROM v1_staged_units
                     WHERE copy_id = $1 AND id = $2 AND NOT retained AND unit IS NOT NULL AND expires_at > $3
                     FOR UPDATE",
                    &[&reservation.copy, &reference.id.as_slice(), &now],
                )? else {
                    return Ok(None);
                };
                *units_expire_at = (*units_expire_at).min(row.try_get(1)?);
                metadata_mismatch |= row.try_get::<_, i32>(2)? as usize != reference.byte_length()
                    || read_digest(&row, 3)? != reference.digest;
                Ok(Some(row.try_get(0)?))
            };
            match (load)() {
                Ok(bytes) => bytes,
                Err(error) => {
                    lookup_error = Some(error);
                    None
                }
            }
        },
    );
    if let Some(error) = lookup_error {
        return Err(error);
    }
    let reason = match admitted {
        Ok(()) if metadata_mismatch => return Err(Error::CorruptData),
        Ok(()) => return Ok(None),
        Err(ProtocolError::InvalidSignature) => {
            return Err(Error::Invalid("v1 publication signature"));
        }
        Err(ProtocolError::RestartMismatch) => return Err(Error::Denied),
        Err(ProtocolError::MissingUnit) => V1FirstPublicationRejection::MissingMaterial,
        Err(ProtocolError::PublicationBudgetExceeded) => V1FirstPublicationRejection::Capacity,
        Err(_) => V1FirstPublicationRejection::InvalidTransition,
    };
    Ok(Some(reason))
}

fn retain(tx: &mut Transaction<'_>, copy: &str, head: &Head, now: i64) -> Result<()> {
    let ids: Vec<_> = head_references(head)
        .map(|unit| unit.id.as_slice())
        .collect();
    let changed = tx.execute(
        "UPDATE v1_staged_units SET retained = TRUE WHERE copy_id = $1 AND id = ANY($2)
         AND NOT retained AND unit IS NOT NULL AND expires_at > $3",
        &[&copy, &ids, &now],
    )?;
    if changed != ids.len() as u64 {
        return Err(Error::CorruptData);
    }
    Ok(())
}

pub(crate) fn committed_entry(
    tx: &mut Transaction<'_>,
    reservation: &OrdinaryReservation,
    log: &mut VerifiedLog,
) -> Result<SignedEntry> {
    let row = tx.query_opt(
        "SELECT operation, input_digest, entry FROM v1_first_publications WHERE copy_id = $1 AND rejection IS NULL",
        &[&reservation.copy],
    )?.ok_or(Error::CorruptData)?;
    verify_committed_entry(tx, &reservation.copy, log, &row)
}

fn verify_committed_entry(
    tx: &mut Transaction<'_>,
    copy: &str,
    log: &mut VerifiedLog,
    row: &Row,
) -> Result<SignedEntry> {
    let entry = SignedEntry::decode(row.try_get(2)?).map_err(|_| Error::CorruptData)?;
    if entry.body().operation != read_digest(row, 0)?
        || entry.hash(log.scope()) != read_digest(row, 1)?
    {
        return Err(Error::CorruptData);
    }
    log.replay_publication(&entry)
        .map_err(|_| Error::CorruptData)?;
    let head = log.head().ok_or(Error::CorruptData)?;
    let ids: Vec<_> = head_references(head)
        .map(|unit| unit.id.as_slice())
        .collect();
    let lengths: Vec<_> = head_references(head)
        .map(|unit| unit.byte_length() as i32)
        .collect();
    let digests: Vec<_> = head_references(head)
        .map(|unit| unit.digest.as_slice())
        .collect();
    let matched: i64 = tx.query_one(
        "SELECT count(*) FROM unnest($2::bytea[], $3::integer[], $4::bytea[]) AS signed(id, byte_length, digest)
         JOIN v1_staged_units u USING (id, byte_length, digest)
         WHERE u.copy_id = $1 AND u.retained AND u.unit IS NOT NULL",
        &[&copy, &ids, &lengths, &digests],
    )?.try_get(0)?;
    if matched != ids.len() as i64 {
        return Err(Error::CorruptData);
    }
    Ok(entry)
}

pub(crate) fn head_references(head: &Head) -> impl Iterator<Item = &UnitRef> {
    std::iter::once(head.manifest()).chain(head.payload())
}

fn receipt(
    tx: &mut Transaction<'_>,
    reservation: &OrdinaryReservation,
    operation: Digest,
) -> Result<Option<(Digest, V1FirstPublicationOutcome)>> {
    let row = tx.query_opt(
        "SELECT operation, input_digest, entry, rejection FROM v1_first_publications WHERE copy_id = $1 AND operation = $2",
        &[&reservation.copy, &operation.as_slice()],
    )?;
    row.map(|row| {
        use V1FirstPublicationRejection::*;
        let digest = read_digest(&row, 1)?;
        let reason = match row.try_get::<_, Option<i16>>(3)? {
            None => {
                let mut log = reservation.verified_genesis(tx)?;
                verify_committed_entry(tx, &reservation.copy, &mut log, &row)?;
                return Ok((digest, V1FirstPublicationOutcome::Committed(digest)));
            }
            Some(0) => StaleState,
            Some(2) => MissingMaterial,
            Some(3) => Capacity,
            Some(4) => InvalidTransition,
            _ => return Err(Error::CorruptData),
        };
        Ok((digest, V1FirstPublicationOutcome::Rejected(reason)))
    })
    .transpose()
}
