use std::num::NonZeroU64;

use crate::cbor::{self, Decoder};
use crate::genesis_wire::READ_LOG_PAGE;
use crate::{
    Digest, Error, MAX_PUBLICATION_REQUEST_BYTES, ProvisionalLogRequest, RecoveryRecord,
    SignedEntry, Transition,
};

pub const MAX_CREATOR_LOG_PAGE_BYTES: usize = MAX_PUBLICATION_REQUEST_BYTES + 1024;

/// The ordinary creator log may contain genesis and its first publication.
/// A partial page's tip is a hint, not an authenticated checkpoint.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreatorLogPage {
    pub tip: Digest,
    pub genesis: Option<(SignedEntry, RecoveryRecord)>,
    pub publication: Option<SignedEntry>,
}

impl CreatorLogPage {
    pub fn encode(&self, request: ProvisionalLogRequest) -> Result<Vec<u8>, Error> {
        self.check(request)?;
        let mut out = cbor::record_envelope(request.scope(), READ_LOG_PAGE);
        cbor::array(&mut out, 2);
        cbor::bytes(&mut out, &self.tip);
        cbor::array(&mut out, self.count());
        if let Some((entry, record)) = &self.genesis {
            cbor::array(&mut out, 2);
            out.extend(entry.encode());
            out.extend(record.encode());
        }
        if let Some(entry) = &self.publication {
            cbor::array(&mut out, 2);
            out.extend(entry.encode());
            cbor::null(&mut out);
        }
        Ok(out)
    }

    pub fn decode(request: ProvisionalLogRequest, bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_CREATOR_LOG_PAGE_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        if cbor::read_record_envelope(&mut input)? != (request.scope(), READ_LOG_PAGE) {
            return Err(Error::InvalidCbor);
        }
        input.array(2)?;
        let mut page = Self {
            tip: input.bytes_fixed()?,
            genesis: None,
            publication: None,
        };
        let count = input.array_len()?;
        if count > 2 || count > u64::from(request.limit()) {
            return Err(Error::InvalidCbor);
        }
        for index in 0..count {
            input.array(2)?;
            if index == 0 && request.anchor().is_none() {
                let entry = SignedEntry::read(&mut input, Some(0))?;
                page.genesis = Some((entry, RecoveryRecord::read(&mut input)?));
            } else if page.publication.is_none() {
                let entry = SignedEntry::read(&mut input, Some(4))?;
                if !input.consume_null() {
                    return Err(Error::InvalidCbor);
                }
                page.publication = Some(entry);
            } else {
                return Err(Error::InvalidCbor);
            }
        }
        input.finish()?;
        page.check(request)?;
        Ok(page)
    }

    /// Verify a complete page with a separately trusted genesis key and any saved pin.
    /// A valid chain does not prove that the relay offered its newest state.
    #[cfg(feature = "verify")]
    pub fn verify_complete(
        &self,
        scope: crate::Scope,
        genesis_key: [u8; 32],
        saved: Option<crate::LogPin>,
    ) -> Result<crate::VerifiedLog, Error> {
        self.check(ProvisionalLogRequest::new(scope, None, 2)?)?;
        let (genesis, record) = self.genesis.as_ref().ok_or(Error::InvalidRecord)?;
        let verified = match saved {
            Some(pin) => {
                let mut log =
                    crate::ReturningLog::from_genesis(scope, genesis_key, pin, genesis, *record)?;
                if let Some(entry) = &self.publication {
                    log.replay_publication(entry)?;
                }
                log.finish()?
            }
            None => {
                let mut log =
                    crate::VerifiedLog::from_genesis(scope, genesis_key, genesis, *record)?;
                if let Some(entry) = &self.publication {
                    log.replay_publication(entry)?;
                }
                log
            }
        };
        Ok(verified)
    }

    fn count(&self) -> u64 {
        u64::from(self.genesis.is_some()) + u64::from(self.publication.is_some())
    }

    fn check(&self, request: ProvisionalLogRequest) -> Result<(), Error> {
        if self.count() > u64::from(request.limit()) {
            return Err(Error::InvalidRecord);
        }
        let scope = request.scope();
        let anchor = match (request.anchor(), &self.genesis) {
            (Some(anchor), None) => anchor,
            (None, Some((entry, record))) => match entry.body().transition {
                Transition::Genesis {
                    record_hash,
                    restart: None,
                    ..
                } if record_hash == record.hash(&scope) => entry.hash(&scope),
                _ => return Err(Error::InvalidRecord),
            },
            _ => return Err(Error::InvalidRecord),
        };
        if let Some(entry) = &self.publication {
            if !matches!(entry.body().transition,
                Transition::Publication { counter, previous, .. }
                    if counter == NonZeroU64::MIN && previous == anchor)
                || entry.hash(&scope) != self.tip
            {
                return Err(Error::InvalidRecord);
            }
        } else if self.tip != anchor && !(self.genesis.is_some() && request.limit() == 1) {
            return Err(Error::InvalidRecord);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
