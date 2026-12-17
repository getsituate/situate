use std::collections::BTreeSet;

use crate::cbor::{self, Decoder};
use crate::client::open_bounded;
use crate::unit::MIN_UNIT_BYTES;
use crate::{
    Digest, Error, Id, MAX_PAYLOAD_REFS, MAX_UNIT_BYTES, UnitHeader, UnitPosition, UnitRef,
    VerifiedManifestHead,
};

const GIT_SHA1: u64 = 1;
// Minimum framing includes a one-byte ciphertext length; at the ceiling it takes five.
const MAX_MANIFEST_BYTES: usize = MAX_UNIT_BYTES - MIN_UNIT_BYTES + 1 - 4;
const MIN_RETAINED_REF_BYTES: usize = 24;
const MIN_CHUNK_BYTES: usize = 106;

pub type GitSha1 = [u8; 20];
pub const MAX_SEGMENT_BYTES: usize = 4 * 1024 * 1024;

pub struct ManifestPolicy<'a> {
    pub max_manifest_bytes: usize,
    pub max_retained_refs: usize,
    pub max_ref_name_bytes: usize,
    pub max_payload_bytes: u64,
    /// Core validates raw Git refnames, including its namespace and alias rules.
    pub allows_retained_ref: &'a dyn Fn(&[u8]) -> bool,
    /// Supported (format, version) pairs from the core's portable export registry.
    pub supported_exports: &'a [(u64, u64)],
}

impl ManifestPolicy<'_> {
    fn byte_limit(&self) -> usize {
        self.max_manifest_bytes.min(MAX_MANIFEST_BYTES)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Manifest {
    pub revision: Id,
    pub parent: Option<Id>,
    pub active: GitSha1,
    pub retained: Vec<RetainedRoot>,
    pub packs: Vec<Payload>,
    pub exports: Vec<Export>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetainedRoot {
    pub name: Vec<u8>,
    pub commit: GitSha1,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Payload {
    pub byte_length: u64,
    pub digest: Digest,
    pub chunks: Vec<Chunk>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Chunk {
    pub origin: Id,
    pub unit: UnitRef,
    pub segment: Option<Segment>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Segment {
    pub position: u64,
    pub byte_length: usize,
    pub digest: Digest,
    pub deflated: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Export {
    pub format: u64,
    pub version: u64,
    pub id: Id,
    pub payload: Payload,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManifestError {
    Protocol(Error),
    LimitExceeded,
    UnsupportedGitAlgorithm,
    InvalidRetainedRef,
    UnsupportedExport,
    InvalidInventory,
    HeadMismatch,
    UnverifiedReuse,
}

impl From<Error> for ManifestError {
    fn from(error: Error) -> Self {
        Self::Protocol(error)
    }
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Protocol(error) => return error.fmt(f),
            Self::LimitExceeded => "manifest exceeds the reconstruction limits",
            Self::UnsupportedGitAlgorithm => "unsupported Git object format",
            Self::InvalidRetainedRef => "invalid or conflicting retained ref",
            Self::UnsupportedExport => "unsupported portable export format or version",
            Self::InvalidInventory => "invalid reconstruction inventory",
            Self::HeadMismatch => "manifest does not match the signed head or its predecessor",
            Self::UnverifiedReuse => "reused descriptor has no verified ancestor evidence",
        })
    }
}

impl std::error::Error for ManifestError {}

impl Manifest {
    /// Encodes the inventory in wire order. Pack and chunk order is significant.
    /// Encoding does not authenticate reused descriptors.
    pub fn encode(&self, policy: &ManifestPolicy<'_>) -> Result<Vec<u8>, ManifestError> {
        self.validate(policy)?;
        let mut out = Vec::new();
        cbor::array(&mut out, 7);
        cbor::bytes(&mut out, &self.revision);
        match self.parent {
            Some(parent) => cbor::bytes(&mut out, &parent),
            None => cbor::null(&mut out),
        }
        cbor::uint(&mut out, GIT_SHA1);
        cbor::bytes(&mut out, &self.active);
        cbor::array(&mut out, self.retained.len() as u64);
        for root in &self.retained {
            if root.name.len() > policy.byte_limit().saturating_sub(out.len()) {
                return Err(ManifestError::LimitExceeded);
            }
            cbor::array(&mut out, 2);
            cbor::bytes(&mut out, &root.name);
            cbor::bytes(&mut out, &root.commit);
        }
        cbor::array(&mut out, self.packs.len() as u64);
        for pack in &self.packs {
            cbor::array(&mut out, 3);
            pack.write(&mut out);
        }
        cbor::array(&mut out, self.exports.len() as u64);
        for export in &self.exports {
            cbor::array(&mut out, 6);
            cbor::uint(&mut out, export.format);
            cbor::uint(&mut out, export.version);
            cbor::bytes(&mut out, &export.id);
            export.payload.write(&mut out);
        }
        if out.len() > policy.byte_limit() {
            return Err(ManifestError::LimitExceeded);
        }
        Ok(out)
    }

    /// Parses canonical plaintext and checks the caller's policy. This does not
    /// authenticate any unit or establish that the inventory can be reconstructed.
    pub fn decode(bytes: &[u8], policy: &ManifestPolicy<'_>) -> Result<Self, ManifestError> {
        if bytes.len() > policy.byte_limit() {
            return Err(ManifestError::LimitExceeded);
        }
        let mut input = Decoder(bytes);
        input.array(7)?;
        let revision = input.bytes_fixed()?;
        let parent = if input.consume_null() {
            None
        } else {
            Some(input.bytes_fixed()?)
        };
        if input.uint()? != GIT_SHA1 {
            return Err(ManifestError::UnsupportedGitAlgorithm);
        }
        let active = input.bytes_fixed()?;
        let count = read_count(&mut input, policy.max_retained_refs, MIN_RETAINED_REF_BYTES)?;
        let retained = (0..count)
            .map(|_| {
                input.array(2)?;
                Ok(RetainedRoot {
                    name: input.bytes(1, policy.max_ref_name_bytes)?.to_vec(),
                    commit: input.bytes_fixed()?,
                })
            })
            .collect::<Result<_, Error>>()?;
        let mut remaining_chunks = MAX_PAYLOAD_REFS;
        let count = read_count(&mut input, remaining_chunks, MIN_CHUNK_BYTES)?;
        let packs = (0..count)
            .map(|_| {
                input.array(3)?;
                Payload::read(&mut input, &mut remaining_chunks)
            })
            .collect::<Result<_, ManifestError>>()?;
        let count = read_count(&mut input, remaining_chunks, MIN_CHUNK_BYTES)?;
        let exports = (0..count)
            .map(|_| {
                input.array(6)?;
                Ok(Export {
                    format: input.uint()?,
                    version: input.uint()?,
                    id: input.bytes_fixed()?,
                    payload: Payload::read(&mut input, &mut remaining_chunks)?,
                })
            })
            .collect::<Result<_, ManifestError>>()?;
        input.finish()?;
        let manifest = Self {
            revision,
            parent,
            active,
            retained,
            packs,
            exports,
        };
        manifest.validate(policy)?;
        Ok(manifest)
    }

    /// Authenticates the manifest against the verified log's current head and
    /// predecessor. Reused units must name their exact origin in that log.
    /// Success does not check payload headers or plaintext, Git history, or export contents.
    pub fn open_current(
        context: &VerifiedManifestHead<'_>,
        epoch_key: &[u8; 32],
        bytes: &[u8],
        policy: &ManifestPolicy<'_>,
    ) -> Result<Self, ManifestError> {
        let (scope, epoch, head, expected_parent) = context.binding();
        let reference = head.manifest();
        let header = UnitHeader {
            epoch,
            origin: head.revision(),
            id: reference.id,
            position: UnitPosition::Manifest,
        };
        let plaintext = open_bounded(
            scope,
            epoch_key,
            &header,
            reference,
            bytes,
            policy.byte_limit(),
        )
        .map_err(|error| match error {
            Error::PlaintextTooLarge => ManifestError::LimitExceeded,
            other => other.into(),
        })?;
        let manifest = Self::decode(&plaintext, policy)?;
        if manifest.revision != head.revision()
            || manifest.parent != expected_parent
            || head.git_target().is_some_and(|target| {
                manifest.active != target
                    || manifest.packs.is_empty()
                    || !manifest.exports.is_empty()
            })
        {
            return Err(ManifestError::HeadMismatch);
        }
        let mut units: Vec<_> = manifest
            .payloads()
            .flat_map(|p| p.chunks.iter())
            .map(|c| c.unit)
            .collect();
        units.sort_unstable_by_key(|unit| unit.id);
        if units != head.payload() {
            return Err(ManifestError::HeadMismatch);
        }
        if manifest
            .payloads()
            .flat_map(|p| &p.chunks)
            .any(|chunk| context.payload_origin(&chunk.unit) != Some(chunk.origin))
        {
            return Err(ManifestError::UnverifiedReuse);
        }
        Ok(manifest)
    }

    fn payloads(&self) -> impl Iterator<Item = &Payload> {
        self.packs
            .iter()
            .chain(self.exports.iter().map(|export| &export.payload))
    }

    fn validate(&self, policy: &ManifestPolicy<'_>) -> Result<(), ManifestError> {
        if self.retained.len()
            > policy
                .max_retained_refs
                .min(policy.byte_limit() / MIN_RETAINED_REF_BYTES)
            || self.packs.len().saturating_add(self.exports.len()) > MAX_PAYLOAD_REFS
        {
            return Err(ManifestError::LimitExceeded);
        }
        if self.parent == Some(self.revision) {
            return Err(ManifestError::InvalidInventory);
        }
        let mut name_bytes = 0;
        for root in &self.retained {
            if root.name.is_empty() || root.name.len() > policy.max_ref_name_bytes {
                return Err(ManifestError::InvalidRetainedRef);
            }
            name_bytes = bounded_sum(
                name_bytes,
                root.name.len() as u64,
                policy.byte_limit() as u64,
            )?;
        }
        if self
            .retained
            .windows(2)
            .any(|pair| pair[0].name >= pair[1].name)
        {
            return Err(ManifestError::InvalidRetainedRef);
        }
        for root in &self.retained {
            if !(policy.allows_retained_ref)(&root.name) {
                return Err(ManifestError::InvalidRetainedRef);
            }
            let mut prefix = root.name.clone();
            prefix.push(b'/');
            let next = self.retained.partition_point(|other| other.name < prefix);
            if self
                .retained
                .get(next)
                .is_some_and(|other| other.name.starts_with(&prefix))
            {
                return Err(ManifestError::InvalidRetainedRef);
            }
        }
        let mut pack_hashes = BTreeSet::new();
        if self
            .packs
            .iter()
            .any(|pack| !pack_hashes.insert(pack.digest))
            || self
                .exports
                .windows(2)
                .any(|pair| pair[0].key() >= pair[1].key())
        {
            return Err(ManifestError::InvalidInventory);
        }
        for export in &self.exports {
            if !policy
                .supported_exports
                .contains(&(export.format, export.version))
            {
                return Err(ManifestError::UnsupportedExport);
            }
        }
        let mut total = 0;
        let mut units = BTreeSet::new();
        let mut remaining_chunks = MAX_PAYLOAD_REFS;
        for payload in self.payloads() {
            if payload.chunks.is_empty() || payload.byte_length < payload.chunks.len() as u64 {
                return Err(ManifestError::InvalidInventory);
            }
            remaining_chunks = remaining_chunks
                .checked_sub(payload.chunks.len())
                .ok_or(ManifestError::LimitExceeded)?;
            total = bounded_sum(total, payload.byte_length, policy.max_payload_bytes)?;
            let mut capacity = 0;
            for (position, chunk) in payload.chunks.iter().enumerate() {
                if !units.insert(chunk.unit.id)
                    || (self.parent.is_none() && chunk.origin != self.revision)
                {
                    return Err(ManifestError::InvalidInventory);
                }
                let largest_plaintext = chunk.unit.byte_length() - MIN_UNIT_BYTES + 1;
                let expanded = if let Some(segment) = chunk.segment {
                    if !(1..=MAX_SEGMENT_BYTES).contains(&segment.byte_length)
                        || segment.position >= MAX_PAYLOAD_REFS as u64
                        || (chunk.origin == self.revision && segment.position != position as u64)
                        || (!segment.deflated && segment.byte_length > largest_plaintext)
                    {
                        return Err(ManifestError::InvalidInventory);
                    }
                    segment.byte_length
                } else {
                    largest_plaintext
                };
                capacity = bounded_sum(capacity, expanded as u64, u64::MAX)?;
            }
            if payload.byte_length > capacity {
                return Err(ManifestError::InvalidInventory);
            }
        }
        Ok(())
    }
}

impl Payload {
    fn read(input: &mut Decoder<'_>, remaining_chunks: &mut usize) -> Result<Self, ManifestError> {
        let byte_length = input.uint()?;
        let digest = input.bytes_fixed()?;
        let count = read_count(input, *remaining_chunks, MIN_CHUNK_BYTES)?;
        *remaining_chunks -= count;
        let chunks = (0..count)
            .map(|_| {
                let arity = input.array_len()?;
                let origin = input.bytes_fixed()?;
                let unit = UnitRef::read(input)?;
                let segment = match arity {
                    2 => None,
                    6 => Some(Segment {
                        position: input.uint()?,
                        byte_length: input.uint()?.try_into().map_err(|_| Error::InvalidLength)?,
                        digest: input.bytes_fixed()?,
                        deflated: match input.uint()? {
                            0 => false,
                            1 => true,
                            _ => return Err(Error::InvalidCbor),
                        },
                    }),
                    _ => return Err(Error::InvalidCbor),
                };
                Ok(Chunk {
                    origin,
                    unit,
                    segment,
                })
            })
            .collect::<Result<_, Error>>()?;
        Ok(Self {
            byte_length,
            digest,
            chunks,
        })
    }

    fn write(&self, out: &mut Vec<u8>) {
        cbor::uint(out, self.byte_length);
        cbor::bytes(out, &self.digest);
        cbor::array(out, self.chunks.len() as u64);
        for chunk in &self.chunks {
            cbor::array(out, if chunk.segment.is_some() { 6 } else { 2 });
            cbor::bytes(out, &chunk.origin);
            chunk.unit.write(out);
            if let Some(segment) = chunk.segment {
                cbor::uint(out, segment.position);
                cbor::uint(out, segment.byte_length as u64);
                cbor::bytes(out, &segment.digest);
                cbor::uint(out, u64::from(segment.deflated));
            }
        }
    }
}

impl Export {
    fn key(&self) -> (u64, Id) {
        (self.format, self.id)
    }
}

fn bounded_sum(total: u64, bytes: u64, max: u64) -> Result<u64, ManifestError> {
    total
        .checked_add(bytes)
        .filter(|&value| value <= max)
        .ok_or(ManifestError::LimitExceeded)
}

fn read_count(
    input: &mut Decoder<'_>,
    max: usize,
    minimum_bytes: usize,
) -> Result<usize, ManifestError> {
    let count = input.array_len()?;
    if count > max as u64 {
        return Err(ManifestError::LimitExceeded);
    }
    if count > (input.0.len() / minimum_bytes) as u64 {
        return Err(Error::InvalidCbor.into());
    }
    Ok(count as usize)
}
