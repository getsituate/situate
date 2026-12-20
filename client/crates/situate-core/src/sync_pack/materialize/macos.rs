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

use ring::digest::{Context, Digest, SHA256};

use super::{DecodedPack, MaterializedPack};
use crate::sync_pack::graph::{Graph, VerifiedGraph, check_deadline};

mod packed;

const STAGE_NAME: &str = "sync-pack-objects-v1";
const MAX_STAGED_BYTES: u64 = 272 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(30);
const HEAD: &[u8] = b"ref: refs/heads/main\n";
const CONFIG: &[u8] = b"[core]\n\trepositoryformatversion = 0\n\tbare = true\n";

pub(super) fn materialize(
    packs: Vec<DecodedPack>,
    roots: &[[u8; 20]],
    private_staging: &Path,
) -> io::Result<MaterializedPack> {
    let mut result = empty(private_staging, MAX_STAGED_BYTES)?;
    result.basis.extend(&result.stage, packs, roots)?;
    Ok(result)
}

pub(super) fn empty(private_staging: &Path, capacity: u64) -> io::Result<MaterializedPack> {
    let stage = Stage::create(private_staging)?;
    let path = &stage.path;
    fs::create_dir(path.join("objects"))?;
    fs::create_dir(path.join("objects/pack"))?;
    fs::create_dir(path.join("refs"))?;
    fs::create_dir(path.join("refs/heads"))?;
    new_file(&path.join("HEAD"))?.write_all(HEAD)?;
    new_file(&path.join("config"))?.write_all(CONFIG)?;
    let basis = Basis {
        graph: VerifiedGraph::default(),
        files: Vec::new(),
        inflated: 0,
        disk_remaining: capacity,
        count: 0,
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
    inflated: u64,
    disk_remaining: u64,
    count: u32,
}

struct StagedFile {
    name: String,
    bytes: u64,
    digest: Digest,
}

impl Basis {
    pub(super) fn object_count(&self) -> u32 {
        self.count
    }

    pub(super) fn inflated_bytes(&self) -> u64 {
        self.inflated
    }

    pub(super) fn extend(
        &mut self,
        stage: &Stage,
        packs: Vec<DecodedPack>,
        roots: &[[u8; 20]],
    ) -> io::Result<()> {
        let deadline = Instant::now() + DEADLINE;
        self.recheck(stage, deadline)?;
        self.append(stage, packs, Some(roots), deadline)
    }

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
            self.append(stage, vec![pack], None, Instant::now() + DEADLINE)
        })?;
        self.graph.finish_ranges(roots, None)
    }

    pub(super) fn check_workspace(&self, stage: &Stage) -> io::Result<()> {
        self.recheck(stage, Instant::now() + DEADLINE)
    }

    fn recheck(&self, stage: &Stage, deadline: Instant) -> io::Result<()> {
        let path = &stage.path;
        let objects = path.join("objects");
        if !owned_directory(&fs::symlink_metadata(path)?)
            || !fs::symlink_metadata(&objects)?.is_dir()
            || !record_matches(&path.join("config"), CONFIG)?
            || !record_matches(&path.join("HEAD"), HEAD)?
        {
            return Err(not_private());
        }
        // A loose object can shadow a verified pack. Alternates and untracked
        // indexes must not contribute objects to the next range either.
        let directory = objects.join("pack");
        if !fs::symlink_metadata(&directory)?.is_dir()
            || !has_entry_count(&objects, 1)?
            || !has_entry_count(&directory, self.files.len())?
        {
            return Err(not_private());
        }
        let mut buffer = [0; 16 * 1024];
        for prior in &self.files {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(directory.join(&prior.name))?;
            let metadata = file.metadata()?;
            if !metadata.is_file() || metadata.nlink() != 1 || metadata.len() != prior.bytes {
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
        mut packs: Vec<DecodedPack>,
        roots: Option<&[[u8; 20]]>,
        deadline: Instant,
    ) -> io::Result<()> {
        let count = packs.iter().map(DecodedPack::object_count).sum();
        let mut graph = Graph::new(count, deadline);
        for pack in &mut packs {
            for ordinal in 0..pack.object_count() {
                let object = pack.object(ordinal)?.ok_or(io::ErrorKind::InvalidData)?;
                let size = object.byte_length();
                graph.add(object.id(), object.kind(), size, || {
                    let mut body = Vec::with_capacity(size as usize);
                    object.take(size + 1).read_to_end(&mut body)?;
                    Ok(body)
                })?;
            }
        }
        if let Some(roots) = roots {
            self.graph.extend(graph, roots)?;
        } else {
            self.graph.append_range(graph, None)?;
        }
        if count != 0 {
            let mut allowance = self.disk_remaining.min(MAX_STAGED_BYTES);
            let before = allowance;
            self.files.extend(packed::write_range(
                &stage.path.join("objects/pack"),
                &mut packs,
                count as u32,
                &mut allowance,
                deadline,
            )?);
            self.disk_remaining -= before - allowance;
            self.count += count as u32;
            self.inflated += packs.iter().map(DecodedPack::inflated_bytes).sum::<u64>();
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
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?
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
        if !owned_directory(&fs::symlink_metadata(private)?) {
            return Err(not_private());
        }
        let private = private.canonicalize()?;
        if !crate::durable_storage::git_staging_is_independent(&private)? {
            return Err(not_private());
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
