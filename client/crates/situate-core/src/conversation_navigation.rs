use crate::{
    ai_storage::{CONVERSATION_STORAGE_UNAVAILABLE as STORAGE, Storage},
    conversation_history::{metadata, open_dir, read_archive, validate_id},
    conversation_store::{CONVERSATION_PAGE_SIZE, ConversationCursor, ConversationSummary},
};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use ring::digest::{SHA256, digest};
use rusqlite::{Connection, OpenFlags, params};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::SystemTime,
};

#[derive(Clone, Default)]
pub(crate) struct Navigation {
    pub(crate) directory: Option<PathBuf>,
    state: Arc<Mutex<Option<Index>>>,
}

#[derive(Default)]
struct Pending {
    ids: HashSet<String>,
    root_time: Option<SystemTime>,
}

type Changes = Mutex<Pending>;
// Writers include short-lived agent storage handles, not just the listing session.
static READERS: Mutex<Vec<(PathBuf, Weak<Changes>)>> = Mutex::new(Vec::new());

struct Index {
    identity: String,
    db: Connection,
    changes: Arc<Changes>,
    audit_after: String,
}

enum Failure {
    Source(String),
    Cache(rusqlite::Error),
}
impl From<rusqlite::Error> for Failure {
    fn from(error: rusqlite::Error) -> Self {
        Self::Cache(error)
    }
}
impl From<String> for Failure {
    fn from(error: String) -> Self {
        Self::Source(error)
    }
}
impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self {
        Self::Source(STORAGE.into())
    }
}

type Result<T> = std::result::Result<T, Failure>;

impl Storage {
    pub(crate) fn invalidate_navigation(&self, id: &str) {
        self.note_change(id, None);
    }

    pub(crate) fn navigation_directory_change<T>(
        &self,
        root: &Dir,
        id: &str,
        change: impl FnOnce() -> T,
    ) -> T {
        let modified = || {
            root.dir_metadata()
                .ok()?
                .modified()
                .ok()
                .map(|t| t.into_std())
        };
        let before = modified();
        let result = change();
        self.note_change(id, Some((before, modified())));
        result
    }

    fn note_change(&self, id: &str, times: Option<(Option<SystemTime>, Option<SystemTime>)>) {
        let mut readers = READERS.lock().unwrap_or_else(|e| e.into_inner());
        readers.retain(|(location, weak)| {
            let Some(changes) = weak.upgrade() else {
                return false;
            };
            if location == &self.location {
                let mut pending = changes.lock().unwrap_or_else(|e| e.into_inner());
                pending.ids.insert(id.into());
                if let Some((before, after)) = times
                    && before.is_some()
                    && pending.root_time == before
                {
                    pending.root_time = after;
                }
            }
            true
        });
    }

    pub(crate) fn navigation_page(
        &self,
        archived: bool,
        after: Option<ConversationCursor>,
    ) -> std::result::Result<Vec<ConversationSummary>, String> {
        let navigation = &self.conversation_indexes.navigation;
        let mut state = navigation.state.lock().map_err(|_| STORAGE)?;
        let _lock = self.lock_conversation(false)?;
        let Some(root) = self.conversations_directory(false)? else {
            *state = None;
            return Ok(Vec::new());
        };
        let identity = identity(self);
        if state
            .as_ref()
            .is_some_and(|index| index.identity != identity)
        {
            *state = None;
        }
        for attempt in 0..3 {
            let path = navigation
                .directory
                .as_ref()
                .filter(|_| state.is_none() && attempt < 2)
                .and_then(|base| cache_path(base, &identity));
            let file = path.as_deref();
            let result = (|| {
                if state.is_none() {
                    *state = Some(Index::open(self, identity.clone(), file)?);
                }
                state
                    .as_mut()
                    .unwrap()
                    .page(&root, archived, after.as_ref())
            })();
            match result {
                Ok(rows) => return Ok(rows),
                Err(Failure::Source(error)) => {
                    *state = None;
                    return Err(error);
                }
                Err(Failure::Cache(error)) => {
                    *state = None;
                    if let Some(path) = file
                        && matches!(
                            error.sqlite_error_code(),
                            Some(
                                rusqlite::ErrorCode::DatabaseCorrupt
                                    | rusqlite::ErrorCode::NotADatabase
                            )
                        )
                    {
                        let _ = fs::remove_file(path);
                    }
                }
            }
        }
        Err(STORAGE.into())
    }
}

fn identity(storage: &Storage) -> String {
    let mut key = storage.location.as_os_str().as_encoded_bytes().to_vec();
    key.push(0);
    key.extend_from_slice(storage.scope.as_bytes());
    digest(&SHA256, &key)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn cache_path(base: &Path, identity: &str) -> Option<PathBuf> {
    let ancestor = base.ancestors().find(|p| p.exists())?.canonicalize().ok()?;
    if !crate::durable_storage::git_staging_is_independent(&ancestor).ok()?
        || ancestor.ancestors().any(|dir| dir.join(".git").exists())
    {
        return None;
    }
    fs::create_dir_all(base).ok()?;
    let base = base.canonicalize().ok()?;
    let parent = crate::durable_storage::open_storage_dir(&base).ok()?;
    let folder = "conversation-navigation-v1";
    let directory = open_dir(&parent, folder, true).ok()??;
    let name = format!("{identity}.sqlite");
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(true)
        .follow(FollowSymlinks::No);
    situate_host::fs::private_file_options(&mut options);
    situate_host::fs::nonblocking_file_options(&mut options);
    let file = directory.open_with(&name, &options).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || !situate_host::fs::is_private_record(&metadata) {
        return None;
    }
    let file = file.into_std();
    if !situate_host::fs::is_single_link(&file, &file.metadata().ok()?).ok()? {
        return None;
    }
    Some(base.join(folder).join(name))
}

const PAGE: &str = "SELECT id, rank FROM chats INDEXED BY navigation
    WHERE archived = ?1 AND (rank, id) > (?2, ?3) ORDER BY rank, id LIMIT ?4";

// Negation makes both key components ascend. JSON timestamps are finite.
fn rank(time: Option<f64>) -> f64 {
    time.map_or(f64::INFINITY, |t| -t)
}

impl Index {
    fn open(storage: &Storage, identity: String, file: Option<&Path>) -> Result<Self> {
        let db = match file {
            Some(path) => Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?,
            None => Connection::open_in_memory()?,
        };
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;
            PRAGMA journal_mode=MEMORY; PRAGMA secure_delete=ON;
            CREATE TABLE IF NOT EXISTS chats(id TEXT PRIMARY KEY, archived INTEGER NOT NULL, rank REAL NOT NULL, stamp BLOB NOT NULL) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS navigation ON chats(archived,rank,id);")?;
        if file.is_some()
            && db.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))? != "ok"
        {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                None,
            )
            .into());
        }
        let changes = Arc::default();
        let mut readers = READERS.lock().unwrap_or_else(|e| e.into_inner());
        readers.retain(|(_, weak)| weak.strong_count() > 0);
        readers.push((storage.location.clone(), Arc::downgrade(&changes)));
        Ok(Self {
            identity,
            db,
            changes,
            audit_after: String::new(),
        })
    }

    fn page(
        &mut self,
        root: &Dir,
        archived: bool,
        after: Option<&ConversationCursor>,
    ) -> Result<Vec<ConversationSummary>> {
        let root_time = root.dir_metadata()?.modified()?.into_std();
        let changed = std::mem::take(&mut *self.changes.lock().unwrap_or_else(|e| e.into_inner()));
        let tx = self.db.transaction()?;
        if changed.root_time != Some(root_time) {
            reconcile(&tx, root)?;
        } else {
            // External replacements inside an existing chat don't touch the root directory.
            let ids = tx
                .prepare_cached("SELECT id, archived, rank, stamp FROM chats WHERE id > ?1 ORDER BY id LIMIT 64")?
                .query_map([&self.audit_after], Key::read)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            self.audit_after = if ids.len() == 64 {
                ids[63].0.clone()
            } else {
                String::new()
            };
            for (id, cached) in ids {
                refresh(&tx, root, &id, Some(&cached))?;
            }
        }
        for id in changed.ids {
            refresh(&tx, root, &id, None)?;
        }
        let (time, id) = after.map_or((f64::NEG_INFINITY, ""), |cursor| {
            (rank(cursor.last_user_message_at), cursor.id.as_str())
        });
        let mut retries = 0;
        let rows = loop {
            if retries > 2 {
                return Err(Failure::Cache(rusqlite::Error::InvalidQuery));
            }
            retries += 1;
            let keys = tx
                .prepare_cached(PAGE)?
                .query_map(
                    params![archived, time, id, CONVERSATION_PAGE_SIZE + 1],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?)),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut rows = Vec::new();
            let mut stale = false;
            for (id, key) in keys {
                let dir = chat(root, &id)?;
                match summary(dir.as_ref(), &id)? {
                    Some(row)
                        if row.archived == archived && rank(row.last_user_message_at) == key =>
                    {
                        rows.push(row)
                    }
                    _ => {
                        refresh(&tx, root, &id, None)?;
                        stale = true;
                    }
                }
            }
            if !stale {
                break rows;
            }
        };
        tx.commit()?;
        self.changes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .root_time = Some(root_time);
        Ok(rows)
    }
}

fn reconcile(db: &Connection, root: &Dir) -> Result<()> {
    let mut removed = db
        .prepare("SELECT id, archived, rank, stamp FROM chats")?
        .query_map([], Key::read)?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    let mut chats = Vec::new();
    for entry in root.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str().filter(|id| validate_id(id).is_ok()) else {
            continue;
        };
        if entry.file_type()?.is_dir() {
            chats.push((id.to_owned(), removed.remove(id)));
        }
    }
    // Only the startup/recovery scan fans out. SQLite writes stay on the owning thread.
    if chats.len() < 1024 {
        for (id, cached) in chats {
            refresh(db, root, &id, cached.as_ref())?;
        }
    } else {
        std::thread::scope(|scope| -> Result<()> {
            let workers = chats
                .chunks(chats.len().div_ceil(4))
                .map(|batch| {
                    std::thread::Builder::new().spawn_scoped(scope, move || {
                        let mut updates = Vec::new();
                        for (id, cached) in batch {
                            let dir =
                                chat(root, id)?.ok_or_else(|| Failure::Source(STORAGE.into()))?;
                            if let Some(key) = inspect(&dir, id, cached.as_ref())? {
                                updates.push((id, key));
                            }
                        }
                        Ok::<_, Failure>(updates)
                    })
                })
                .collect::<io::Result<Vec<_>>>()?;
            for worker in workers {
                for (id, key) in worker
                    .join()
                    .map_err(|_| Failure::Source(STORAGE.into()))??
                {
                    key.write(db, id)?;
                }
            }
            Ok(())
        })?;
    }
    for id in removed.into_keys() {
        db.execute("DELETE FROM chats WHERE id=?1", [id])?;
    }
    Ok(())
}

fn chat(root: &Dir, id: &str) -> Result<Option<Dir>> {
    validate_id(id)?;
    match root.open_dir_nofollow(id) {
        Ok(dir) => Ok(Some(dir)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn summary(dir: Option<&Dir>, id: &str) -> Result<Option<ConversationSummary>> {
    let Some(dir) = dir else { return Ok(None) };
    let value = match metadata(dir, id) {
        Ok(Some(value)) => value,
        Err(error) if error == STORAGE => return Err(Failure::Source(error)),
        Ok(None) | Err(_) => return Ok(None),
    };
    Ok(ConversationSummary::from_metadata(
        value,
        read_archive(dir)?,
    ))
}

fn stamp(dir: &Dir) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    for name in ["metadata.json", "archive.json"] {
        match dir.symlink_metadata(name) {
            Ok(m) => {
                bytes.push(u8::from(m.is_file()) + 1);
                bytes.extend_from_slice(&m.len().to_le_bytes());
                if let Some((dev, ino, sec, nanos, mode)) =
                    situate_host::fs::file_change_identity(&m)
                {
                    bytes.extend_from_slice(&dev.to_le_bytes());
                    bytes.extend_from_slice(&ino.to_le_bytes());
                    bytes.extend_from_slice(&sec.to_le_bytes());
                    bytes.extend_from_slice(&nanos.to_le_bytes());
                    bytes.extend_from_slice(&mode.to_le_bytes());
                }
                bytes.extend_from_slice(
                    &m.modified()?
                        .into_std()
                        .duration_since(SystemTime::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos()
                        .to_le_bytes(),
                );
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => bytes.push(0),
            Err(error) => return Err(error),
        }
    }
    Ok(bytes)
}

struct Key {
    archived: i32,
    rank: f64,
    stamp: Vec<u8>,
}

impl Key {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, Self)> {
        Ok((
            row.get(0)?,
            Self {
                archived: row.get(1)?,
                rank: row.get(2)?,
                stamp: row.get(3)?,
            },
        ))
    }

    fn write(self, db: &Connection, id: &str) -> Result<()> {
        db.prepare_cached("INSERT OR REPLACE INTO chats VALUES(?1,?2,?3,?4)")?
            .execute(params![id, self.archived, self.rank, self.stamp])?;
        Ok(())
    }
}

fn refresh(db: &Connection, root: &Dir, id: &str, cached: Option<&Key>) -> Result<()> {
    let Some(dir) = chat(root, id)? else {
        db.execute("DELETE FROM chats WHERE id=?1", [id])?;
        return Ok(());
    };
    if let Some(key) = inspect(&dir, id, cached)? {
        key.write(db, id)?;
    }
    Ok(())
}

fn inspect(dir: &Dir, id: &str, cached: Option<&Key>) -> Result<Option<Key>> {
    let mut stamp = stamp(dir)?;
    stamp.extend_from_slice(id.as_bytes());
    let proof = |archived: i32, key: f64| {
        let mut bytes = stamp.clone();
        bytes.extend_from_slice(&archived.to_le_bytes());
        bytes.extend_from_slice(&(if key == 0.0 { 0.0 } else { key }).to_le_bytes());
        digest(&SHA256, &bytes)
    };
    // Older indexes also stamped transient read failures as hidden chats.
    if let Some(key) = cached
        && matches!(key.archived, 0 | 1)
        && key.stamp == proof(key.archived, key.rank).as_ref()
    {
        return Ok(None);
    }
    let (archived, key) = summary(Some(dir), id)?.map_or((2, 0.0), |row| {
        (i32::from(row.archived), rank(row.last_user_message_at))
    });
    Ok(Some(Key {
        archived,
        rank: key,
        stamp: proof(archived, key).as_ref().to_vec(),
    }))
}

#[cfg(test)]
mod tests;
