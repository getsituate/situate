use std::num::NonZeroU64;

use sha2::{Digest as _, Sha256};

use crate::{
    Digest, Error, Id, MAX_PUBLICATION_REQUEST_BYTES, ReservationRejection, Scope, SignedEntry,
    UuidV4,
    cbor::{self, Decoder},
};

const READ_RECEIPT: u64 = 51;
const MAX_RECEIPT_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestartAction {
    Reserve = 36,
    Cutover = 37,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RestartRequest {
    Reserve {
        scope: Scope,
        operation: Id,
        old_tip: Digest,
        cutover: Id,
    },
    Cutover {
        scope: Scope,
        operation: Id,
        old_tip: Digest,
        successor: UuidV4,
        verification: Id,
        entry: Box<SignedEntry>,
    },
    ReadReceipt {
        scope: Scope,
        action: RestartAction,
        operation: Id,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestartReceipt {
    Reserved {
        successor: UuidV4,
        expires: NonZeroU64,
    },
    Committed {
        successor: UuidV4,
        entry_hash: Digest,
    },
    Rejected(ReservationRejection),
    NotRecorded,
}

impl RestartRequest {
    pub fn scope(&self) -> Scope {
        match self {
            Self::Reserve { scope, .. }
            | Self::Cutover { scope, .. }
            | Self::ReadReceipt { scope, .. } => *scope,
        }
    }

    fn action(&self) -> RestartAction {
        match self {
            Self::Reserve { .. } => RestartAction::Reserve,
            Self::Cutover { .. } => RestartAction::Cutover,
            Self::ReadReceipt { action, .. } => *action,
        }
    }

    fn wire_action(&self) -> u64 {
        if matches!(self, Self::ReadReceipt { .. }) {
            READ_RECEIPT
        } else {
            self.action() as u64
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = cbor::record_envelope(self.scope(), self.wire_action());
        cbor::array(&mut out, 2);
        if let Self::ReadReceipt {
            action, operation, ..
        } = self
        {
            cbor::uint(&mut out, *action as u64);
            cbor::bytes(&mut out, operation);
        } else {
            self.write_mutation(&mut out);
        }
        out
    }

    fn write_mutation(&self, out: &mut Vec<u8>) {
        match self {
            Self::Reserve {
                operation,
                old_tip,
                cutover,
                ..
            } => {
                cbor::bytes(out, operation);
                cbor::array(out, 2);
                cbor::bytes(out, old_tip);
                cbor::bytes(out, cutover);
            }
            Self::Cutover {
                operation,
                old_tip,
                successor,
                verification,
                entry,
                ..
            } => {
                cbor::bytes(out, operation);
                cbor::array(out, 4);
                cbor::bytes(out, old_tip);
                cbor::bytes(out, successor.as_bytes());
                cbor::bytes(out, verification);
                out.extend(entry.encode());
            }
            Self::ReadReceipt { .. } => unreachable!("receipt lookup has no mutation arguments"),
        }
    }

    pub fn input_digest(&self, actor: UuidV4) -> Option<Digest> {
        if matches!(self, Self::ReadReceipt { .. }) {
            return None;
        }
        let mut out = cbor::binding(23, &self.scope());
        cbor::array(&mut out, 4);
        cbor::uint(&mut out, self.action() as u64);
        cbor::bytes(&mut out, actor.as_bytes());
        self.write_mutation(&mut out);
        Some(Sha256::digest(out).into())
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_PUBLICATION_REQUEST_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        let (scope, action) = cbor::read_record_envelope(&mut input)?;
        input.array(2)?;
        let record = match action {
            36 => {
                let operation = input.bytes_fixed()?;
                input.array(2)?;
                Self::Reserve {
                    scope,
                    operation,
                    old_tip: input.bytes_fixed()?,
                    cutover: input.bytes_fixed()?,
                }
            }
            37 => {
                let operation = input.bytes_fixed()?;
                input.array(4)?;
                let old_tip = input.bytes_fixed()?;
                let successor = UuidV4::from_bytes(input.bytes_fixed()?)?;
                if successor == scope.copy {
                    return Err(Error::InvalidRecord);
                }
                Self::Cutover {
                    scope,
                    operation,
                    old_tip,
                    successor,
                    verification: input.bytes_fixed()?,
                    entry: Box::new(SignedEntry::read(&mut input, Some(4))?),
                }
            }
            READ_RECEIPT => {
                let action = match input.uint()? {
                    36 => RestartAction::Reserve,
                    37 => RestartAction::Cutover,
                    _ => return Err(Error::InvalidCbor),
                };
                Self::ReadReceipt {
                    scope,
                    action,
                    operation: input.bytes_fixed()?,
                }
            }
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        Ok(record)
    }

    pub fn encode_receipt(&self, receipt: RestartReceipt) -> Result<Vec<u8>, Error> {
        self.check_receipt(receipt)?;
        let mut out = cbor::record_envelope(self.scope(), self.wire_action());
        match receipt {
            RestartReceipt::Reserved { successor, expires } => {
                committed(&mut out, successor);
                cbor::uint(&mut out, expires.get());
            }
            RestartReceipt::Committed {
                successor,
                entry_hash,
            } => {
                committed(&mut out, successor);
                cbor::bytes(&mut out, &entry_hash);
            }
            RestartReceipt::Rejected(reason) => {
                cbor::array(&mut out, 2);
                cbor::uint(&mut out, 1);
                reason.write(&mut out);
            }
            RestartReceipt::NotRecorded => {
                cbor::array(&mut out, 1);
                cbor::uint(&mut out, 2);
            }
        }
        Ok(out)
    }

    pub fn decode_receipt(&self, bytes: &[u8]) -> Result<RestartReceipt, Error> {
        if bytes.len() > MAX_RECEIPT_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        if cbor::read_record_envelope(&mut input)? != (self.scope(), self.wire_action()) {
            return Err(Error::InvalidCbor);
        }
        let receipt = match (input.array_len()?, input.uint()?) {
            (2, 0) => {
                input.array(2)?;
                let successor = UuidV4::from_bytes(input.bytes_fixed()?)?;
                match self.action() {
                    RestartAction::Reserve => RestartReceipt::Reserved {
                        successor,
                        expires: NonZeroU64::new(input.uint()?).ok_or(Error::InvalidRecord)?,
                    },
                    RestartAction::Cutover => RestartReceipt::Committed {
                        successor,
                        entry_hash: input.bytes_fixed()?,
                    },
                }
            }
            (2, 1) => RestartReceipt::Rejected(ReservationRejection::read(&mut input)?),
            (1, 2) => RestartReceipt::NotRecorded,
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        self.check_receipt(receipt)?;
        Ok(receipt)
    }

    fn check_receipt(&self, receipt: RestartReceipt) -> Result<(), Error> {
        let valid = match receipt {
            RestartReceipt::Reserved { successor, .. } => {
                self.action() == RestartAction::Reserve && successor != self.scope().copy
            }
            RestartReceipt::Committed {
                successor,
                entry_hash,
            } => match self {
                Self::Cutover {
                    scope,
                    successor: expected,
                    entry,
                    ..
                } => {
                    successor == *expected
                        && successor != scope.copy
                        && entry_hash
                            == entry.hash(&Scope {
                                copy: successor,
                                ..*scope
                            })
                }
                Self::ReadReceipt {
                    scope,
                    action: RestartAction::Cutover,
                    ..
                } => scope.copy != successor,
                _ => false,
            },
            RestartReceipt::Rejected(_) => true,
            RestartReceipt::NotRecorded => matches!(self, Self::ReadReceipt { .. }),
        };
        if valid {
            Ok(())
        } else {
            Err(Error::InvalidRecord)
        }
    }
}

#[cfg(test)]
mod tests;

fn committed(out: &mut Vec<u8>, successor: UuidV4) {
    cbor::array(out, 2);
    cbor::uint(out, 0);
    cbor::array(out, 2);
    cbor::bytes(out, successor.as_bytes());
}
