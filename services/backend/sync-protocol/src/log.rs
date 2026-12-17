use std::num::NonZeroU64;

use sha2::{Digest as _, Sha256};

use crate::cbor::{self, Decoder};
use crate::{Digest, Error, Id, RecoveryChallenge, Scope, UnitRef, UuidV4};

pub const MAX_LOG_ITEM_BYTES: usize = 8 * 1024 * 1024;
/// Pilot limit, matching service publication admission. The manifest is separate.
pub const MAX_PAYLOAD_REFS: usize = 256;
// E([W_e,G]) is one array byte and two 34-byte strings, plus the AEAD tag.
pub const RECOVERY_CIPHERTEXT_BYTES: usize = 69 + crate::unit::TAG_BYTES;
const MIN_UNIT_REF_BYTES: usize = 71;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeviceRecord {
    pub device: UuidV4,
    pub signing_key: [u8; 32],
    pub hpke_key: [u8; 32],
}

impl DeviceRecord {
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 3);
        cbor::bytes(out, self.device.as_bytes());
        cbor::bytes(out, &self.signing_key);
        cbor::bytes(out, &self.hpke_key);
    }

    pub(crate) fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(3)?;
        Ok(Self {
            device: UuidV4::from_bytes(input.bytes_fixed()?)?,
            signing_key: input.bytes_fixed()?,
            hpke_key: input.bytes_fixed()?,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RestartBinding {
    pub old_copy: UuidV4,
    pub old_tip: Digest,
    pub cutover_operation: Id,
}

impl RestartBinding {
    fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 3);
        cbor::bytes(out, self.old_copy.as_bytes());
        cbor::bytes(out, &self.old_tip);
        cbor::bytes(out, &self.cutover_operation);
    }

    fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(3)?;
        Ok(Self {
            old_copy: UuidV4::from_bytes(input.bytes_fixed()?)?,
            old_tip: input.bytes_fixed()?,
            cutover_operation: input.bytes_fixed()?,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct GitRange {
    base: Option<[u8; 20]>,
    target: [u8; 20],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Head {
    revision: Id,
    manifest: UnitRef,
    payload: Vec<UnitRef>,
    git: Option<GitRange>,
}

impl Head {
    pub fn new(revision: Id, manifest: UnitRef, payload: Vec<UnitRef>) -> Result<Self, Error> {
        if payload.len() > MAX_PAYLOAD_REFS {
            return Err(Error::TooManyPayloadRefs);
        }
        if payload.windows(2).any(|pair| pair[0].id >= pair[1].id)
            || payload
                .binary_search_by_key(&manifest.id, |unit| unit.id)
                .is_ok()
        {
            return Err(Error::InvalidHead);
        }
        Ok(Self {
            revision,
            manifest,
            payload,
            git: None,
        })
    }

    pub fn with_git_range(
        mut self,
        base: Option<[u8; 20]>,
        target: [u8; 20],
    ) -> Result<Self, Error> {
        if base == Some([0; 20]) || target == [0; 20] {
            return Err(Error::InvalidHead);
        }
        self.git = Some(GitRange { base, target });
        Ok(self)
    }

    pub fn git_target(&self) -> Option<[u8; 20]> {
        self.git.map(|range| range.target)
    }

    pub fn git_base(&self) -> Option<[u8; 20]> {
        self.git.and_then(|range| range.base)
    }

    pub fn revision(&self) -> Id {
        self.revision
    }

    pub fn manifest(&self) -> &UnitRef {
        &self.manifest
    }

    pub fn payload(&self) -> &[UnitRef] {
        &self.payload
    }

    fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, if self.git.is_some() { 5 } else { 3 });
        cbor::bytes(out, &self.revision);
        self.manifest.write(out);
        cbor::array(out, self.payload.len() as u64);
        for unit in &self.payload {
            unit.write(out);
        }
        if let Some(range) = self.git {
            match range.base {
                Some(base) => cbor::bytes(out, &base),
                None => cbor::null(out),
            }
            cbor::bytes(out, &range.target);
        }
    }

    fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        let fields = input.array_len()?;
        if !matches!(fields, 3 | 5) {
            return Err(Error::InvalidCbor);
        }
        let revision = input.bytes_fixed()?;
        let manifest = UnitRef::read(input)?;
        let count = input.array_len()?;
        if count > MAX_PAYLOAD_REFS as u64 {
            return Err(Error::TooManyPayloadRefs);
        }
        if count > (input.0.len() / MIN_UNIT_REF_BYTES) as u64 {
            return Err(Error::InvalidCbor);
        }
        let payload = (0..count)
            .map(|_| UnitRef::read(input))
            .collect::<Result<Vec<_>, _>>()?;
        let head = Self::new(revision, manifest, payload)?;
        if fields == 3 {
            return Ok(head);
        }
        let base = if input.consume_null() {
            None
        } else {
            Some(input.bytes_fixed()?)
        };
        head.with_git_range(base, input.bytes_fixed()?)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryRecord {
    pub epoch: NonZeroU64,
    pub generation: NonZeroU64,
    pub id: Id,
    pub recovery_key: [u8; 32],
    pub ciphertext_hash: Digest,
}

impl RecoveryRecord {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let record = Self::read(&mut input)?;
        input.finish()?;
        Ok(record)
    }

    pub fn hash(&self, scope: &Scope) -> Digest {
        let mut out = cbor::binding(16, scope);
        self.write(&mut out);
        Sha256::digest(out).into()
    }

    pub fn ciphertext_hash(scope: &Scope, ciphertext: &[u8; RECOVERY_CIPHERTEXT_BYTES]) -> Digest {
        let mut out = cbor::binding(24, scope);
        cbor::bytes(&mut out, ciphertext);
        Sha256::digest(out).into()
    }

    fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 2);
        cbor::array(out, 4);
        cbor::uint(out, self.epoch.get());
        cbor::uint(out, self.generation.get());
        cbor::bytes(out, &self.id);
        cbor::bytes(out, &self.recovery_key);
        cbor::bytes(out, &self.ciphertext_hash);
    }

    pub(crate) fn read(input: &mut Decoder<'_>) -> Result<Self, Error> {
        input.array(2)?;
        input.array(4)?;
        Ok(Self {
            epoch: NonZeroU64::new(input.uint()?).ok_or(Error::InvalidRecord)?,
            generation: NonZeroU64::new(input.uint()?).ok_or(Error::InvalidRecord)?,
            id: input.bytes_fixed()?,
            recovery_key: input.bytes_fixed()?,
            ciphertext_hash: input.bytes_fixed()?,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryAttachment<'a> {
    pub record: RecoveryRecord,
    pub ciphertext: &'a [u8; RECOVERY_CIPHERTEXT_BYTES],
}

pub type GenesisAttachment<'a> = RecoveryAttachment<'a>;

impl<'a> RecoveryAttachment<'a> {
    /// Checks the attachment digest, not the AEAD tag or the signed record hash.
    pub fn verify_ciphertext(&self, scope: &Scope) -> Result<(), Error> {
        if RecoveryRecord::ciphertext_hash(scope, self.ciphertext) != self.record.ciphertext_hash {
            return Err(Error::InvalidRecord);
        }
        Ok(())
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        cbor::array(&mut out, 2);
        self.record.write(&mut out);
        cbor::bytes(&mut out, self.ciphertext);
        out
    }

    pub fn decode(bytes: &'a [u8]) -> Result<Self, Error> {
        let mut input = Decoder(bytes);
        let attachment = Self::read(&mut input)?;
        input.finish()?;
        Ok(attachment)
    }

    pub(crate) fn read(input: &mut Decoder<'a>) -> Result<Self, Error> {
        input.array(2)?;
        let record = RecoveryRecord::read(input)?;
        let ciphertext = input.bytes(RECOVERY_CIPHERTEXT_BYTES, RECOVERY_CIPHERTEXT_BYTES)?;
        Ok(Self {
            record,
            ciphertext: ciphertext.try_into().map_err(|_| Error::InvalidRecord)?,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Transition {
    Genesis {
        creator: DeviceRecord,
        record_hash: Digest,
        restart: Option<RestartBinding>,
    },
    PairingAdmission {
        counter: NonZeroU64,
        previous: Digest,
        approval: Box<crate::PairingApproval>,
        proof: crate::PairingProof,
    },
    RecoveryAdmission {
        counter: NonZeroU64,
        previous: Digest,
        challenge: RecoveryChallenge,
        proof: [u8; 64],
        recipient: DeviceRecord,
    },
    RecoveryReplacement {
        counter: NonZeroU64,
        previous: Digest,
        record_hash: Digest,
    },
    Publication {
        counter: NonZeroU64,
        previous: Digest,
        head: Head,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EntryBody {
    pub actor: UuidV4,
    pub operation: Id,
    pub transition: Transition,
}

impl EntryBody {
    pub fn counter(&self) -> u64 {
        match &self.transition {
            Transition::Genesis { .. } => 0,
            Transition::Publication { counter, .. }
            | Transition::PairingAdmission { counter, .. }
            | Transition::RecoveryAdmission { counter, .. }
            | Transition::RecoveryReplacement { counter, .. } => counter.get(),
        }
    }

    pub fn previous(&self) -> Option<Digest> {
        match &self.transition {
            Transition::Genesis { .. } => None,
            Transition::Publication { previous, .. }
            | Transition::PairingAdmission { previous, .. }
            | Transition::RecoveryAdmission { previous, .. }
            | Transition::RecoveryReplacement { previous, .. } => Some(*previous),
        }
    }

    pub fn signing_bytes(&self, scope: &Scope) -> Vec<u8> {
        let mut out = cbor::binding(1, scope);
        self.write(&mut out);
        out
    }

    #[cfg(feature = "client")]
    pub fn sign(
        self,
        scope: &Scope,
        key: &ring::signature::Ed25519KeyPair,
    ) -> Result<SignedEntry, Error> {
        let sig = key.sign(&self.signing_bytes(scope));
        SignedEntry::from_parts(
            self,
            sig.as_ref()
                .try_into()
                .map_err(|_| Error::InvalidSignature)?,
        )
    }

    fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 6);
        cbor::uint(out, self.counter());
        match self.previous() {
            Some(previous) => cbor::bytes(out, &previous),
            None => cbor::null(out),
        }
        cbor::bytes(out, self.actor.as_bytes());
        cbor::bytes(out, &self.operation);
        match &self.transition {
            Transition::Genesis {
                creator,
                record_hash,
                restart,
            } => {
                cbor::uint(out, 0);
                cbor::array(out, 3);
                creator.write(out);
                cbor::bytes(out, record_hash);
                match restart {
                    Some(binding) => binding.write(out),
                    None => cbor::null(out),
                }
            }
            Transition::PairingAdmission {
                approval, proof, ..
            } => {
                cbor::uint(out, 1);
                cbor::array(out, 2);
                approval.write(out);
                proof.write(out);
            }
            Transition::RecoveryAdmission {
                challenge,
                proof,
                recipient,
                ..
            } => {
                cbor::uint(out, 2);
                cbor::array(out, 3);
                challenge.write(out);
                cbor::bytes(out, proof);
                recipient.write(out);
            }
            Transition::RecoveryReplacement { record_hash, .. } => {
                cbor::uint(out, 3);
                cbor::array(out, 1);
                cbor::bytes(out, record_hash);
            }
            Transition::Publication { head, .. } => {
                cbor::uint(out, 4);
                cbor::array(out, 1);
                head.write(out);
            }
        }
    }

    fn read_kind(input: &mut Decoder<'_>, expected_kind: Option<u64>) -> Result<Self, Error> {
        input.array(6)?;
        let counter = NonZeroU64::new(input.uint()?);
        let previous = if input.consume_null() {
            None
        } else {
            Some(input.bytes_fixed()?)
        };
        let actor = UuidV4::from_bytes(input.bytes_fixed()?)?;
        let operation = input.bytes_fixed()?;
        let kind = input.uint()?;
        if expected_kind.is_some_and(|expected| expected != kind) {
            return Err(Error::UnsupportedEntryKind);
        }
        let transition = match (kind, counter, previous) {
            (0, None, None) => {
                input.array(3)?;
                let creator = DeviceRecord::read(input)?;
                let record_hash = input.bytes_fixed()?;
                let restart = if input.consume_null() {
                    None
                } else {
                    Some(RestartBinding::read(input)?)
                };
                Transition::Genesis {
                    creator,
                    record_hash,
                    restart,
                }
            }
            (1, Some(counter), Some(previous)) => {
                input.array(2)?;
                Transition::PairingAdmission {
                    counter,
                    previous,
                    approval: Box::new(crate::PairingApproval::read(input)?),
                    proof: crate::PairingProof::read(input)?,
                }
            }
            (2, Some(counter), Some(previous)) => {
                input.array(3)?;
                Transition::RecoveryAdmission {
                    counter,
                    previous,
                    challenge: RecoveryChallenge::read(input)?,
                    proof: input.bytes_fixed()?,
                    recipient: DeviceRecord::read(input)?,
                }
            }
            (3, Some(counter), Some(previous)) => {
                input.array(1)?;
                Transition::RecoveryReplacement {
                    counter,
                    previous,
                    record_hash: input.bytes_fixed()?,
                }
            }
            (4, Some(counter), Some(previous)) => {
                input.array(1)?;
                Transition::Publication {
                    counter,
                    previous,
                    head: Head::read(input)?,
                }
            }
            (0..=4, _, _) => return Err(Error::InvalidPredecessor),
            _ => return Err(Error::UnsupportedEntryKind),
        };
        Ok(Self {
            actor,
            operation,
            transition,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SignedEntry {
    body: EntryBody,
    signature: [u8; 64],
}

impl SignedEntry {
    pub fn from_parts(body: EntryBody, signature: [u8; 64]) -> Result<Self, Error> {
        let entry = Self { body, signature };
        entry.check_size(entry.encode().len())?;
        Ok(entry)
    }

    pub fn body(&self) -> &EntryBody {
        &self.body
    }

    pub fn signature(&self) -> &[u8; 64] {
        &self.signature
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write(&mut out);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_LOG_ITEM_BYTES {
            return Err(Error::LogItemTooLarge);
        }
        let mut input = Decoder(bytes);
        let entry = Self::read(&mut input, None)?;
        input.finish()?;
        Ok(entry)
    }

    pub(crate) fn read(input: &mut Decoder<'_>, expected_kind: Option<u64>) -> Result<Self, Error> {
        let size_before = input.0.len();
        input.array(2)?;
        let body = EntryBody::read_kind(input, expected_kind)?;
        let signature = input.bytes_fixed()?;
        let entry = Self { body, signature };
        entry.check_size(size_before - input.0.len())?;
        Ok(entry)
    }

    pub fn hash(&self, scope: &Scope) -> Digest {
        let mut out = cbor::binding(2, scope);
        self.write(&mut out);
        Sha256::digest(out).into()
    }

    fn write(&self, out: &mut Vec<u8>) {
        cbor::array(out, 2);
        self.body.write(out);
        cbor::bytes(out, &self.signature);
    }

    fn check_size(&self, len: usize) -> Result<(), Error> {
        // Genesis and its fixed-width descriptor fit; publication uses E([entry,null]).
        if matches!(self.body.transition, Transition::Publication { .. })
            && len + 2 > MAX_LOG_ITEM_BYTES
        {
            return Err(Error::LogItemTooLarge);
        }
        Ok(())
    }
}
