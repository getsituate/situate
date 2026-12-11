use postgres::{Row, Transaction};
use ring::signature::{ED25519, UnparsedPublicKey};
use situate_sync_protocol::{
    Error as ProtocolError, Head, MAX_LOG_PUBLICATIONS, OperationBinding, ParsedUnit,
    PublicationByteBudget, PublicationRoute, Scope, SignedEntry, Transition, UnitPosition, UnitRef,
    UuidV4, VerifiedLog,
};

use crate::{
    Digest, Error, Result, Session, Store,
    genesis::OrdinaryReservation,
    read_digest,
    reservations::observe_time,
    v1_recovery::{MAX_FOLLOWING_LOG_BYTES, PublishedCopy},
};

const MAX_REJECTIONS_PER_DEVICE: i64 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum V1PublicationOutcome {
    Committed(Digest),
    Rejected(V1PublicationRejection),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i16)]
pub enum V1PublicationRejection {
    StaleState = 0,
    MissingMaterial = 2,
    Capacity = 3,
    InvalidTransition = 4,
}

impl Store {
    /// Reads a signed, retained unit for an unfenced roster member.
    pub fn read_v1_retained_unit(
        &mut self,
        session: &Session,
        scope: Scope,
        id: Digest,
    ) -> Result<Option<Vec<u8>>> {
        let namespace = self.namespace;
        let mut tx = self.read()?;
        let reservation = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        let published = PublishedCopy::load_member(&mut tx, &reservation, session)?;
        let Some((reference, origin, manifest)) = published.retained_reference(id) else {
            return Ok(None);
        };
        let row = tx.query_opt(
            "SELECT unit, retired_at FROM v1_staged_units WHERE copy_id = $1 AND id = $2 AND retained",
            &[&reservation.copy, &id.as_slice()],
        )?.ok_or(Error::CorruptData)?;
        let Some(bytes): Option<Vec<u8>> = row.try_get(0)? else {
            if !manifest && row.try_get::<_, Option<i64>>(1)?.is_some() {
                return Ok(None);
            }
            return Err(Error::CorruptData);
        };
        let unit = ParsedUnit::parse(&bytes, published.log.record().epoch, id)
            .map_err(|_| Error::CorruptData)?;
        unit.verify_reference(&reference)
            .map_err(|_| Error::CorruptData)?;
        let header = unit.header();
        if header.origin != origin || (header.position == UnitPosition::Manifest) != manifest {
            return Err(Error::CorruptData);
        }
        Ok(Some(bytes))
    }

    /// Commits a signed head against the exact verified tip of an ordinary copy.
    pub fn publish_v1(
        &mut self,
        session: &Session,
        scope: Scope,
        entry: &SignedEntry,
    ) -> Result<V1PublicationOutcome> {
        use V1PublicationRejection::*;
        let namespace = self.namespace;
        let budget = PublicationByteBudget::new(self.limits.account_bytes as u64);
        let mut tx = self.write()?;
        let reservation = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        let actor: UuidV4 = session.device.parse().map_err(|_| Error::CorruptData)?;
        if entry.body().actor != actor {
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
        let operation = entry.body().operation;
        let input_digest = entry.hash(&scope);
        let published = publication_context(&mut tx, &reservation, session, actor)?;
        if let Some((digest, outcome)) =
            receipt(&mut tx, &reservation, published.as_ref(), actor, operation)?
        {
            return if input_digest == digest {
                Ok(outcome)
            } else {
                Err(Error::Conflict)
            };
        }
        if reservation.restart.is_some() && counter.get() == 1 {
            return Err(Error::Denied);
        }
        let now = observe_time(&mut tx)?;
        let first = published.is_none();
        let (mut log, following_bytes) = if let Some(published) = published {
            published.require_following_slot()?;
            (published.log, published.following_bytes)
        } else {
            if reservation.restart.is_some() || reservation.expires_at <= now {
                tx.commit()?;
                return Err(Error::Denied);
            }
            let count: i64 = tx.query_one(
                "SELECT count(*) FROM v1_reservations r JOIN v1_first_publications p USING (copy_id)
                 WHERE r.account_id = $1",
                &[&session.account],
            )?.try_get(0)?;
            if count >= MAX_LOG_PUBLICATIONS as i64 {
                return Err(Error::Capacity("v1 publication receipts"));
            }
            (reservation.verified_genesis(&mut tx)?, 0)
        };
        let signer = log
            .roster()
            .iter()
            .find(|member| member.device == actor)
            .ok_or(Error::Denied)?;
        UnparsedPublicKey::new(&ED25519, signer.signing_key)
            .verify(&entry.body().signing_bytes(&scope), entry.signature())
            .map_err(|_| Error::Invalid("v1 publication signature"))?;

        let encoded = entry.encode();
        let (number, tip) = log.tip();
        let mut units_expire_at = i64::MAX;
        let mut rejection = if *previous != tip || number.checked_add(1) != Some(counter.get()) {
            Some(StaleState)
        } else if !first && following_bytes + encoded.len() as i64 > MAX_FOLLOWING_LOG_BYTES {
            Some(Capacity)
        } else {
            admit(
                &mut tx,
                &reservation,
                &mut log,
                entry,
                (PublicationRoute::Ordinary, budget),
                now,
                &mut units_expire_at,
            )?
        };
        let now = observe_time(&mut tx)?;
        if first && reservation.expires_at <= now {
            tx.commit()?;
            return Err(Error::Denied);
        }
        if rejection.is_none() && units_expire_at <= now {
            rejection = Some(MissingMaterial);
        }
        let copy = &reservation.copy;
        if rejection.is_some() {
            let count: i64 = if first {
                tx.query_one(
                    "SELECT count(*) FROM v1_first_publications WHERE copy_id = $1 AND rejection IS NOT NULL",
                    &[copy],
                )?
            } else {
                tx.query_one(
                    "SELECT count(*) FROM v1_following_publications
                     WHERE copy_id = $1 AND device_id = $2 AND rejection IS NOT NULL",
                    &[copy, &session.device],
                )?
            }.try_get(0)?;
            if count >= MAX_REJECTIONS_PER_DEVICE {
                tx.commit()?;
                return Err(Error::Capacity("v1 publication receipts"));
            }
        } else {
            retain(&mut tx, copy, head, now)?;
            if !first {
                crate::v1_restart::invalidate_for_changed_tip(&mut tx, copy)?;
                // The replaced tip cannot authorize a recovery admission.
                crate::v1_pairing::invalidate_pairing(&mut tx, Some(copy))?;
                tx.execute(
                    "DELETE FROM v1_recovery_challenges WHERE copy_id = $1",
                    &[copy],
                )?;
            }
        }
        let encoded = rejection.is_none().then_some(encoded);
        let reason = rejection.map(|reason| reason as i16);
        if first {
            tx.execute(
                "INSERT INTO v1_first_publications (copy_id, operation, input_digest, rejection, entry)
                 VALUES ($1, $2, $3, $4, $5)",
                &[copy, &operation.as_slice(), &input_digest.as_slice(), &reason, &encoded],
            )?;
        } else {
            let counter = rejection.is_none().then_some(counter.get() as i64);
            tx.execute(
                "INSERT INTO v1_following_publications (copy_id, device_id, operation, input_digest, counter, rejection, entry)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
                &[copy, &session.device, &operation.as_slice(), &input_digest.as_slice(), &counter, &reason, &encoded],
            )?;
        }
        tx.commit()?;
        Ok(rejection.map_or(
            V1PublicationOutcome::Committed(input_digest),
            V1PublicationOutcome::Rejected,
        ))
    }

    /// Returns only receipts bound to the calling device, including first-publication receipts.
    pub fn v1_publication_receipt(
        &mut self,
        session: &Session,
        scope: Scope,
        operation: Digest,
    ) -> Result<Option<V1PublicationOutcome>> {
        let namespace = self.namespace;
        let mut tx = self.read()?;
        let reservation = OrdinaryReservation::load_scoped(&mut tx, session, scope, namespace)?;
        let actor: UuidV4 = session.device.parse().map_err(|_| Error::CorruptData)?;
        let published = publication_context(&mut tx, &reservation, session, actor)?;
        Ok(
            receipt(&mut tx, &reservation, published.as_ref(), actor, operation)?
                .map(|(_, outcome)| outcome),
        )
    }
}

fn publication_context(
    tx: &mut Transaction<'_>,
    reservation: &OrdinaryReservation,
    session: &Session,
    actor: UuidV4,
) -> Result<Option<PublishedCopy>> {
    if reservation.is_published(tx)? {
        PublishedCopy::load_member(tx, reservation, session).map(Some)
    } else if actor == reservation.creator {
        Ok(None)
    } else {
        Err(Error::Denied)
    }
}

pub(crate) fn admit(
    tx: &mut Transaction<'_>,
    reservation: &OrdinaryReservation,
    log: &mut VerifiedLog,
    entry: &SignedEntry,
    (route, budget): (PublicationRoute, PublicationByteBudget),
    now: i64,
    units_expire_at: &mut i64,
) -> Result<Option<V1PublicationRejection>> {
    let mut lookup_error = None;
    let mut metadata_mismatch = false;
    let admitted = log.admit_publication(
        entry,
        entry.body().actor,
        OperationBinding::Unused,
        route,
        budget,
        |_, _, reference: &UnitRef| {
            let mut load = || -> Result<Option<Vec<u8>>> {
                let Some(row) = tx.query_opt(
                    "SELECT unit, expires_at, byte_length, digest, retained FROM v1_staged_units
                     WHERE copy_id = $1 AND id = $2 AND unit IS NOT NULL AND (retained OR expires_at > $3)
                     FOR UPDATE",
                    &[&reservation.copy, &reference.id.as_slice(), &now],
                )? else {
                    return Ok(None);
                };
                if !row.try_get::<_, bool>(4)? {
                    *units_expire_at = (*units_expire_at).min(row.try_get(1)?);
                }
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
        Err(ProtocolError::MissingUnit) => V1PublicationRejection::MissingMaterial,
        Err(ProtocolError::PublicationBudgetExceeded | ProtocolError::LogCapacityExceeded) => {
            V1PublicationRejection::Capacity
        }
        Err(_) => V1PublicationRejection::InvalidTransition,
    };
    Ok(Some(reason))
}

pub(crate) fn retain(tx: &mut Transaction<'_>, copy: &str, head: &Head, now: i64) -> Result<()> {
    let ids: Vec<_> = head_references(head)
        .map(|unit| unit.id.as_slice())
        .collect();
    tx.execute(
        "UPDATE v1_staged_units SET retired_at = $3 WHERE copy_id = $1 AND compactable
         AND retained AND retired_at IS NULL AND NOT (id = ANY($2))",
        &[&copy, &ids, &now],
    )?;
    tx.execute(
        "UPDATE v1_staged_units SET retained = TRUE, compactable = id <> $4, retired_at = NULL
         WHERE copy_id = $1 AND id = ANY($2) AND unit IS NOT NULL AND (retained OR expires_at > $3)",
        &[&copy, &ids, &now, &head.manifest().id.as_slice()],
    )?;
    verify_retained_metadata(tx, copy, head)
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
    verify_bindings(tx, copy, log.head().ok_or(Error::CorruptData)?, true)?;
    Ok(entry)
}

pub(crate) fn verify_retained_metadata(
    tx: &mut Transaction<'_>,
    copy: &str,
    head: &Head,
) -> Result<()> {
    verify_bindings(tx, copy, head, false)
}

fn verify_bindings(
    tx: &mut Transaction<'_>,
    copy: &str,
    head: &Head,
    historical: bool,
) -> Result<()> {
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
         WHERE u.copy_id = $1 AND u.retained AND (u.retired_at IS NULL OR $5)
           AND (u.unit IS NOT NULL OR ($5 AND u.id <> $6 AND u.retired_at IS NOT NULL))",
        &[&copy, &ids, &lengths, &digests, &historical, &head.manifest().id.as_slice()],
    )?.try_get(0)?;
    if matched != ids.len() as i64 {
        return Err(Error::CorruptData);
    }
    Ok(())
}

fn head_references(head: &Head) -> impl Iterator<Item = &UnitRef> {
    std::iter::once(head.manifest()).chain(head.payload())
}

fn receipt(
    tx: &mut Transaction<'_>,
    reservation: &OrdinaryReservation,
    published: Option<&PublishedCopy>,
    actor: UuidV4,
    operation: Digest,
) -> Result<Option<(Digest, V1PublicationOutcome)>> {
    let row = if actor == reservation.creator {
        tx.query_opt(
            "SELECT input_digest, rejection FROM v1_first_publications WHERE copy_id = $1 AND operation = $2",
            &[&reservation.copy, &operation.as_slice()],
        )?
    } else {
        None
    };
    if let Some(row) = row {
        let digest = read_digest(&row, 0)?;
        let outcome = match row.try_get::<_, Option<i16>>(1)? {
            Some(reason) => rejection_outcome(reason)?,
            None if published.is_some() => V1PublicationOutcome::Committed(digest),
            None => return Err(Error::CorruptData),
        };
        return Ok(Some((digest, outcome)));
    }
    let Some(published) = published else {
        return Ok(None);
    };
    if let Some((entry, _)) = published.entries.iter().skip(2).find(|(entry, _)| {
        matches!(entry.body().transition, Transition::Publication { .. })
            && entry.body().actor == actor
            && entry.body().operation == operation
    }) {
        let digest = entry.hash(published.log.scope());
        return Ok(Some((digest, V1PublicationOutcome::Committed(digest))));
    }
    let actor = uuid::Uuid::from_bytes(*actor.as_bytes()).to_string();
    tx.query_opt(
        "SELECT input_digest, rejection FROM v1_following_publications
         WHERE copy_id = $1 AND device_id = $2 AND operation = $3 AND rejection IS NOT NULL",
        &[&reservation.copy, &actor, &operation.as_slice()],
    )?
    .map(|row| Ok((read_digest(&row, 0)?, rejection_outcome(row.try_get(1)?)?)))
    .transpose()
}

fn rejection_outcome(reason: i16) -> Result<V1PublicationOutcome> {
    use V1PublicationRejection::*;
    Ok(V1PublicationOutcome::Rejected(match reason {
        0 => StaleState,
        2 => MissingMaterial,
        3 => Capacity,
        4 => InvalidTransition,
        _ => return Err(Error::CorruptData),
    }))
}
