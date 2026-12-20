use std::num::NonZeroU64;

use sha2::{Digest as _, Sha256};

use crate::Error;
use crate::cbor::{self, Decoder};

pub const MAX_UNIT_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const TAG_BYTES: usize = 16;
// The shortest header and framing take 74 bytes, before ciphertext and tag.
pub(crate) const MIN_UNIT_BYTES: usize = 74 + 1 + TAG_BYTES;

pub type Id = [u8; 32];
pub type Digest = [u8; 32];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnitPosition {
    Manifest,
    Payload(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitHeader {
    pub epoch: NonZeroU64,
    pub origin: Id,
    pub id: Id,
    pub position: UnitPosition,
}

impl UnitHeader {
    #[cfg(feature = "client")]
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 5);
        cbor::uint(out, self.epoch.get());
        cbor::bytes(out, &self.origin);
        cbor::bytes(out, &self.id);
        let (kind, index) = match self.position {
            UnitPosition::Manifest => (0, 0),
            UnitPosition::Payload(index) => (1, index),
        };
        cbor::uint(out, kind);
        cbor::uint(out, index);
    }

    fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(5)?;
        let epoch = NonZeroU64::new(input.uint()?).ok_or(Error::InvalidHeader)?;
        let origin = input.bytes_fixed()?;
        let id = input.bytes_fixed()?;
        let position = match (input.uint()?, input.uint()?) {
            (0, 0) => UnitPosition::Manifest,
            (1, index) => UnitPosition::Payload(index),
            _ => return Err(Error::InvalidHeader),
        };
        Ok(Self {
            epoch,
            origin,
            id,
            position,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnitRef {
    pub id: Id,
    byte_length: usize,
    pub digest: Digest,
}

impl UnitRef {
    pub fn new(id: Id, byte_length: usize, digest: Digest) -> Result<Self, Error> {
        if !(MIN_UNIT_BYTES..=MAX_UNIT_BYTES).contains(&byte_length) {
            return Err(Error::InvalidLength);
        }
        Ok(Self {
            id,
            byte_length,
            digest,
        })
    }

    pub fn byte_length(&self) -> usize {
        self.byte_length
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let reference = Self::read(&mut input)?;
        input.finish()?;
        Ok(reference)
    }

    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 3);
        cbor::bytes(out, &self.id);
        cbor::uint(out, self.byte_length as u64);
        cbor::bytes(out, &self.digest);
    }

    pub(crate) fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(3)?;
        let id = input.bytes_fixed()?;
        let byte_length = usize::try_from(input.uint()?).map_err(|_| Error::InvalidLength)?;
        let digest = input.bytes_fixed()?;
        Self::new(id, byte_length, digest)
    }

    pub(crate) fn for_unit(id: Id, bytes: &[u8]) -> Self {
        Self {
            id,
            byte_length: bytes.len(),
            digest: Sha256::digest(bytes).into(),
        }
    }
}

pub struct ParsedUnit<'a> {
    header: UnitHeader,
    reference: UnitRef,
    ciphertext: &'a [u8],
}

impl<'a> ParsedUnit<'a> {
    /// Checks canonical framing and derives a reference from the complete bytes.
    ///
    /// The caller supplies the authorized epoch and requested ID using its
    /// own state. Ciphertext framing does not authenticate the scope or payload.
    pub fn parse(bytes: &'a [u8], epoch: NonZeroU64, id: Id) -> Result<Self, Error> {
        if !(MIN_UNIT_BYTES..=MAX_UNIT_BYTES).contains(&bytes.len()) {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        input.array(2)?;
        let header = UnitHeader::read(&mut input)?;
        // Neither a manifest encoding nor a payload chunk can be empty.
        let ciphertext = input.bytes(TAG_BYTES + 1, MAX_UNIT_BYTES)?;
        input.finish()?;
        if header.id != id {
            return Err(Error::UnitIdMismatch);
        }
        if header.epoch != epoch {
            return Err(Error::EpochMismatch);
        }
        let reference = UnitRef::for_unit(id, bytes);
        Ok(Self {
            header,
            reference,
            ciphertext,
        })
    }

    pub fn header(&self) -> UnitHeader {
        self.header
    }

    pub fn reference(&self) -> UnitRef {
        self.reference
    }

    /// Checks the ID, length and digest of the parsed bytes against a reference.
    /// This does not verify the AEAD tag.
    pub fn verify_reference(&self, expected: &UnitRef) -> Result<(), Error> {
        if self.reference.id != expected.id {
            return Err(Error::UnitIdMismatch);
        }
        if self.reference.byte_length != expected.byte_length {
            return Err(Error::InvalidLength);
        }
        if self.reference.digest != expected.digest {
            return Err(Error::DigestMismatch);
        }
        Ok(())
    }

    pub fn ciphertext(&self) -> &'a [u8] {
        self.ciphertext
    }
}
