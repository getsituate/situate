use super::*;
use crate::{durable_storage, sync_pack};
use flate2::{Decompress, FlushDecompress, Status};
use observation::FileStamp;
use std::{
    cell::Cell,
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    sync::{Arc, Weak},
};

// Prefer the numerous small records over attachments. Bound the scan even if
// every entry is ineligible, and charge inflation independently of disk size.
const MIN_LOOSE: usize = 128;
const MIN_BATCH: usize = 32;
const RETIRE_PER_LEASE: usize = 32;
const BATCH: usize = 1024;
const SCAN: usize = BATCH * 4;
const SMALL: usize = 16 << 10;
const BYTES: usize = 2 << 20;
const PACK_LIMIT: u64 = 3 << 20;

/// Does not keep the editor's ownership alive across close or a store replacement.
pub struct HistoryPacking {
    owner: Weak<ContentOwnership>,
    start: Cell<u8>,
}

impl ContentStore {
    pub fn history_packing(&self) -> HistoryPacking {
        HistoryPacking {
            owner: Arc::downgrade(&self._ownership),
            start: Cell::new(0),
        }
    }
}

/// One private, self-contained pack. Preparation does not open the workspace
/// repository, consult its configuration or borrow objects from its packs.
pub struct PreparedHistoryPack {
    owner: Weak<ContentOwnership>,
    basis: Basis,
    installed: Option<(FileStamp, FileStamp)>,
    loose: BTreeMap<Oid, Loose>,
    pack: Member,
    index: Member,
}

struct Loose {
    stamp: FileStamp,
    compressed: Vec<u8>,
}

struct Member {
    name: String,
    bytes: Vec<u8>,
}

#[derive(PartialEq, Eq)]
struct Basis {
    history: same_file::Handle,
    objects: same_file::Handle,
    packs: same_file::Handle,
    pack_generation: (u64, u64, i64, i64, u32),
    lock: FileStamp,
    config: FileStamp,
    main: FileStamp,
    files: Option<FileStamp>,
}

fn identity(dir: &Dir) -> Result<same_file::Handle> {
    Ok(same_file::Handle::from_file(
        dir.try_clone()?.into_std_file(),
    )?)
}

fn stamp(dir: &Dir, name: &str) -> Result<FileStamp> {
    let stamp = FileStamp::read(&dir.symlink_metadata(name)?)?;
    if !stamp.reusable(&stamp) {
        return Err(ContentError::Busy);
    }
    Ok(stamp)
}

fn generation(dir: &Dir) -> Result<(u64, u64, i64, i64, u32)> {
    situate_host::fs::file_change_identity(&dir.dir_metadata()?).ok_or(ContentError::Busy)
}

impl Basis {
    fn read(marker: &Dir, history: &Dir, objects: &Dir, packs: &Dir) -> Result<Self> {
        sync_apply::require_no_interrupted_apply(history)?;
        require_absent(history, "commondir", "native.content.reference.invalid")?;
        let info = child_dir(objects, "info")?;
        for name in [
            "alternates",
            "http-alternates",
            "commit-graph",
            "commit-graphs",
        ] {
            require_absent(&info, name, "native.content.reference.invalid")?;
        }
        require_absent(
            packs,
            "multi-pack-index",
            "native.content.reference.invalid",
        )?;
        let refs = child_dir(history, "refs")?;
        let files = match child_dir(&refs, "situate")
            .map_err(ContentError::from)
            .and_then(|dir| stamp(&dir, "files"))
        {
            Ok(value) => Some(value),
            Err(ContentError::Io(error)) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        Ok(Self {
            history: identity(history)?,
            objects: identity(objects)?,
            packs: identity(packs)?,
            pack_generation: generation(packs)?,
            lock: stamp(marker, "content.lock")?,
            config: stamp(history, "config")?,
            main: stamp(&child_dir(&refs, "heads")?, "main")?,
            files,
        })
    }
}

impl HistoryPacking {
    pub fn is_open(&self) -> bool {
        self.owner.strong_count() > 0
    }

    /// Both paths belong to the admitted session. The staging parent must be
    /// private and outside any workspace. Call without the editor or writer lock.
    pub fn prepare(&self, root: &Path, private: &Path) -> Result<Option<PreparedHistoryPack>> {
        // A temporary checkpoint store has already closed. Never reopen and
        // recursively validate an entire history just to do maintenance.
        if !self.is_open() {
            return Ok(None);
        }
        let marker = durable_storage::open_workspace_marker(root)?;
        let history = child_dir(&marker, "history.git")?;
        let objects = child_dir(&history, "objects")?;
        // An ODB opened without this directory has no refreshable pack backend.
        let packs = child_dir(&objects, "pack")?;
        let basis = Basis::read(&marker, &history, &objects, &packs)?;
        let ids = candidates(&objects, &self.start)?;
        if ids.len() < MIN_LOOSE {
            return Ok(None);
        }
        // Refresh scans this directory. Refuse links, non-files and inventories
        // too large to refresh in one writer lease.
        for (i, entry) in packs.entries()?.enumerate() {
            if i >= 4096 || !entry?.file_type()?.is_file() {
                return Err(invalid_object());
            }
        }
        let db = Odb::new()?;
        let _memory = db.add_new_mempack_backend(1)?;
        let loose = collect(&objects, &db, ids)?;
        // A byte-limited batch can be smaller than the loose-file trigger.
        if loose.len() < MIN_BATCH {
            return Ok(None);
        }
        let source = Repository::from_odb(db)?;
        let ids = loose.keys().copied().collect::<Vec<_>>();
        let parent = crate::sync_git_snapshot::staging_parent(private)?;
        let mut builder = tempfile::Builder::new();
        builder.permissions(std::fs::Permissions::from_mode(0o700));
        let stage = builder.tempdir_in(parent)?;
        let mut stream =
            sync_pack::export_selected_objects(&source, &ids, stage.path(), PACK_LIMIT)?;
        let path = stage.path().join("pack");
        std::fs::create_dir(&path)?;
        let mut indexer = git2::Indexer::new(None, &path, 0o600, false)?;
        io::copy(&mut stream, &mut indexer)?;
        let name = indexer.commit()?;
        let dir = durable_storage::open_storage_dir(&path)?;
        let pack = Member::read(&dir, format!("pack-{name}.pack"), PACK_LIMIT)?;
        let index = Member::read(
            &dir,
            format!("pack-{name}.idx"),
            index_size(ids.len()) as u64,
        )?;
        verify(
            stage.path(),
            &source.odb()?,
            &ids,
            &pack.bytes,
            &index.bytes,
        )?;
        Ok(Some(PreparedHistoryPack {
            owner: self.owner.clone(),
            basis,
            installed: None,
            loose,
            pack,
            index,
        }))
    }
}

impl PreparedHistoryPack {
    /// Run one step under the live session's exclusive operation and editor
    /// leases. Release both before the next step. True means cleanup finished;
    /// stopping at any earlier point leaves all objects readable.
    pub fn install_step(&mut self, root: &Path, store: &mut ContentStore) -> Result<bool> {
        if !self.owner.ptr_eq(&Arc::downgrade(&store._ownership)) {
            return Err(ContentError::Busy);
        }
        store.validate_location(root)?;
        let history = &store.history_dir;
        let objects = child_dir(history, "objects")?;
        let packs = child_dir(&objects, "pack")?;
        if self.basis != Basis::read(&store.marker, history, &objects, &packs)? {
            return Err(ContentError::Busy);
        }
        if let Some((pack, index)) = &self.installed {
            if stamp(&packs, &self.pack.name)? != *pack
                || stamp(&packs, &self.index.name)? != *index
            {
                return Err(ContentError::Busy);
            }
            return self.retire(&objects);
        }
        // libgit2 discovers a pair through the index. Never expose a partial
        // index, replace an existing member, or trust a previous failed flush.
        let have_pack = self.pack.present(&packs)?;
        let have_index = self.index.present(&packs)?;
        let mut batch = durable_storage::SyncBatch::default();
        for (member, present) in [(&self.pack, have_pack), (&self.index, have_index)] {
            if present {
                batch.sync_file(history_file_for_sync(&packs, member.name.as_ref())?)?;
            } else {
                member.publish(&packs, &mut batch)?;
            }
        }
        batch.sync_directory(&packs)?;
        batch.sync_directory(&objects)?;
        batch.finish()?;
        let installed = (
            stamp(&packs, &self.pack.name)?,
            stamp(&packs, &self.index.name)?,
        );
        self.pack.check(&packs)?;
        self.index.check(&packs)?;
        // Other live ODBs (including disk alternates) refresh the pack backend
        // on a loose ENOENT. Refresh the writer before retiring even one copy.
        store.repo.odb()?.refresh()?;
        self.basis.pack_generation = generation(&packs)?;
        self.installed = Some(installed);
        Ok(false)
    }

    fn retire(&mut self, objects: &Dir) -> Result<bool> {
        for _ in 0..RETIRE_PER_LEASE {
            let Some((id, loose)) = self.loose.first_key_value() else {
                break;
            };
            let hex = id.to_string();
            let dir = child_dir(objects, &hex[..2])?;
            let name = &hex[2..];
            if stamp(&dir, name)? != loose.stamp
                || read_file_bounded(&dir, name, SMALL as u64)?.0 != loose.compressed
                || stamp(&dir, name)? != loose.stamp
            {
                return Err(ContentError::Busy);
            }
            dir.remove_file(name)?;
            self.loose.pop_first();
        }
        Ok(self.loose.is_empty())
    }
}

impl Member {
    fn read(dir: &Dir, name: String, limit: u64) -> Result<Self> {
        let bytes = read_file_bounded(dir, &name, limit)?.0;
        Ok(Self { name, bytes })
    }

    fn check(&self, dir: &Dir) -> Result<()> {
        if read_file_bounded(dir, &self.name, self.bytes.len() as u64)?.0 != self.bytes {
            return Err(invalid_object());
        }
        Ok(())
    }

    fn present(&self, dir: &Dir) -> Result<bool> {
        match dir.symlink_metadata(&self.name) {
            Ok(_) => self.check(dir).map(|()| true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn publish(&self, dir: &Dir, batch: &mut durable_storage::SyncBatch) -> Result<()> {
        let temp = stage_file(dir, &self.bytes, None, |file| batch.sync_file(file))?;
        durable_storage::rename_noreplace(dir, &temp, dir, &self.name)?;
        Ok(())
    }
}

fn candidates(objects: &Dir, start: &Cell<u8>) -> Result<Vec<Oid>> {
    let mut ids = Vec::new();
    let mut remaining = SCAN;
    let first = start.get();
    for offset in 0..=u8::MAX {
        let prefix = first.wrapping_add(offset);
        let name = format!("{prefix:02x}");
        let dir = match child_dir(objects, &name) {
            Ok(dir) => dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        for entry in dir.entries()?.take(remaining) {
            remaining -= 1;
            let entry = entry?;
            let name = entry.file_name();
            if let Some(name) = name.to_str()
                && name.len() == 38
                && name.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
            {
                if !entry.file_type()?.is_file() {
                    return Err(invalid_object());
                }
                if entry.metadata()?.len() <= SMALL as u64 {
                    ids.push(Oid::from_str(&format!("{prefix:02x}{name}"))?);
                }
            }
        }
        if remaining == 0 || ids.len() >= BATCH {
            // Oversized files in early fanouts must not hide later batches.
            start.set(prefix.wrapping_add(1));
            break;
        }
    }
    ids.sort_unstable();
    Ok(ids)
}

fn collect(objects: &Dir, db: &Odb<'_>, ids: Vec<Oid>) -> Result<BTreeMap<Oid, Loose>> {
    let mut selected = BTreeMap::new();
    let mut remaining = BYTES;
    let mut buf = vec![0; SMALL + 1];
    for id in ids {
        if selected.len() == BATCH || remaining < 2 * buf.len() {
            break;
        }
        let hex = id.to_string();
        let dir = child_dir(objects, &hex[..2])?;
        let name = &hex[2..];
        let before = stamp(&dir, name)?;
        let compressed = read_file_bounded(&dir, name, SMALL as u64)?.0;
        let mut decoder = Decompress::new(true);
        let status = decoder
            .decompress(&compressed, &mut buf, FlushDecompress::Finish)
            .map_err(|_| invalid_object())?;
        let len = decoder.total_out() as usize;
        remaining -= len + compressed.len();
        if len > SMALL {
            continue;
        }
        if status != Status::StreamEnd || decoder.total_in() != compressed.len() as u64 {
            return Err(invalid_object());
        }
        let raw = &buf[..len];
        let end = raw
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(invalid_object)?;
        let data = &raw[end + 1..];
        let (kind, size) = std::str::from_utf8(&raw[..end])
            .ok()
            .and_then(|header| header.split_once(' '))
            .ok_or_else(invalid_object)?;
        let kind = match kind {
            "blob" => ObjectType::Blob,
            "tree" => ObjectType::Tree,
            "commit" => ObjectType::Commit,
            "tag" => continue,
            _ => return Err(invalid_object()),
        };
        if size != data.len().to_string() || db.write(kind, data)? != id {
            return Err(invalid_object());
        }
        selected.insert(
            id,
            Loose {
                stamp: before,
                compressed,
            },
        );
    }
    Ok(selected)
}

fn index_size(objects: usize) -> usize {
    // Git index v2: header, fanout, SHA-1 IDs, CRCs, 32-bit offsets and two checksums.
    8 + 256 * 4 + objects * (20 + 4 + 4) + 40
}

fn verify(stage: &Path, source: &Odb<'_>, ids: &[Oid], pack: &[u8], index: &[u8]) -> Result<()> {
    let checksum = |input: &[u8]| -> Result<Oid> {
        let (data, trailer) =
            input.split_at(input.len().checked_sub(20).ok_or_else(invalid_object)?);
        let mut hash = Sha1CD::default();
        hash.update(data);
        let digest = hash.finalize_cd().map_err(|_| invalid_object())?;
        if digest.as_slice() != trailer {
            return Err(invalid_object());
        }
        Ok(Oid::from_bytes(trailer)?)
    };
    checksum(index)?;
    if index.len() != index_size(ids.len())
        || &index[index.len() - 40..index.len() - 20] != checksum(pack)?.as_bytes()
    {
        return Err(invalid_object());
    }
    // A workspace ODB could satisfy every read from loose files or cache. This
    // database sees only the newly indexed pack, including unreachable objects.
    let packed = Odb::new()?;
    packed.add_disk_alternate(stage.to_str().ok_or(ContentError::InvalidPath)?)?;
    let mut found = Vec::new();
    packed.foreach(|id| {
        found.push(*id);
        found.len() <= ids.len()
    })?;
    found.sort_unstable();
    if found != ids {
        return Err(invalid_object());
    }
    for &id in ids {
        let actual = packed.read(id)?;
        let expected = source.read(id)?;
        if actual.kind() != expected.kind() || actual.data() != expected.data() {
            return Err(invalid_object());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
