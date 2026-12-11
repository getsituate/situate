use postgres::{Row, Transaction};
use sha2::{Digest as _, Sha256};
use situate_sync_protocol::{
    GenesisAttachment, LogPin, RECOVERY_CIPHERTEXT_BYTES, RecoveryRecord, RestartBinding, Scope,
    SignedEntry, Transition, UuidV4, VerifiedLog,
};
use uuid::Uuid;

use crate::{
    Digest, Error, Result, Session, Store, read_digest,
    reservations::{V1AccountScope, authorize, observe_time},
    v1_publication::committed_entry,
    v1_restart::{current_tip, require_active_copy},
};

const MAX_STALE_GENESIS_RECEIPTS_PER_COPY: i64 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum V1GenesisOutcome {
    Committed(Digest),
    RejectedStaleState,
}

#[derive(Debug, PartialEq, Eq)]
pub struct V1ProvisionalGenesis {
    pub entry: SignedEntry,
    pub record: RecoveryRecord,
}

#[derive(Debug, PartialEq, Eq)]
pub struct V1CreatorLog {
    pub tip: LogPin,
    pub genesis: V1ProvisionalGenesis,
    pub first_publication: Option<SignedEntry>,
}

impl Store {
    /// Reads the creator's verified signed log and public recovery descriptor. Published
    /// metadata remains available to that creator after the original reservation expires.
    pub fn read_v1_creator_log(
        &mut self,
        session: &Session,
        scope: Scope,
    ) -> Result<Option<V1CreatorLog>> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let reservation = OrdinaryReservation::load(&mut tx, session, scope, namespace)?;
        let record = reservation.committed(&mut tx)?;
        let published = reservation.is_published(&mut tx)?;
        if !published {
            let now = observe_time(&mut tx)?;
            if !reservation.live(&mut tx, now)? {
                tx.commit()?;
                return Err(Error::Denied);
            }
        }
        let Some(mut record) = record else {
            return Ok(None);
        };
        let first_publication = if published {
            Some(committed_entry(
                &mut tx,
                &reservation,
                &mut record.verified,
            )?)
        } else {
            None
        };
        let (counter, hash) = record.verified.tip();
        tx.commit()?;
        Ok(Some(V1CreatorLog {
            tip: LogPin { counter, hash },
            genesis: record.log,
            first_publication,
        }))
    }

    /// Installs ordinary genesis, without granting access or making a copy available.
    /// An exact retry returns the recorded outcome even after reservation expiry.
    /// A valid but stale submission binds its outcome unless receipt capacity is exhausted.
    pub fn install_v1_genesis(
        &mut self,
        session: &Session,
        scope: Scope,
        entry: &SignedEntry,
        attachment: GenesisAttachment<'_>,
    ) -> Result<V1GenesisOutcome> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let reservation = OrdinaryReservation::load(&mut tx, session, scope, namespace)?;
        if reservation.creator != entry.body().actor {
            return Err(Error::Denied);
        }
        if !matches!(entry.body().transition, Transition::Genesis { .. }) {
            return Err(Error::Invalid("v1 genesis entry"));
        }
        let operation = entry.body().operation;
        let committed = reservation.committed(&mut tx)?;
        if let Some(record) = &committed {
            if record.log.entry.body().operation == operation {
                record.require_exact(entry, attachment)?;
                return Ok(V1GenesisOutcome::Committed(record.hash));
            }
            if let Some(digest) = reservation.rejected(&mut tx, operation)? {
                if digest != reservation.input_digest(&entry.encode(), &attachment.encode()) {
                    return Err(Error::Conflict);
                }
                return Ok(V1GenesisOutcome::RejectedStaleState);
            }
        }
        let now = observe_time(&mut tx)?;
        if !reservation.live(&mut tx, now)? {
            tx.commit()?;
            return Err(Error::Denied);
        }
        attachment
            .verify_ciphertext(&scope)
            .map_err(|_| Error::Invalid("v1 genesis attachment"))?;
        let hash = verify_genesis(
            scope,
            reservation.creator,
            reservation.restart,
            entry,
            attachment.record,
        )?
        .tip()
        .1;
        let outcome = if committed.is_some() {
            let count: i64 = tx
                .query_one(
                    "SELECT count(*) FROM v1_genesis_rejections WHERE copy_id = $1",
                    &[&reservation.copy],
                )?
                .try_get(0)?;
            if count >= MAX_STALE_GENESIS_RECEIPTS_PER_COPY {
                tx.commit()?;
                return Err(Error::Capacity("v1 genesis receipts"));
            }
            let input_digest = reservation.input_digest(&entry.encode(), &attachment.encode());
            insert_rejection(&mut tx, &reservation.copy, operation, input_digest)?;
            V1GenesisOutcome::RejectedStaleState
        } else {
            tx.execute(
                "INSERT INTO v1_genesis (copy_id, operation, entry_hash, entry, attachment)
                 VALUES ($1, $2, $3, $4, $5)",
                &[
                    &reservation.copy,
                    &operation.as_slice(),
                    &hash.as_slice(),
                    &entry.encode(),
                    &attachment.encode(),
                ],
            )?;
            store_genesis_descriptor(&mut tx, &reservation.copy, attachment.record)?;
            V1GenesisOutcome::Committed(hash)
        };
        tx.commit()?;
        Ok(outcome)
    }

    /// Only the authenticated reservation creator may look up recorded outcomes.
    /// A receipt is not a grant and never includes recovery material.
    pub fn v1_genesis_receipt(
        &mut self,
        session: &Session,
        scope: Scope,
        operation: Digest,
    ) -> Result<Option<V1GenesisOutcome>> {
        let namespace = self.namespace;
        let mut tx = self.read()?;
        let reservation = OrdinaryReservation::load(&mut tx, session, scope, namespace)?;
        let Some(record) = reservation.committed(&mut tx)? else {
            return Ok(None);
        };
        if record.log.entry.body().operation == operation {
            return Ok(Some(V1GenesisOutcome::Committed(record.hash)));
        }
        Ok(reservation
            .rejected(&mut tx, operation)?
            .map(|_| V1GenesisOutcome::RejectedStaleState))
    }

    /// Reads public log metadata only for the creator of a live ordinary reservation.
    pub fn read_v1_provisional_genesis(
        &mut self,
        session: &Session,
        scope: Scope,
    ) -> Result<Option<V1ProvisionalGenesis>> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let reservation = OrdinaryReservation::load(&mut tx, session, scope, namespace)?;
        let now = observe_time(&mut tx)?;
        if !reservation.live(&mut tx, now)? || reservation.is_published(&mut tx)? {
            tx.commit()?;
            return Err(Error::Denied);
        }
        let record = reservation.committed(&mut tx)?;
        tx.commit()?;
        Ok(record.map(|record| record.log))
    }
}

pub(crate) struct OrdinaryReservation {
    pub(crate) scope: Scope,
    pub(crate) copy: String,
    pub(crate) creator: UuidV4,
    pub(crate) expires_at: i64,
    pub(crate) restart: Option<RestartBinding>,
    cancelled: bool,
}

impl OrdinaryReservation {
    pub(crate) fn load(
        tx: &mut Transaction<'_>,
        session: &Session,
        scope: Scope,
        namespace: Digest,
    ) -> Result<Self> {
        let copy = Self::load_scoped(tx, session, scope, namespace)?;
        if copy.creator != session.device.parse().map_err(|_| Error::CorruptData)? {
            return Err(Error::Denied);
        }
        Ok(copy)
    }

    pub(crate) fn load_scoped(
        tx: &mut Transaction<'_>,
        session: &Session,
        scope: Scope,
        namespace: Digest,
    ) -> Result<Self> {
        authorize(
            tx,
            session,
            V1AccountScope {
                service: scope.service,
                account: *scope.account.as_bytes(),
            },
            namespace,
        )?;
        let copy = Uuid::from_bytes(*scope.copy.as_bytes()).to_string();
        require_active_copy(tx, &copy)?;
        let row = tx
            .query_opt(
                "SELECT r.creator_id, r.expires_at, s.old_copy_id, s.old_tip, s.cutover, s.cancelled
                 FROM v1_reservations r JOIN v1_deployment d ON d.id = 1
                 LEFT JOIN v1_restarts s ON s.successor_id = r.copy_id
                 WHERE r.copy_id = $1 AND r.account_id = $2 AND d.namespace = $3
                   AND NOT EXISTS (SELECT 1 FROM v1_device_fences f
                                   WHERE f.copy_id = r.copy_id AND f.device_id = $4)",
                &[&copy, &session.account, &scope.service.as_slice(), &session.device],
            )?
            .ok_or(Error::Denied)?;
        Self::from_row(scope, copy, &row)
    }

    fn from_row(scope: Scope, copy: String, row: &Row) -> Result<Self> {
        let restart = row
            .try_get::<_, Option<&str>>(2)?
            .map(|old_copy| {
                Ok::<_, Error>(RestartBinding {
                    old_copy: old_copy.parse().map_err(|_| Error::CorruptData)?,
                    old_tip: read_digest(row, 3)?,
                    cutover_operation: read_digest(row, 4)?,
                })
            })
            .transpose()?;
        Ok(Self {
            scope,
            copy,
            creator: row
                .try_get::<_, &str>(0)?
                .parse()
                .map_err(|_| Error::CorruptData)?,
            expires_at: row.try_get(1)?,
            restart,
            cancelled: row.try_get::<_, Option<bool>>(5)?.unwrap_or(false),
        })
    }

    pub(crate) fn live(&self, tx: &mut Transaction<'_>, now: i64) -> Result<bool> {
        if self.cancelled || self.expires_at <= now {
            return Ok(false);
        }
        if let Some(restart) = self.restart {
            return current_tip(
                tx,
                Scope {
                    copy: restart.old_copy,
                    ..self.scope
                },
                restart.old_tip,
            );
        }
        Ok(true)
    }

    pub(crate) fn published_for_cleanup(
        tx: &mut Transaction<'_>,
        namespace: Digest,
        copy: &str,
    ) -> Result<crate::v1_recovery::PublishedCopy> {
        require_active_copy(tx, copy)?;
        let row = tx.query_opt(
            "SELECT r.creator_id, r.expires_at, s.old_copy_id, s.old_tip, s.cutover, s.cancelled, r.account_id
              FROM v1_reservations r LEFT JOIN v1_restarts s ON s.successor_id = r.copy_id
             WHERE r.copy_id = $1", &[&copy],
        )?.ok_or(Error::CorruptData)?;
        let scope = Scope {
            service: namespace,
            account: row
                .try_get::<_, &str>(6)?
                .parse()
                .map_err(|_| Error::CorruptData)?,
            copy: copy.parse().map_err(|_| Error::CorruptData)?,
        };
        let reservation = Self::from_row(scope, copy.to_owned(), &row)?;
        crate::v1_recovery::PublishedCopy::load(tx, &reservation)
    }

    pub(crate) fn verified_genesis(&self, tx: &mut Transaction<'_>) -> Result<VerifiedLog> {
        let genesis = self.committed(tx)?.ok_or(Error::Denied)?;
        if genesis.current_record != genesis.log.record {
            return Err(Error::CorruptData);
        }
        Ok(genesis.verified)
    }

    pub(crate) fn is_published(&self, tx: &mut Transaction<'_>) -> Result<bool> {
        Ok(tx.query_one(
            "SELECT EXISTS (SELECT 1 FROM v1_first_publications WHERE copy_id = $1 AND rejection IS NULL)",
            &[&self.copy],
        )?.try_get(0)?)
    }

    pub(crate) fn committed(&self, tx: &mut Transaction<'_>) -> Result<Option<RecordedGenesis>> {
        tx.query_opt(
            "SELECT g.operation, g.entry_hash, g.entry, g.attachment, r.record FROM v1_genesis g
             LEFT JOIN v1_genesis_recovery_records r USING (copy_id) WHERE g.copy_id = $1",
            &[&self.copy],
        )?
        .map(|row| {
            let bytes = row
                .try_get::<_, Option<&[u8]>>(4)?
                .ok_or(Error::CorruptData)?;
            let descriptor = RecoveryRecord::decode(bytes).map_err(|_| Error::CorruptData)?;
            RecordedGenesis::verify(&row, self, Some(descriptor))
        })
        .transpose()
    }

    fn rejected(&self, tx: &mut Transaction<'_>, operation: Digest) -> Result<Option<Digest>> {
        tx.query_opt(
            "SELECT input_digest FROM v1_genesis_rejections WHERE copy_id = $1 AND operation = $2",
            &[&self.copy, &operation.as_slice()],
        )?
        .map(|row| read_digest(&row, 0))
        .transpose()
    }

    fn input_digest(&self, entry: &[u8], attachment: &[u8]) -> Digest {
        let mut hash = Sha256::new();
        hash.update(b"situate-sync genesis rejection v1\0");
        hash.update(self.scope.encode());
        hash.update(self.creator.as_bytes());
        hash.update((entry.len() as u32).to_be_bytes());
        hash.update(entry);
        hash.update(attachment);
        hash.finalize().into()
    }
}

fn insert_rejection(
    tx: &mut Transaction<'_>,
    copy: &str,
    operation: Digest,
    input_digest: Digest,
) -> Result<()> {
    tx.execute(
        "INSERT INTO v1_genesis_rejections (copy_id, operation, input_digest) VALUES ($1, $2, $3)",
        &[&copy, &operation.as_slice(), &input_digest.as_slice()],
    )?;
    Ok(())
}

pub(crate) fn migrate_v4_rejections(tx: &mut Transaction<'_>, namespace: Digest) -> Result<()> {
    tx.batch_execute(
        "DECLARE v4_rejections NO SCROLL CURSOR FOR
         SELECT j.operation, j.entry_hash, j.entry, j.attachment,
                r.copy_id, r.account_id, r.creator_id, r.expires_at
         FROM v1_genesis_rejections_v4 j LEFT JOIN v1_reservations r ON r.copy_id = j.copy_id",
    )?;
    loop {
        let rows = tx.query("FETCH FORWARD 64 FROM v4_rejections", &[])?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            let uuid = |index| -> Result<UuidV4> {
                row.try_get::<_, &str>(index)?
                    .parse()
                    .map_err(|_| Error::CorruptData)
            };
            let reservation = OrdinaryReservation {
                scope: Scope {
                    service: namespace,
                    account: uuid(5)?,
                    copy: uuid(4)?,
                },
                copy: row.try_get(4)?,
                creator: uuid(6)?,
                expires_at: row.try_get(7)?,
                restart: None,
                cancelled: false,
            };
            let record = RecordedGenesis::verify(&row, &reservation, None)?;
            let digest = reservation.input_digest(row.try_get(2)?, row.try_get(3)?);
            insert_rejection(
                tx,
                &reservation.copy,
                record.log.entry.body().operation,
                digest,
            )?;
        }
    }
    tx.batch_execute("CLOSE v4_rejections; DROP TABLE v1_genesis_rejections_v4")?;
    Ok(())
}

pub(crate) fn migrate_v13_recovery_descriptors(
    tx: &mut Transaction<'_>,
    namespace: Digest,
) -> Result<()> {
    if tx.query_one(
        "SELECT EXISTS (SELECT 1 FROM v1_genesis g WHERE (g.attachment IS NULL) <> (
          EXISTS (SELECT 1 FROM v1_deleted_copies d WHERE d.copy_id = g.copy_id)
          OR EXISTS (SELECT 1 FROM v1_restart_cutovers c WHERE c.old_copy_id = g.copy_id AND c.rejection IS NULL)))",
        &[],
    )?.try_get::<_, bool>(0)? {
        return Err(Error::CorruptData);
    }
    tx.batch_execute(
        "DECLARE v13_recovery NO SCROLL CURSOR FOR
         SELECT g.operation, g.entry_hash, g.entry, g.attachment, r.copy_id, r.account_id,
                r.creator_id, r.expires_at, s.old_copy_id, s.old_tip, s.cutover, s.cancelled
         FROM v1_genesis g JOIN v1_reservations r USING (copy_id)
         LEFT JOIN v1_restarts s ON s.successor_id = g.copy_id WHERE g.attachment IS NOT NULL",
    )?;
    loop {
        let rows = tx.query("FETCH FORWARD 64 FROM v13_recovery", &[])?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            let uuid = |index| -> Result<UuidV4> {
                row.try_get::<_, &str>(index)?
                    .parse()
                    .map_err(|_| Error::CorruptData)
            };
            let reservation = OrdinaryReservation {
                scope: Scope {
                    service: namespace,
                    account: uuid(5)?,
                    copy: uuid(4)?,
                },
                copy: row.try_get(4)?,
                creator: uuid(6)?,
                expires_at: row.try_get(7)?,
                restart: row
                    .try_get::<_, Option<&str>>(8)?
                    .map(|old_copy| {
                        Ok::<_, Error>(RestartBinding {
                            old_copy: old_copy.parse().map_err(|_| Error::CorruptData)?,
                            old_tip: read_digest(&row, 9)?,
                            cutover_operation: read_digest(&row, 10)?,
                        })
                    })
                    .transpose()?,
                cancelled: row.try_get::<_, Option<bool>>(11)?.unwrap_or(false),
            };
            let genesis = RecordedGenesis::verify(&row, &reservation, None)?;
            store_genesis_descriptor(tx, &reservation.copy, genesis.log.record)?;
        }
    }
    tx.batch_execute("CLOSE v13_recovery")?;
    Ok(())
}

fn store_genesis_descriptor(
    tx: &mut Transaction<'_>,
    copy: &str,
    record: RecoveryRecord,
) -> Result<()> {
    tx.execute(
        "INSERT INTO v1_genesis_recovery_records (copy_id, record) VALUES ($1, $2)",
        &[&copy, &record.encode()],
    )?;
    Ok(())
}

pub(crate) struct RecordedGenesis {
    hash: Digest,
    pub(crate) log: V1ProvisionalGenesis,
    pub(crate) current_record: RecoveryRecord,
    pub(crate) ciphertext: [u8; RECOVERY_CIPHERTEXT_BYTES],
    pub(crate) verified: VerifiedLog,
}

impl RecordedGenesis {
    fn verify(
        row: &Row,
        reservation: &OrdinaryReservation,
        descriptor: Option<RecoveryRecord>,
    ) -> Result<Self> {
        let entry = SignedEntry::decode(row.try_get(2)?).map_err(|_| Error::CorruptData)?;
        let bytes = row
            .try_get::<_, Option<&[u8]>>(3)?
            .ok_or(Error::CorruptData)?;
        let attachment = GenesisAttachment::decode(bytes).map_err(|_| Error::CorruptData)?;
        attachment
            .verify_ciphertext(&reservation.scope)
            .map_err(|_| Error::CorruptData)?;
        let record = descriptor.unwrap_or(attachment.record);
        let verified = verify_genesis(
            reservation.scope,
            reservation.creator,
            reservation.restart,
            &entry,
            record,
        )
        .map_err(|_| Error::CorruptData)?;
        let hash = verified.tip().1;
        if entry.body().operation != read_digest(row, 0)? || hash != read_digest(row, 1)? {
            return Err(Error::CorruptData);
        }
        Ok(Self {
            hash,
            log: V1ProvisionalGenesis { entry, record },
            current_record: attachment.record,
            ciphertext: *attachment.ciphertext,
            verified,
        })
    }

    fn require_exact(&self, entry: &SignedEntry, attachment: GenesisAttachment<'_>) -> Result<()> {
        if self.log.entry != *entry
            || self.log.record != attachment.record
            || attachment.verify_ciphertext(self.verified.scope()).is_err()
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

fn verify_genesis(
    scope: Scope,
    caller: UuidV4,
    restart: Option<RestartBinding>,
    entry: &SignedEntry,
    record: RecoveryRecord,
) -> Result<VerifiedLog> {
    let Transition::Genesis {
        creator,
        restart: signed_restart,
        ..
    } = &entry.body().transition
    else {
        return Err(Error::Invalid("v1 genesis entry"));
    };
    if caller != entry.body().actor || restart != *signed_restart {
        return Err(Error::Invalid("v1 genesis reservation binding"));
    }
    // The authenticated reservation authorizes its creator to introduce the first key.
    VerifiedLog::from_genesis(scope, creator.signing_key, entry, record)
        .map_err(|_| Error::Invalid("v1 genesis"))
}
