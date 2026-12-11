use sha2::{Digest as _, Sha256};

use crate::{
    Digest, Error, Id, ReservationRejection, Scope, UuidV4, VerificationDeadline,
    cbor::{self, Decoder},
};

const MAX_RECORD_BYTES: usize = 160;
const READ_RECEIPT: u64 = 51;
const START_DELETION: u64 = 55;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyManagementAction {
    Fence = 33,
    Delete = 35,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyManagementRequest {
    Fence {
        scope: Scope,
        operation: Id,
        target: UuidV4,
    },
    Delete {
        scope: Scope,
        operation: Id,
        verification: Id,
    },
    ReadReceipt {
        scope: Scope,
        action: CopyManagementAction,
        operation: Id,
    },
    StartDeletion {
        scope: Scope,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CopyManagementReply {
    Committed,
    Rejected(ReservationRejection),
    NotRecorded,
    VerificationIssued(VerificationDeadline),
}

impl CopyManagementRequest {
    pub fn scope(self) -> Scope {
        match self {
            Self::Fence { scope, .. }
            | Self::Delete { scope, .. }
            | Self::ReadReceipt { scope, .. }
            | Self::StartDeletion { scope } => scope,
        }
    }

    fn wire_action(self) -> u64 {
        match self {
            Self::Fence { .. } => CopyManagementAction::Fence as u64,
            Self::Delete { .. } => CopyManagementAction::Delete as u64,
            Self::ReadReceipt { .. } => READ_RECEIPT,
            Self::StartDeletion { .. } => START_DELETION,
        }
    }

    pub fn encode(self) -> Vec<u8> {
        let mut out = cbor::record_envelope(self.scope(), self.wire_action());
        match self {
            Self::ReadReceipt {
                action, operation, ..
            } => {
                cbor::array(&mut out, 2);
                cbor::uint(&mut out, action as u64);
                cbor::bytes(&mut out, &operation);
            }
            Self::StartDeletion { .. } => cbor::array(&mut out, 0),
            _ => {
                cbor::array(&mut out, 2);
                self.write_mutation(&mut out);
            }
        }
        out
    }

    fn write_mutation(self, out: &mut Vec<u8>) {
        let (operation, argument): (Id, &[u8]) = match &self {
            Self::Fence {
                operation, target, ..
            } => (*operation, target.as_bytes()),
            Self::Delete {
                operation,
                verification,
                ..
            } => (*operation, verification),
            _ => unreachable!("not a management mutation"),
        };
        cbor::bytes(out, &operation);
        cbor::array(out, 1);
        cbor::bytes(out, argument);
    }

    pub fn input_digest(self, actor: UuidV4) -> Option<Digest> {
        if !matches!(self, Self::Fence { .. } | Self::Delete { .. }) {
            return None;
        }
        let mut out = cbor::binding(23, &self.scope());
        cbor::array(&mut out, 4);
        cbor::uint(&mut out, self.wire_action());
        cbor::bytes(&mut out, actor.as_bytes());
        self.write_mutation(&mut out);
        Some(Sha256::digest(out).into())
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        let (scope, action) = cbor::read_record_envelope(&mut input)?;
        let request = match action {
            33 | 35 => {
                input.array(2)?;
                let operation = input.bytes_fixed()?;
                input.array(1)?;
                if action == 33 {
                    Self::Fence {
                        scope,
                        operation,
                        target: UuidV4::from_bytes(input.bytes_fixed()?)?,
                    }
                } else {
                    Self::Delete {
                        scope,
                        operation,
                        verification: input.bytes_fixed()?,
                    }
                }
            }
            READ_RECEIPT => {
                input.array(2)?;
                let action = match input.uint()? {
                    33 => CopyManagementAction::Fence,
                    35 => CopyManagementAction::Delete,
                    _ => return Err(Error::InvalidCbor),
                };
                Self::ReadReceipt {
                    scope,
                    action,
                    operation: input.bytes_fixed()?,
                }
            }
            START_DELETION => {
                input.array(0)?;
                Self::StartDeletion { scope }
            }
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        Ok(request)
    }

    pub fn encode_reply(self, reply: CopyManagementReply) -> Result<Vec<u8>, Error> {
        let mut out = cbor::record_envelope(self.scope(), self.wire_action());
        match (self, reply) {
            (Self::StartDeletion { .. }, CopyManagementReply::VerificationIssued(deadline)) => {
                cbor::array(&mut out, 2);
                deadline.write(&mut out);
            }
            (Self::StartDeletion { .. }, _) | (_, CopyManagementReply::VerificationIssued(_)) => {
                return Err(Error::InvalidRecord);
            }
            (_, CopyManagementReply::Committed) => {
                cbor::array(&mut out, 2);
                cbor::uint(&mut out, 0);
                cbor::null(&mut out);
            }
            (_, CopyManagementReply::Rejected(reason)) => {
                cbor::array(&mut out, 2);
                cbor::uint(&mut out, 1);
                reason.write(&mut out);
            }
            (Self::ReadReceipt { .. }, CopyManagementReply::NotRecorded) => {
                cbor::array(&mut out, 1);
                cbor::uint(&mut out, 2);
            }
            (_, CopyManagementReply::NotRecorded) => return Err(Error::InvalidRecord),
        }
        Ok(out)
    }

    pub fn decode_reply(self, bytes: &[u8]) -> Result<CopyManagementReply, Error> {
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        if cbor::read_record_envelope(&mut input)? != (self.scope(), self.wire_action()) {
            return Err(Error::InvalidCbor);
        }
        let reply = if matches!(self, Self::StartDeletion { .. }) {
            input.array(2)?;
            CopyManagementReply::VerificationIssued(VerificationDeadline::read(&mut input)?)
        } else {
            match (input.array_len()?, input.uint()?) {
                (2, 0) => {
                    if !input.consume_null() {
                        return Err(Error::InvalidCbor);
                    }
                    CopyManagementReply::Committed
                }
                (2, 1) => CopyManagementReply::Rejected(ReservationRejection::read(&mut input)?),
                (1, 2) if matches!(self, Self::ReadReceipt { .. }) => {
                    CopyManagementReply::NotRecorded
                }
                _ => return Err(Error::InvalidCbor),
            }
        };
        input.finish()?;
        Ok(reply)
    }
}

#[cfg(test)]
mod tests;
