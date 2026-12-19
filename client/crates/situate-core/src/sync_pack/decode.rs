use std::{
    fmt,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Take},
    path::Path,
};

use situate_sync_protocol::AuthenticatedPack;

use super::{PackObjectKind, PackPreflightLimits};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(super) use macos::decode_ranges;

/// Private, unnamed staging for an ordinary Git pack. Pack framing, inflation
/// and object IDs are checked, but object bodies and dependency closure are not.
/// This is not a repository and must not be used to activate a workspace.
pub struct DecodedPack {
    file: File,
    objects: Vec<ObjectRecord>,
    inflated_bytes: u64,
    #[cfg(target_os = "macos")]
    _slot: std::sync::Arc<macos::Slot>,
}

impl fmt::Debug for DecodedPack {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DecodedPack")
            .field("object_count", &self.object_count())
            .field("inflated_bytes", &self.inflated_bytes())
            .finish_non_exhaustive()
    }
}

impl DecodedPack {
    pub fn object_count(&self) -> usize {
        self.objects.len()
    }

    pub fn inflated_bytes(&self) -> u64 {
        self.inflated_bytes
    }

    /// Opens one entry in pack order. The reader cannot reach other objects.
    pub fn object(&mut self, ordinal: usize) -> io::Result<Option<DecodedPackObject<'_>>> {
        let Some(&record) = self.objects.get(ordinal) else {
            return Ok(None);
        };
        self.file.seek(SeekFrom::Start(record.offset))?;
        Ok(Some(DecodedPackObject {
            record,
            body: (&mut self.file).take(record.byte_length),
        }))
    }
}

#[derive(Clone, Copy)]
struct ObjectRecord {
    kind: PackObjectKind,
    id: [u8; 20],
    offset: u64,
    byte_length: u64,
}

/// An ordinary Git object with a collision-checked Git SHA-1 ID. Reads return
/// the uncompressed body, without the `type size\0` prefix used to compute the ID.
/// Commit and tree bytes are still untrusted.
pub struct DecodedPackObject<'a> {
    record: ObjectRecord,
    body: Take<&'a mut File>,
}

impl DecodedPackObject<'_> {
    pub fn kind(&self) -> PackObjectKind {
        self.record.kind
    }

    pub fn id(&self) -> [u8; 20] {
        self.record.id
    }

    pub fn byte_length(&self) -> u64 {
        self.record.byte_length
    }
}

impl Read for DecodedPackObject<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.body.read(buf)?;
        if count == 0 && !buf.is_empty() && self.body.limit() != 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(count)
    }
}

/// Decodes authenticated Git pack v2 SHA-1 entries without invoking libgit2.
/// The application must keep `private_staging` stable, local and outside live
/// workspaces and repositories. It must be an existing, owner-only directory.
/// Only one decode or retained output may occupy the process's staging slot.
/// The decode deadline is checked during scanning; it cannot interrupt a
/// blocked filesystem call.
pub fn decode_authenticated_pack(
    pack: AuthenticatedPack,
    limits: PackPreflightLimits,
    private_staging: &Path,
) -> io::Result<DecodedPack> {
    #[cfg(target_os = "macos")]
    {
        let mut packs = macos::decode_many(vec![pack], limits, private_staging)?;
        Ok(packs.pop().expect("one authenticated pack"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (pack, limits, private_staging);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Git pack decoding is unavailable on this platform",
        ))
    }
}

pub(crate) fn decode_authenticated_packs(
    packs: Vec<AuthenticatedPack>,
    limits: PackPreflightLimits,
    private_staging: &Path,
) -> io::Result<Vec<DecodedPack>> {
    #[cfg(target_os = "macos")]
    {
        macos::decode_many(packs, limits, private_staging)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (packs, limits, private_staging);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Git pack decoding is unavailable on this platform",
        ))
    }
}
