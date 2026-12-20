use crate::cbor::{self, Decoder};
use crate::genesis_wire::READ_LOG_PAGE;
use crate::{
    DeviceRecord, Digest, Error, GenesisAttachment, Id, RECOVERY_CIPHERTEXT_BYTES,
    RecoveryChallenge, RecoveryRecord, Scope, SignedEntry, Transition,
};

const OPEN_RECOVERY: u64 = 49;
const RECOVERY_PURPOSE: u64 = 1;
pub const MAX_RECOVERY_OPENING_BYTES: usize = 1024;
pub const MAX_RECOVERY_LOG_BYTES: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OpenRecoveryRequest {
    pub scope: Scope,
    pub recipient: DeviceRecord,
}

impl OpenRecoveryRequest {
    pub fn encode(self) -> Vec<u8> {
        let mut out = cbor::record_envelope(self.scope, OPEN_RECOVERY);
        cbor::array(&mut out, 1);
        self.recipient.write(&mut out);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let (scope, action) = cbor::read_record_envelope(&mut input)?;
        if action != OPEN_RECOVERY {
            return Err(Error::InvalidCbor);
        }
        input.array(1)?;
        let recipient = DeviceRecord::read(&mut input)?;
        input.finish()?;
        Ok(Self { scope, recipient })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryOpening<'a> {
    pub challenge: RecoveryChallenge,
    pub attachment: GenesisAttachment<'a>,
}

impl<'a> RecoveryOpening<'a> {
    pub fn encode(self, request: OpenRecoveryRequest) -> Result<Vec<u8>, Error> {
        self.check(request)?;
        let mut out = cbor::record_envelope(request.scope, OPEN_RECOVERY);
        cbor::array(&mut out, 3);
        self.challenge.write(&mut out);
        out.extend(self.attachment.record.encode());
        cbor::bytes(&mut out, self.attachment.ciphertext);
        Ok(out)
    }

    pub fn decode(request: OpenRecoveryRequest, bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_RECOVERY_OPENING_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        if cbor::read_record_envelope(&mut input)? != (request.scope, OPEN_RECOVERY) {
            return Err(Error::InvalidCbor);
        }
        input.array(3)?;
        let challenge = RecoveryChallenge::read(&mut input)?;
        let record = RecoveryRecord::read(&mut input)?;
        let ciphertext = input.bytes(RECOVERY_CIPHERTEXT_BYTES, RECOVERY_CIPHERTEXT_BYTES)?;
        input.finish()?;
        let opening = Self {
            challenge,
            attachment: GenesisAttachment {
                record,
                ciphertext: ciphertext.try_into().map_err(|_| Error::InvalidLength)?,
            },
        };
        opening.check(request)?;
        Ok(opening)
    }

    fn check(&self, request: OpenRecoveryRequest) -> Result<(), Error> {
        let record = self.attachment.record;
        if request.recipient != self.challenge.recipient
            || self.challenge.epoch != record.epoch
            || self.challenge.generation != record.generation
            || self.challenge.record_hash != record.hash(&request.scope)
        {
            return Err(Error::InvalidRecord);
        }
        self.attachment.verify_ciphertext(&request.scope)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryLogRequest {
    scope: Scope,
    anchor: Option<Digest>,
    limit: u8,
    challenge: Option<Id>,
}

impl RecoveryLogRequest {
    pub fn new(
        scope: Scope,
        anchor: Option<Digest>,
        limit: u8,
        challenge: Option<Id>,
    ) -> Result<Self, Error> {
        if !(1..=128).contains(&limit) {
            return Err(Error::InvalidRecord);
        }
        Ok(Self {
            scope,
            anchor,
            limit,
            challenge,
        })
    }

    pub fn scope(self) -> Scope {
        self.scope
    }
    pub fn anchor(self) -> Option<Digest> {
        self.anchor
    }
    pub fn limit(self) -> u8 {
        self.limit
    }
    pub fn challenge(self) -> Option<Id> {
        self.challenge
    }

    pub fn encode(self) -> Vec<u8> {
        let mut out = cbor::record_envelope(self.scope, READ_LOG_PAGE);
        cbor::array(&mut out, if self.challenge.is_some() { 4 } else { 2 });
        if let Some(anchor) = self.anchor {
            cbor::bytes(&mut out, &anchor);
        } else {
            cbor::null(&mut out);
        }
        cbor::uint(&mut out, self.limit.into());
        if let Some(challenge) = self.challenge {
            cbor::uint(&mut out, RECOVERY_PURPOSE);
            cbor::bytes(&mut out, &challenge);
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let (scope, action) = cbor::read_record_envelope(&mut input)?;
        if action != READ_LOG_PAGE {
            return Err(Error::InvalidCbor);
        }
        let length = input.array_len()?;
        let anchor = if input.consume_null() {
            None
        } else {
            Some(input.bytes_fixed()?)
        };
        let limit = u8::try_from(input.uint()?).map_err(|_| Error::InvalidCbor)?;
        let challenge = match length {
            2 => None,
            4 if input.uint()? == RECOVERY_PURPOSE => Some(input.bytes_fixed()?),
            _ => return Err(Error::InvalidCbor),
        };
        input.finish()?;
        Self::new(scope, anchor, limit, challenge)
    }
}

/// Canonical signed log records. The recipient still verifies signatures and any durable pin.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryLogPage {
    pub tip: Digest,
    pub entries: Vec<(SignedEntry, Option<RecoveryRecord>)>,
}

impl RecoveryLogPage {
    pub fn encode(&self, request: RecoveryLogRequest) -> Result<Vec<u8>, Error> {
        self.check(request)?;
        let mut out = cbor::record_envelope(request.scope, READ_LOG_PAGE);
        cbor::array(&mut out, 2);
        cbor::bytes(&mut out, &self.tip);
        cbor::array(&mut out, self.entries.len() as u64);
        for (entry, record) in &self.entries {
            cbor::array(&mut out, 2);
            out.extend(entry.encode());
            if let Some(record) = record {
                out.extend(record.encode());
            } else {
                cbor::null(&mut out);
            }
            if out.len() > MAX_RECOVERY_LOG_BYTES {
                return Err(Error::InvalidLength);
            }
        }
        Ok(out)
    }

    /// Candidate reads require the exact tip advertised by their original challenge.
    pub fn decode(
        request: RecoveryLogRequest,
        bytes: &[u8],
        challenge_tip: Option<Digest>,
    ) -> Result<Self, Error> {
        if request.challenge.is_some() != challenge_tip.is_some() {
            return Err(Error::InvalidRecord);
        }
        Self::decode_at_tip(request, bytes, challenge_tip)
    }

    pub(crate) fn decode_at_tip(
        request: RecoveryLogRequest,
        bytes: &[u8],
        expected_tip: Option<Digest>,
    ) -> Result<Self, Error> {
        if bytes.len() > MAX_RECOVERY_LOG_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        if cbor::read_record_envelope(&mut input)? != (request.scope, READ_LOG_PAGE) {
            return Err(Error::InvalidCbor);
        }
        input.array(2)?;
        let tip = input.bytes_fixed()?;
        if expected_tip.is_some_and(|expected| expected != tip) {
            return Err(Error::PinMismatch);
        }
        let count = input.array_len()?;
        if count > request.limit.into() {
            return Err(Error::InvalidLength);
        }
        let mut entries = Vec::with_capacity(count as usize);
        for _ in 0..count {
            input.array(2)?;
            let entry = SignedEntry::read(&mut input, None)?;
            let record = if input.consume_null() {
                None
            } else {
                Some(RecoveryRecord::read(&mut input)?)
            };
            entries.push((entry, record));
        }
        input.finish()?;
        let page = Self { tip, entries };
        page.check(request)?;
        Ok(page)
    }

    /// Verify a complete genesis-to-tip chain. A saved pin must be supplied by a returning device;
    /// the advertised tip alone is not proof of freshness.
    #[cfg(feature = "verify")]
    pub fn verify_complete(
        &self,
        scope: Scope,
        genesis_key: [u8; 32],
        saved: Option<crate::LogPin>,
    ) -> Result<crate::VerifiedLog, Error> {
        self.check(RecoveryLogRequest::new(scope, None, 128, None)?)?;
        let ((genesis, descriptor), following) = self
            .entries
            .split_first()
            .ok_or(Error::InvalidPredecessor)?;
        let descriptor = descriptor.ok_or(Error::InvalidRecord)?;
        let log = match saved {
            Some(pin) => {
                let mut log = crate::ReturningLog::from_genesis(
                    scope,
                    genesis_key,
                    pin,
                    genesis,
                    descriptor,
                )?;
                for (entry, descriptor) in following {
                    log.replay_item(entry, *descriptor)?;
                }
                log.finish()?
            }
            None => {
                let mut log =
                    crate::VerifiedLog::from_genesis(scope, genesis_key, genesis, descriptor)?;
                for (entry, descriptor) in following {
                    log.replay_item(entry, *descriptor)?;
                }
                log
            }
        };
        if log.tip().1 != self.tip {
            return Err(Error::PinNotReached);
        }
        Ok(log)
    }

    fn check(&self, request: RecoveryLogRequest) -> Result<(), Error> {
        if self.entries.len() > usize::from(request.limit) {
            return Err(Error::InvalidLength);
        }
        if self.entries.is_empty() {
            return if request.anchor == Some(self.tip) {
                Ok(())
            } else {
                Err(Error::InvalidPredecessor)
            };
        }
        let mut previous = request.anchor;
        let mut counter: Option<u64> = None;
        for (index, (entry, record)) in self.entries.iter().enumerate() {
            let body = entry.body();
            let hash = entry.hash(&request.scope);
            if body.previous() != previous
                || counter.is_some_and(|counter| counter.checked_add(1) != Some(body.counter()))
                || (index + 1 != self.entries.len() && hash == self.tip)
                || previous == Some(self.tip)
            {
                return Err(Error::InvalidPredecessor);
            }
            match (&body.transition, record) {
                (
                    Transition::Genesis { record_hash, .. }
                    | Transition::RecoveryReplacement { record_hash, .. },
                    Some(record),
                ) if *record_hash == record.hash(&request.scope) => {}
                (Transition::Genesis { .. } | Transition::RecoveryReplacement { .. }, _)
                | (_, Some(_)) => return Err(Error::InvalidRecord),
                (_, None) => (),
            }
            previous = Some(hash);
            counter = Some(body.counter());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
