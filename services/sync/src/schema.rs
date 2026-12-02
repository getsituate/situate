use std::time::Duration;

use postgres::{Client, Config, IsolationLevel, NoTls, Transaction, config::TargetSessionAttrs};
use sha2::{Digest as _, Sha256};

use crate::{Error, Limits, Result};

const VERSION: i32 = 1;
const STARTUP_LOCK: i64 = 0x5359_4e43_0000_0001;
const SERVICE_LOCK: i64 = 0x5359_4e43_0000_0002;
pub(crate) const WRITE_LOCK: i64 = 0x5359_4e43_0000_0003;

// Caller-chosen identifiers use BYTEA so PostgreSQL preserves their UTF-8 bytes exactly.
const SCHEMA: &str = "
SET LOCAL search_path TO public;
CREATE TABLE store_format (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    version INTEGER NOT NULL,
    fingerprint BYTEA NOT NULL CHECK (length(fingerprint) = 32)
);
CREATE TABLE limits (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    account_bytes BIGINT NOT NULL,
    staging_bytes BIGINT NOT NULL CHECK (staging_bytes > 0 AND staging_bytes <= account_bytes),
    ciphertext_bytes BIGINT NOT NULL DEFAULT 0 CHECK (ciphertext_bytes >= 0)
);
CREATE TABLE accounts (
    id TEXT COLLATE \"C\" PRIMARY KEY
);
CREATE TABLE devices (
    account_id TEXT COLLATE \"C\" NOT NULL REFERENCES accounts(id),
    id TEXT COLLATE \"C\" NOT NULL,
    credential_digest BYTEA NOT NULL UNIQUE CHECK (length(credential_digest) = 32),
    PRIMARY KEY (account_id, id)
);
CREATE TABLE account_emails (
    email TEXT COLLATE \"C\" PRIMARY KEY,
    account_id TEXT COLLATE \"C\" NOT NULL UNIQUE REFERENCES accounts(id)
);
CREATE TABLE sessions (
    digest BYTEA PRIMARY KEY CHECK (length(digest) = 32),
    account_id TEXT COLLATE \"C\" NOT NULL,
    device_id TEXT COLLATE \"C\" NOT NULL,
    UNIQUE (account_id, device_id),
    FOREIGN KEY (account_id, device_id) REFERENCES devices(account_id, id)
);
CREATE TABLE email_requests (
    email TEXT COLLATE \"C\" NOT NULL,
    requested_at BIGINT NOT NULL
);
CREATE INDEX email_request_times ON email_requests(email, requested_at);
CREATE TABLE email_challenges (
    email TEXT COLLATE \"C\" PRIMARY KEY,
    id BYTEA NOT NULL CHECK (length(id) = 16),
    verifier BYTEA NOT NULL CHECK (length(verifier) = 32),
    expires_at BIGINT NOT NULL,
    attempts_left BIGINT NOT NULL CHECK (attempts_left > 0),
    delivered BOOLEAN NOT NULL
);
CREATE TABLE creation_tickets (
    email TEXT COLLATE \"C\" PRIMARY KEY,
    digest BYTEA NOT NULL UNIQUE CHECK (length(digest) = 32),
    device_digest BYTEA NOT NULL CHECK (length(device_digest) = 32),
    expires_at BIGINT NOT NULL
);
CREATE TABLE auth_clock (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    floor BIGINT NOT NULL CHECK (floor >= 0)
);
CREATE TABLE copies (
    id TEXT COLLATE \"C\" PRIMARY KEY,
    account_id TEXT COLLATE \"C\" NOT NULL,
    creator_id TEXT COLLATE \"C\" NOT NULL,
    creation_id BYTEA NOT NULL,
    recovery_record BYTEA NOT NULL,
    head TEXT COLLATE \"C\",
    UNIQUE (id, account_id),
    UNIQUE (account_id, creator_id, creation_id),
    FOREIGN KEY (account_id, creator_id) REFERENCES devices(account_id, id)
);
CREATE TABLE grants (
    copy_id TEXT COLLATE \"C\" NOT NULL,
    account_id TEXT COLLATE \"C\" NOT NULL,
    device_id TEXT COLLATE \"C\" NOT NULL,
    revoked BOOLEAN NOT NULL,
    PRIMARY KEY (copy_id, device_id),
    FOREIGN KEY (copy_id, account_id) REFERENCES copies(id, account_id),
    FOREIGN KEY (account_id, device_id) REFERENCES devices(account_id, id)
);
CREATE TABLE units (
    copy_id TEXT COLLATE \"C\" NOT NULL REFERENCES copies(id),
    id BYTEA NOT NULL,
    byte_length INTEGER NOT NULL CHECK (byte_length BETWEEN 1 AND 8388608),
    digest BYTEA NOT NULL CHECK (length(digest) = 32),
    ciphertext BYTEA NOT NULL CHECK (length(ciphertext) = byte_length),
    retained BOOLEAN NOT NULL,
    PRIMARY KEY (copy_id, id)
);
CREATE INDEX unit_usage ON units(copy_id, retained, byte_length);
CREATE TABLE publications (
    copy_id TEXT COLLATE \"C\" NOT NULL,
    device_id TEXT COLLATE \"C\" NOT NULL,
    operation_id BYTEA NOT NULL,
    request_digest BYTEA NOT NULL CHECK (length(request_digest) = 32),
    revision TEXT COLLATE \"C\",
    rejection TEXT COLLATE \"C\" CHECK (rejection IN ('stale_head', 'missing_material')),
    CHECK ((revision IS NULL) != (rejection IS NULL)),
    PRIMARY KEY (copy_id, device_id, operation_id),
    UNIQUE (copy_id, revision),
    FOREIGN KEY (copy_id, device_id) REFERENCES grants(copy_id, device_id)
);
ALTER TABLE copies ADD FOREIGN KEY (id, head) REFERENCES publications(copy_id, revision);
CREATE TABLE revision_units (
    copy_id TEXT COLLATE \"C\" NOT NULL,
    revision TEXT COLLATE \"C\" NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    unit_id BYTEA NOT NULL,
    PRIMARY KEY (copy_id, revision, ordinal),
    FOREIGN KEY (copy_id, revision) REFERENCES publications(copy_id, revision),
    FOREIGN KEY (copy_id, unit_id) REFERENCES units(copy_id, id)
);
SET LOCAL search_path TO pg_catalog, public, pg_temp;
";

pub(crate) fn open(
    database_url: &str,
    initialize: bool,
    new_limits: Limits,
    service: bool,
) -> Result<(Client, Limits)> {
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
    if service
        && !db
            .query_one("SELECT pg_try_advisory_lock($1)", &[&SERVICE_LOCK])?
            .try_get::<_, bool>(0)?
    {
        return Err(Error::StoreLocked);
    }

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
    if initialize {
        if !is_empty(&mut tx)? {
            return Err(Error::NonEmptyDatabase);
        }
        tx.batch_execute(SCHEMA)?;
        tx.execute(
            "INSERT INTO limits VALUES (1, $1, $2)",
            &[&new_limits.account_bytes, &new_limits.staging_bytes],
        )?;
        tx.execute("INSERT INTO auth_clock VALUES (1, 0)", &[])?;
        let fingerprint = schema_fingerprint(&mut tx)?;
        tx.execute(
            "INSERT INTO store_format VALUES (1, $1, $2)",
            &[&VERSION, &fingerprint.as_slice()],
        )?;
    } else {
        check_schema(&mut tx)?;
    }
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
    tx.commit()?;
    Ok((db, limits))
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
    // Inspect catalog shape before reading any stored data from an unfamiliar schema.
    let fingerprint = schema_fingerprint(tx)?;
    let marker = tx
        .query_opt(
            "SELECT version, fingerprint FROM store_format WHERE id = 1",
            &[],
        )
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
    if marker.try_get::<_, i32>(0).ok() != Some(VERSION)
        || marker.try_get::<_, &[u8]>(1).ok() != Some(&fingerprint[..])
    {
        return Err(Error::IncompatibleStore);
    }
    Ok(())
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
