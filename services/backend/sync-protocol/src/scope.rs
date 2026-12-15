use std::str::FromStr;

use crate::Error;
use crate::cbor::{self, Decoder};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct UuidV4([u8; 16]);

impl UuidV4 {
    pub fn from_bytes(bytes: [u8; 16]) -> Result<Self, Error> {
        if bytes[6] >> 4 != 4 || bytes[8] >> 6 != 2 {
            return Err(Error::InvalidUuid);
        }
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl FromStr for UuidV4 {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        fn digit(byte: u8) -> Result<u8, Error> {
            match byte {
                b'0'..=b'9' => Ok(byte - b'0'),
                b'a'..=b'f' => Ok(byte - b'a' + 10),
                _ => Err(Error::InvalidUuid),
            }
        }

        let text = text.as_bytes();
        if text.len() != 36 {
            return Err(Error::InvalidUuid);
        }
        let mut offset = 0;
        let mut bytes = [0; 16];
        for (index, byte) in bytes.iter_mut().enumerate() {
            if matches!(index, 4 | 6 | 8 | 10) {
                if text[offset] != b'-' {
                    return Err(Error::InvalidUuid);
                }
                offset += 1;
            }
            *byte = (digit(text[offset])? << 4) | digit(text[offset + 1])?;
            offset += 2;
        }
        Self::from_bytes(bytes)
    }
}

/// A complete copy scope. Account-level records with a null copy are not unit scopes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scope {
    pub service: [u8; 32],
    pub account: UuidV4,
    pub copy: UuidV4,
}

impl Scope {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let scope = Self::read(&mut input)?;
        input.finish()?;
        Ok(scope)
    }

    pub(crate) fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(3)?;
        Ok(Self {
            service: input.bytes_fixed()?,
            account: UuidV4::from_bytes(input.bytes_fixed()?)?,
            copy: UuidV4::from_bytes(input.bytes_fixed()?)?,
        })
    }

    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 3);
        cbor::bytes(out, &self.service);
        cbor::bytes(out, self.account.as_bytes());
        cbor::bytes(out, self.copy.as_bytes());
    }
}
