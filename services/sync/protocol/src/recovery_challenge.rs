use std::num::NonZeroU64;

use crate::cbor::{self, Decoder};
use crate::{DeviceRecord, Digest, Error, Id, Scope};

// Array head, three 32-byte strings, three u64 values, and a device record.
const MAX_CHALLENGE_BYTES: usize = 1 + 3 * 34 + 3 * 9 + (1 + 17 + 2 * 34);

/// The public v1 challenge fields. Decoding does not authenticate the challenge
/// or establish that the service will accept a proof.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryChallenge {
    pub id: Id,
    pub expires: u64,
    pub pin: Digest,
    pub epoch: NonZeroU64,
    pub generation: NonZeroU64,
    pub record_hash: Digest,
    pub recipient: DeviceRecord,
}

impl RecoveryChallenge {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_CHALLENGE_BYTES {
            return Err(Error::InvalidLength);
        }
        let mut input = Decoder(bytes);
        input.array(7)?;
        let challenge = Self {
            id: input.bytes_fixed()?,
            expires: input.uint()?,
            pin: input.bytes_fixed()?,
            epoch: NonZeroU64::new(input.uint()?).ok_or(Error::InvalidRecord)?,
            generation: NonZeroU64::new(input.uint()?).ok_or(Error::InvalidRecord)?,
            record_hash: input.bytes_fixed()?,
            recipient: DeviceRecord::read(&mut input)?,
        };
        input.finish()?;
        Ok(challenge)
    }

    pub fn proof_message(&self, scope: &Scope, operation: &Id) -> Vec<u8> {
        let mut out = cbor::binding(17, scope);
        cbor::array(&mut out, 2);
        cbor::bytes(&mut out, operation);
        self.write(&mut out);
        out
    }

    /// Verify the signed proof against the exact authenticated predecessor.
    /// A service must separately check the saved challenge, caller, lifetime and non-reuse.
    #[cfg(feature = "verify")]
    pub fn verify_proof(
        &self,
        log: &crate::VerifiedLog,
        recipient: &DeviceRecord,
        operation: &Id,
        signature: &[u8; 64],
    ) -> Result<(), Error> {
        self.check_predecessor(log, recipient)?;
        crate::verify::verify_signature(
            &log.record().recovery_key,
            &self.proof_message(log.scope(), operation),
            signature,
        )
    }

    #[cfg(feature = "verify")]
    pub(crate) fn check_predecessor(
        &self,
        log: &crate::VerifiedLog,
        recipient: &DeviceRecord,
    ) -> Result<(), Error> {
        if log.head().is_none() {
            return Err(Error::InvalidPredecessor);
        }
        if self.pin != log.tip().1 {
            return Err(Error::PinMismatch);
        }
        let record = log.record();
        if self.epoch != record.epoch
            || self.generation != record.generation
            || self.record_hash != record.hash(log.scope())
        {
            return Err(Error::InvalidRecord);
        }
        let creator = log.creator();
        if &self.recipient != recipient
            || recipient.device == creator.device
            || recipient.signing_key == creator.signing_key
            || recipient.hpke_key == creator.hpke_key
        {
            return Err(Error::InvalidSigner);
        }
        crate::verify::check_ed25519_key(recipient.signing_key)?;
        crate::verify::check_x25519_encoding(recipient.hpke_key)
    }

    fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 7);
        cbor::bytes(out, &self.id);
        cbor::uint(out, self.expires);
        cbor::bytes(out, &self.pin);
        cbor::uint(out, self.epoch.get());
        cbor::uint(out, self.generation.get());
        cbor::bytes(out, &self.record_hash);
        self.recipient.write(out);
    }
}
