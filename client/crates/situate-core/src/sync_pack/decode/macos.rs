use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use sha1collisiondetection::Sha1CD;
use situate_sync_protocol::AuthenticatedPack;

use super::{DecodedPack, ObjectRecord, PackObjectKind, PackPreflightLimits};
use crate::sync_pack::{
    bind_ordinary_pack, clamp_network_limits, invalid_pack,
    preflight::{PackSink, scan_ordinary_pack},
    staging_file, write_loose_header,
};

const DECODE_TIME: Duration = Duration::from_secs(15);
static SLOT_ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
pub(super) struct Slot;

impl Slot {
    fn acquire() -> io::Result<Self> {
        SLOT_ACTIVE
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| io::Error::new(io::ErrorKind::WouldBlock, "Pack decoding slot is busy"))?;
        Ok(Self)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        SLOT_ACTIVE.store(false, Ordering::Release);
    }
}

pub(super) fn decode_many(
    packs: Vec<AuthenticatedPack>,
    limits: PackPreflightLimits,
    private_staging: &Path,
) -> io::Result<Vec<DecodedPack>> {
    let slot = acquire(private_staging)?;
    let deadline = Instant::now() + DECODE_TIME;
    let mut remaining = clamp_network_limits(limits);
    let mut decoded = Vec::with_capacity(packs.len());
    for pack in packs {
        let byte_length = pack.byte_length();
        let item = decode(pack, remaining, private_staging, deadline, slot.clone())?;
        remaining.pack_bytes -= byte_length;
        remaining.objects -= item.object_count() as u32;
        remaining.inflated_bytes -= item.inflated_bytes();
        decoded.push(item);
    }
    Ok(decoded)
}

pub(crate) fn decode_ranges(
    packs: Vec<AuthenticatedPack>,
    limits: PackPreflightLimits,
    private_staging: &Path,
    mut accept: impl FnMut(DecodedPack) -> io::Result<()>,
) -> io::Result<()> {
    let slot = acquire(private_staging)?;
    let limits = clamp_network_limits(limits);
    for pack in packs {
        let deadline = Instant::now() + DECODE_TIME;
        accept(decode(
            pack,
            limits,
            private_staging,
            deadline,
            slot.clone(),
        )?)?;
    }
    Ok(())
}

fn acquire(private_staging: &Path) -> io::Result<Arc<Slot>> {
    let metadata = fs::symlink_metadata(private_staging)?;
    if !metadata.is_dir()
        || metadata.mode() & 0o077 != 0
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Pack output requires private staging",
        ));
    }
    Slot::acquire().map(Arc::new)
}

fn decode(
    pack: AuthenticatedPack,
    limits: PackPreflightLimits,
    private_staging: &Path,
    deadline: Instant,
    slot: Arc<Slot>,
) -> io::Result<DecodedPack> {
    let byte_length = pack.byte_length();
    let (pack, limits) = bind_ordinary_pack(pack, byte_length, limits)?;
    decode_to_file(pack, limits, staging_file(private_staging)?, deadline, slot)
}

fn decode_to_file(
    pack: impl Read,
    limits: PackPreflightLimits,
    file: File,
    deadline: Instant,
    slot: Arc<Slot>,
) -> io::Result<DecodedPack> {
    let mut sink = LooseObjects {
        file,
        objects: Vec::new(),
        hash: Sha1CD::default(),
        written: 0,
        deadline,
    };
    let summary = scan_ordinary_pack(DeadlineReader { pack, deadline }, limits, &mut sink)?;
    check_deadline(deadline)?;
    Ok(DecodedPack {
        file: sink.file,
        objects: sink.objects,
        inflated_bytes: summary.inflated_bytes,
        _slot: slot,
    })
}

struct LooseObjects {
    file: File,
    objects: Vec<ObjectRecord>,
    hash: Sha1CD,
    written: u64,
    deadline: Instant,
}

impl PackSink for LooseObjects {
    fn begin_pack(&mut self, objects: u32) -> io::Result<()> {
        self.objects
            .try_reserve_exact(objects as usize)
            .map_err(|_| io::ErrorKind::OutOfMemory.into())
    }

    fn begin_object(&mut self, kind: PackObjectKind, bytes: u64) -> io::Result<()> {
        write_loose_header(&mut self.hash, kind, bytes)?;
        self.objects.push(ObjectRecord {
            kind,
            id: [0; 20],
            offset: self.written,
            byte_length: bytes,
        });
        Ok(())
    }

    fn write_chunk(&mut self, bytes: &[u8]) -> io::Result<()> {
        check_deadline(self.deadline)?;
        self.hash.update(bytes);
        self.file.write_all(bytes)?;
        self.written += bytes.len() as u64;
        Ok(())
    }

    fn end_object(&mut self) -> io::Result<()> {
        let id = self
            .hash
            .finalize_reset_cd()
            .map_err(|_| invalid_pack("Git object has a SHA-1 collision"))?;
        self.objects
            .last_mut()
            .expect("object has started")
            .id
            .copy_from_slice(&id);
        Ok(())
    }
}

struct DeadlineReader<R> {
    pack: R,
    deadline: Instant,
}

impl<R: Read> Read for DeadlineReader<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        check_deadline(self.deadline)?;
        self.pack.read(bytes)
    }
}

#[cfg(test)]
#[test]
fn expired_decode_discards_staging_and_releases_slot() {
    let _decoder = crate::sync_pack::decode_fixture();
    let slot = Slot::acquire().unwrap();
    assert_eq!(
        Slot::acquire().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    let private = tempfile::tempdir().unwrap();
    let error = decode_to_file(
        b"PACK".as_slice(),
        crate::sync_pack::NETWORK_PREFLIGHT_CAPS,
        staging_file(private.path()).unwrap(),
        Instant::now(),
        Arc::new(slot),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(private.path().read_dir().unwrap().next().is_none());
    assert!(Slot::acquire().is_ok());
}

fn check_deadline(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Pack decoding timed out",
        ));
    }
    Ok(())
}
