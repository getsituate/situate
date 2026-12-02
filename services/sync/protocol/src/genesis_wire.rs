use crate::cbor::{
    self, Decoder, read_record_envelope as read_envelope, record_envelope as envelope,
};
use crate::{
    Digest, Error, GenesisAttachment, Id, ReservationRejection, Scope, SignedEntry, Transition,
};

const GENESIS: u64 = 0;
pub(crate) const READ_LOG_PAGE: u64 = 41;
const READ_RECEIPT: u64 = 51;

pub const MAX_GENESIS_REQUEST_BYTES: usize = 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GenesisSubmission<'a> {
    scope: Scope,
    entry: SignedEntry,
    attachment: GenesisAttachment<'a>,
}

impl<'a> GenesisSubmission<'a> {
    pub fn new(
        scope: Scope,
        entry: SignedEntry,
        attachment: GenesisAttachment<'a>,
    ) -> Result<Self, Error> {
        if !matches!(entry.body().transition, Transition::Genesis { .. }) {
            return Err(Error::UnsupportedEntryKind);
        }
        Ok(Self {
            scope,
            entry,
            attachment,
        })
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }
    pub fn entry(&self) -> &SignedEntry {
        &self.entry
    }
    pub fn attachment(&self) -> GenesisAttachment<'a> {
        self.attachment
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GenesisRequest<'a> {
    Submit(Box<GenesisSubmission<'a>>),
    ReadReceipt { scope: Scope, operation: Id },
}

impl<'a> GenesisRequest<'a> {
    pub fn scope(&self) -> Scope {
        match self {
            Self::Submit(submission) => submission.scope,
            Self::ReadReceipt { scope, .. } => *scope,
        }
    }

    pub fn operation(&self) -> Id {
        match self {
            Self::Submit(submission) => submission.entry.body().operation,
            Self::ReadReceipt { operation, .. } => *operation,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = self.envelope();
        cbor::array(&mut out, 2);
        match self {
            Self::Submit(submission) => {
                out.extend(submission.entry.encode());
                out.extend(submission.attachment.encode());
            }
            Self::ReadReceipt { operation, .. } => {
                cbor::uint(&mut out, GENESIS);
                cbor::bytes(&mut out, operation);
            }
        }
        out
    }

    pub fn decode(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_GENESIS_REQUEST_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        let (scope, action) = read_envelope(&mut input)?;
        input.array(2)?;
        let request = match action {
            GENESIS => Self::Submit(Box::new(GenesisSubmission {
                scope,
                entry: SignedEntry::read(&mut input, Some(GENESIS))?,
                attachment: GenesisAttachment::read(&mut input)?,
            })),
            READ_RECEIPT if input.uint()? == GENESIS => Self::ReadReceipt {
                scope,
                operation: input.bytes_fixed()?,
            },
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        Ok(request)
    }

    fn action(&self) -> u64 {
        match self {
            Self::Submit(_) => GENESIS,
            Self::ReadReceipt { .. } => READ_RECEIPT,
        }
    }

    fn envelope(&self) -> Vec<u8> {
        envelope(self.scope(), self.action())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryReceipt {
    Committed { entry_hash: Digest },
    Rejected(ReservationRejection),
    NotRecorded,
}

pub type GenesisReceipt = EntryReceipt;

impl EntryReceipt {
    pub fn encode(self, request: &GenesisRequest<'_>) -> Result<Vec<u8>, Error> {
        self.check_request(request)?;
        let mut out = request.envelope();
        self.write(&mut out);
        Ok(out)
    }

    pub(crate) fn write(self, out: &mut Vec<u8>) {
        match self {
            Self::Committed { entry_hash } => {
                cbor::array(out, 2);
                cbor::uint(out, 0);
                cbor::bytes(out, &entry_hash);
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

    pub fn decode(request: &GenesisRequest<'_>, bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        if read_envelope(&mut input)? != (request.scope(), request.action()) {
            return Err(Error::InvalidCbor);
        }
        let receipt = Self::read(&mut input)?;
        input.finish()?;
        receipt.check_request(request)?;
        Ok(receipt)
    }

    pub(crate) fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        match (input.array_len()?, input.uint()?) {
            (2, 0) => Ok(Self::Committed {
                entry_hash: input.bytes_fixed()?,
            }),
            (2, 1) => Ok(Self::Rejected(ReservationRejection::read(input)?)),
            (1, 2) => Ok(Self::NotRecorded),
            _ => Err(Error::InvalidCbor),
        }
    }

    pub(crate) fn check_submission(self, entry: &SignedEntry, scope: &Scope) -> Result<(), Error> {
        match self {
            Self::NotRecorded => Err(Error::InvalidCbor),
            Self::Committed { entry_hash } if entry.hash(scope) != entry_hash => {
                Err(Error::InvalidCbor)
            }
            _ => Ok(()),
        }
    }

    fn check_request(self, request: &GenesisRequest<'_>) -> Result<(), Error> {
        if let GenesisRequest::Submit(submission) = request {
            self.check_submission(&submission.entry, &submission.scope)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProvisionalLogRequest {
    scope: Scope,
    anchor: Option<Digest>,
    limit: u8,
}

impl ProvisionalLogRequest {
    pub fn new(scope: Scope, anchor: Option<Digest>, limit: u8) -> Result<Self, Error> {
        if !(1..=128).contains(&limit) {
            return Err(Error::InvalidRecord);
        }
        Ok(Self {
            scope,
            anchor,
            limit,
        })
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }

    pub fn anchor(&self) -> Option<Digest> {
        self.anchor
    }

    pub fn limit(&self) -> u8 {
        self.limit
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = envelope(self.scope, READ_LOG_PAGE);
        cbor::array(&mut out, 2);
        match self.anchor {
            Some(anchor) => cbor::bytes(&mut out, &anchor),
            None => cbor::null(&mut out),
        }
        cbor::uint(&mut out, self.limit.into());
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_GENESIS_REQUEST_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        let (scope, action) = read_envelope(&mut input)?;
        if action != READ_LOG_PAGE {
            return Err(Error::InvalidCbor);
        }
        input.array(2)?;
        let anchor = if input.consume_null() {
            None
        } else {
            Some(input.bytes_fixed()?)
        };
        let limit = u8::try_from(input.uint()?).map_err(|_| Error::InvalidCbor)?;
        input.finish()?;
        Self::new(scope, anchor, limit)
    }
}

#[cfg(test)]
mod tests;
