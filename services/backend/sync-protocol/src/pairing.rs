use std::num::NonZeroU64;

use sha2::{Digest as _, Sha256};

use crate::cbor::{self, Decoder};
use crate::{DeviceRecord, Digest, Error, Id, Scope, UuidV4};

pub const PAIRING_LIFETIME_SECONDS: u64 = 600;

/// The v1 pairing context `I`. Scope is bound separately by each hash domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PairingContext {
    pub attempt: Id,
    pub expires: u64,
    pub pin: Digest,
    pub epoch: NonZeroU64,
    pub recovery_generation: NonZeroU64,
    pub approver: DeviceRecord,
    pub recipient: DeviceRecord,
}

impl PairingContext {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    /// Checks the wire shape, not public-key validity, roster membership or freshness.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let context = Self::read(&mut input)?;
        input.finish()?;
        Ok(context)
    }

    pub(crate) fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(7)?;
        Ok(Self {
            attempt: input.bytes_fixed()?,
            expires: input.uint()?,
            pin: input.bytes_fixed()?,
            epoch: NonZeroU64::new(input.uint()?).ok_or(Error::InvalidCbor)?,
            recovery_generation: NonZeroU64::new(input.uint()?).ok_or(Error::InvalidCbor)?,
            approver: DeviceRecord::read(input)?,
            recipient: DeviceRecord::read(input)?,
        })
    }

    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 7);
        cbor::bytes(out, &self.attempt);
        cbor::uint(out, self.expires);
        cbor::bytes(out, &self.pin);
        cbor::uint(out, self.epoch.get());
        cbor::uint(out, self.recovery_generation.get());
        self.approver.write(out);
        self.recipient.write(out);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum PairingRole {
    Approver = 0,
    Recipient = 1,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PairingView {
    pub scope: Scope,
    pub context: PairingContext,
}

impl PairingView {
    /// Use a fresh OS-random salt for each attempt. Keep it private until both
    /// commitments are fixed and `record_opening` accepts the local opening.
    pub fn salt_commitment(&self, role: PairingRole, salt: &[u8; 32]) -> Digest {
        let mut out = cbor::binding(3, &self.scope);
        cbor::array(&mut out, 3);
        self.context.write(&mut out);
        cbor::uint(&mut out, role as u64);
        cbor::bytes_head(&mut out, salt.len());
        Sha256::new()
            .chain_update(out)
            .chain_update(salt)
            .finalize()
            .into()
    }
}

#[derive(Default)]
struct Phases {
    commitments: [Option<Digest>; 2],
    openings: [Option<[u8; 32]>; 2],
}

/// Tracks one in-memory attempt. Before committing, the caller must check the
/// view against locally trusted scope, keys and pinned state. The caller also
/// enforces expiry, cancellation and non-reuse across interactions, and gets
/// independent user confirmation on each device.
///
/// Exact phase retries are harmless. Any rejected phase stops the transcript,
/// including a conflict received after both openings. Discard comparison
/// evidence if the transcript stops or the attempt is no longer live.
pub struct PairingTranscript {
    view: PairingView,
    phases: Option<Phases>,
}

impl PairingTranscript {
    pub fn new(view: PairingView) -> Result<Self, Error> {
        let PairingContext {
            approver,
            recipient,
            ..
        } = view.context;
        if approver.device == recipient.device
            || approver.signing_key == recipient.signing_key
            || approver.hpke_key == recipient.hpke_key
        {
            return Err(Error::PairingRoleMismatch);
        }
        Ok(Self {
            view,
            phases: Some(Phases::default()),
        })
    }

    /// Supply the phase's observed view and sender, not values rewritten to
    /// match the expected role. This checks identity equality, not authentication.
    pub fn record_commitment(
        &mut self,
        view: &PairingView,
        role: PairingRole,
        sender: UuidV4,
        commitment: Digest,
    ) -> Result<(), Error> {
        self.update(view, role, sender, |phases| {
            record_value(&mut phases.commitments[role as usize], commitment)
        })
    }

    /// Apply the same view and sender checks as for a commitment. For a local
    /// opening, call this before disclosing the salt.
    pub fn record_opening(
        &mut self,
        view: &PairingView,
        role: PairingRole,
        sender: UuidV4,
        salt: [u8; 32],
    ) -> Result<(), Error> {
        self.update(view, role, sender, |phases| {
            let [Some(approver), Some(recipient)] = phases.commitments else {
                return Err(Error::PairingPhaseOutOfOrder);
            };
            record_value(&mut phases.openings[role as usize], salt)?;
            if [approver, recipient][role as usize] != view.salt_commitment(role, &salt) {
                return Err(Error::PairingOpeningMismatch);
            }
            Ok(())
        })
    }

    fn update(
        &mut self,
        view: &PairingView,
        role: PairingRole,
        sender: UuidV4,
        apply: impl FnOnce(&mut Phases) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut phases = self.phases.take().ok_or(Error::PairingStopped)?;
        if *view != self.view {
            return Err(Error::PairingViewMismatch);
        }
        let expected = match role {
            PairingRole::Approver => self.view.context.approver.device,
            PairingRole::Recipient => self.view.context.recipient.device,
        };
        if sender != expected {
            return Err(Error::PairingRoleMismatch);
        }
        apply(&mut phases)?;
        self.phases = Some(phases);
        Ok(())
    }

    pub fn comparison(&self) -> Option<PairingComparison<'_>> {
        let phases = self.phases.as_ref()?;
        let [Some(salt_a), Some(salt_b)] = phases.openings else {
            return None;
        };
        let mut out = cbor::binding(4, &self.view.scope);
        cbor::array(&mut out, 5);
        self.view.context.write(&mut out);
        for value in [
            phases.commitments[0]?,
            phases.commitments[1]?,
            salt_a,
            salt_b,
        ] {
            cbor::bytes(&mut out, &value);
        }
        Some(PairingComparison {
            view: &self.view,
            transcript_hash: Sha256::digest(out).into(),
        })
    }
}

fn record_value(slot: &mut Option<[u8; 32]>, value: [u8; 32]) -> Result<(), Error> {
    if slot.is_some_and(|prior| prior != value) {
        return Err(Error::PairingPhaseConflict);
    }
    *slot = Some(value);
    Ok(())
}

/// Evidence of two matching openings for this exact view. It is not user
/// confirmation, evidence of an unexpired attempt, or an authorization grant.
pub struct PairingComparison<'a> {
    view: &'a PairingView,
    transcript_hash: Digest,
}

impl PairingComparison<'_> {
    pub fn view(&self) -> &PairingView {
        self.view
    }

    pub fn transcript_hash(&self) -> Digest {
        self.transcript_hash
    }

    /// Display only for comparison with the other device over a trusted channel.
    /// The code is not secret and can also be computed by the relay.
    pub fn code(&self) -> String {
        let mut out = cbor::binding(5, &self.view.scope);
        cbor::bytes(&mut out, &self.transcript_hash);
        let hash = Sha256::digest(out);
        format!(
            "{:02X}{:02X}-{:02X}{:02X}",
            hash[0], hash[1], hash[2], hash[3]
        )
    }
}
