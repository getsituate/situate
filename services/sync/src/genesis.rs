use postgres::{Row, Transaction};
use situate_sync_protocol::{
    GenesisAttachment, OperationBinding, RECOVERY_CIPHERTEXT_BYTES, RecoveryRecord, Scope,
    SignedEntry, Transition, UuidV4, VerifiedLog,
};
use uuid::Uuid;

use crate::{
    Digest, Error, Result, Session, Store, read_digest,
    reservations::{V1AccountScope, authorize, observe_time},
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

impl Store {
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
            if let Some(record) = reservation.rejected(&mut tx, operation)? {
                record.require_exact(entry, attachment)?;
                return Ok(V1GenesisOutcome::RejectedStaleState);
            }
        }
        if reservation.expires_at <= observe_time(&mut tx)? {
            tx.commit()?;
            return Err(Error::Denied);
        }
        let hash = verify_genesis(scope, reservation.creator, entry, attachment)?;
        let (insert, outcome) = if committed.is_some() {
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
            (
                "INSERT INTO v1_genesis_rejections (copy_id, operation, entry_hash, entry, attachment)
                 VALUES ($1, $2, $3, $4, $5)",
                V1GenesisOutcome::RejectedStaleState,
            )
        } else {
            (
                "INSERT INTO v1_genesis (copy_id, operation, entry_hash, entry, attachment)
                 VALUES ($1, $2, $3, $4, $5)",
                V1GenesisOutcome::Committed(hash),
            )
        };
        tx.execute(
            insert,
            &[
                &reservation.copy,
                &operation.as_slice(),
                &hash.as_slice(),
                &entry.encode(),
                &attachment.encode(),
            ],
        )?;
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
        if reservation.expires_at <= observe_time(&mut tx)? {
            tx.commit()?;
            return Err(Error::Denied);
        }
        let record = reservation.committed(&mut tx)?;
        tx.commit()?;
        Ok(record.map(|record| record.log))
    }
}

struct OrdinaryReservation {
    scope: Scope,
    copy: String,
    creator: UuidV4,
    expires_at: i64,
}

impl OrdinaryReservation {
    fn load(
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
        // v1_reservations only contains ordinary reservations. Restart needs its own bound state.
        let row = tx
            .query_opt(
                "SELECT r.expires_at FROM v1_reservations r JOIN v1_deployment d ON d.id = 1
             WHERE r.copy_id = $1 AND r.account_id = $2 AND r.creator_id = $3 AND d.namespace = $4",
                &[
                    &copy,
                    &session.account,
                    &session.device,
                    &scope.service.as_slice(),
                ],
            )?
            .ok_or(Error::Denied)?;
        Ok(Self {
            scope,
            copy,
            creator: session.device.parse().map_err(|_| Error::CorruptData)?,
            expires_at: row.try_get(0)?,
        })
    }

    fn committed(&self, tx: &mut Transaction<'_>) -> Result<Option<RecordedGenesis>> {
        tx.query_opt(
            "SELECT operation, entry_hash, entry, attachment FROM v1_genesis WHERE copy_id = $1",
            &[&self.copy],
        )?
        .map(|row| RecordedGenesis::verify(&row, self))
        .transpose()
    }

    fn rejected(
        &self,
        tx: &mut Transaction<'_>,
        operation: Digest,
    ) -> Result<Option<RecordedGenesis>> {
        tx.query_opt(
            "SELECT operation, entry_hash, entry, attachment FROM v1_genesis_rejections
             WHERE copy_id = $1 AND operation = $2",
            &[&self.copy, &operation.as_slice()],
        )?
        .map(|row| RecordedGenesis::verify(&row, self))
        .transpose()
    }
}

struct RecordedGenesis {
    hash: Digest,
    log: V1ProvisionalGenesis,
    ciphertext: [u8; RECOVERY_CIPHERTEXT_BYTES],
}

impl RecordedGenesis {
    fn verify(row: &Row, reservation: &OrdinaryReservation) -> Result<Self> {
        let entry = SignedEntry::decode(row.try_get(2)?).map_err(|_| Error::CorruptData)?;
        let attachment =
            GenesisAttachment::decode(row.try_get(3)?).map_err(|_| Error::CorruptData)?;
        let hash = verify_genesis(reservation.scope, reservation.creator, &entry, attachment)
            .map_err(|_| Error::CorruptData)?;
        if entry.body().operation != read_digest(row, 0)? || hash != read_digest(row, 1)? {
            return Err(Error::CorruptData);
        }
        Ok(Self {
            hash,
            log: V1ProvisionalGenesis {
                entry,
                record: attachment.record,
            },
            ciphertext: *attachment.ciphertext,
        })
    }

    fn require_exact(&self, entry: &SignedEntry, attachment: GenesisAttachment<'_>) -> Result<()> {
        // Both types have a single canonical encoding, including the opaque ciphertext bytes.
        if self.log.entry != *entry
            || self.log.record != attachment.record
            || self.ciphertext != *attachment.ciphertext
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

fn verify_genesis(
    scope: Scope,
    caller: UuidV4,
    entry: &SignedEntry,
    attachment: GenesisAttachment<'_>,
) -> Result<Digest> {
    let Transition::Genesis { creator, .. } = &entry.body().transition else {
        return Err(Error::Invalid("v1 genesis entry"));
    };
    // The authenticated reservation authorizes its creator to introduce the first key.
    let log = VerifiedLog::admit_genesis(
        scope,
        creator.signing_key,
        caller,
        None,
        OperationBinding::Unused,
        entry,
        attachment,
    )
    .map_err(|_| Error::Invalid("v1 genesis"))?;
    Ok(log.tip().1)
}
