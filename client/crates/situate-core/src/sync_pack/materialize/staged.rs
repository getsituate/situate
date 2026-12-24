use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use ring::digest::{Context, Digest, SHA256};
use situate_host::{SyncStorage, SyncStorageHost};

use super::{DecodedPack, MaterializedPack};
use crate::sync_pack::graph::{Graph, VerifiedGraph, check_deadline};

mod packed;

const STAGE_NAME: &str = "sync-pack-objects-v1";
const MAX_STAGED_BYTES: u64 = 272 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(30);
const HEAD: &[u8] = b"ref: refs/heads/main\n";
const CONFIG: &[u8] = b"[core]\n\trepositoryformatversion = 0\n\tbare = true\n";

pub(super) fn materialize(
    pack: DecodedPack,
    roots: &[[u8; 20]],
    private_staging: &Path,
) -> io::Result<MaterializedPack> {
    let mut result = empty(private_staging, MAX_STAGED_BYTES)?;
    let deadline = Instant::now() + DEADLINE;
    result.basis.recheck(&result.stage, deadline)?;
    result
        .basis
        .append(&result.stage, pack, Some(roots), deadline)?;
    Ok(result)
}

pub(super) fn empty(private_staging: &Path, capacity: u64) -> io::Result<MaterializedPack> {
    let stage = Stage::create(private_staging)?;
    let path = &stage.path;
    for name in ["objects", "objects/pack", "refs", "refs/heads"] {
        SyncStorage::create_directory(&path.join(name))?;
    }
    new_file(&path.join("HEAD"))?.write_all(HEAD)?;
    new_file(&path.join("config"))?.write_all(CONFIG)?;
    let basis = Basis {
        graph: VerifiedGraph::default(),
        files: Vec::new(),
        disk_remaining: capacity,
    };
    Ok(MaterializedPack {
        path: stage.path.clone(),
        stage,
        basis: Box::new(basis),
    })
}

pub(super) struct Basis {
    pub(super) graph: VerifiedGraph,
    files: Vec<StagedFile>,
    disk_remaining: u64,
}

struct StagedFile {
    name: String,
    bytes: u64,
    digest: Digest,
}

impl Basis {
    pub(super) fn receive_ranges(
        &mut self,
        stage: &Stage,
        packs: Vec<situate_sync_protocol::AuthenticatedPack>,
        roots: &[[u8; 20]],
        limits: crate::sync_pack::PackPreflightLimits,
    ) -> io::Result<()> {
        self.check_workspace(stage)?;
        let parent = stage.path.parent().ok_or_else(not_private)?;
        crate::sync_pack::decode::decode_ranges(packs, limits, parent, |pack| {
            self.append(stage, pack, None, Instant::now() + DEADLINE)
        })?;
        self.graph.finish_ranges(roots, None)
    }

    pub(super) fn check_workspace(&self, stage: &Stage) -> io::Result<()> {
        self.recheck(stage, Instant::now() + DEADLINE)
    }

    fn recheck(&self, stage: &Stage, deadline: Instant) -> io::Result<()> {
        let path = &stage.path;
        let objects = path.join("objects");
        SyncStorage::open_directory(path)?;
        SyncStorage::open_directory(&objects)?;
        if !record_matches(&path.join("config"), CONFIG)?
            || !record_matches(&path.join("HEAD"), HEAD)?
        {
            return Err(not_private());
        }
        // A loose object can shadow a verified pack. Alternates and untracked
        // indexes must not contribute objects to the next range either.
        let directory = objects.join("pack");
        SyncStorage::open_directory(&directory)?;
        if !has_entry_count(&objects, 1)? || !has_entry_count(&directory, self.files.len())? {
            return Err(not_private());
        }
        let mut buffer = [0; 16 * 1024];
        for prior in &self.files {
            let file = SyncStorage::open_record(&directory.join(&prior.name))?;
            if file.metadata()?.len() != prior.bytes {
                return Err(not_private());
            }
            let mut reader = file.take(prior.bytes + 1);
            let mut hash = Context::new(&SHA256);
            loop {
                check_deadline(deadline)?;
                let len = reader.read(&mut buffer)?;
                if len == 0 {
                    break;
                }
                hash.update(&buffer[..len]);
            }
            if reader.limit() != 1 || hash.finish().as_ref() != prior.digest.as_ref() {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(())
    }

    fn append(
        &mut self,
        stage: &Stage,
        mut pack: DecodedPack,
        roots: Option<&[[u8; 20]]>,
        deadline: Instant,
    ) -> io::Result<()> {
        let count = pack.object_count();
        let mut graph = Graph::new(count, deadline);
        for ordinal in 0..pack.object_count() {
            let object = pack.object(ordinal)?.ok_or(io::ErrorKind::InvalidData)?;
            let size = object.byte_length();
            graph.add(object.id(), object.kind(), size, || {
                let mut body = Vec::with_capacity(size as usize);
                object.take(size + 1).read_to_end(&mut body)?;
                Ok(body)
            })?;
        }
        if let Some(roots) = roots {
            graph.verify(roots)?;
        } else {
            self.graph.append_range(graph, None)?;
        }
        if count != 0 {
            let mut allowance = self.disk_remaining.min(MAX_STAGED_BYTES);
            let before = allowance;
            self.files.extend(packed::write_range(
                &stage.path.join("objects/pack"),
                &mut pack,
                &mut allowance,
                deadline,
            )?);
            self.disk_remaining -= before - allowance;
        }
        check_deadline(deadline)
    }
}

fn has_entry_count(path: &Path, expected: usize) -> io::Result<bool> {
    let count = fs::read_dir(path)?
        .take(expected + 1)
        .try_fold(0, |n, entry| entry.map(|_| n + 1))?;
    Ok(count == expected)
}

fn record_matches(path: &Path, expected: &[u8]) -> io::Result<bool> {
    let mut bytes = Vec::new();
    SyncStorage::open_record(path)?
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes == expected)
}

pub(super) struct Stage {
    path: PathBuf,
    _lock: File,
}

impl Stage {
    fn create(private: &Path) -> io::Result<Self> {
        let lock = SyncStorage::lock_stage(private)?;
        let private = private.canonicalize()?;
        if !crate::durable_storage::git_staging_is_independent(&private)? {
            return Err(not_private());
        }
        let path = private.join(STAGE_NAME);
        match path.symlink_metadata() {
            Ok(metadata) if !metadata.is_dir() => return Err(not_private()),
            Ok(_) => {
                SyncStorage::open_directory(&path)?;
                fs::remove_dir_all(&path)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        SyncStorage::create_directory(&path)?;
        Ok(Self { path, _lock: lock })
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn not_private() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Git objects require private staging",
    )
}

fn new_file(path: &Path) -> io::Result<File> {
    SyncStorage::create_record(path)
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
                "Git packs and indexes exceed their staging budget",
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
