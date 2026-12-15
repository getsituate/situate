pub mod account;
mod genesis;
mod publication;
mod reservations;
mod restart_capacity;
mod schema;
mod units;
mod v1_catalog;
mod v1_download;
mod v1_labels;
mod v1_management;
mod v1_pairing;
mod v1_publication;
mod v1_recovery;
mod v1_replacement;
mod v1_restart;
mod v1_staging;

#[cfg(all(test, feature = "postgres-tests"))]
#[path = "../tests/support/postgres.rs"]
mod postgres_fixture;

pub mod hosted_accounts;

use std::cell::RefCell;

use postgres::{Client, IsolationLevel, Row, Transaction};
use thiserror::Error;
use uuid::Uuid;

pub use genesis::{V1CreatorLog, V1GenesisOutcome, V1ProvisionalGenesis};
pub use publication::{Head, Publication, PublicationOutcome, Rejection};
pub use reservations::V1AccountScope;
pub use schema::DatabaseIdentity;
pub use units::{Digest, MAX_UNIT_BYTES, StagedUnit, UnitInfo};
pub use v1_publication::{V1PublicationOutcome, V1PublicationRejection};
pub use v1_recovery::{V1RecoveryLogPage, V1RecoveryOpening};

const MAX_ID_BYTES: usize = 128;
const MAX_RECOVERY_BYTES: usize = 64 * 1024;
const MAX_COPIES_PER_ACCOUNT: i64 = 128;

#[derive(Debug, Error)]
pub enum Error {
    #[error("access denied")]
    Denied,
    #[error("resource not found")]
    NotFound,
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
    #[error("PostgreSQL database identity does not match the upgrade target")]
    WrongDatabase,
    #[error(
        "reading the upgrade target identity requires EXECUTE on pg_catalog.pg_control_system()"
    )]
    DatabaseIdentityPermission,
    #[error("cannot initialize a store in a non-empty database")]
    NonEmptyDatabase,
    #[error("synchronization store is locked by another service instance")]
    StoreLocked,
    #[error("stored synchronization data failed validation")]
    CorruptData,
    #[error("operating system randomness is unavailable")]
    RandomUnavailable,
    #[error("server clock is outside the supported range")]
    InvalidClock,
    #[error("storage I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("PostgreSQL operation failed")]
    Database(#[from] postgres::Error),
}

impl Error {
    /// A diagnostic category that never includes database details or input values.
    pub fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::NotFound => "not_found",
            Self::Invalid(_) => "invalid_input",
            Self::Conflict => "conflict",
            Self::Capacity(_) => "capacity",
            Self::UninitializedStore => "store_uninitialized",
            Self::IncompatibleStore => "store_incompatible",
            Self::WrongDatabase => "wrong_database",
            Self::DatabaseIdentityPermission => "database_identity_permission",
            Self::NonEmptyDatabase => "database_not_empty",
            Self::StoreLocked => "store_locked",
            Self::CorruptData => "corrupt_data",
            Self::RandomUnavailable => "random_unavailable",
            Self::InvalidClock => "invalid_clock",
            Self::Io(_) => "io",
            Self::Database(_) => "database",
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Resolved bearer identity. Storage operations recheck revocation in their own transaction.
#[derive(Clone)]
pub struct Session {
    account: String,
    device: String,
    digest: Digest,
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
            staging_bytes: 1_000_000_000,
        }
    }
}

pub struct Store {
    db: RefCell<Client>,
    limits: Limits,
    namespace: Digest,
    published_cleanup_after: String,
    retired_cleanup_after: String,
}

impl Store {
    /// Initializes only an empty database. Open an initialized store with `initialize` false.
    pub fn open(database_url: &str, initialize: bool) -> Result<Self> {
        Self::connect(database_url, initialize, Limits::default(), false)
    }

    /// Keep this connection alive while serving to exclude other service instances.
    pub fn open_for_service(database_url: &str, initialize: bool) -> Result<Self> {
        Self::open_for_service_with_limits(database_url, initialize.then(Limits::default))
    }

    /// Use the supplied limits only when initializing an empty database.
    pub fn open_for_service_with_limits(
        database_url: &str,
        limits: Option<Limits>,
    ) -> Result<Self> {
        if limits.is_some_and(|limits| !limits.valid()) {
            return Err(Error::Invalid("ciphertext limits"));
        }
        Self::connect(
            database_url,
            limits.is_some(),
            limits.unwrap_or_default(),
            true,
        )
    }

    /// An existing store must already have the requested limits.
    pub fn open_with_limits(database_url: &str, initialize: bool, limits: Limits) -> Result<Self> {
        if !limits.valid() {
            return Err(Error::Invalid("ciphertext limits"));
        }
        let store = Self::connect(database_url, initialize, limits, false)?;
        if limits != store.limits {
            return Err(Error::Invalid("ciphertext limits do not match the store"));
        }
        Ok(store)
    }

    /// Requires an offline v1 store and commits the schema upgrade as one transaction.
    pub fn migrate_v1_to_v2(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 1)
    }

    /// Adds the reservation store to an offline v2 database without rewriting legacy copies.
    pub fn migrate_v2_to_v3(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 2)
    }

    /// Adds ordinary genesis storage to an offline v3 database.
    pub fn migrate_v3_to_v4(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 3)
    }

    /// Adds ordinary provisional staging to an offline v4 database.
    pub fn migrate_v4_to_v5(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 4)
    }

    /// Adds first publication and retention to an offline v5 database.
    pub fn migrate_v5_to_v6(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 5)
    }

    /// Adds recovery challenges and admissions to an offline v6 database.
    pub fn migrate_v6_to_v7(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 6)
    }

    /// Adds subsequent publication storage to an offline v7 database.
    pub fn migrate_v7_to_v8(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 7)
    }

    pub fn migrate_v8_to_v9(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 8)
    }

    pub fn migrate_v9_to_v10(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 9)
    }

    /// Installs pairing storage without rewriting signed history.
    pub fn migrate_v10_to_v11(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 10)
    }

    pub fn migrate_v11_to_v12(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 11)
    }

    pub fn migrate_v12_to_v13(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 12)
    }

    pub fn migrate_v13_to_v14(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 13)
    }

    pub fn migrate_v14_to_v15(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 14)
    }

    pub fn migrate_v15_to_v16(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
        schema::migrate(database_url, expected, 15)
    }

    fn connect(
        database_url: &str,
        initialize: bool,
        limits: Limits,
        service: bool,
    ) -> Result<Self> {
        let (db, limits, namespace) = schema::open(database_url, initialize, limits, service)?;
        Ok(Self {
            db: RefCell::new(db),
            limits,
            namespace,
            published_cleanup_after: String::new(),
            retired_cleanup_after: String::new(),
        })
    }

    pub fn check_connection(&mut self) -> Result<()> {
        self.db.get_mut().simple_query("SELECT 1")?;
        Ok(())
    }

    pub fn check_transfer_scope(&mut self, session: &Session, copy: &str, id: &str) -> Result<()> {
        check_id(copy)?;
        check_id(id)?;
        check_grant(&mut self.read()?, session, copy)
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
        let mut tx = self.write()?;
        check_session(&mut tx, session)?;
        let existing = tx.query_opt(
            "SELECT id, recovery_record = $4 FROM copies WHERE account_id = $1 AND creator_id = $2 AND creation_id = $3",
            &[&session.account, &session.device, &creation_id.as_bytes(), &recovery_record],
        )?;
        if let Some(row) = existing {
            return if row.try_get::<_, bool>(1)? {
                Ok(row.try_get(0)?)
            } else {
                Err(Error::Conflict)
            };
        }
        let count: i64 = tx
            .query_one(
                "SELECT count(*) FROM copies WHERE account_id = $1",
                &[&session.account],
            )?
            .try_get(0)?;
        if count >= MAX_COPIES_PER_ACCOUNT {
            return Err(Error::Capacity("copies"));
        }
        let copy = allocate_copy_id(&mut tx)?.to_string();
        tx.execute(
            "INSERT INTO copies (id, account_id, creator_id, creation_id, recovery_record) VALUES ($1, $2, $3, $4, $5)",
            &[&copy, &session.account, &session.device, &creation_id.as_bytes(), &recovery_record],
        )?;
        tx.execute(
            "INSERT INTO grants VALUES ($1, $2, $3, FALSE)",
            &[&copy, &session.account, &session.device],
        )?;
        tx.commit()?;
        Ok(copy)
    }

    pub fn published_copies(&mut self, session: &Session) -> Result<Vec<String>> {
        let mut tx = self.read()?;
        check_session(&mut tx, session)?;
        Ok(tx
            .query(
                "SELECT id FROM copies WHERE account_id = $1 AND head IS NOT NULL ORDER BY id",
                &[&session.account],
            )?
            .iter()
            .map(|row| row.try_get(0))
            .collect::<std::result::Result<_, _>>()?)
    }

    pub fn recovery_record(&mut self, session: &Session, copy: &str) -> Result<Vec<u8>> {
        check_id(copy)?;
        let mut tx = self.read()?;
        check_session(&mut tx, session)?;
        if copy.contains('\0') {
            return Err(Error::Denied);
        }
        Ok(tx
            .query_opt(
                "SELECT recovery_record FROM copies WHERE account_id = $1 AND id = $2",
                &[&session.account, &copy],
            )?
            .ok_or(Error::Denied)?
            .try_get(0)?)
    }

    pub fn granted_devices(&mut self, session: &Session, copy: &str) -> Result<Vec<String>> {
        check_id(copy)?;
        let mut tx = self.read()?;
        check_session(&mut tx, session)?;
        if copy.contains('\0') {
            return Err(Error::Denied);
        }
        Ok(tx
            .query_opt(
                "SELECT ARRAY(SELECT g.device_id FROM grants g
                              WHERE g.copy_id = c.id AND NOT g.revoked ORDER BY g.device_id)
                 FROM copies c WHERE c.id = $1 AND c.account_id = $2",
                &[&copy, &session.account],
            )?
            .ok_or(Error::Denied)?
            .try_get(0)?)
    }

    pub fn revoke_grant(&mut self, session: &Session, copy: &str, device_id: &str) -> Result<()> {
        check_id(copy)?;
        check_id(device_id)?;
        let mut tx = self.write()?;
        check_session(&mut tx, session)?;
        if copy.contains('\0') || device_id.contains('\0') {
            return Err(Error::Denied);
        }
        let changed = tx.execute(
            "UPDATE grants SET revoked = TRUE WHERE copy_id = $1 AND account_id = $2 AND device_id = $3",
            &[&copy, &session.account, &device_id],
        )?;
        if changed != 1 {
            return Err(Error::Denied);
        }
        tx.commit()?;
        Ok(())
    }

    fn read(&mut self) -> Result<Transaction<'_>> {
        // Authorization and the data it protects must use the same snapshot.
        Ok(self
            .db
            .get_mut()
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()?)
    }

    fn write(&mut self) -> Result<Transaction<'_>> {
        self.write_with_timeout(None)
    }

    fn write_with_timeout(&mut self, timeout: Option<&str>) -> Result<Transaction<'_>> {
        // Read committed takes fresh snapshots after waiting for the previous writer to commit.
        let mut tx = self
            .db
            .get_mut()
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .start()?;
        if let Some(timeout) = timeout {
            tx.query_one(
                "SELECT set_config('statement_timeout', $1, true)",
                &[&timeout],
            )?;
        }
        tx.query_one("SELECT pg_advisory_xact_lock($1)", &[&schema::WRITE_LOCK])?;
        Ok(tx)
    }
}

fn new_id() -> String {
    Uuid::new_v4().to_string()
}

fn allocate_copy_id(tx: &mut Transaction<'_>) -> Result<Uuid> {
    let id = Uuid::new_v4();
    if tx
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM copies WHERE id = $1
                        UNION ALL SELECT 1 FROM v1_reservations WHERE copy_id = $1
                        UNION ALL SELECT 1 FROM account_deleted_copies WHERE id = $1)",
            &[&id.to_string()],
        )?
        .try_get(0)?
    {
        return Err(Error::Conflict);
    }
    Ok(id)
}

fn check_id(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(Error::Invalid("identifier length"));
    }
    Ok(())
}

fn read_digest(row: &Row, index: usize) -> Result<Digest> {
    row.try_get::<_, &[u8]>(index)?
        .try_into()
        .map_err(|_| Error::CorruptData)
}

fn check_session(tx: &mut Transaction<'_>, session: &Session) -> Result<()> {
    if tx.query_one(
        "SELECT EXISTS (SELECT 1 FROM sessions WHERE account_id = $1 AND device_id = $2 AND digest = $3)",
        &[&session.account, &session.device, &session.digest.as_slice()],
    )?.try_get(0)? {
        Ok(())
    } else {
        Err(Error::Denied)
    }
}

fn check_grant(tx: &mut Transaction<'_>, session: &Session, copy: &str) -> Result<()> {
    check_session(tx, session)?;
    if copy.contains('\0') {
        return Err(Error::Denied);
    }
    // The grant's foreign keys bind both the device and the copy to the same account.
    if tx.query_one(
        "SELECT EXISTS (SELECT 1 FROM grants WHERE copy_id = $1 AND account_id = $2 AND device_id = $3 AND NOT revoked)",
        &[&copy, &session.account, &session.device],
    )?.try_get(0)? {
        Ok(())
    } else {
        Err(Error::Denied)
    }
}
