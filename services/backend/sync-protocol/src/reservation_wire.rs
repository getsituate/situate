use crate::cbor::{self, Decoder};
use crate::{Error, Id, UuidV4};

const VERSION: u64 = 1;
const RESERVE: u64 = 32;
const READ_RECEIPT: u64 = 51;
const IDENTIFY: u64 = 52;
const NULL: u8 = 0xf6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReservationRequest {
    Identify { service: Id },
    Reserve { scope: AccountScope, operation: Id },
    ReadReceipt { scope: AccountScope, operation: Id },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AccountScope {
    pub service: Id,
    pub account: UuidV4,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionIdentity {
    pub account: UuidV4,
    pub device: UuidV4,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReservationRejection {
    StaleState,
    UnusableProof,
    MissingMaterial,
    Capacity,
    InvalidTransition,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReservationReceipt {
    Committed { copy: UuidV4 },
    Rejected(ReservationRejection),
    NotRecorded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReservationResponse {
    Identity(SessionIdentity),
    Receipt(ReservationReceipt),
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Envelope {
    service: Id,
    account: Option<UuidV4>,
    action: u64,
}

impl ReservationRequest {
    pub fn service(self) -> Id {
        self.envelope().service
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let header = Envelope::read(&mut input)?;
        let request = match (header.action, header.account) {
            (IDENTIFY, None) => {
                input.array(0)?;
                Self::Identify {
                    service: header.service,
                }
            }
            (RESERVE | READ_RECEIPT, Some(account)) => {
                input.array(2)?;
                let scope = AccountScope {
                    service: header.service,
                    account,
                };
                if header.action == RESERVE {
                    let operation = input.bytes_fixed()?;
                    input.array(0)?;
                    Self::Reserve { scope, operation }
                } else {
                    if input.uint()? != RESERVE {
                        return Err(Error::InvalidCbor);
                    }
                    Self::ReadReceipt {
                        scope,
                        operation: input.bytes_fixed()?,
                    }
                }
            }
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        Ok(request)
    }

    pub fn encode(self) -> Vec<u8> {
        let mut out = self.envelope().encode();
        match self {
            Self::Identify { .. } => cbor::array(&mut out, 0),
            Self::Reserve { operation, .. } => {
                cbor::array(&mut out, 2);
                cbor::bytes(&mut out, &operation);
                cbor::array(&mut out, 0);
            }
            Self::ReadReceipt { operation, .. } => {
                cbor::array(&mut out, 2);
                cbor::uint(&mut out, RESERVE);
                cbor::bytes(&mut out, &operation);
            }
        }
        out
    }

    fn envelope(self) -> Envelope {
        match self {
            Self::Identify { service } => Envelope {
                service,
                account: None,
                action: IDENTIFY,
            },
            Self::Reserve { scope, .. } => scope.envelope(RESERVE),
            Self::ReadReceipt { scope, .. } => scope.envelope(READ_RECEIPT),
        }
    }
}

impl AccountScope {
    pub(crate) fn read_envelope(input: &mut Decoder<'_>, action: u64) -> Result<Self, Error> {
        let envelope = Envelope::read(input)?;
        if envelope.action != action {
            return Err(Error::InvalidCbor);
        }
        Ok(Self {
            service: envelope.service,
            account: envelope.account.ok_or(Error::InvalidCbor)?,
        })
    }

    pub(crate) fn record_envelope(self, action: u64) -> Vec<u8> {
        self.envelope(action).encode()
    }

    fn envelope(self, action: u64) -> Envelope {
        Envelope {
            service: self.service,
            account: Some(self.account),
            action,
        }
    }
}

impl ReservationResponse {
    pub fn decode(request: ReservationRequest, bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        if Envelope::read(&mut input)? != request.envelope() {
            return Err(Error::InvalidCbor);
        }
        let response = match request {
            ReservationRequest::Identify { .. } => {
                input.array(2)?;
                Self::Identity(SessionIdentity {
                    account: UuidV4::from_bytes(input.bytes_fixed()?)?,
                    device: UuidV4::from_bytes(input.bytes_fixed()?)?,
                })
            }
            _ => Self::Receipt(ReservationReceipt::read(&mut input)?),
        };
        input.finish()?;
        if response.matches(request) {
            Ok(response)
        } else {
            Err(Error::InvalidCbor)
        }
    }

    pub fn encode(self, request: ReservationRequest) -> Result<Vec<u8>, Error> {
        if !self.matches(request) {
            return Err(Error::InvalidCbor);
        }
        let mut out = request.envelope().encode();
        match self {
            Self::Identity(identity) => {
                cbor::array(&mut out, 2);
                cbor::bytes(&mut out, identity.account.as_bytes());
                cbor::bytes(&mut out, identity.device.as_bytes());
            }
            Self::Receipt(receipt) => receipt.write(&mut out),
        }
        Ok(out)
    }

    fn matches(self, request: ReservationRequest) -> bool {
        match (self, request) {
            (Self::Identity(_), ReservationRequest::Identify { .. }) => true,
            (
                Self::Receipt(ReservationReceipt::NotRecorded),
                ReservationRequest::Reserve { .. },
            ) => false,
            (
                Self::Receipt(_),
                ReservationRequest::Reserve { .. } | ReservationRequest::ReadReceipt { .. },
            ) => true,
            _ => false,
        }
    }
}

impl ReservationReceipt {
    fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        let len = match input.0.first() {
            Some(0x81) => 1,
            Some(0x82) => 2,
            _ => return Err(Error::InvalidCbor),
        };
        input.array(len)?;
        let receipt = match (len, input.uint()?) {
            (2, 0) => Self::Committed {
                copy: UuidV4::from_bytes(input.bytes_fixed()?)?,
            },
            (2, 1) => Self::Rejected(ReservationRejection::read(input)?),
            (1, 2) => Self::NotRecorded,
            _ => return Err(Error::InvalidCbor),
        };
        Ok(receipt)
    }

    fn write(self, out: &mut Vec<u8>) {
        match self {
            Self::Committed { copy } => {
                cbor::array(out, 2);
                cbor::uint(out, 0);
                cbor::bytes(out, copy.as_bytes());
            }
            Self::Rejected(reason) => {
                cbor::array(out, 2);
                cbor::uint(out, 1);
                reason.write(out);
            }
            Self::NotRecorded => {
                cbor::array(out, 1);
                cbor::uint(out, 2);
            }
        }
    }
}

impl ReservationRejection {
    pub(crate) fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        match input.uint()? {
            0 => Ok(Self::StaleState),
            1 => Ok(Self::UnusableProof),
            2 => Ok(Self::MissingMaterial),
            3 => Ok(Self::Capacity),
            4 => Ok(Self::InvalidTransition),
            _ => Err(Error::InvalidCbor),
        }
    }

    pub(crate) fn write(self, out: &mut Vec<u8>) {
        let reason = match self {
            Self::StaleState => 0,
            Self::UnusableProof => 1,
            Self::MissingMaterial => 2,
            Self::Capacity => 3,
            Self::InvalidTransition => 4,
        };
        cbor::uint(out, reason);
    }
}

impl Envelope {
    fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(4)?;
        if input.uint()? != VERSION {
            return Err(Error::InvalidCbor);
        }
        input.array(3)?;
        let service = input.bytes_fixed()?;
        let account = if take_null(input) {
            None
        } else {
            Some(UuidV4::from_bytes(input.bytes_fixed()?)?)
        };
        if !take_null(input) {
            return Err(Error::InvalidCbor);
        }
        Ok(Self {
            service,
            account,
            action: input.uint()?,
        })
    }

    fn encode(self) -> Vec<u8> {
        let mut out = Vec::new();
        cbor::array(&mut out, 4);
        cbor::uint(&mut out, VERSION);
        cbor::array(&mut out, 3);
        cbor::bytes(&mut out, &self.service);
        match self.account {
            Some(id) => cbor::bytes(&mut out, id.as_bytes()),
            None => out.push(NULL),
        }
        out.push(NULL);
        cbor::uint(&mut out, self.action);
        out
    }
}

fn take_null(input: &mut Decoder<'_>) -> bool {
    if let Some(rest) = input.0.strip_prefix(&[NULL]) {
        input.0 = rest;
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests;
