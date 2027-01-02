pub mod account;
pub mod admin;
pub mod events;
mod overlap;
pub mod reports;
mod schema;
mod sync;

#[cfg(all(test, feature = "postgres-tests"))]
#[path = "../tests/support/postgres.rs"]
mod postgres_fixture;

pub mod hosted_accounts;

use std::{cell::RefCell, collections::HashSet, sync::Arc};

use postgres::{Client, IsolationLevel, Row, Transaction};
use thiserror::Error;
use uuid::Uuid;

pub use overlap::RollingBudget;
use schema::Access;
pub use sync::{
    V1AccountScope, V1CreatorLog, V1GenesisOutcome, V1ProvisionalGenesis, V1PublicationOutcome,
    V1PublicationRejection, V1RecoveryLogPage, V1RecoveryOpening,
};

pub enum MemberLogPoll {
    Provisional,
    Verifying,
    Ready(V1RecoveryLogPage),
}

pub type Digest = [u8; 32];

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
#[derive(Clone, PartialEq, Eq, Hash)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnalyticsEvent {
    AccountCreated,
    CopyPublished,
    DeviceAdmitted,
    PublicationRejected {
        first: bool,
        reason: situate_sync_protocol::ReservationRejection,
    },
    PairingRejected(situate_sync_protocol::ReservationRejection),
}

pub struct Store {
    db: RefCell<Client>,
    events: events::Registry,
    analytics: Option<tokio::sync::mpsc::Sender<AnalyticsEvent>>,
    allowed_emails: Option<Arc<HashSet<String>>>,
    limits: Limits,
    namespace: Digest,
    overlap: Option<Digest>,
    maintenance_owner: bool,
    published_cleanup_after: String,
    retired_cleanup_after: String,
}

impl Store {
    /// Initializes only an empty database. Open an initialized store with `initialize` false.
    pub fn open(database_url: &str, initialize: bool) -> Result<Self> {
        Self::connect(database_url, initialize, Limits::default(), Access::Direct)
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
            Access::Exclusive,
        )
    }

    /// Only for hosted services with the same code key and access policy.
    pub fn open_for_overlap(database_url: &str, policy: Digest) -> Result<Self> {
        Self::connect(
            database_url,
            false,
            Limits::default(),
            Access::Overlap(policy),
        )
    }

    pub fn overlaps(&self) -> bool {
        self.overlap.is_some()
    }

    /// An existing store must already have the requested limits.
    pub fn open_with_limits(database_url: &str, initialize: bool, limits: Limits) -> Result<Self> {
        if !limits.valid() {
            return Err(Error::Invalid("ciphertext limits"));
        }
        let store = Self::connect(database_url, initialize, limits, Access::Direct)?;
        if limits != store.limits {
            return Err(Error::Invalid("ciphertext limits do not match the store"));
        }
        Ok(store)
    }

    fn connect(
        database_url: &str,
        initialize: bool,
        limits: Limits,
        access: Access,
    ) -> Result<Self> {
        let (db, limits, namespace) = schema::open(database_url, initialize, limits, access)?;
        Ok(Self {
            db: RefCell::new(db),
            events: events::Registry::default(),
            analytics: None,
            allowed_emails: None,
            limits,
            namespace,
            overlap: match access {
                Access::Overlap(policy) => Some(policy),
                _ => None,
            },
            maintenance_owner: !matches!(access, Access::Overlap(_)),
            published_cleanup_after: String::new(),
            retired_cleanup_after: String::new(),
        })
    }

    pub fn set_analytics(&mut self, sender: tokio::sync::mpsc::Sender<AnalyticsEvent>) {
        self.analytics = Some(sender);
    }

    fn track(&self, event: AnalyticsEvent) {
        if let Some(sender) = &self.analytics {
            let _ = sender.try_send(event);
        }
    }

    /// Apply the startup policy before opening readers or accepting sessions.
    pub fn with_allowed_emails(mut self, emails: HashSet<String>) -> Self {
        self.allowed_emails = Some(Arc::new(emails));
        self
    }

    /// Open an independent reader for the same initialized deployment, without a second service lock.
    pub fn open_record_reader(&self, database_url: &str) -> Result<Self> {
        let mut reader = Self::open_with_limits(database_url, false, self.limits)?;
        if reader.namespace != self.namespace {
            return Err(Error::IncompatibleStore);
        }
        reader
            .db
            .get_mut()
            .batch_execute("SET default_transaction_read_only = on")?;
        reader.allowed_emails = self.allowed_emails.clone();
        Ok(reader)
    }

    pub fn check_connection(&mut self) -> Result<()> {
        self.db.get_mut().simple_query("SELECT 1")?;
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
