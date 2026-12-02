use std::{str::FromStr, time::Duration};

use postgres::{Client, Config, IsolationLevel, NoTls, Transaction, config::TargetSessionAttrs};
use sha2::{Digest as _, Sha256};

use crate::{Error, Limits, Result, units::STAGING_GRACE_SECONDS};

const VERSION: i32 = 2;
// pg_get_constraintdef reports named NOT NULL constraints starting in PostgreSQL 18.
const V1_FINGERPRINTS: &[&str] = &[
    "aeb12692e9c51487c9269cb5e9611c21a652284ab5071e7d8c68b0dcb4551c3e",
    "b58ce8876336a63670468373602d15047aaf809275fb0894e7a3b9adb157e39f",
];
const STARTUP_LOCK: i64 = 0x5359_4e43_0000_0001;
const SERVICE_LOCK: i64 = 0x5359_4e43_0000_0002;
pub(crate) const WRITE_LOCK: i64 = 0x5359_4e43_0000_0003;

const V1_SCHEMA: &str = include_str!("schema/v1.sql");

#[derive(PartialEq, Eq)]
pub struct DatabaseIdentity {
    system_identifier: i64,
    database_oid: u32,
}

impl FromStr for DatabaseIdentity {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        const INVALID: &str = "database identity; expected <system-identifier>:<database-oid>";
        let (system, database) = value.split_once(':').ok_or(Error::Invalid(INVALID))?;
        match (system.parse::<i64>(), database.parse::<u32>()) {
            (Ok(system_identifier), Ok(database_oid))
                if system_identifier != 0 && database_oid != 0 =>
            {
                Ok(Self {
                    system_identifier,
                    database_oid,
                })
            }
            _ => Err(Error::Invalid(INVALID)),
        }
    }
}

impl DatabaseIdentity {
    fn read(db: &mut Client) -> Result<Self> {
        let row = db
            .query_one(
                "SELECT c.system_identifier, d.oid
             FROM pg_catalog.pg_control_system() c, pg_catalog.pg_database d
             WHERE d.datname = pg_catalog.current_database()",
                &[],
            )
            .map_err(|error| {
                if error.code() == Some(&postgres::error::SqlState::INSUFFICIENT_PRIVILEGE) {
                    Error::DatabaseIdentityPermission
                } else {
                    error.into()
                }
            })?;
        Ok(Self {
            system_identifier: row.try_get(0)?,
            database_oid: row.try_get(1)?,
        })
    }
}

pub(crate) fn open(
    database_url: &str,
    initialize: bool,
    new_limits: Limits,
    service: bool,
) -> Result<(Client, Limits)> {
    let mut db = connect(database_url)?;
    if service {
        lock_service(&mut db)?;
    }
    let mut tx = startup(&mut db)?;
    let limits = if initialize {
        if !is_empty(&mut tx)? {
            return Err(Error::NonEmptyDatabase);
        }
        tx.batch_execute(V1_SCHEMA)?;
        tx.execute(
            "INSERT INTO limits VALUES (1, $1, $2)",
            &[&new_limits.account_bytes, &new_limits.staging_bytes],
        )?;
        tx.execute("INSERT INTO auth_clock VALUES (1, 0)", &[])?;
        add_expiry(&mut tx)?;
        let fingerprint = schema_fingerprint(&mut tx)?;
        tx.execute(
            "INSERT INTO store_format VALUES (1, $1, $2)",
            &[&VERSION, &fingerprint.as_slice()],
        )?;
        new_limits
    } else {
        check_schema(&mut tx, VERSION)?;
        read_limits(&mut tx)?
    };
    tx.commit()?;
    Ok((db, limits))
}

pub(crate) fn migrate_v1_to_v2(database_url: &str, expected: DatabaseIdentity) -> Result<()> {
    let mut db = connect(database_url)?;
    if DatabaseIdentity::read(&mut db)? != expected {
        return Err(Error::WrongDatabase);
    }
    lock_service(&mut db)?;
    let mut tx = startup(&mut db)?;
    tx.query_one("SELECT pg_advisory_xact_lock($1)", &[&WRITE_LOCK])?;
    let prior = check_schema(&mut tx, 1)?;
    read_limits(&mut tx)?;
    add_expiry(&mut tx)?;
    let fingerprint = schema_fingerprint(&mut tx)?;
    if tx.execute(
        "UPDATE store_format SET version = $1, fingerprint = $2
         WHERE id = 1 AND version = 1 AND fingerprint = $3",
        &[&VERSION, &fingerprint.as_slice(), &prior.as_slice()],
    )? != 1
    {
        return Err(Error::IncompatibleStore);
    }
    tx.commit()?;
    Ok(())
}

fn add_expiry(tx: &mut Transaction<'_>) -> Result<()> {
    tx.batch_execute("ALTER TABLE units ADD COLUMN expires_at TIMESTAMPTZ")?;
    tx.execute(
        "UPDATE units SET expires_at = statement_timestamp() + make_interval(secs => $1::bigint)
         WHERE NOT retained",
        &[&STAGING_GRACE_SECONDS],
    )?;
    tx.batch_execute(
        "ALTER TABLE units ADD CONSTRAINT unit_retention CHECK (retained = (expires_at IS NULL));
         CREATE INDEX unit_expiry ON units(expires_at, copy_id, id) WHERE NOT retained;",
    )?;
    Ok(())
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
        "SET search_path TO pg_catalog, public, pg_temp;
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
            "SELECT account_bytes, staging_bytes FROM limits WHERE id = 1",
            &[],
        )?
        .ok_or(Error::CorruptData)?;
    let limits = Limits {
        account_bytes: row.try_get(0)?,
        staging_bytes: row.try_get(1)?,
    };
    if !limits.valid()
        || !tx
            .query_one("SELECT EXISTS (SELECT 1 FROM auth_clock WHERE id = 1)", &[])?
            .try_get::<_, bool>(0)?
    {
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

fn check_schema(tx: &mut Transaction<'_>, version: i32) -> Result<[u8; 32]> {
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
    // Inspect catalog shape before reading any stored data from an unfamiliar schema.
    let fingerprint = schema_fingerprint(tx)?;
    if version == 1
        && (!V1_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str())
            || tx
                .query_one("SELECT EXISTS (SELECT 1 FROM pg_event_trigger)", &[])?
                .try_get(0)?)
    {
        return Err(Error::IncompatibleStore);
    }
    let marker_query = if version == 1 {
        "SELECT version, fingerprint FROM store_format WHERE id = 1 FOR UPDATE"
    } else {
        "SELECT version, fingerprint FROM store_format WHERE id = 1"
    };
    let marker = tx
        .query_opt(marker_query, &[])
        .map_err(|error| match error.code() {
            Some(code)
                if *code == postgres::error::SqlState::UNDEFINED_COLUMN
                    || *code == postgres::error::SqlState::UNDEFINED_FUNCTION =>
            {
                Error::IncompatibleStore
            }
            _ => error.into(),
        })?;
    let Some(marker) = marker else {
        return Err(Error::IncompatibleStore);
    };
    if marker.try_get::<_, i32>(0).ok() != Some(version)
        || marker.try_get::<_, &[u8]>(1).ok() != Some(&fingerprint[..])
    {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn schema_fingerprint(tx: &mut Transaction<'_>) -> Result<[u8; 32]> {
    // Catalog definitions detect schema drift without depending on installation-specific OIDs.
    let rows = tx.query(
        "WITH relations AS (SELECT * FROM pg_class WHERE relnamespace = to_regnamespace('public'))
         SELECT jsonb_build_array('relation', relname, relkind, relpersistence,
                    relrowsecurity, relforcerowsecurity, relispartition)::text FROM relations
         UNION ALL
         SELECT jsonb_build_array('column', r.relname, a.attnum, a.attname,
                    format_type(a.atttypid, a.atttypmod), c.collname, a.attnotnull, a.attidentity,
                    a.attgenerated, pg_get_expr(d.adbin, d.adrelid))::text
            FROM relations r JOIN pg_attribute a ON r.oid = a.attrelid
            LEFT JOIN pg_attrdef d ON d.adrelid = r.oid AND d.adnum = a.attnum
            LEFT JOIN pg_collation c ON c.oid = a.attcollation
            WHERE r.relkind = 'r' AND a.attnum > 0 AND NOT a.attisdropped
         UNION ALL
         SELECT jsonb_build_array('constraint', r.relname, c.conname, c.convalidated,
                    pg_get_constraintdef(c.oid))::text
            FROM relations r JOIN pg_constraint c ON r.oid = c.conrelid
         UNION ALL
         SELECT jsonb_build_array('index', pg_get_indexdef(i.indexrelid), i.indisvalid)::text
            FROM relations r JOIN pg_index i ON r.oid = i.indrelid
         UNION ALL
         SELECT jsonb_build_array('trigger', r.relname, t.tgname, t.tgenabled,
                    CASE WHEN NOT t.tgisinternal THEN pg_get_triggerdef(t.oid) END)::text
            FROM relations r JOIN pg_trigger t ON r.oid = t.tgrelid
            WHERE NOT t.tgisinternal OR t.tgenabled <> 'O'
         UNION ALL
         SELECT jsonb_build_array('rule', pg_get_ruledef(w.oid), w.ev_enabled)::text
            FROM relations r JOIN pg_rewrite w ON r.oid = w.ev_class",
        &[],
    )?;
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
