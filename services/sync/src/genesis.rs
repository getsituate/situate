use postgres::Transaction;
use situate_sync_protocol::{
    GenesisAttachment, OperationBinding, RecoveryRecord, Scope, SignedEntry, Transition, UuidV4,
    VerifiedLog,
};
use uuid::Uuid;

use crate::{
    Digest, Error, Result, Session, Store, read_digest,
    reservations::{V1AccountScope, authorize, observe_time},
};

#[derive(Debug, PartialEq, Eq)]
pub struct V1ProvisionalGenesis {
    pub entry: SignedEntry,
    pub record: RecoveryRecord,
}

impl Store {
    /// Installs ordinary genesis, without granting access or making a copy available.
    /// An exact retry returns the committed hash even after reservation expiry.
    pub fn install_v1_genesis(
        &mut self,
        session: &Session,
        scope: Scope,
        entry: &SignedEntry,
        attachment: GenesisAttachment<'_>,
    ) -> Result<Digest> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let copy = Uuid::from_bytes(*scope.copy.as_bytes()).to_string();
        let expires_at = ordinary_reservation(&mut tx, session, scope, namespace, &copy)?;
        let caller: UuidV4 = session.device.parse().map_err(|_| Error::CorruptData)?;
        if caller != entry.body().actor {
            return Err(Error::Denied);
        }
        let Transition::Genesis { creator, .. } = &entry.body().transition else {
            return Err(Error::Invalid("v1 genesis entry"));
        };
        let operation = entry.body().operation.as_slice();
        let entry_bytes = entry.encode();
        let attachment_bytes = attachment.encode();
        let installed = tx.query_opt(
            "SELECT entry_hash, operation = $2, entry = $3 AND attachment = $4
             FROM v1_genesis WHERE copy_id = $1",
            &[&copy, &operation, &entry_bytes, &attachment_bytes],
        )?;
        if let Some(row) = &installed
            && row.try_get::<_, bool>(1)?
        {
            return if row.try_get::<_, bool>(2)? {
                read_digest(row, 0)
            } else {
                Err(Error::Conflict)
            };
        }
        if expires_at <= observe_time(&mut tx)? {
            tx.commit()?;
            return Err(Error::Denied);
        }
        if installed.is_some() {
            return Err(Error::Conflict);
        }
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
        let (_, hash) = log.tip();
        tx.execute(
            "INSERT INTO v1_genesis (copy_id, operation, entry_hash, entry, attachment)
             VALUES ($1, $2, $3, $4, $5)",
            &[
                &copy,
                &operation,
                &hash.as_slice(),
                &entry_bytes,
                &attachment_bytes,
            ],
        )?;
        tx.commit()?;
        Ok(hash)
    }

    /// Only the authenticated reservation creator may look up its committed operation.
    /// A receipt is not a grant and never includes recovery material.
    pub fn v1_genesis_receipt(
        &mut self,
        session: &Session,
        scope: Scope,
        operation: Digest,
    ) -> Result<Option<Digest>> {
        let namespace = self.namespace;
        let mut tx = self.read()?;
        let copy = Uuid::from_bytes(*scope.copy.as_bytes()).to_string();
        ordinary_reservation(&mut tx, session, scope, namespace, &copy)?;
        tx.query_opt(
            "SELECT entry_hash FROM v1_genesis WHERE copy_id = $1 AND operation = $2",
            &[&copy, &operation.as_slice()],
        )?
        .map(|row| read_digest(&row, 0))
        .transpose()
    }

    /// Reads public log metadata only for the creator of a live ordinary reservation.
    pub fn read_v1_provisional_genesis(
        &mut self,
        session: &Session,
        scope: Scope,
    ) -> Result<Option<V1ProvisionalGenesis>> {
        let namespace = self.namespace;
        let mut tx = self.write()?;
        let copy = Uuid::from_bytes(*scope.copy.as_bytes()).to_string();
        let expires_at = ordinary_reservation(&mut tx, session, scope, namespace, &copy)?;
        if expires_at <= observe_time(&mut tx)? {
            tx.commit()?;
            return Err(Error::Denied);
        }
        let row = tx.query_opt(
            "SELECT entry, attachment FROM v1_genesis WHERE copy_id = $1",
            &[&copy],
        )?;
        tx.commit()?;
        row.map(|row| {
            let entry = SignedEntry::decode(row.try_get(0)?).map_err(|_| Error::CorruptData)?;
            let attachment =
                GenesisAttachment::decode(row.try_get(1)?).map_err(|_| Error::CorruptData)?;
            Ok(V1ProvisionalGenesis {
                entry,
                record: attachment.record,
            })
        })
        .transpose()
    }
}

fn ordinary_reservation(
    tx: &mut Transaction<'_>,
    session: &Session,
    scope: Scope,
    namespace: Digest,
    copy: &str,
) -> Result<i64> {
    authorize(
        tx,
        session,
        V1AccountScope {
            service: scope.service,
            account: *scope.account.as_bytes(),
        },
        namespace,
    )?;
    // v1_reservations only contains ordinary reservations. Restart needs its own bound state.
    tx.query_opt(
        "SELECT r.expires_at FROM v1_reservations r JOIN v1_deployment d ON d.id = 1
         WHERE r.copy_id = $1 AND r.account_id = $2 AND r.creator_id = $3 AND d.namespace = $4",
        &[
            &copy,
            &session.account,
            &session.device,
            &scope.service.as_slice(),
        ],
    )?
    .ok_or(Error::Denied)?
    .try_get(0)
    .map_err(Into::into)
}
