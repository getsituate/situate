use std::{str::FromStr, time::Duration};

use postgres::{Client, Config, IsolationLevel, NoTls, Transaction, config::TargetSessionAttrs};
use sha2::{Digest as _, Sha256};

use crate::{Digest, Error, Limits, Result, read_digest, units::STAGING_GRACE_SECONDS};

const VERSION: i32 = 16;
const V16_FINGERPRINTS: &[&str] = &[
    "e8025282050155bbdaf28da2e2aac51ffa54fc4a0626ff91b8307a4f1d6e3c20",
    "198d5032bbde4a3bb1800802e8ecbe78191f69c8e7a9075c74a8a68d5600974d",
];
const V15_FINGERPRINTS: &[&str] = &[
    "694356186a94fbc256363b707b5f9f13fb8ae80ddf8573cabdd371c686c2c4db",
    "84ff77a209baf40627235905e032e08018d5e7ad7bc6fca3354f6c16132c9e18",
];
const V14_FINGERPRINTS: &[&str] = &[
    "3485ddcd30ffbc02accd945a6c94b194053bb8936e5437076ac4f3f64aed706a",
    "26a47a774f0077e326750b8443ee90de53e679c2963404d883b3bfb06feaf3b9",
];
const V13_FINGERPRINTS: &[&str] = &[
    "45f7f1fa9c2d0efaba4c94ac1273ea0e22db4ced244470589b83f1eee0ee7315",
    "b8b73b138bb026f34ef3ceeb7f6ce26ee0faa6c20d9e53fcb39736c607dc5174",
];
const V12_FINGERPRINTS: &[&str] = &[
    "aeff1951181e8bcf38706a2e963a23f728f577118058266f5c628c5cbb59a3aa",
    "57e0b216eddd6f0f4d706fc8a6abfb3745dd7a0fe91c0b9a8ad1316e934ee410",
];
const V11_FINGERPRINTS: &[&str] = &[
    "be0e7d466ff73a9778ed87f1f22feae42137bbd14c3f83eacafa6a7fc40b3185",
    "5850029e9aa1a688bd15203c2d6d6e57695b0d5abefb35499e2d20907ea876b6",
];
const V10_FINGERPRINTS: &[&str] = &[
    "0cf9cd32232e6377ecf574aff36c490b5d0633c331e6983cd45e17704530a416",
    "6b7e647f57d7e7fa46201aa74396b35fef66e9426a153f63e461b759556c4642",
];
const V9_FINGERPRINTS: &[&str] = &[
    "3b9ed19e7b63f706d47e0f98c4f65028f7176a875d612105c11590836818b6a6",
    "9025c6948851846b962553663be1e85f41548fc5edf82b655fab28bbd041fcc4",
];
// pg_get_constraintdef reports named NOT NULL constraints starting in PostgreSQL 18.
const V1_FINGERPRINTS: &[&str] = &[
    "aeb12692e9c51487c9269cb5e9611c21a652284ab5071e7d8c68b0dcb4551c3e",
    "b58ce8876336a63670468373602d15047aaf809275fb0894e7a3b9adb157e39f",
];
const V2_INDEXED_FINGERPRINTS: &[&str] = &[
    "e7700cf36280c4811bc810c53094dc8a0b67cc96a7470655828b23d6d0362168",
    "056a08535f847b27706f23dab363933405303f176c65361826faaf81311f33a8",
];
const V2_EARLIER_FINGERPRINTS: &[&str] = &[
    "0ebd0f86bdad3e7d66c6e3d09acb8d9b0e1d4ec278c840dc8f9fb211bb760610",
    "57c68f46ac196fc3870237ebb1560fd41c5d35a72a7de6f66fd3ffe1b631e1ce",
];
const V3_FINGERPRINTS: &[&str] = &[
    "19f45c90cbb2587cc66407d25f33c54da3544e52834fd6cf903b7ed451b1ba8b",
    "a8e435b798b8af929d50290a02d386a875fcdeab2eddb097944ba6f555628e77",
];
const V4_GENESIS_ONLY_FINGERPRINTS: &[&str] = &[
    "5b6b39dc6c52171dbf8ca35b381fd711db5e4a0cb543dde228b4681feab5a0c6",
    "7813c03edb8b1924253b051eacc7766e350c8a285c253019be5d340c71292ee9",
];
const V4_FINGERPRINTS: &[&str] = &[
    "6e606951fb74b3045f51bd01d0ad249bb66c3d8a0a7ebbe312b788d6225aab0a",
    "6209ca9bddbe1a6b0c72921889cd0d1937697b1fe319cb556afde4293f1471a8",
];
const V5_FINGERPRINTS: &[&str] = &[
    "651661d408c94ae11240ee369796772094adc717b1efddc629cebc5aeaf14d9c",
    "ec0fb5a9a680c793f860e4b9890ae19c3668797f257183ac646156904c54beb0",
];
const V6_FINGERPRINTS: &[&str] = &[
    "d551e0134a7d76df4949401e6648f8fe2381014498d7d660199964f3e6ab2ac2",
    "4e66618f31257848ef36f309d5017390a4944b24d3fb8d8987da6ce96e2ee8c5",
];
const V7_FINGERPRINTS: &[&str] = &[
    "bf0729dfd7db6719e58316ac564d092f42efc33f8e7bf4103eacb65d14438048",
    "8a2bc16665c8dc7fe7112bb4e892108609955eb5cb184ba620b49e70a282411b",
];
const V8_FINGERPRINTS: &[&str] = &[
    "ac359062f159b8b8781e16f8af69a06cb3957859bd6f9612d5b1c65be4527e87",
    "838f634ea8d82ac91bec65c8542c83b7b0768d2eed3b162d90bdb540b571158a",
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
) -> Result<(Client, Limits, Digest)> {
    let mut db = connect(database_url)?;
    if service {
        lock_service(&mut db)?;
    }
    let mut tx = startup(&mut db)?;
    let limits = if initialize {
        if !is_empty(&mut tx)? {
            return Err(Error::NonEmptyDatabase);
        }
        initialize_v13(&mut tx, new_limits)?;
        add_v14(&mut tx)?;
        add_v15(&mut tx)?;
        let fingerprint = add_v16(&mut tx)?;
        tx.execute(
            "INSERT INTO store_format VALUES (1, $1, $2)",
            &[&VERSION, &fingerprint.as_slice()],
        )?;
        new_limits
    } else {
        check_schema(&mut tx, VERSION)?;
        read_limits(&mut tx)?
    };
    let namespace = read_namespace(&mut tx)?;
    tx.commit()?;
    Ok((db, limits, namespace))
}

pub(crate) fn migrate(database_url: &str, expected: DatabaseIdentity, from: i32) -> Result<()> {
    let mut db = connect(database_url)?;
    if DatabaseIdentity::read(&mut db)? != expected {
        return Err(Error::WrongDatabase);
    }
    lock_service(&mut db)?;
    let mut tx = startup(&mut db)?;
    tx.query_one("SELECT pg_advisory_xact_lock($1)", &[&WRITE_LOCK])?;
    let prior = check_schema(&mut tx, from)?;
    read_limits(&mut tx)?;
    let fingerprint = match from {
        1 => install_v2(&mut tx)?,
        2 => {
            if V2_EARLIER_FINGERPRINTS.contains(&hex::encode(prior).as_str()) {
                tx.batch_execute(
                    "CREATE INDEX revision_units_reference ON revision_units(copy_id, unit_id)",
                )?;
            }
            install_v3(&mut tx)?
        }
        3 => {
            read_namespace(&mut tx)?;
            install_v4(&mut tx)?
        }
        4 => install_v5(
            &mut tx,
            V4_FINGERPRINTS.contains(&hex::encode(prior).as_str()),
        )?,
        5 => install_v6(&mut tx)?,
        6 => install_v7(&mut tx)?,
        7 => install_v8(&mut tx)?,
        8 => install_v9(&mut tx)?,
        9 => install_v10(&mut tx)?,
        10 => install_v11(&mut tx)?,
        11 => add_v12(&mut tx)?,
        12 => add_v13(&mut tx)?,
        13 => add_v14(&mut tx)?,
        14 => add_v15(&mut tx)?,
        15 => add_v16(&mut tx)?,
        _ => return Err(Error::IncompatibleStore),
    };
    if tx.execute(
        "UPDATE store_format SET version = $1, fingerprint = $2
         WHERE id = 1 AND version = $3 AND fingerprint = $4",
        &[
            &(from + 1),
            &fingerprint.as_slice(),
            &from,
            &prior.as_slice(),
        ],
    )? != 1
    {
        return Err(Error::IncompatibleStore);
    }
    tx.commit()?;
    Ok(())
}

fn install_v2(tx: &mut Transaction<'_>) -> Result<[u8; 32]> {
    tx.batch_execute("ALTER TABLE units ADD COLUMN expires_at TIMESTAMPTZ")?;
    tx.execute(
        "UPDATE units SET expires_at = statement_timestamp() + make_interval(secs => $1::bigint)
         WHERE NOT retained",
        &[&STAGING_GRACE_SECONDS],
    )?;
    tx.batch_execute(
        "ALTER TABLE units ADD CONSTRAINT unit_retention CHECK (retained = (expires_at IS NULL));
         CREATE INDEX unit_expiry ON units(expires_at, copy_id, id) WHERE NOT retained;
         CREATE INDEX revision_units_reference ON revision_units(copy_id, unit_id);",
    )?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V2_INDEXED_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn install_v3(tx: &mut Transaction<'_>) -> Result<Digest> {
    tx.batch_execute(include_str!("schema/v3.sql"))?;
    let mut namespace = [0; 32];
    getrandom::fill(&mut namespace).map_err(|_| Error::RandomUnavailable)?;
    tx.execute(
        "INSERT INTO v1_deployment VALUES (1, $1, 0)",
        &[&namespace.as_slice()],
    )?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V3_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn install_v4(tx: &mut Transaction<'_>) -> Result<Digest> {
    tx.batch_execute(include_str!("schema/v4.sql"))?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V4_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn install_v5(tx: &mut Transaction<'_>, has_rejections: bool) -> Result<Digest> {
    let namespace = read_namespace(tx)?;
    if has_rejections {
        tx.batch_execute("ALTER TABLE v1_genesis_rejections RENAME TO v1_genesis_rejections_v4")?;
    }
    tx.batch_execute(include_str!("schema/v5.sql"))?;
    if has_rejections {
        crate::genesis::migrate_v4_rejections(tx, namespace)?;
    }
    let fingerprint = schema_fingerprint(tx)?;
    if !V5_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn install_v6(tx: &mut Transaction<'_>) -> Result<Digest> {
    read_namespace(tx)?;
    tx.batch_execute(include_str!("schema/v6.sql"))?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V6_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn install_v7(tx: &mut Transaction<'_>) -> Result<Digest> {
    read_namespace(tx)?;
    tx.batch_execute(include_str!("schema/v7.sql"))?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V7_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn initialize_v13(tx: &mut Transaction<'_>, limits: Limits) -> Result<Digest> {
    tx.batch_execute(V1_SCHEMA)?;
    tx.execute(
        "INSERT INTO limits VALUES (1, $1, $2)",
        &[&limits.account_bytes, &limits.staging_bytes],
    )?;
    tx.execute("INSERT INTO auth_clock VALUES (1, 0)", &[])?;
    install_v2(tx)?;
    install_v3(tx)?;
    install_v4(tx)?;
    install_v5(tx, true)?;
    install_v6(tx)?;
    install_v7(tx)?;
    install_v8(tx)?;
    install_v9(tx)?;
    install_v10(tx)?;
    install_v11(tx)?;
    add_v12(tx)?;
    add_v13(tx)
}

fn add_v16(tx: &mut Transaction<'_>) -> Result<Digest> {
    tx.batch_execute(include_str!("schema/v16.sql"))?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V16_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn add_v15(tx: &mut Transaction<'_>) -> Result<Digest> {
    tx.batch_execute(include_str!("schema/v15.sql"))?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V15_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn add_v14(tx: &mut Transaction<'_>) -> Result<Digest> {
    tx.batch_execute(include_str!("schema/v14.sql"))?;
    let namespace = read_namespace(tx)?;
    crate::genesis::migrate_v13_recovery_descriptors(tx, namespace)?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V14_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn add_v13(tx: &mut Transaction<'_>) -> Result<Digest> {
    tx.batch_execute(include_str!("schema/v13.sql"))?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V13_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn add_v12(tx: &mut Transaction<'_>) -> Result<Digest> {
    tx.batch_execute(include_str!("schema/v12.sql"))?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V12_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn install_v11(tx: &mut Transaction<'_>) -> Result<Digest> {
    read_namespace(tx)?;
    tx.batch_execute(include_str!("schema/v11.sql"))?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V11_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn install_v10(tx: &mut Transaction<'_>) -> Result<Digest> {
    read_namespace(tx)?;
    tx.batch_execute(include_str!("schema/v10.sql"))?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V10_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn install_v9(tx: &mut Transaction<'_>) -> Result<Digest> {
    read_namespace(tx)?;
    tx.batch_execute(include_str!("schema/v9.sql"))?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V9_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn install_v8(tx: &mut Transaction<'_>) -> Result<Digest> {
    read_namespace(tx)?;
    tx.batch_execute(include_str!("schema/v8.sql"))?;
    let fingerprint = schema_fingerprint(tx)?;
    if !V8_FINGERPRINTS.contains(&hex::encode(fingerprint).as_str()) {
        return Err(Error::IncompatibleStore);
    }
    Ok(fingerprint)
}

fn read_namespace(tx: &mut Transaction<'_>) -> Result<Digest> {
    let deployment = tx
        .query_opt("SELECT namespace FROM v1_deployment WHERE id = 1", &[])?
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
    let encoded = hex::encode(fingerprint);
    let known = match version {
        1 => V1_FINGERPRINTS.contains(&encoded.as_str()),
        2 => {
            V2_INDEXED_FINGERPRINTS.contains(&encoded.as_str())
                || V2_EARLIER_FINGERPRINTS.contains(&encoded.as_str())
        }
        3 => V3_FINGERPRINTS.contains(&encoded.as_str()),
        4 => {
            V4_FINGERPRINTS.contains(&encoded.as_str())
                || V4_GENESIS_ONLY_FINGERPRINTS.contains(&encoded.as_str())
        }
        5 => V5_FINGERPRINTS.contains(&encoded.as_str()),
        6 => V6_FINGERPRINTS.contains(&encoded.as_str()),
        7 => V7_FINGERPRINTS.contains(&encoded.as_str()),
        8 => V8_FINGERPRINTS.contains(&encoded.as_str()),
        9 => V9_FINGERPRINTS.contains(&encoded.as_str()),
        10 => V10_FINGERPRINTS.contains(&encoded.as_str()),
        11 => V11_FINGERPRINTS.contains(&encoded.as_str()),
        12 => V12_FINGERPRINTS.contains(&encoded.as_str()),
        13 => V13_FINGERPRINTS.contains(&encoded.as_str()),
        14 => V14_FINGERPRINTS.contains(&encoded.as_str()),
        15 => V15_FINGERPRINTS.contains(&encoded.as_str()),
        VERSION => V16_FINGERPRINTS.contains(&encoded.as_str()),
        _ => false,
    };
    if !known
        || (version < VERSION
            && tx
                .query_one("SELECT EXISTS (SELECT 1 FROM pg_event_trigger)", &[])?
                .try_get(0)?)
    {
        return Err(Error::IncompatibleStore);
    }
    let marker_query = if version < VERSION {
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

#[cfg(all(test, feature = "postgres-tests"))]
#[path = "schema/v14_tests.rs"]
mod v14_tests;

#[cfg(all(test, feature = "postgres-tests"))]
mod tests {
    use super::{Error, V1_SCHEMA, install_v2, schema_fingerprint};
    use crate::{
        Store,
        postgres_fixture::{TestDatabase, connect},
    };

    #[test]
    fn v2_installation_does_not_certify_an_unexpected_catalog() {
        let db = TestDatabase::new();
        let mut pg = connect(db.url());
        let mut tx = pg.transaction().unwrap();
        tx.batch_execute(V1_SCHEMA).unwrap();
        tx.batch_execute("CREATE INDEX unexpected ON units(byte_length)")
            .unwrap();
        assert!(matches!(install_v2(&mut tx), Err(Error::IncompatibleStore)));
        tx.rollback().unwrap();
        assert!(matches!(
            Store::open(db.url(), false),
            Err(Error::UninitializedStore)
        ));
    }

    #[test]
    fn v16_without_display_names_is_not_upgraded_or_replaced() {
        let db = TestDatabase::new();
        let namespace = Store::open(db.url(), true).unwrap().v1_service_namespace();
        let mut pg = connect(db.url());
        pg.batch_execute(
            "DROP TABLE public.v1_device_hostnames, public.v1_workspace_names;
             UPDATE public.store_format SET fingerprint = decode(CASE
                 WHEN current_setting('server_version_num')::integer >= 180000
                   THEN '7b54043073b326aacd0469368e7527d9724ad13978d1492a64e9c5cddab0a861'
                 ELSE 'f7701c4ca3a1bd38a3b536bebce8fb6ee4acbdf7919d276d0c7b5a37b2d4b983' END, 'hex');
             INSERT INTO public.accounts VALUES ('existing-test-account');",
        )
        .unwrap();

        assert!(matches!(
            Store::open(db.url(), false),
            Err(Error::IncompatibleStore)
        ));
        assert!(matches!(
            Store::open(db.url(), true),
            Err(Error::NonEmptyDatabase)
        ));

        let row = pg
            .query_one(
                "SELECT namespace,
                    (SELECT version = 16 FROM public.store_format),
                    to_regclass('public.v1_device_hostnames') IS NULL
                    AND to_regclass('public.v1_workspace_names') IS NULL,
                    EXISTS (SELECT FROM public.accounts WHERE id = 'existing-test-account')
             FROM public.v1_deployment WHERE id = 1",
                &[],
            )
            .unwrap();
        assert_eq!(row.get::<_, &[u8]>(0), namespace);
        assert!(row.get::<_, bool>(1));
        assert!(row.get::<_, bool>(2));
        assert!(row.get::<_, bool>(3));
    }

    #[test]
    fn earlier_v2_upgrades_only_explicitly_and_rejects_self_certified_drift() {
        let db = TestDatabase::new();
        let mut pg = connect(db.url());
        {
            let mut tx = super::startup(&mut pg).unwrap();
            tx.batch_execute(V1_SCHEMA).unwrap();
            tx.batch_execute(
                "INSERT INTO limits VALUES (1, 1000000000, 12);
                              INSERT INTO auth_clock VALUES (1, 0)",
            )
            .unwrap();
            let fingerprint = install_v2(&mut tx).unwrap();
            tx.execute(
                "INSERT INTO store_format VALUES (1, 2, $1)",
                &[&fingerprint.as_slice()],
            )
            .unwrap();
            tx.commit().unwrap();
        }
        pg.batch_execute("SET search_path TO pg_catalog, public, pg_temp")
            .unwrap();
        let set_marker = |pg: &mut postgres::Client, ddl: &str| {
            let mut tx = pg.transaction().unwrap();
            tx.batch_execute(ddl).unwrap();
            let fingerprint = schema_fingerprint(&mut tx).unwrap();
            tx.execute(
                "UPDATE store_format SET fingerprint = $1",
                &[&fingerprint.as_slice()],
            )
            .unwrap();
            tx.commit().unwrap();
            fingerprint
        };
        let earlier = set_marker(&mut pg, "DROP INDEX revision_units_reference");
        assert!(matches!(
            Store::open(db.url(), false),
            Err(Error::IncompatibleStore)
        ));
        let row = pg.query_one(
            "SELECT fingerprint, to_regclass('revision_units_reference') IS NULL FROM store_format", &[],
        ).unwrap();
        assert_eq!(row.get::<_, &[u8]>(0), earlier);
        assert!(row.get::<_, bool>(1));

        let identity = || super::DatabaseIdentity::read(&mut connect(db.url())).unwrap();
        set_marker(
            &mut pg,
            "CREATE INDEX revision_units_reference ON revision_units(unit_id, revision)",
        );
        assert!(matches!(
            Store::migrate_v2_to_v3(db.url(), identity()),
            Err(Error::IncompatibleStore)
        ));
        assert!(
            pg.query_one(
                "SELECT to_regclass('v1_deployment') IS NULL FROM store_format WHERE version = 2",
                &[]
            )
            .unwrap()
            .get::<_, bool>(0)
        );

        set_marker(&mut pg, "DROP INDEX revision_units_reference");
        let service_lock = super::SERVICE_LOCK;
        pg.query_one("SELECT pg_advisory_lock($1)", &[&service_lock])
            .unwrap();
        assert!(matches!(
            Store::migrate_v2_to_v3(db.url(), identity()),
            Err(Error::StoreLocked)
        ));
        pg.query_one("SELECT pg_advisory_unlock($1)", &[&service_lock])
            .unwrap();
        Store::migrate_v2_to_v3(db.url(), identity()).unwrap();
        let limits = crate::Limits {
            account_bytes: 1_000_000_000,
            staging_bytes: 12,
        };
        let original: Vec<u8> = pg
            .query_one("SELECT namespace FROM v1_deployment", &[])
            .unwrap()
            .get(0);
        assert!(matches!(
            Store::migrate_v2_to_v3(db.url(), identity()),
            Err(Error::IncompatibleStore)
        ));
        Store::migrate_v3_to_v4(db.url(), identity()).unwrap();
        Store::migrate_v4_to_v5(db.url(), identity()).unwrap();
        Store::migrate_v5_to_v6(db.url(), identity()).unwrap();
        assert!(matches!(
            Store::open(db.url(), false),
            Err(Error::IncompatibleStore)
        ));
        Store::migrate_v6_to_v7(db.url(), identity()).unwrap();
        Store::migrate_v7_to_v8(db.url(), identity()).unwrap();
        Store::migrate_v8_to_v9(db.url(), identity()).unwrap();
        Store::migrate_v9_to_v10(db.url(), identity()).unwrap();
        Store::migrate_v10_to_v11(db.url(), identity()).unwrap();
        Store::migrate_v11_to_v12(db.url(), identity()).unwrap();
        Store::migrate_v12_to_v13(db.url(), identity()).unwrap();
        Store::migrate_v13_to_v14(db.url(), identity()).unwrap();
        Store::migrate_v14_to_v15(db.url(), identity()).unwrap();
        Store::migrate_v15_to_v16(db.url(), identity()).unwrap();
        assert_eq!(
            Store::open_with_limits(db.url(), false, limits)
                .unwrap()
                .v1_service_namespace()
                .as_slice(),
            original.as_slice()
        );
    }
}
