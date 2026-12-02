use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::num::NonZeroU64;
use std::path::Path;

use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use crate::client::open_bounded;
use crate::manifest::{Manifest, ManifestError, ManifestPolicy, Payload};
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
        let (binding, payload) = self.select(descriptor)?;
        if payload.byte_length > max_staged_bytes {
            return Err(AssemblyError::StagingLimit);
        }

        let mut output = private_file(private_staging).map_err(AssemblyError::Staging)?;
        let mut hash = Sha256::new();
        let mut remaining = payload.byte_length;
        for (index, chunk) in payload.chunks.iter().enumerate() {
            let reference = &chunk.unit;
            let header = UnitHeader {
                epoch: self.epoch,
                origin: self.manifest.revision,
                id: reference.id,
                position: UnitPosition::Payload(index as u64),
            };
            let sealed = read_complete_unit(
                read_unit(reference).map_err(AssemblyError::Input)?,
                reference,
            )?;
            let cap = remaining.min(MAX_UNIT_BYTES as u64) as usize;
            let plaintext = Zeroizing::new(
                open_bounded(self.scope, self.epoch_key, &header, reference, &sealed, cap)
                    .map_err(|error| match error {
                        Error::PlaintextTooLarge => AssemblyError::LengthMismatch,
                        other => AssemblyError::Unit(other),
                    })?,
            );
            output
                .write_all(&plaintext)
                .map_err(AssemblyError::Staging)?;
            hash.update(&*plaintext);
            remaining -= plaintext.len() as u64;
        }
        if remaining != 0 {
            return Err(AssemblyError::LengthMismatch);
        }
        let digest: Digest = hash.finalize().into();
        if digest != payload.digest {
            return Err(AssemblyError::DigestMismatch);
        }
        output.rewind().map_err(AssemblyError::Staging)?;
        Ok(AssembledPayload {
            file: output,
            binding,
        })
    }

    /// Releases the read-only payload at byte zero only if it matches the
    /// descriptor selected from this authenticated inventory. On mismatch the
    /// supplied handle is dropped without exposing its contents.
    pub fn open_assembled(
        &self,
        descriptor: Descriptor,
        assembled: AssembledPayload,
    ) -> Result<impl Read, AssemblyError> {
        let (expected, _) = self.select(descriptor)?;
        assembled.open(&expected)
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
