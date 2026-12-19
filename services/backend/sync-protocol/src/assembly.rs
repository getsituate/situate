use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::num::NonZeroU64;
use std::path::Path;

use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use crate::client::open_bounded;
use crate::manifest::{Chunk, Manifest, ManifestError, ManifestPolicy, Payload};
use crate::{
    AuthenticatedPack, Digest, Error, Id, MAX_UNIT_BYTES, Scope, UnitHeader, UnitPosition, UnitRef,
    VerifiedManifestHead,
};

#[derive(Clone, Copy)]
pub enum Descriptor {
    Pack(usize),
    Export(usize),
}

/// The inventory authenticated against one verified log head. Descriptors
/// selected for assembly cannot be substituted with parsed but unverified data.
pub struct AuthenticatedInventory<'a> {
    manifest: Manifest,
    manifest_ref: UnitRef,
    scope: &'a Scope,
    epoch: NonZeroU64,
    epoch_key: &'a [u8; 32],
}

impl<'a> AuthenticatedInventory<'a> {
    pub fn open(
        context: &'a VerifiedManifestHead<'_>,
        epoch_key: &'a [u8; 32],
        bytes: &[u8],
        policy: &ManifestPolicy<'_>,
    ) -> Result<Self, ManifestError> {
        let manifest = Manifest::open_current(context, epoch_key, bytes, policy)?;
        let (scope, epoch, head, _) = context.binding();
        Ok(Self {
            manifest,
            manifest_ref: *head.manifest(),
            scope,
            epoch,
            epoch_key,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Reads one complete sealed unit at a time in descriptor order. Each reader
    /// must end at that unit; the caller owns transport deadlines and cancellation.
    /// `max_staged_bytes` is the remaining plaintext staging budget allocated
    /// by the caller for this descriptor.
    ///
    /// The caller supplies an existing, application-owned private directory outside
    /// any workspace, with a stable path during assembly. No named output or
    /// readable handle is published on failure. Success authenticates bytes only;
    /// it does not validate pack objects, exports, or the rest of the inventory.
    pub fn assemble<R: Read>(
        &self,
        descriptor: Descriptor,
        private_staging: &Path,
        max_staged_bytes: u64,
        mut read_unit: impl FnMut(&UnitRef) -> io::Result<R>,
    ) -> Result<AssembledPayload, AssemblyError> {
        let mut assembly = self
            .plan(descriptor, max_staged_bytes)?
            .begin(private_staging)?;
        while let Some(reference) = assembly.next_unit() {
            let sealed = read_complete_unit(
                read_unit(reference).map_err(AssemblyError::Input)?,
                reference,
            )?;
            assembly = assembly.append(&sealed)?;
        }
        assembly.finish()
    }

    /// Selects one authenticated descriptor for assembly within the caller's staging budget.
    pub fn plan(
        &self,
        descriptor: Descriptor,
        max_staged_bytes: u64,
    ) -> Result<PayloadPlan, AssemblyError> {
        let (binding, payload) = self.select(descriptor)?;
        if payload.byte_length > max_staged_bytes {
            return Err(AssemblyError::StagingLimit);
        }
        Ok(PayloadPlan {
            binding,
            epoch_key: Zeroizing::new(*self.epoch_key),
            chunks: payload.chunks.clone(),
        })
    }

    /// Releases the read-only payload at byte zero only if it matches the
    /// descriptor selected from this authenticated inventory. On mismatch the
    /// supplied handle is dropped without exposing its contents.
    pub fn open_assembled(
        &self,
        descriptor: Descriptor,
        assembled: AssembledPayload,
    ) -> Result<PayloadReader, AssemblyError> {
        let (expected, _) = self.select(descriptor)?;
        assembled.open(&expected).map(PayloadReader)
    }

    /// Releases the same staged file for bounded pack preflight, without a write handle.
    pub fn open_assembled_pack(
        &self,
        index: usize,
        assembled: AssembledPayload,
    ) -> Result<AuthenticatedPack, AssemblyError> {
        let (expected, _) = self.select(Descriptor::Pack(index))?;
        let file = assembled.open(&expected)?;
        Ok(AuthenticatedPack::new(file, expected.byte_length))
    }

    fn select(&self, descriptor: Descriptor) -> Result<(PayloadBinding, &Payload), AssemblyError> {
        let (identity, payload) = match descriptor {
            Descriptor::Pack(index) => {
                let pack = self
                    .manifest
                    .packs
                    .get(index)
                    .ok_or(AssemblyError::UnknownDescriptor)?;
                (DescriptorIdentity::Pack(index), pack)
            }
            Descriptor::Export(index) => {
                let export = self
                    .manifest
                    .exports
                    .get(index)
                    .ok_or(AssemblyError::UnknownDescriptor)?;
                (
                    DescriptorIdentity::Export {
                        format: export.format,
                        version: export.version,
                        id: export.id,
                    },
                    &export.payload,
                )
            }
        };
        Ok((
            PayloadBinding {
                scope: *self.scope,
                epoch: self.epoch,
                revision: self.manifest.revision,
                manifest_ref: self.manifest_ref,
                identity,
                digest: payload.digest,
                byte_length: payload.byte_length,
            },
            payload,
        ))
    }
}

/// Owned input to begin an authenticated assembly on a blocking worker.
pub struct PayloadPlan {
    binding: PayloadBinding,
    epoch_key: Zeroizing<[u8; 32]>,
    chunks: Vec<Chunk>,
}

impl PayloadPlan {
    /// The caller supplies an application-owned private directory outside workspaces.
    pub fn begin(self, private_staging: &Path) -> Result<PayloadAssembly, AssemblyError> {
        Ok(PayloadAssembly {
            file: private_file(private_staging).map_err(AssemblyError::Staging)?,
            remaining: self.binding.byte_length,
            binding: self.binding,
            epoch_key: self.epoch_key,
            chunks: self.chunks,
            next: 0,
            hash: Sha256::new(),
        })
    }
}

/// An incomplete private payload. No read handle is available until it is complete.
pub struct PayloadAssembly {
    file: File,
    binding: PayloadBinding,
    epoch_key: Zeroizing<[u8; 32]>,
    chunks: Vec<Chunk>,
    remaining: u64,
    next: usize,
    hash: Sha256,
}

impl PayloadAssembly {
    pub fn next_unit(&self) -> Option<&UnitRef> {
        self.chunks.get(self.next).map(|chunk| &chunk.unit)
    }

    pub fn next_reuses_unit(&self) -> bool {
        self.chunks
            .get(self.next)
            .is_some_and(|chunk| chunk.origin != self.binding.revision)
    }

    /// Consumes the staging handle on any failure, including a partial disk write.
    pub fn append(mut self, sealed: &[u8]) -> Result<Self, AssemblyError> {
        let chunk = self
            .chunks
            .get(self.next)
            .ok_or(AssemblyError::LengthMismatch)?;
        let reference = &chunk.unit;
        let header = UnitHeader {
            epoch: self.binding.epoch,
            origin: chunk.origin,
            id: reference.id,
            position: UnitPosition::Payload(
                chunk
                    .segment
                    .map_or(self.next as u64, |segment| segment.position),
            ),
        };
        let cap = match chunk.segment {
            Some(segment) if segment.byte_length as u64 <= self.remaining => segment.byte_length,
            Some(_) => return Err(AssemblyError::LengthMismatch),
            None => self.remaining.min(MAX_UNIT_BYTES as u64) as usize,
        };
        let plaintext = Zeroizing::new(
            open_bounded(
                &self.binding.scope,
                &self.epoch_key,
                &header,
                reference,
                sealed,
                cap,
            )
            .map_err(|error| match error {
                Error::PlaintextTooLarge => AssemblyError::LengthMismatch,
                other => AssemblyError::Unit(other),
            })?,
        );
        let plaintext = if let Some(segment) = chunk.segment {
            let plaintext = if segment.deflated {
                inflate_segment(&plaintext, cap)?
            } else {
                plaintext
            };
            if plaintext.len() != cap {
                return Err(AssemblyError::LengthMismatch);
            }
            if Sha256::digest(&*plaintext).as_slice() != segment.digest {
                return Err(AssemblyError::DigestMismatch);
            }
            plaintext
        } else {
            plaintext
        };
        self.file
            .write_all(&plaintext)
            .map_err(AssemblyError::Staging)?;
        self.hash.update(&*plaintext);
        self.remaining -= plaintext.len() as u64;
        self.next += 1;
        Ok(self)
    }

    pub fn finish(mut self) -> Result<AssembledPayload, AssemblyError> {
        if self.remaining != 0 || self.next != self.chunks.len() {
            return Err(AssemblyError::LengthMismatch);
        }
        let digest: Digest = self.hash.finalize().into();
        if digest != self.binding.digest {
            return Err(AssemblyError::DigestMismatch);
        }
        self.file.rewind().map_err(AssemblyError::Staging)?;
        Ok(AssembledPayload {
            file: self.file,
            binding: self.binding,
        })
    }
}

pub fn compress_segment(plaintext: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut output = Zeroizing::new(Vec::new());
    let mut encoder = ZlibEncoder::new(&mut *output, Compression::fast());
    encoder.write_all(plaintext)?;
    encoder.finish()?;
    Ok(output)
}

fn inflate_segment(compressed: &[u8], length: usize) -> Result<Zeroizing<Vec<u8>>, AssemblyError> {
    if compressed.len() >= length {
        return Err(AssemblyError::LengthMismatch);
    }
    let mut decoder = Decompress::new(true);
    let mut output = Zeroizing::new(vec![0; length + 1]);
    let status = decoder
        .decompress(compressed, &mut output, FlushDecompress::Finish)
        .map_err(|_| AssemblyError::LengthMismatch)?;
    if status != Status::StreamEnd
        || decoder.total_in() != compressed.len() as u64
        || decoder.total_out() != length as u64
    {
        return Err(AssemblyError::LengthMismatch);
    }
    output.truncate(length);
    Ok(output)
}

/// Read-only access to bytes authenticated for one manifest descriptor.
pub struct PayloadReader(File);

impl PayloadReader {
    pub fn rewind(&mut self) -> io::Result<()> {
        self.0.rewind()
    }
}

impl Read for PayloadReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

/// Private staged bytes. Use [`AuthenticatedInventory::open_assembled`] with
/// the expected descriptor to obtain a reader. Dropping closes the file.
pub struct AssembledPayload {
    file: File,
    binding: PayloadBinding,
}

impl AssembledPayload {
    fn open(self, expected: &PayloadBinding) -> Result<File, AssemblyError> {
        if self.binding != *expected {
            return Err(AssemblyError::DescriptorMismatch);
        }
        Ok(self.file)
    }
}

#[derive(PartialEq, Eq)]
struct PayloadBinding {
    scope: Scope,
    epoch: NonZeroU64,
    revision: Id,
    manifest_ref: UnitRef,
    identity: DescriptorIdentity,
    digest: Digest,
    byte_length: u64,
}

#[derive(PartialEq, Eq)]
enum DescriptorIdentity {
    Pack(usize),
    Export { format: u64, version: u64, id: Id },
}

#[derive(Debug)]
pub enum AssemblyError {
    UnknownDescriptor,
    DescriptorMismatch,
    StagingLimit,
    Input(io::Error),
    Staging(io::Error),
    Unit(Error),
    LengthMismatch,
    DigestMismatch,
}

impl std::fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::UnknownDescriptor => "manifest descriptor does not exist",
            Self::DescriptorMismatch => {
                "assembled payload belongs to a different authenticated descriptor"
            }
            Self::StagingLimit => "payload exceeds the private staging limit",
            Self::Input(_) => "could not read a sealed payload unit",
            Self::Staging(_) => "could not stage the payload privately",
            Self::Unit(error) => return error.fmt(f),
            Self::LengthMismatch => "assembled payload length does not match the manifest",
            Self::DigestMismatch => "assembled payload digest does not match the manifest",
        })
    }
}

impl std::error::Error for AssemblyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Input(error) | Self::Staging(error) => Some(error),
            Self::Unit(error) => Some(error),
            _ => None,
        }
    }
}

fn read_complete_unit(
    mut source: impl Read,
    reference: &UnitRef,
) -> Result<Vec<u8>, AssemblyError> {
    let mut bytes = vec![0; reference.byte_length()];
    source.read_exact(&mut bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            AssemblyError::Unit(Error::InvalidLength)
        } else {
            AssemblyError::Input(error)
        }
    })?;
    match source.read_exact(&mut [0]) {
        Ok(()) => Err(AssemblyError::Unit(Error::InvalidLength)),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(bytes),
        Err(error) => Err(AssemblyError::Input(error)),
    }
}

fn private_file(directory: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        // Require unlink to succeed before the file can receive plaintext.
        let (file, path) = tempfile::NamedTempFile::new_in(directory)?.into_parts();
        path.close()?;
        Ok(file)
    }
    #[cfg(not(unix))]
    tempfile::tempfile_in(directory)
}
