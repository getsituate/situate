use std::num::NonZeroU64;

use crate::cbor::{self, Decoder};
use crate::unit::MIN_UNIT_BYTES;
use crate::{Error, Id, MAX_UNIT_BYTES, ParsedUnit, Scope, UnitRef};

const PUT_UNIT: u64 = 42;
const INSPECT_UNIT: u64 = 43;
const READ_UNIT: u64 = 44;

pub const MAX_STAGED_UNIT_REQUEST_BYTES: usize = MAX_UNIT_BYTES + 128;
pub const MAX_RETAINED_UNIT_RESPONSE_BYTES: usize = MAX_UNIT_BYTES + 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StagedUnitRequest<'a> {
    Put {
        scope: Scope,
        id: Id,
        bytes: &'a [u8],
    },
    Inspect {
        scope: Scope,
        id: Id,
    },
}

impl<'a> StagedUnitRequest<'a> {
    pub fn scope(self) -> Scope {
        match self {
            Self::Put { scope, .. } | Self::Inspect { scope, .. } => scope,
        }
    }

    pub fn id(self) -> Id {
        match self {
            Self::Put { id, .. } | Self::Inspect { id, .. } => id,
        }
    }

    pub fn encode(self) -> Result<Vec<u8>, Error> {
        let mut out = cbor::record_envelope(self.scope(), self.action());
        match self {
            Self::Put { id, bytes, .. } => {
                if !(MIN_UNIT_BYTES..=MAX_UNIT_BYTES).contains(&bytes.len()) {
                    return Err(Error::InvalidLength);
                }
                cbor::array(&mut out, 3);
                cbor::null(&mut out);
                cbor::bytes(&mut out, &id);
                cbor::bytes(&mut out, bytes);
            }
            Self::Inspect { id, .. } => {
                cbor::array(&mut out, 1);
                cbor::bytes(&mut out, &id);
            }
        }
        Ok(out)
    }

    pub fn decode(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_STAGED_UNIT_REQUEST_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        let (scope, action) = cbor::read_record_envelope(&mut input)?;
        let request = match action {
            PUT_UNIT => {
                input.array(3)?;
                if !input.consume_null() {
                    return Err(Error::InvalidCbor);
                }
                Self::Put {
                    scope,
                    id: input.bytes_fixed()?,
                    bytes: input.bytes(MIN_UNIT_BYTES, MAX_UNIT_BYTES)?,
                }
            }
            INSPECT_UNIT => {
                input.array(1)?;
                Self::Inspect {
                    scope,
                    id: input.bytes_fixed()?,
                }
            }
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        Ok(request)
    }

    pub fn encode_reference(self, reference: UnitRef) -> Result<Vec<u8>, Error> {
        if self.id() != reference.id {
            return Err(Error::UnitIdMismatch);
        }
        let mut out = cbor::record_envelope(self.scope(), self.action());
        cbor::array(&mut out, 1);
        reference.write(&mut out);
        Ok(out)
    }

    /// An inspect result is not proof of plaintext authentication or publication.
    pub fn decode_reference(self, bytes: &[u8]) -> Result<UnitRef, Error> {
        let mut input = Decoder(bytes);
        if cbor::read_record_envelope(&mut input)? != (self.scope(), self.action()) {
            return Err(Error::InvalidCbor);
        }
        input.array(1)?;
        let reference = UnitRef::read(&mut input)?;
        input.finish()?;
        if self.id() != reference.id {
            return Err(Error::UnitIdMismatch);
        }
        if let Self::Put { id, bytes, .. } = self {
            if reference.byte_length() != bytes.len() {
                return Err(Error::InvalidLength);
            }
            if reference != UnitRef::for_unit(id, bytes) {
                return Err(Error::DigestMismatch);
            }
        }
        Ok(reference)
    }

    fn action(self) -> u64 {
        match self {
            Self::Put { .. } => PUT_UNIT,
            Self::Inspect { .. } => INSPECT_UNIT,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RetainedUnitRequest {
    pub scope: Scope,
    pub id: Id,
}

impl RetainedUnitRequest {
    pub fn encode(self) -> Vec<u8> {
        let mut out = cbor::record_envelope(self.scope, READ_UNIT);
        cbor::array(&mut out, 1);
        cbor::bytes(&mut out, &self.id);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let (scope, action) = cbor::read_record_envelope(&mut input)?;
        if action != READ_UNIT {
            return Err(Error::InvalidCbor);
        }
        input.array(1)?;
        let id = input.bytes_fixed()?;
        input.finish()?;
        Ok(Self { scope, id })
    }

    pub fn encode_unit(self, unit: &[u8]) -> Result<Vec<u8>, Error> {
        if !(MIN_UNIT_BYTES..=MAX_UNIT_BYTES).contains(&unit.len()) {
            return Err(Error::InvalidLength);
        }
        let mut out = cbor::record_envelope(self.scope, READ_UNIT);
        cbor::array(&mut out, 1);
        cbor::bytes(&mut out, unit);
        Ok(out)
    }

    /// Check the exact authenticated reference and epoch before handing bytes to the AEAD opener.
    pub fn decode_unit<'a>(
        self,
        bytes: &'a [u8],
        epoch: NonZeroU64,
        expected: &UnitRef,
    ) -> Result<&'a [u8], Error> {
        if bytes.len() > MAX_RETAINED_UNIT_RESPONSE_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        if cbor::read_record_envelope(&mut input)? != (self.scope, READ_UNIT) {
            return Err(Error::InvalidCbor);
        }
        input.array(1)?;
        let unit = input.bytes(MIN_UNIT_BYTES, MAX_UNIT_BYTES)?;
        input.finish()?;
        ParsedUnit::parse(unit, epoch, self.id)?.verify_reference(expected)?;
        Ok(unit)
    }
}

#[cfg(test)]
mod tests;
