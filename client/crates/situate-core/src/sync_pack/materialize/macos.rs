use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use flate2::{Compression, write::ZlibEncoder};

use super::{DecodedPack, MaterializedPack};
use crate::sync_pack::{
    graph::{Graph, check_deadline},
    write_loose_header,
};

const STAGE_NAME: &str = "sync-pack-objects-v1";
const MAX_LOOSE_BYTES: u64 = 272 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(30);
const HEAD: &[u8] = b"ref: refs/heads/main\n";
const CONFIG: &[u8] = b"[core]\n\trepositoryformatversion = 0\n\tbare = true\n";

pub(super) fn materialize(
    mut pack: DecodedPack,
    roots: &[[u8; 20]],
    private_staging: &Path,
) -> io::Result<MaterializedPack> {
    let deadline = Instant::now() + DEADLINE;
    let mut graph = Graph::new(pack.object_count(), deadline);
    for ordinal in 0..pack.object_count() {
        let object = pack.object(ordinal)?.ok_or(io::ErrorKind::InvalidData)?;
        let size = object.byte_length();
        graph.add(object.id(), object.kind(), size, || {
            let mut body = Vec::with_capacity(size as usize);
            object.take(size + 1).read_to_end(&mut body)?;
            Ok(body)
        })?;
    }
    graph.verify(roots)?;
    let stage = Stage::create(private_staging)?;
    let path = &stage.path;
    let objects = path.join("objects");
    fs::create_dir(&objects)?;
    fs::create_dir(path.join("refs"))?;
    fs::create_dir(path.join("refs/heads"))?;
    new_file(&path.join("HEAD"))?.write_all(HEAD)?;
    new_file(&path.join("config"))?.write_all(CONFIG)?;

    let mut remaining = MAX_LOOSE_BYTES;
    let mut fanout = [false; 256];
    let mut buffer = [0; 16 * 1024];
    for ordinal in 0..pack.object_count() {
        check_deadline(deadline)?;
        let mut object = pack.object(ordinal)?.ok_or(io::ErrorKind::InvalidData)?;
        let id = object.id();
        let hex = lowercase_hex(id);
        let prefix = objects.join(&hex[..2]);
        let existed = &mut fanout[usize::from(id[0])];
        if !*existed {
            fs::create_dir(&prefix)?;
            *existed = true;
        }
        let file = new_file(&prefix.join(&hex[2..]))?;
        let mut loose = ZlibEncoder::new(
            DiskBudget {
                file,
                remaining: &mut remaining,
            },
            Compression::fast(),
        );
        write_loose_header(&mut loose, object.kind(), object.byte_length())?;
        loop {
            check_deadline(deadline)?;
            let count = object.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            loose.write_all(&buffer[..count])?;
        }
        loose.finish()?;
    }
    check_deadline(deadline)?;
    Ok(MaterializedPack {
        path: stage.path.clone(),
        _stage: stage,
    })
}

pub(super) struct Stage {
    path: PathBuf,
    _lock: File,
}

impl Stage {
    fn create(private: &Path) -> io::Result<Self> {
        if !owned_directory(&fs::symlink_metadata(private)?) {
            return Err(not_private());
        }
        let private = private.canonicalize()?;
        for ancestor in private.ancestors() {
            for marker in [".git", ".situate", "HEAD"] {
                match ancestor.join(marker).symlink_metadata() {
                    Ok(_) => return Err(not_private()),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                    Err(error) => return Err(error),
                }
            }
        }
        // Lock the stable parent so cleanup cannot unlink another process's lock.
        let lock = File::open(&private)?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let path = private.join(STAGE_NAME);
        match path.symlink_metadata() {
            Ok(metadata) if owned_directory(&metadata) => fs::remove_dir_all(&path)?,
            Ok(_) => return Err(not_private()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self { path, _lock: lock })
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn owned_directory(metadata: &fs::Metadata) -> bool {
    metadata.is_dir()
        && metadata.mode() & 0o077 == 0
        && metadata.uid() == unsafe { libc::geteuid() }
}

fn not_private() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Git objects require private staging",
    )
}

fn new_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

fn lowercase_hex(id: [u8; 20]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut name = String::with_capacity(40);
    for byte in id {
        name.push(char::from(HEX[usize::from(byte >> 4)]));
        name.push(char::from(HEX[usize::from(byte & 0xf)]));
    }
    name
}

struct DiskBudget<'a> {
    file: File,
    remaining: &'a mut u64,
}

impl Write for DiskBudget<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > *self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::FileTooLarge,
                "Loose Git objects exceed their staging budget",
            ));
        }
        let written = self.file.write(bytes)?;
        *self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
#[test]
fn disk_budget_is_shared_across_files_and_refuses_excess_before_writing() {
    let mut remaining = 5;
    for payload in [b"123".as_slice(), b"45"] {
        let mut writer = DiskBudget {
            file: tempfile::tempfile().unwrap(),
            remaining: &mut remaining,
        };
        writer.write_all(payload).unwrap();
        assert_eq!(writer.file.metadata().unwrap().len(), payload.len() as u64);
    }
    let mut writer = DiskBudget {
        file: tempfile::tempfile().unwrap(),
        remaining: &mut remaining,
    };
    assert_eq!(
        writer.write_all(b"6").unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
    assert_eq!(writer.file.metadata().unwrap().len(), 0);
}
