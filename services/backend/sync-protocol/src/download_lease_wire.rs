use crate::{
    Error, Id, Scope,
    cbor::{self, Decoder},
};

const PROTECT: u64 = 57;
const RELEASE: u64 = 58;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DownloadLease {
    pub scope: Scope,
    pub id: Id,
    pub revision: Id,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DownloadLeaseRequest {
    Protect(DownloadLease),
    Release(DownloadLease),
}

impl DownloadLeaseRequest {
    pub fn encode(self) -> Vec<u8> {
        let (lease, tag) = match self {
            Self::Protect(lease) => (lease, PROTECT),
            Self::Release(lease) => (lease, RELEASE),
        };
        let mut bytes = cbor::record_envelope(lease.scope, tag);
        cbor::array(&mut bytes, 2);
        cbor::bytes(&mut bytes, &lease.id);
        cbor::bytes(&mut bytes, &lease.revision);
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let (scope, tag) = cbor::read_record_envelope(&mut input)?;
        if !matches!(tag, PROTECT | RELEASE) {
            return Err(Error::InvalidCbor);
        }
        input.array(2)?;
        let id = input.bytes_fixed()?;
        let revision = input.bytes_fixed()?;
        input.finish()?;
        let lease = DownloadLease {
            scope,
            id,
            revision,
        };
        Ok(if tag == PROTECT {
            Self::Protect(lease)
        } else {
            Self::Release(lease)
        })
    }
}
