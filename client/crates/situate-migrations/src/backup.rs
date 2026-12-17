use crate::{MigrationError, MigrationErrorKind, Result, filesystem as fs, metadata};
use cap_std::fs::{Dir, File, Permissions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
};

pub(crate) const TEMPORARY: &str = "backup.tar.tmp";
pub(crate) const RECOVERABLE: &str = "backup.tar";
pub(crate) const RETIRED: &str = "retired.tar";
const LEGACY_MANIFEST_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    directory: bool,
    mode: u32,
    bytes: u64,
    digest: String,
}
// The payload is a sorted depth-first walk. Generate the same JSON object
// in that order so verification needs only the previous path and a digest.
struct Manifest<W> {
    output: W,
    bytes: u64,
    previous: String,
    was_directory: bool,
}

impl<W: Write> Manifest<W> {
    fn new(mut output: W) -> Result<Self> {
        output.write_all(b"{")?;
        Ok(Self {
            output,
            bytes: 1,
            previous: String::new(),
            was_directory: false,
        })
    }

    fn record(&mut self, name: &str, entry: &Entry) -> Result<()> {
        // Strict component order excludes duplicates. A non-root parent
        // must be the preceding directory or contain the preceding entry.
        let parent = Path::new(name).parent().ok_or_else(invalid)?;
        let previous = Path::new(&self.previous);
        if !path_order(&self.previous, name).is_lt()
            || !previous.starts_with(parent)
            || (!self.previous.is_empty() && previous == parent && !self.was_directory)
        {
            return Err(invalid());
        }
        name.clone_into(&mut self.previous);
        self.was_directory = entry.directory;
        let mut field = serde_json::to_vec(name).map_err(|_| invalid())?;
        field.push(b':');
        serde_json::to_writer(&mut field, entry).map_err(|_| invalid())?;
        if field.len() as u64 + 2 > LEGACY_MANIFEST_LIMIT {
            return Err(invalid());
        }
        if self.bytes > 1 {
            self.output.write_all(b",")?;
            self.bytes += 1;
        }
        self.output.write_all(&field)?;
        self.bytes += field.len() as u64;
        Ok(())
    }

    fn finish(mut self) -> Result<(W, u64)> {
        self.output.write_all(b"}")?;
        Ok((self.output, self.bytes + 1))
    }
}

fn verify_manifest<R: Read>(
    mut entry: tar::Entry<'_, R>,
    manifest: Manifest<Sha256>,
    source: Option<Sha256>,
) -> Result<()> {
    let (hash, size) = manifest.finish()?;
    if !entry.header().entry_type().is_file() || entry.size() != size {
        return Err(invalid());
    }
    let expected = hash.finalize();
    if source.is_some_and(|source| source.finalize() != expected) {
        return Err(invalid());
    }
    if size > LEGACY_MANIFEST_LIMIT {
        let mut actual = Sha256::new();
        if std::io::copy(&mut entry, &mut actual)? != size || actual.finalize() != expected {
            return Err(invalid());
        }
        return Ok(());
    }

    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes)?;
    if Sha256::digest(&bytes) == expected {
        return Ok(());
    }
    // Older writers sorted full path strings: e.g. a.txt precedes a/b.
    // Only their bounded manifests can need this alternate ordering.
    let old: BTreeMap<String, Entry> = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let mut fields: Vec<_> = old.into_iter().collect();
    fields.sort_unstable_by(|a, b| path_order(&a.0, &b.0));
    let mut canonical = Manifest::new(Sha256::new())?;
    for (name, entry) in fields {
        canonical.record(&name, &entry)?;
    }
    if canonical.finish()?.0.finalize() != expected {
        return Err(invalid());
    }
    Ok(())
}

fn path_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.split(std::path::MAIN_SEPARATOR)
        .cmp(b.split(std::path::MAIN_SEPARATOR))
}

pub(crate) struct VerifiedBackup {
    file: File,
    pub metadata: Option<serde_json::Value>,
}

struct Hashed<R> {
    reader: R,
    hash: Sha256,
    bytes: u64,
}
impl<R: Read> Hashed<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            hash: Sha256::new(),
            bytes: 0,
        }
    }
}
impl<R: Read> Read for Hashed<R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let read = self.reader.read(bytes)?;
        self.hash.update(&bytes[..read]);
        self.bytes += read as u64;
        Ok(read)
    }
}

#[cfg(unix)]
fn mode(metadata: &cap_std::fs::Metadata) -> u32 {
    use cap_std::fs::PermissionsExt;
    metadata.permissions().mode() & 0o777
}
#[cfg(not(unix))]
fn mode(_: &cap_std::fs::Metadata) -> u32 {
    0o600
}
fn set_mode(dir: &Dir, name: &str, mode: u32) -> Result<()> {
    #[cfg(unix)]
    {
        use cap_std::fs::PermissionsExt;
        dir.set_permissions(name, Permissions::from_mode(mode))?;
    }
    let _ = (dir, name, mode);
    Ok(())
}
fn invalid() -> MigrationError {
    MigrationError::new(MigrationErrorKind::RestorationFailed)
}
fn header(directory: bool, mode: u32, bytes: u64) -> tar::Header {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(if directory {
        tar::EntryType::Directory
    } else {
        tar::EntryType::Regular
    });
    header.set_mode(mode);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header.set_size(bytes);
    header
}
fn pack(
    dir: &Dir,
    prefix: &Path,
    archive: &mut tar::Builder<&mut File>,
    manifest: &mut Manifest<Sha256>,
) -> Result<()> {
    for name in fs::names(dir)? {
        if prefix.as_os_str().is_empty() && name == fs::CONTROL {
            continue;
        }
        let path = prefix.join(&name);
        let metadata = dir.symlink_metadata(&name)?;
        let directory = metadata.is_dir();
        if !directory && !metadata.is_file() {
            return Err(MigrationError::new(MigrationErrorKind::UnsafePath));
        }
        let mode = mode(&metadata);
        let mut header = header(directory, mode, if directory { 0 } else { metadata.len() });
        let (bytes, digest) = if directory {
            archive.append_data(
                &mut header,
                Path::new("payload").join(&path),
                std::io::empty(),
            )?;
            (0, String::new())
        } else {
            let file = fs::open_read(dir, &name)?;
            let mut reader = Hashed::new(file.take(metadata.len()));
            archive.append_data(&mut header, Path::new("payload").join(&path), &mut reader)?;
            if reader.bytes != metadata.len() {
                return Err(MigrationError::new(MigrationErrorKind::Io));
            }
            (reader.bytes, format!("{:x}", reader.hash.finalize()))
        };
        fs::checkpoint("copy-write")?;
        manifest.record(
            path.to_str().ok_or_else(invalid)?,
            &Entry {
                directory,
                mode,
                bytes,
                digest,
            },
        )?;
        if directory {
            pack(&fs::child(dir, &name)?, &path, archive, manifest)?;
        }
        fs::checkpoint("copy-entry")?;
    }
    Ok(())
}
fn payload_path(path: &Path) -> Result<PathBuf> {
    let relative = path.strip_prefix("payload").map_err(|_| invalid())?;
    let components: Vec<_> = relative.components().collect();
    if components.is_empty()
        || components
            .iter()
            .any(|component| !matches!(component, Component::Normal(_)))
        || components[0]
            .as_os_str()
            .to_str()
            .is_none_or(|name| name.eq_ignore_ascii_case(fs::CONTROL))
    {
        return Err(invalid());
    }
    Ok(components.iter().collect())
}
// tar's decoded iterator buffers extension bodies before exposing their
// sizes. Our writers only use GNU long names, never links or PAX records.
fn archive_entries<R: Read>(
    archive: &mut tar::Archive<R>,
) -> Result<impl Iterator<Item = Result<(PathBuf, tar::Entry<'_, R>)>>> {
    let mut entries = archive.entries()?.raw(true);
    Ok(std::iter::from_fn(move || {
        let first = entries.next()?;
        Some((|| {
            let mut entry = first?;
            let path = if entry.header().entry_type().is_gnu_longname() {
                if entry.header().as_gnu().is_none() || entry.size() > LEGACY_MANIFEST_LIMIT {
                    return Err(invalid());
                }
                let mut name = String::new();
                entry.read_to_string(&mut name)?;
                let path = name.strip_suffix('\0').ok_or_else(invalid)?;
                if path.contains('\0') {
                    return Err(invalid());
                }
                entry = entries.next().ok_or_else(invalid)??;
                PathBuf::from(path)
            } else {
                entry.path()?.into_owned()
            };
            let kind = entry.header().entry_type();
            if !kind.is_file() && !kind.is_dir() {
                return Err(invalid());
            }
            Ok((path, entry))
        })())
    }))
}

fn inspect(file: &mut File, source: Option<Sha256>) -> Result<Option<serde_json::Value>> {
    let mut manifest = Manifest::new(Sha256::new())?;
    let mut archive = tar::Archive::new(BufReader::new(file));
    let mut entries = archive_entries(&mut archive)?;
    let mut compatibility = None;
    for entry in entries.by_ref() {
        let (path, entry) = entry?;
        if path == Path::new("manifest.json") {
            verify_manifest(entry, manifest, source)?;
            if entries.next().is_some() {
                return Err(invalid());
            }
            return Ok(compatibility);
        }
        payload_entry(&path, entry, &mut manifest, &mut compatibility)?;
    }
    Err(invalid())
}

fn payload_entry<R: Read, W: Write>(
    path: &Path,
    entry: tar::Entry<'_, R>,
    manifest: &mut Manifest<W>,
    compatibility: &mut Option<serde_json::Value>,
) -> Result<()> {
    let path = payload_path(path)?;
    let name = path.to_str().ok_or_else(invalid)?;
    let directory = entry.header().entry_type().is_dir();
    if directory && entry.size() != 0 {
        return Err(invalid());
    }
    let mode = entry.header().mode()?;
    if mode & !0o777 != 0 {
        return Err(invalid());
    }
    let size = entry.size();
    let mut reader = Hashed::new(entry);
    if name == metadata::FILE {
        if directory || size > metadata::LIMIT {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes)?;
        *compatibility = Some(metadata::decode(&bytes)?);
    } else {
        std::io::copy(&mut reader, &mut std::io::sink())?;
    }
    if reader.bytes != size {
        return Err(invalid());
    }
    let value = Entry {
        directory,
        mode,
        bytes: reader.bytes,
        digest: if directory {
            String::new()
        } else {
            format!("{:x}", reader.hash.finalize())
        },
    };
    manifest.record(name, &value)
}

pub(crate) fn pending(control: &Dir) -> Result<bool> {
    for name in [TEMPORARY, RECOVERABLE, RETIRED] {
        if fs::exists(control, name)? {
            return Ok(true);
        }
    }
    Ok(false)
}
pub(crate) fn create(managed: &Dir, control: &Dir) -> Result<()> {
    if pending(control)? {
        return Err(MigrationError::new(MigrationErrorKind::Io));
    }
    let mut file = control.open_with(
        TEMPORARY,
        fs::options().read(true).write(true).create_new(true),
    )?;
    fs::sync(control)?;
    let mut archive = tar::Builder::new(&mut file);
    let mut manifest = Manifest::new(Sha256::new())?;
    pack(managed, Path::new(""), &mut archive, &mut manifest)?;
    fs::checkpoint("backup-copied")?;
    let (source, size) = manifest.finish()?;
    // Replay the immutable payload prefix, not the live workspace. This keeps
    // the manifest out of memory without leaving a second recovery file.
    let length = archive.get_mut().stream_position()?;
    let input = fs::open_read(control, TEMPORARY)?.take(length);
    let mut payload = tar::Archive::new(BufReader::new(input));
    let mut description = header(false, 0o600, size);
    let output = archive.append_writer(&mut description, "manifest.json")?;
    let mut writer = Manifest::new(BufWriter::new(output))?;
    for entry in archive_entries(&mut payload)? {
        let (path, entry) = entry?;
        payload_entry(&path, entry, &mut writer, &mut None)?;
        fs::checkpoint("manifest-record")?;
    }
    let (mut output, written) = writer.finish()?;
    if written != size {
        return Err(invalid());
    }
    output.flush()?;
    output.into_inner().map_err(|e| e.into_error())?.finish()?;
    drop(payload);
    archive.finish()?;
    drop(archive);
    file.flush()?;
    fs::checkpoint("file-sync")?;
    file.sync_all()?;
    file.seek(SeekFrom::Start(0))?;
    inspect(&mut file, Some(source)).map_err(|error| error.with_kind(MigrationErrorKind::Io))?;
    drop(file);
    fs::checkpoint("backup-complete")?;
    fs::checkpoint("publish-rename")?;
    control.rename(TEMPORARY, control, RECOVERABLE)?;
    fs::checkpoint("backup-published")?;
    fs::sync(control)?;
    fs::checkpoint("backup-durable")?;
    Ok(())
}
pub(crate) fn verify(control: &Dir) -> Result<VerifiedBackup> {
    let mut file = fs::open_read(control, RECOVERABLE)?;
    let metadata = inspect(&mut file, None)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(VerifiedBackup { file, metadata })
}
pub(crate) fn restore(managed: &Dir, control: &Dir) -> Result<()> {
    let backup = verify(control)?;
    fs::sync(control)?;
    set_mode(managed, ".", 0o700)?;
    for name in fs::names(managed)? {
        if name != fs::CONTROL {
            fs::remove_tree(managed, &name)?;
            fs::checkpoint("restore-remove")?;
        }
    }
    fs::checkpoint("restore-empty")?;
    let mut directories = Vec::new();
    let mut archive = tar::Archive::new(BufReader::new(backup.file));
    for entry in archive_entries(&mut archive)? {
        let (path, mut entry) = entry?;
        if path == Path::new("manifest.json") {
            continue;
        }
        let path = payload_path(&path)?;
        let mut parent = managed.try_clone()?;
        for component in path.parent().ok_or_else(invalid)?.components() {
            parent = fs::child(&parent, component.as_os_str())?;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(invalid)?;
        let mode = entry.header().mode()?;
        if entry.header().entry_type().is_dir() {
            fs::ensure_child(&parent, name)?;
            directories.push((path, mode));
        } else {
            let mut to = parent.open_with(name, fs::options().write(true).create_new(true))?;
            std::io::copy(&mut entry, &mut to)?;
            fs::checkpoint("restore-write")?;
            set_mode(&parent, name, mode)?;
            to.sync_all()?;
            fs::sync(&parent)?;
        }
        fs::checkpoint("restore-entry")?;
    }
    for (path, mode) in directories.into_iter().rev() {
        let dir = fs::child(managed, &path)?;
        set_mode(&dir, ".", mode)?;
        fs::sync(&dir)?;
    }
    fs::sync(managed)?;
    fs::checkpoint("restored")
}
fn remove_archive(control: &Dir, name: &str) -> Result<()> {
    fs::regular(control, name)?;
    fs::checkpoint("delete-entry")?;
    control.remove_file(name)?;
    fs::checkpoint("entry-deleted")?;
    fs::sync(control)
}
pub(crate) fn cleanup(control: &Dir) -> Result<()> {
    if fs::exists(control, RETIRED)? {
        fs::sync(control)?;
        fs::checkpoint("cleanup-start")?;
        remove_archive(control, RETIRED)?;
        fs::checkpoint("cleanup-finished")?;
    }
    if fs::exists(control, TEMPORARY)? {
        remove_archive(control, TEMPORARY)?;
    }
    fs::sync(control)
}
pub(crate) fn retire(control: &Dir) -> Result<()> {
    if fs::exists(control, RETIRED)? {
        return Err(MigrationError::new(MigrationErrorKind::CleanupFailed));
    }
    fs::checkpoint("retire-start")?;
    fs::checkpoint("retire-rename")?;
    control.rename(RECOVERABLE, control, RETIRED)?;
    fs::checkpoint("backup-retired")?;
    fs::sync(control)?;
    fs::checkpoint("retirement-durable")?;
    cleanup(control)
}

#[cfg(test)]
#[path = "../tests/support/backup_cases.rs"]
mod tests;
