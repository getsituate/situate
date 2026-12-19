use std::time::{Duration, Instant};

use ring::signature::{Ed25519KeyPair, KeyPair as _};

use crate::{
    DeviceRecord, Error, GenesisAttachment, Id, RecoveryChallenge, RecoveryKey, Scope, UuidV4,
    VerifiedLog, pairing_envelope::hpke_public_bytes,
};

use super::open_with_signer;

const CHALLENGE_LIFETIME: Duration = Duration::from_secs(300);

/// A recipient record derived from the device's own signing and HPKE keys.
pub struct LocalRecoveryRecipient(DeviceRecord);

impl LocalRecoveryRecipient {
    pub fn from_local_keys(
        device: UuidV4,
        signing: &Ed25519KeyPair,
        hpke_secret: &[u8; 32],
    ) -> Result<Self, Error> {
        Ok(Self(DeviceRecord {
            device,
            signing_key: signing
                .public_key()
                .as_ref()
                .try_into()
                .map_err(|_| Error::InvalidPublicKey)?,
            hpke_key: hpke_public_bytes(hpke_secret)?,
        }))
    }

    pub fn record(&self) -> DeviceRecord {
        self.0
    }
}

/// An untrusted challenge associated with its original route and local receipt
/// time. It does not represent a service grant or reserve an admission.
pub struct ReceivedRecoveryChallenge {
    scope: Scope,
    challenge: RecoveryChallenge,
    received_at: Instant,
}

impl ReceivedRecoveryChallenge {
    /// Capture the chosen scope and local monotonic time on initial receipt;
    /// do not restart the deadline when replaying or retrying the challenge.
    pub fn new(scope: Scope, challenge: RecoveryChallenge, received_at: Instant) -> Self {
        Self {
            scope,
            challenge,
            received_at,
        }
    }

    /// Signs only against the verified published tip. For a returning device,
    /// supply the log produced by `ReturningLog::finish` with the saved pin.
    /// `own_device` is derived from local device keys. Sample `now` on the same monotonic clock before
    /// calling. The service still checks its own expiry, session and eligibility.
    pub fn sign_proof(
        &self,
        log: &VerifiedLog,
        own_device: &LocalRecoveryRecipient,
        key: &RecoveryKey,
        attachment: GenesisAttachment<'_>,
        operation: &Id,
        now: Instant,
    ) -> Result<[u8; 64], RecoveryProofError> {
        if !now
            .checked_duration_since(self.received_at)
            .is_some_and(|age| age < CHALLENGE_LIFETIME)
        {
            return Err(RecoveryProofError::Expired);
        }
        if &self.scope != log.scope() {
            return Err(Error::Authentication.into());
        }
        self.challenge.check_predecessor(log, &own_device.0)?;
        if &attachment.record != log.record() {
            return Err(Error::InvalidRecord.into());
        }
        let (opened, signer) = open_with_signer(&self.scope, key, attachment)?;
        if opened.genesis_signing_key != log.creator().signing_key {
            return Err(Error::InvalidRecord.into());
        }
        drop(opened);
        let message = self.challenge.proof_message(&self.scope, operation);
        signer
            .sign(&message)
            .as_ref()
            .try_into()
            .map_err(|_| Error::InvalidSignature.into())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryProofError {
    Expired,
    Protocol(Error),
}

impl From<Error> for RecoveryProofError {
    fn from(error: Error) -> Self {
        Self::Protocol(error)
    }
}

impl std::fmt::Display for RecoveryProofError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Expired => f.write_str("local recovery challenge deadline expired"),
            Self::Protocol(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for RecoveryProofError {}
