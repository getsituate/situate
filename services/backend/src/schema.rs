use std::time::Duration;

use postgres::{Client, Config, IsolationLevel, NoTls, Transaction, config::TargetSessionAttrs};
use sha2::{Digest as _, Sha256};

use crate::{Digest, Error, Limits, Result, read_digest};

const VERSION: i32 = 1;
const FINGERPRINTS: &[&str] = &[
    "0039276df5cf3210b5b948c1b3b4ab240c2af07cb189e12de57e3288beaec99a",
    "ea9a0cf22d2d349bf7bfdf6670b3869bb364d2332eb741ff31a491a7437c9f64",
];
const STARTUP_LOCK: i64 = 0x5359_4e43_0000_0001;
pub(crate) const SERVICE_LOCK: i64 = 0x5359_4e43_0000_0002;
pub(crate) const WRITE_LOCK: i64 = 0x5359_4e43_0000_0003;

#[derive(Clone, Copy)]
pub(crate) enum Access {
    Direct,
    Exclusive,
    Overlap(Digest),
}

pub(crate) fn open(
    database_url: &str,
    initialize: bool,
    new_limits: Limits,
    access: Access,
) -> Result<(Client, Limits, Digest)> {
    let mut db = connect(database_url)?;
    if matches!(access, Access::Exclusive) {
        lock_service(&mut db)?;
    }
    let mut tx = startup(&mut db)?;
    if matches!(access, Access::Overlap(_))
        && !tx
            .query_one("SELECT pg_try_advisory_lock_shared($1)", &[&SERVICE_LOCK])?
            .get::<_, bool>(0)
    {
        return Err(Error::StoreLocked);
    }
    let limits = if initialize {
        if !is_empty(&mut tx)? {
            return Err(Error::NonEmptyDatabase);
        }
        tx.batch_execute(include_str!("schema.sql"))?;
        let mut namespace = [0; 32];
        getrandom::fill(&mut namespace).map_err(|_| Error::RandomUnavailable)?;
        tx.execute(
            "INSERT INTO service_state (id, namespace, account_bytes, staging_bytes) VALUES (1,$1,$2,$3)",
            &[&namespace.as_slice(), &new_limits.account_bytes, &new_limits.staging_bytes],
        )?;
        let fingerprint = checked_fingerprint(&mut tx)?;
        tx.execute(
            "INSERT INTO store_format VALUES (1, $1, $2)",
            &[&VERSION, &fingerprint.as_slice()],
        )?;
        new_limits
    } else {
        check_schema(&mut tx)?;
        read_limits(&mut tx)?
    };
    if initialize || !matches!(access, Access::Direct) {
        let allow_create = !matches!(access, Access::Overlap(_));
        ensure_auxiliary_schema(
            &mut tx,
            allow_create,
            "diagnostics",
            include_str!("diagnostics.sql"),
            "cb519008f401e1d3e7e3256c8bfccb2ab85c511f7baf42621a0eff2a9545f7a2",
        )?;
        ensure_auxiliary_schema(
            &mut tx,
            allow_create,
            "support",
            include_str!("support.sql"),
            "22a60b82f6e62b8c0d05143393a74cb420eb94dd36e94837d68a9e0d5edb6757",
        )?;
    }
    let namespace = read_namespace(&mut tx)?;
    if let Access::Overlap(policy) = access {
        crate::overlap::join(&mut tx, namespace, limits, policy)?;
    }
    tx.commit()?;
    Ok((db, limits, namespace))
}

fn read_namespace(tx: &mut Transaction<'_>) -> Result<Digest> {
    let deployment = tx
        .query_opt("SELECT namespace FROM service_state WHERE id = 1", &[])?
        .ok_or(Error::CorruptData)?;
    read_digest(&deployment, 0)
}

fn connect(database_url: &str) -> Result<Client> {
    let mut config: Config = database_url.parse()?;
    if config.get_dbname().is_none_or(str::is_empty) {
        return Err(Error::Invalid("database name"));
    }
    let mut db = config
        .target_session_attrs(TargetSessionAttrs::ReadWrite)
        .connect_timeout(Duration::from_secs(5))
        .connect(NoTls)?;
    db.batch_execute(
        "SET search_path TO pg_catalog, account, sync, public, pg_temp;
         SET synchronous_commit TO on;
         SET lock_timeout TO '5s';",
    )?;
    Ok(db)
}

fn lock_service(db: &mut Client) -> Result<()> {
    if !db
        .query_one("SELECT pg_try_advisory_lock($1)", &[&SERVICE_LOCK])?
        .try_get::<_, bool>(0)?
    {
        return Err(Error::StoreLocked);
    }
    Ok(())
}

fn startup(db: &mut Client) -> Result<Transaction<'_>> {
    let mut tx = db
        .build_transaction()
        .isolation_level(IsolationLevel::ReadCommitted)
        .start()?;
    tx.query_one("SELECT pg_advisory_xact_lock($1)", &[&STARTUP_LOCK])?;
    if tx
        .query_one("SHOW server_encoding", &[])?
        .try_get::<_, &str>(0)?
        != "UTF8"
    {
        return Err(Error::IncompatibleStore);
    }
    Ok(tx)
}

fn read_limits(tx: &mut Transaction<'_>) -> Result<Limits> {
    let row = tx
        .query_opt(
            "SELECT account_bytes, staging_bytes FROM service_state WHERE id = 1",
            &[],
        )?
        .ok_or(Error::CorruptData)?;
    let limits = Limits {
        account_bytes: row.try_get(0)?,
        staging_bytes: row.try_get(1)?,
    };
    if !limits.valid() {
        return Err(Error::CorruptData);
    }
    Ok(limits)
}

fn is_empty(tx: &mut Transaction<'_>) -> Result<bool> {
    // In a fresh database the only non-system schema is public, which has no objects.
    Ok(tx
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM pg_namespace WHERE nspname = 'public')
            AND NOT EXISTS (SELECT 1 FROM pg_namespace WHERE nspname NOT IN
                ('pg_catalog', 'pg_toast', 'information_schema', 'public')
                AND nspname !~ '^pg_(temp|toast_temp)_[0-9]+$')
            AND NOT EXISTS (SELECT 1 FROM pg_depend
                WHERE refclassid = 'pg_namespace'::regclass
                  AND refobjid = to_regnamespace('public'))
            AND NOT EXISTS (SELECT 1 FROM pg_extension WHERE extname <> 'plpgsql')
            AND NOT EXISTS (SELECT 1 FROM pg_largeobject_metadata)
            AND NOT EXISTS (SELECT 1 FROM pg_default_acl)
            AND NOT EXISTS (SELECT 1 FROM pg_event_trigger)
            AND NOT EXISTS (SELECT 1 FROM pg_foreign_data_wrapper)
            AND NOT EXISTS (SELECT 1 FROM pg_publication)
            AND NOT EXISTS (SELECT 1 FROM pg_stat_subscription)",
            &[],
        )?
        .try_get(0)?)
}

fn check_schema(tx: &mut Transaction<'_>) -> Result<()> {
    let marker_exists: bool = tx
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM pg_class WHERE relnamespace = to_regnamespace('public')
                         AND relname = 'store_format' AND relkind = 'r')",
            &[],
        )?
        .try_get(0)?;
    if !marker_exists {
        return Err(if is_empty(tx)? {
            Error::UninitializedStore
        } else {
            Error::IncompatibleStore
        });
    }
    let fingerprint = checked_fingerprint(tx)?;
    let marker = tx.query_opt(
        "SELECT version, fingerprint FROM store_format WHERE id = 1",
        &[],
    )?;
    let Some(marker) = marker else {
        return Err(Error::IncompatibleStore);
    };
    if marker.try_get::<_, i32>(0).ok() != Some(VERSION)
        || marker.try_get::<_, &[u8]>(1).ok() != Some(&fingerprint[..])
    {
        return Err(Error::IncompatibleStore);
    }
    Ok(())
}

fn checked_fingerprint(tx: &mut Transaction<'_>) -> Result<Digest> {
    let fingerprint = schema_fingerprint(tx)?;
    if !FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn ensure_auxiliary_schema(
    tx: &mut Transaction<'_>,
    allow_create: bool,
    name: &str,
    ddl: &str,
    expected: &str,
) -> Result<()> {
    // Older services ignore this independent schema. Never rewrite their store marker.
    if !tx
        .query_one("SELECT to_regnamespace($1) IS NOT NULL", &[&name])?
        .get::<_, bool>(0)
    {
        if !allow_create {
            return Err(Error::IncompatibleStore);
        }
        tx.batch_execute(ddl)?;
    }
    check_auxiliary_schema(tx, &format!("'{name}'"), expected)
}

pub(crate) fn check_auxiliary_schema(
    tx: &mut Transaction<'_>,
    schema: &str,
    expected: &str,
) -> Result<()> {
    // PostgreSQL 18 also lists NOT NULL in pg_constraint; attnotnull already covers it.
    let catalog = include_str!("catalog.sql")
        .replace("'public', 'account', 'sync'", schema)
        .replace(
            "r.oid = c.conrelid",
            "r.oid = c.conrelid AND c.contype <> 'n'",
        );
    let fingerprint = catalog_fingerprint(tx, &catalog)?;
    if hex::encode(fingerprint) != expected {
        return Err(Error::IncompatibleStore);
    }
    Ok(())
}

fn schema_fingerprint(tx: &mut Transaction<'_>) -> Result<[u8; 32]> {
    catalog_fingerprint(tx, include_str!("catalog.sql"))
}

fn catalog_fingerprint(tx: &mut Transaction<'_>, query: &str) -> Result<Digest> {
    // Catalog definitions detect schema drift without depending on installation-specific OIDs.
    let rows = tx.query(query, &[])?;
    let mut definitions = rows
        .iter()
        .map(|row| row.try_get::<_, &str>(0))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    definitions.sort_unstable();
    let mut hash = Sha256::new();
    for definition in definitions {
        hash.update(definition);
        hash.update(b"\n");
    }
    Ok(hash.finalize().into())
}
