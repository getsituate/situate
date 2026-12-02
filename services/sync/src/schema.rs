use std::{
    fs,
    io::{ErrorKind, Read},
    path::Path,
    time::Duration,
};

use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use tempfile::NamedTempFile;

use crate::{Error, Limits, Result};

const APPLICATION_ID: i64 = 0x5359_4e43;
// Earlier unpublished stores are opened only by their matching binaries. V1 has
// no verified email bindings, and V2 creation tickets are not bound to a device.
const VERSION: i64 = 3;
const PAGE_SIZE: i64 = 4096;
const MAX_PAGES: i64 = 2_097_152;
const FILE_NAME: &str = "sync.sqlite3";

const SCHEMA: &str = "CREATE TABLE limits (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    account_bytes INTEGER NOT NULL,
    staging_bytes INTEGER NOT NULL CHECK (staging_bytes > 0 AND staging_bytes <= account_bytes)
) STRICT;
CREATE TABLE accounts (
    id TEXT PRIMARY KEY NOT NULL
) STRICT;
CREATE TABLE devices (
    account_id TEXT NOT NULL REFERENCES accounts(id),
    id TEXT NOT NULL,
    credential_digest BLOB NOT NULL UNIQUE CHECK (length(credential_digest) = 32),
    PRIMARY KEY (account_id, id)
) STRICT;
CREATE TABLE account_emails (
    email TEXT PRIMARY KEY NOT NULL,
    account_id TEXT NOT NULL UNIQUE REFERENCES accounts(id)
) STRICT;
CREATE TABLE sessions (
    digest BLOB PRIMARY KEY NOT NULL CHECK (length(digest) = 32),
    account_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    UNIQUE (account_id, device_id),
    FOREIGN KEY (account_id, device_id) REFERENCES devices(account_id, id)
) STRICT;
CREATE TABLE email_requests (
    id INTEGER PRIMARY KEY,
    email TEXT NOT NULL,
    requested_at INTEGER NOT NULL
) STRICT;
CREATE INDEX email_request_times ON email_requests(email, requested_at);
CREATE TABLE email_challenges (
    email TEXT PRIMARY KEY NOT NULL,
    id BLOB NOT NULL CHECK (length(id) = 16),
    verifier BLOB NOT NULL CHECK (length(verifier) = 32),
    expires_at INTEGER NOT NULL,
    attempts_left INTEGER NOT NULL CHECK (attempts_left > 0),
    delivered INTEGER NOT NULL CHECK (delivered IN (0, 1))
) STRICT;
CREATE TABLE creation_tickets (
    email TEXT PRIMARY KEY NOT NULL,
    digest BLOB NOT NULL UNIQUE CHECK (length(digest) = 32),
    device_digest BLOB NOT NULL CHECK (length(device_digest) = 32),
    expires_at INTEGER NOT NULL
) STRICT;
CREATE TABLE auth_clock (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    floor INTEGER NOT NULL CHECK (floor >= 0)
) STRICT;
CREATE TABLE copies (
    id TEXT PRIMARY KEY NOT NULL,
    account_id TEXT NOT NULL,
    creator_id TEXT NOT NULL,
    creation_id TEXT NOT NULL,
    recovery_record BLOB NOT NULL,
    head TEXT,
    UNIQUE (id, account_id),
    UNIQUE (account_id, creator_id, creation_id),
    FOREIGN KEY (account_id, creator_id) REFERENCES devices(account_id, id),
    FOREIGN KEY (id, head) REFERENCES publications(copy_id, revision)
) STRICT;
CREATE TABLE grants (
    copy_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    revoked INTEGER NOT NULL CHECK (revoked IN (0, 1)),
    PRIMARY KEY (copy_id, device_id),
    FOREIGN KEY (copy_id, account_id) REFERENCES copies(id, account_id),
    FOREIGN KEY (account_id, device_id) REFERENCES devices(account_id, id)
) STRICT;
CREATE TABLE units (
    copy_id TEXT NOT NULL REFERENCES copies(id),
    id TEXT NOT NULL,
    byte_length INTEGER NOT NULL CHECK (byte_length > 0),
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    ciphertext BLOB NOT NULL CHECK (length(ciphertext) = byte_length),
    retained INTEGER NOT NULL CHECK (retained IN (0, 1)),
    PRIMARY KEY (copy_id, id)
) STRICT;
CREATE INDEX unit_usage ON units(copy_id, retained, byte_length);
CREATE TABLE publications (
    copy_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    request_digest BLOB NOT NULL CHECK (length(request_digest) = 32),
    revision TEXT,
    rejection TEXT CHECK (rejection IN ('stale_head', 'missing_material')),
    CHECK ((revision IS NULL) != (rejection IS NULL)),
    PRIMARY KEY (copy_id, device_id, operation_id),
    UNIQUE (copy_id, revision),
    FOREIGN KEY (copy_id, device_id) REFERENCES grants(copy_id, device_id)
) STRICT;
CREATE TABLE revision_units (
    copy_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    unit_id TEXT NOT NULL,
    PRIMARY KEY (copy_id, revision, ordinal),
    FOREIGN KEY (copy_id, revision) REFERENCES publications(copy_id, revision),
    FOREIGN KEY (copy_id, unit_id) REFERENCES units(copy_id, id)
) STRICT;
";

pub(crate) fn open(
    data_dir: &Path,
    initialize: bool,
    new_limits: Limits,
    preflight_header: bool,
) -> Result<(Connection, Limits)> {
    if initialize {
        fs::create_dir_all(data_dir)?;
    }
    // SQLite's NOFOLLOW also rejects symlinked ancestors, including /var on macOS.
    let data_dir = match data_dir.canonicalize() {
        Err(error) if !initialize && error.kind() == ErrorKind::NotFound => {
            return Err(Error::UninitializedStore);
        }
        result => result?,
    };
    let path = data_dir.join(FILE_NAME);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(Error::IncompatibleStore),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if !initialize {
                return Err(Error::UninitializedStore);
            }
            if fs::read_dir(&data_dir)?.next().transpose()?.is_some() {
                return Err(Error::NonEmptyDataDirectory);
            }
            initialize_store(&data_dir, &path, new_limits)?;
        }
        Err(error) => return Err(error.into()),
    }

    if preflight_header {
        check_file_header(&path)?;
    }
    let db = connect(&path)?;
    let journal_mode: String = db.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    if db.is_readonly("main")?
        || journal_mode != "delete"
        || pragma(&db, "application_id")? != APPLICATION_ID
        || pragma(&db, "user_version")? != VERSION
        || pragma(&db, "page_size")? != PAGE_SIZE
        || !has_expected_schema(&db)?
    {
        return Err(Error::IncompatibleStore);
    }
    let max_pages = db.pragma_update_and_check(None, "max_page_count", MAX_PAGES, |row| {
        row.get::<_, i64>(0)
    })?;
    if max_pages != MAX_PAGES {
        return Err(Error::IncompatibleStore);
    }
    let limits = db.query_row(
        "SELECT account_bytes, staging_bytes FROM limits WHERE id = 1",
        [],
        |row| {
            Ok(Limits {
                account_bytes: row.get(0)?,
                staging_bytes: row.get(1)?,
            })
        },
    )?;
    if !limits.valid() {
        return Err(Error::CorruptData);
    }
    // A previous start may have linked the database but exited before syncing its path.
    #[cfg(unix)]
    if preflight_header || initialize {
        for directory in data_dir.ancestors() {
            fs::File::open(directory)?.sync_all()?;
        }
    }
    Ok((db, limits))
}

fn check_file_header(path: &Path) -> Result<()> {
    // SQLite may roll back a hot journal on its first read. Check the fields that
    // our transactions never change before giving SQLite access to the file.
    let mut header = [0; 100];
    if let Err(error) = fs::File::open(path)?.read_exact(&mut header) {
        return if error.kind() == ErrorKind::UnexpectedEof {
            Err(Error::CorruptData)
        } else {
            Err(error.into())
        };
    }
    if &header[..16] != b"SQLite format 3\0" {
        return Err(Error::CorruptData);
    }
    let page_size = i64::from(u16::from_be_bytes([header[16], header[17]]));
    let format_versions = &header[18..20];
    let user_version = i64::from(u32::from_be_bytes(header[60..64].try_into().unwrap()));
    let application_id = i64::from(u32::from_be_bytes(header[68..72].try_into().unwrap()));
    if application_id != APPLICATION_ID
        || user_version != VERSION
        || page_size != PAGE_SIZE
        || format_versions != [1, 1]
    {
        return Err(Error::IncompatibleStore);
    }
    Ok(())
}

fn connect(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = EXTRA;")?;
    Ok(db)
}

fn initialize_store(data_dir: &Path, path: &Path, limits: Limits) -> Result<()> {
    let temp = NamedTempFile::new_in(data_dir)?;
    let mut db = connect(temp.path())?;
    db.pragma_update(None, "page_size", PAGE_SIZE)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(SCHEMA)?;
    tx.execute(
        "INSERT INTO limits VALUES (1, ?1, ?2)",
        params![limits.account_bytes, limits.staging_bytes],
    )?;
    tx.execute("INSERT INTO auth_clock VALUES (1, 0)", [])?;
    tx.pragma_update(None, "application_id", APPLICATION_ID)?;
    tx.pragma_update(None, "user_version", VERSION)?;
    tx.commit()?;
    db.close().map_err(|(_, error)| error)?;
    temp.as_file().sync_all()?;
    fs::hard_link(temp.path(), path)?;
    Ok(())
}

fn pragma(db: &Connection, name: &str) -> Result<i64> {
    Ok(db.pragma_query_value(None, name, |row| row.get(0))?)
}

fn has_expected_schema(db: &Connection) -> Result<bool> {
    let mut expected: Vec<_> = SCHEMA
        .trim_end()
        .trim_end_matches(';')
        .split(";\n")
        .collect();
    expected.sort_unstable();
    let mut statement =
        db.prepare("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY sql")?;
    let actual = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(actual == expected)
}
