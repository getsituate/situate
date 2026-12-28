mod catalog;
mod download;
pub(crate) mod genesis;
mod journal;
mod labels;
pub(crate) mod management;
mod pairing;
mod publication;
pub(crate) mod quota;
mod recovery;
mod replacement;
mod reservations;
pub(crate) mod restart;
mod restart_capacity;
mod staging;

use postgres::Transaction;
use uuid::Uuid;

use crate::{Error, Result};

pub use genesis::{V1CreatorLog, V1GenesisOutcome, V1ProvisionalGenesis};
pub use publication::{V1PublicationOutcome, V1PublicationRejection};
pub use recovery::{V1RecoveryLogPage, V1RecoveryOpening};
pub use reservations::V1AccountScope;

fn allocate_copy_id(tx: &mut Transaction<'_>) -> Result<Uuid> {
    let id = Uuid::new_v4();
    if tx
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM workspaces WHERE copy_id = $1
                        UNION ALL SELECT 1 FROM retired_identifiers WHERE kind = 'workspace' AND id = $1)",
            &[&id.to_string()],
        )?
        .try_get(0)?
    {
        return Err(Error::Conflict);
    }
    Ok(id)
}

pub(crate) fn delete_account_copies(tx: &mut Transaction<'_>, account: &str) -> Result<()> {
    let ids = tx
        .query(
            "INSERT INTO retired_identifiers
             SELECT 'workspace', copy_id FROM workspaces WHERE account_id = $1
             RETURNING id",
            &[&account],
        )?
        .into_iter()
        .map(|row| row.try_get::<_, String>(0))
        .collect::<std::result::Result<Vec<_>, _>>()?;

    quota::discard_units(tx, &ids)?;

    for table in [
        "pairing_messages",
        "operation_receipts",
        "deletion_verifications",
        "recovery_challenges",
    ] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE copy_id = ANY($1)"),
            &[&ids],
        )?;
    }
    for table in ["restart_members", "restart_verifications"] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE successor_id = ANY($1)"),
            &[&ids],
        )?;
    }
    tx.execute("DELETE FROM restarts WHERE account_id = $1", &[&account])?;
    // Admissions reference their pairing attempts, which in turn require genesis.
    tx.execute(
        "DELETE FROM workspace_log WHERE copy_id = ANY($1) AND counter > 0",
        &[&ids],
    )?;
    tx.execute(
        "DELETE FROM pairing_attempts WHERE copy_id = ANY($1)",
        &[&ids],
    )?;
    tx.execute("DELETE FROM workspace_log WHERE copy_id = ANY($1)", &[&ids])?;
    tx.execute("DELETE FROM workspaces WHERE account_id = $1", &[&account])?;
    Ok(())
}
