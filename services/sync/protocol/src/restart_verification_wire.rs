use std::num::NonZeroU64;

use crate::cbor::{self, Decoder};
use crate::{Digest, Error, Id, Scope, UuidV4};

const START: u64 = 53;
const VERIFY: u64 = 54;
const STATUS: u64 = 56;
const MAX_RECORD_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RestartTarget {
    pub old_scope: Scope,
    pub cutover: Id,
    pub successor: UuidV4,
    pub first_entry_hash: Digest,
}

/// The submitted code is not an immutable retry or receipt field.
pub struct ManagementCode([u8; 6]);

impl ManagementCode {
    pub fn from_bytes(bytes: [u8; 6]) -> Result<Self, Error> {
        if !bytes.iter().all(u8::is_ascii_digit) {
            return Err(Error::InvalidRecord);
        }
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 6] {
        &self.0
    }
}

pub enum RestartVerificationRequest {
    Start(RestartTarget),
    Status(RestartTarget),
    Verify {
        scope: Scope,
        transaction: Id,
        code: ManagementCode,
    },
}

impl RestartVerificationRequest {
    pub fn scope(&self) -> Scope {
        match self {
            Self::Start(target) | Self::Status(target) => target.old_scope,
            Self::Verify { scope, .. } => *scope,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let mut out = cbor::record_envelope(self.scope(), self.action());
        match self {
            Self::Start(target) | Self::Status(target) => {
                if target.successor == target.old_scope.copy {
                    return Err(Error::InvalidRecord);
                }
                cbor::array(&mut out, 3);
                cbor::bytes(&mut out, &target.cutover);
                cbor::bytes(&mut out, target.successor.as_bytes());
                cbor::bytes(&mut out, &target.first_entry_hash);
            }
            Self::Verify {
                transaction, code, ..
            } => {
                cbor::array(&mut out, 2);
                cbor::bytes(&mut out, transaction);
                cbor::bytes(&mut out, code.as_bytes());
            }
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        let (scope, action) = cbor::read_record_envelope(&mut input)?;
        let request = match action {
            START | STATUS => {
                input.array(3)?;
                let target = RestartTarget {
                    old_scope: scope,
                    cutover: input.bytes_fixed()?,
                    successor: UuidV4::from_bytes(input.bytes_fixed()?)?,
                    first_entry_hash: input.bytes_fixed()?,
                };
                if target.successor == scope.copy {
                    return Err(Error::InvalidRecord);
                }
                if action == START {
                    Self::Start(target)
                } else {
                    Self::Status(target)
                }
            }
            VERIFY => {
                input.array(2)?;
                Self::Verify {
                    scope,
                    transaction: input.bytes_fixed()?,
                    code: ManagementCode::from_bytes(input.bytes_fixed()?)?,
                }
            }
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        Ok(request)
    }

    fn action(&self) -> u64 {
        match self {
            Self::Start(_) => START,
            Self::Status(_) => STATUS,
            Self::Verify { .. } => VERIFY,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VerificationDeadline {
    pub transaction: Id,
    pub expires: NonZeroU64,
}

impl VerificationDeadline {
    pub(crate) fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        Ok(Self {
            transaction: input.bytes_fixed()?,
            expires: NonZeroU64::new(input.uint()?).ok_or(Error::InvalidRecord)?,
        })
    }

    pub(crate) fn write(self, out: &mut Vec<u8>) {
        cbor::bytes(out, &self.transaction);
        cbor::uint(out, self.expires.get());
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VerificationState {
    Pending,
    Verified,
    Unusable,
    Consumed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestartVerificationReply {
    Issued(VerificationDeadline),
    /// A verification response does not itself consume the transaction or switch copies.
    Checked,
    /// An absent record does not show that the original start request is no longer in flight.
    NotRecorded,
    Recorded {
        deadline: VerificationDeadline,
        state: VerificationState,
    },
}

impl RestartVerificationReply {
    pub fn encode(self, request: &RestartVerificationRequest) -> Result<Vec<u8>, Error> {
        let mut out = cbor::record_envelope(request.scope(), request.action());
        match (self, request) {
            (Self::Issued(deadline), RestartVerificationRequest::Start(_)) => {
                cbor::array(&mut out, 2);
                deadline.write(&mut out);
            }
            (Self::Checked, RestartVerificationRequest::Verify { .. }) => {
                cbor::array(&mut out, 0);
            }
            (Self::NotRecorded, RestartVerificationRequest::Status(_)) => {
                cbor::array(&mut out, 1);
                cbor::uint(&mut out, 0);
            }
            (Self::Recorded { deadline, state }, RestartVerificationRequest::Status(_)) => {
                cbor::array(&mut out, 4);
                cbor::uint(&mut out, 1);
                deadline.write(&mut out);
                cbor::uint(
                    &mut out,
                    match state {
                        VerificationState::Pending => 0,
                        VerificationState::Verified => 1,
                        VerificationState::Unusable => 2,
                        VerificationState::Consumed => 3,
                    },
                );
            }
            _ => return Err(Error::InvalidCbor),
        }
        Ok(out)
    }

    pub fn decode(request: &RestartVerificationRequest, bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        if cbor::read_record_envelope(&mut input)? != (request.scope(), request.action()) {
            return Err(Error::InvalidCbor);
        }
        let reply = match request {
            RestartVerificationRequest::Start(_) => {
                input.array(2)?;
                Self::Issued(VerificationDeadline::read(&mut input)?)
            }
            RestartVerificationRequest::Verify { .. } => {
                input.array(0)?;
                Self::Checked
            }
            RestartVerificationRequest::Status(_) => match (input.array_len()?, input.uint()?) {
                (1, 0) => Self::NotRecorded,
                (4, 1) => Self::Recorded {
                    deadline: VerificationDeadline::read(&mut input)?,
                    state: match input.uint()? {
                        0 => VerificationState::Pending,
                        1 => VerificationState::Verified,
                        2 => VerificationState::Unusable,
                        3 => VerificationState::Consumed,
                        _ => return Err(Error::InvalidCbor),
                    },
                },
                _ => return Err(Error::InvalidCbor),
            },
        };
        input.finish()?;
        Ok(reply)
    }
}

#[cfg(test)]
mod tests;
