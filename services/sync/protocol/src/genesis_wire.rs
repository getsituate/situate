use crate::cbor::{self, Decoder};
use crate::{
    Digest, Error, GenesisAttachment, Id, RecoveryRecord, ReservationRejection, Scope, SignedEntry,
    Transition,
};

const VERSION: u64 = 1;
const GENESIS: u64 = 0;
const READ_LOG_PAGE: u64 = 41;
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
pub enum GenesisReceipt {
    Committed { entry_hash: Digest },
    Rejected(ReservationRejection),
    NotRecorded,
}

impl GenesisReceipt {
    pub fn encode(self, request: &GenesisRequest<'_>) -> Result<Vec<u8>, Error> {
        self.check_request(request)?;
        let mut out = request.envelope();
        match self {
            Self::Committed { entry_hash } => {
                cbor::array(&mut out, 2);
                cbor::uint(&mut out, 0);
                cbor::bytes(&mut out, &entry_hash);
            }
            Self::Rejected(reason) => {
                cbor::array(&mut out, 2);
                cbor::uint(&mut out, 1);
                reason.write(&mut out);
            }
            Self::NotRecorded => {
                cbor::array(&mut out, 1);
                cbor::uint(&mut out, 2);
            }
        }
        Ok(out)
    }

    pub fn decode(request: &GenesisRequest<'_>, bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        if read_envelope(&mut input)? != (request.scope(), request.action()) {
            return Err(Error::InvalidCbor);
        }
        let receipt = match (input.array_len()?, input.uint()?) {
            (2, 0) => Self::Committed {
                entry_hash: input.bytes_fixed()?,
            },
            (2, 1) => Self::Rejected(ReservationRejection::read(&mut input)?),
            (1, 2) => Self::NotRecorded,
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        receipt.check_request(request)?;
        Ok(receipt)
    }

    fn check_request(self, request: &GenesisRequest<'_>) -> Result<(), Error> {
        match (self, request) {
            (Self::NotRecorded, GenesisRequest::Submit(_)) => Err(Error::InvalidCbor),
            (Self::Committed { entry_hash }, GenesisRequest::Submit(submission))
                if submission.entry.hash(&submission.scope) != entry_hash =>
            {
                Err(Error::InvalidCbor)
            }
            _ => Ok(()),
        }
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

/// The ordinary provisional log contains at most one entry. A page does not
/// establish the trust anchor: verify the entry against the independently known key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvisionalLogPage {
    pub tip: Digest,
    pub genesis: Option<(SignedEntry, RecoveryRecord)>,
}

impl ProvisionalLogPage {
    pub fn encode(&self, request: ProvisionalLogRequest) -> Result<Vec<u8>, Error> {
        self.check(request)?;
        let mut out = envelope(request.scope, READ_LOG_PAGE);
        cbor::array(&mut out, 2);
        cbor::bytes(&mut out, &self.tip);
        if let Some((entry, record)) = &self.genesis {
            cbor::array(&mut out, 1);
            cbor::array(&mut out, 2);
            out.extend(entry.encode());
            out.extend(record.encode());
        } else {
            cbor::array(&mut out, 0);
        }
        Ok(out)
    }

    pub fn decode(request: ProvisionalLogRequest, bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_GENESIS_REQUEST_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        if read_envelope(&mut input)? != (request.scope, READ_LOG_PAGE) {
            return Err(Error::InvalidCbor);
        }
        input.array(2)?;
        let tip = input.bytes_fixed()?;
        let genesis = match input.array_len()? {
            0 => None,
            1 => {
                input.array(2)?;
                Some((
                    SignedEntry::read(&mut input, Some(GENESIS))?,
                    RecoveryRecord::read(&mut input)?,
                ))
            }
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        let page = Self { tip, genesis };
        page.check(request)?;
        Ok(page)
    }

    fn check(&self, request: ProvisionalLogRequest) -> Result<(), Error> {
        match (&self.genesis, request.anchor) {
            (Some((entry, record)), None) => match entry.body().transition {
                Transition::Genesis {
                    record_hash,
                    restart: None,
                    ..
                } if self.tip == entry.hash(&request.scope)
                    && record_hash == record.hash(&request.scope) =>
                {
                    Ok(())
                }
                _ => Err(Error::InvalidRecord),
            },
            (None, Some(anchor)) if anchor == self.tip => Ok(()),
            _ => Err(Error::InvalidRecord),
        }
    }
}

fn envelope(scope: Scope, action: u64) -> Vec<u8> {
    let mut out = Vec::new();
    cbor::array(&mut out, 4);
    cbor::uint(&mut out, VERSION);
    scope.write(&mut out);
    cbor::uint(&mut out, action);
    out
}

fn read_envelope(input: &mut Decoder<'_>) -> Result<(Scope, u64), Error> {
    input.array(4)?;
    if input.uint()? != VERSION {
        return Err(Error::InvalidCbor);
    }
    Ok((Scope::read(input)?, input.uint()?))
}

#[cfg(test)]
mod tests;
