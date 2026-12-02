mod publication;
mod schema;
mod units;

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use thiserror::Error;
use uuid::Uuid;

pub use publication::{Head, Publication, PublicationOutcome, Rejection};
pub use units::{Digest, StagedUnit, UnitInfo};

const MAX_ID_BYTES: usize = 128;
const MAX_RECOVERY_BYTES: usize = 64 * 1024;
const MAX_ACCOUNTS: i64 = 256;
const MAX_DEVICES_PER_ACCOUNT: i64 = 64;
const MAX_COPIES_PER_ACCOUNT: i64 = 128;

#[derive(Debug, Error)]
pub enum Error {
    #[error("access denied")]
    Denied,
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("an identifier is already in use for different data")]
    Conflict,
    #[error("capacity reached: {0}")]
    Capacity(&'static str),
    #[error("synchronization store is not initialized")]
    UninitializedStore,
    #[error("incompatible synchronization store")]
    IncompatibleStore,
    #[error("cannot initialize a store in a non-empty data directory")]
    NonEmptyDataDirectory,
    #[error("stored synchronization data failed validation")]
    CorruptData,
    #[error("storage I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("SQLite operation failed: {0}")]
    Database(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Identity capability issued only to trusted in-process callers. An ID is not a session.
#[derive(Clone)]
pub struct Session {
    account: String,
    device: String,
}

impl Session {
    pub fn device_id(&self) -> &str {
        &self.device
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub account_bytes: i64,
    pub staging_bytes: i64,
}

impl Limits {
    fn valid(self) -> bool {
        self.staging_bytes > 0 && self.staging_bytes <= self.account_bytes
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            account_bytes: 1_000_000_000,
            staging_bytes: 128 * 1024 * 1024,
        }
    }
}

pub struct Store {
    db: Connection,
    limits: Limits,
}

impl Store {
    pub fn open(data_dir: impl AsRef<Path>, initialize: bool) -> Result<Self> {
        let (db, limits) = schema::open(data_dir.as_ref(), initialize, Limits::default(), false)?;
        Ok(Self { db, limits })
    }

    /// Opens the first connection at service startup while the runtime lock is held.
    /// A raw header read must not run alongside SQLite connections in this process:
    /// closing the raw file descriptor can release their POSIX file locks.
    pub fn open_for_service(data_dir: impl AsRef<Path>, initialize: bool) -> Result<Self> {
        let (db, limits) = schema::open(data_dir.as_ref(), initialize, Limits::default(), true)?;
        Ok(Self { db, limits })
    }

    /// Selects limits at initialization; an existing store must already have these limits.
    pub fn open_with_limits(
        data_dir: impl AsRef<Path>,
        initialize: bool,
        limits: Limits,
    ) -> Result<Self> {
        if !limits.valid() {
            return Err(Error::Invalid("ciphertext limits"));
        }
        let (db, stored_limits) = schema::open(data_dir.as_ref(), initialize, limits, false)?;
        if limits != stored_limits {
            return Err(Error::Invalid("ciphertext limits do not match the store"));
        }
        Ok(Self { db, limits })
    }

    /// Provisions a fresh account and first device; only the trusted identity layer may call this.
    pub fn provision_account(&mut self) -> Result<Session> {
        let tx = self.write()?;
        let count = tx.query_row("SELECT count(*) FROM accounts", [], |row| {
            row.get::<_, i64>(0)
        })?;
        if count >= MAX_ACCOUNTS {
            return Err(Error::Capacity("accounts"));
        }
        let account = new_id();
        tx.execute("INSERT INTO accounts VALUES (?1)", [&account])?;
        let session = insert_device(&tx, &account)?;
        tx.commit()?;
        Ok(session)
    }

    /// Provisions a device for a verified account without granting access to any copy.
    /// Only the trusted identity layer may call this.
    pub fn provision_device(&mut self, session: &Session) -> Result<Session> {
        let tx = self.write()?;
        check_session(&tx, session)?;
        let count = tx.query_row(
            "SELECT count(*) FROM devices WHERE account_id = ?1",
            [&session.account],
            |row| row.get::<_, i64>(0),
        )?;
        if count >= MAX_DEVICES_PER_ACCOUNT {
            return Err(Error::Capacity("devices"));
        }
        let device = insert_device(&tx, &session.account)?;
        tx.commit()?;
        Ok(device)
    }

    pub fn create_copy(
        &mut self,
        session: &Session,
        creation_id: &str,
        recovery_record: &[u8],
    ) -> Result<String> {
        check_id(creation_id)?;
        if recovery_record.is_empty() || recovery_record.len() > MAX_RECOVERY_BYTES {
            return Err(Error::Invalid("recovery record length"));
        }
        let tx = self.write()?;
        check_session(&tx, session)?;
        let existing = tx.query_row(
            "SELECT id, recovery_record = ?4 FROM copies WHERE account_id = ?1 AND creator_id = ?2 AND creation_id = ?3",
            params![session.account, session.device, creation_id, recovery_record],
            |row| Ok((row.get(0)?, row.get::<_, bool>(1)?)),
        ).optional()?;
        if let Some((id, same_record)) = existing {
            return if same_record {
                Ok(id)
            } else {
                Err(Error::Conflict)
            };
        }
        let count = tx.query_row(
            "SELECT count(*) FROM copies WHERE account_id = ?1",
            [&session.account],
            |row| row.get::<_, i64>(0),
        )?;
        if count >= MAX_COPIES_PER_ACCOUNT {
            return Err(Error::Capacity("copies"));
        }
        let copy = new_id();
        tx.execute(
            "INSERT INTO copies (id, account_id, creator_id, creation_id, recovery_record) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![copy, session.account, session.device, creation_id, recovery_record],
        )?;
        tx.execute(
            "INSERT INTO grants VALUES (?1, ?2, ?3, 0)",
            params![copy, session.account, session.device],
        )?;
        tx.commit()?;
        Ok(copy)
    }

    pub fn published_copies(&mut self, session: &Session) -> Result<Vec<String>> {
        let tx = self.db.transaction()?;
        check_session(&tx, session)?;
        let mut statement = tx.prepare(
            "SELECT id FROM copies WHERE account_id = ?1 AND head IS NOT NULL ORDER BY id",
        )?;
        Ok(statement
            .query_map([&session.account], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn recovery_record(&mut self, session: &Session, copy: &str) -> Result<Vec<u8>> {
        check_id(copy)?;
        let tx = self.db.transaction()?;
        check_session(&tx, session)?;
        tx.query_row(
            "SELECT recovery_record FROM copies WHERE account_id = ?1 AND id = ?2",
            params![session.account, copy],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(Error::Denied)
    }

    pub fn revoke_grant(&mut self, session: &Session, copy: &str, device_id: &str) -> Result<()> {
        check_id(copy)?;
        check_id(device_id)?;
        let tx = self.write()?;
        check_session(&tx, session)?;
        let changed = tx.execute(
            "UPDATE grants SET revoked = 1 WHERE copy_id = ?1 AND account_id = ?2 AND device_id = ?3",
            params![copy, session.account, device_id],
        )?;
        if changed != 1 {
            return Err(Error::Denied);
        }
        tx.commit()?;
        Ok(())
    }

    fn write(&mut self) -> Result<Transaction<'_>> {
        Ok(self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }
}

fn insert_device(tx: &Transaction<'_>, account: &str) -> Result<Session> {
    let device = new_id();
    tx.execute(
        "INSERT INTO devices VALUES (?1, ?2)",
        params![account, device],
    )?;
    Ok(Session {
        account: account.into(),
        device,
    })
}

fn new_id() -> String {
    Uuid::new_v4().to_string()
}

fn check_id(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(Error::Invalid("identifier length"));
    }
    Ok(())
}

fn check_session(tx: &Transaction<'_>, session: &Session) -> Result<()> {
    if tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM devices WHERE account_id = ?1 AND id = ?2)",
        params![session.account, session.device],
        |row| row.get(0),
    )? {
        Ok(())
    } else {
        Err(Error::Denied)
    }
}

fn check_grant(tx: &Transaction<'_>, session: &Session, copy: &str) -> Result<()> {
    // The grant's foreign keys bind both the device and the copy to the same account.
    if tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM grants WHERE copy_id = ?1 AND account_id = ?2 AND device_id = ?3 AND revoked = 0)",
        params![copy, session.account, session.device], |row| row.get(0),
    )? {
        Ok(())
    } else {
        Err(Error::Denied)
    }
}
