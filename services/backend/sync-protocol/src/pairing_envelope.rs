use std::{
    convert::Infallible,
    num::NonZeroU64,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use hpke::{
    Deserializable, Kem as KemTrait, OpModeR, OpModeS, Serializable,
    aead::{AeadTag, ChaCha20Poly1305},
    kdf::HkdfSha256,
    kem::X25519HkdfSha256,
    rand_core::{TryCryptoRng, TryRng},
    setup_sender_with_rng, single_shot_open_inout_detached,
};
use ring::{rand, rand::SecureRandom as _, signature, signature::KeyPair as _};
use zeroize::{Zeroize as _, Zeroizing};

use crate::{
    Digest, EntryBody, Error, Id, PairingComparison, PairingProof, PairingView, Scope, SignedEntry,
    Transition, VerifiedLog,
    cbor::{self, Decoder},
    pairing_evidence::{
        PairingApproval, Route, Signature, approval_bytes, confirmation_bytes, sealed_hash,
        token_hash,
    },
    verify::{check_ed25519_key, check_x25519_encoding, verify_signature},
};

pub use crate::PairingEnvelope;

type Kem = X25519HkdfSha256;
type PrivateKey = <Kem as KemTrait>::PrivateKey;
type PublicKey = <Kem as KemTrait>::PublicKey;
type EncappedKey = <Kem as KemTrait>::EncappedKey;
const CLEAR_BYTES: usize = 1 + 3 * (2 + 32);
const CIPHERTEXT_BYTES: usize = CLEAR_BYTES + 16;
const PAIRING_LIFETIME: Duration = Duration::from_secs(crate::PAIRING_LIFETIME_SECONDS);

/// Key material from the approver's locally verified workspace state.
pub struct PairingEpochKey<'a> {
    pub scope: &'a Scope,
    pub epoch: NonZeroU64,
    pub content_key: &'a [u8; 32],
}

/// The approver's local confirmation for one transcript, not a grant or an
/// attestation that the user compared the codes.
pub struct LocalPairingConfirmation {
    view: PairingView,
    transcript: Digest,
    joined_at: Instant,
}

impl LocalPairingConfirmation {
    /// Call only from the user's confirmation of the independent comparison.
    /// Use the original local join time, not the time of confirmation. Discard
    /// this and the transcript if the interaction stops or is cancelled.
    pub fn record_after_user_comparison(
        comparison: &PairingComparison<'_>,
        joined_at: Instant,
    ) -> Result<Self, Error> {
        let confirmation = Self {
            view: *comparison.view(),
            transcript: comparison.transcript_hash(),
            joined_at,
        };
        confirmation.check_live()?;
        Ok(confirmation)
    }

    fn check_live(&self) -> Result<(), Error> {
        if !Instant::now()
            .checked_duration_since(self.joined_at)
            .is_some_and(|elapsed| elapsed < PAIRING_LIFETIME)
            || !SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .is_ok_and(|now| now.as_secs() < self.view.context.expires)
        {
            return Err(Error::PairingStopped);
        }
        Ok(())
    }
}

/// Authenticated delivery, not proof of user comparison, log validity, or admission.
pub struct OpenedPairingCandidate {
    pub view: PairingView,
    pub content_key: Zeroizing<[u8; 32]>,
    pub genesis_signing_key: [u8; 32],
    pub delivery_token: Zeroizing<[u8; 32]>,
    approval: PairingApproval,
}

/// Call only after the recipient independently compares both displays and
/// confirms this live attempt. Keep the exact returned signature for opening.
pub fn sign_pairing_confirmation(
    comparison: &PairingComparison<'_>,
    recipient_signing_key: &signature::Ed25519KeyPair,
) -> Result<Signature, Error> {
    sign(
        recipient_signing_key,
        &comparison.view().context.recipient.signing_key,
        &comparison_confirmation_bytes(comparison),
    )
}

/// Supply the current locally verified log for the selected workspace, not a
/// log retained from when the attempt began. This projection supports only the
/// initial creator; the caller still checks cancellation and service access.
/// Retries must resend the existing envelope, not seal again for the attempt.
pub fn seal_pairing_envelope(
    comparison: &PairingComparison<'_>,
    local_confirmation: LocalPairingConfirmation,
    confirmation: Signature,
    current_log: &VerifiedLog,
    approver_signing_key: &signature::Ed25519KeyPair,
    approver_hpke_secret: &[u8; 32],
    epoch_key: PairingEpochKey<'_>,
) -> Result<PairingEnvelope, Error> {
    let PairingView { scope, context } = comparison.view();
    local_confirmation.check_live()?;
    if local_confirmation.view != *comparison.view()
        || local_confirmation.transcript != comparison.transcript_hash()
        || scope != current_log.scope()
        || scope != epoch_key.scope
    {
        return Err(Error::PairingViewMismatch);
    }
    current_log.check_pairing_view(comparison.view())?;
    if context.epoch != epoch_key.epoch {
        return Err(Error::EpochMismatch);
    }
    verify_confirmation(comparison, &confirmation)?;
    let sender = local_hpke_key(approver_hpke_secret, &context.approver.hpke_key)?;
    let recipient = public_hpke_key(context.recipient.hpke_key)?;
    if approver_signing_key.public_key().as_ref() != context.approver.signing_key {
        return Err(Error::PairingRoleMismatch);
    }

    let rng = rand::SystemRandom::new();
    let mut ephemeral_rng = EncapsulationEntropy {
        seed: Zeroizing::new([0; 32]),
        state: EntropyState::Ready,
    };
    rng.fill(ephemeral_rng.seed.as_mut_slice())
        .map_err(|_| Error::Randomness)?;
    let mut token = Zeroizing::new([0; 32]);
    rng.fill(token.as_mut_slice())
        .map_err(|_| Error::Randomness)?;
    let mut route = Route {
        context: *context,
        transcript: comparison.transcript_hash(),
        confirmation,
        token_hash: [0; 32],
    };
    route.token_hash = token_hash(scope, &route, &token);
    let sender_setup = setup_sender_with_rng::<ChaCha20Poly1305, HkdfSha256, Kem>(
        &OpModeS::Auth(sender),
        &recipient,
        &route.binding(7, scope),
        &mut ephemeral_rng,
    );
    if !matches!(ephemeral_rng.state, EntropyState::Consumed) {
        return Err(Error::Randomness);
    }
    let (enc, mut hpke) = sender_setup.map_err(|_| Error::Encryption)?;

    local_confirmation.check_live()?;
    let mut buffer = Zeroizing::new(Vec::with_capacity(CLEAR_BYTES));
    cbor::array(&mut buffer, 3);
    cbor::bytes(&mut buffer, epoch_key.content_key);
    cbor::bytes(&mut buffer, &current_log.creator().signing_key);
    cbor::bytes(&mut buffer, token.as_slice());
    let tag = hpke
        .seal_inout_detached(buffer.as_mut_slice().into(), &route.binding(8, scope))
        .map_err(|_| Error::Encryption)?;
    let encapsulation = enc.to_bytes().into();
    let mut ciphertext = [0; CIPHERTEXT_BYTES];
    ciphertext[..CLEAR_BYTES].copy_from_slice(&buffer);
    ciphertext[CLEAR_BYTES..].copy_from_slice(&tag.to_bytes());
    let sealed_hash = sealed_hash(scope, &encapsulation, &ciphertext);
    let approval_signature = sign(
        approver_signing_key,
        &context.approver.signing_key,
        &approval_bytes(scope, &route, &sealed_hash),
    )?;
    Ok(PairingEnvelope {
        approval: PairingApproval {
            route,
            sealed_hash,
            signature: approval_signature,
        },
        encapsulation,
        ciphertext,
    })
}

/// Use the recipient's frozen local transcript and the exact confirmation it
/// sent after independent comparison. Before using the candidate or requesting
/// admission, verify the log through the pinned entry, its epoch and recovery
/// generation, the approver's active roster record and any saved checkpoint.
/// The caller still enforces attempt lifetime, cancellation and authorization.
pub fn open_pairing_candidate(
    comparison: &PairingComparison<'_>,
    sent_confirmation: &Signature,
    recipient_hpke_secret: &[u8; 32],
    envelope: &PairingEnvelope,
) -> Result<OpenedPairingCandidate, Error> {
    let view = comparison.view();
    let PairingView { scope, context } = view;
    let route = &envelope.approval.route;
    if route.context != *context || route.transcript != comparison.transcript_hash() {
        return Err(Error::PairingViewMismatch);
    }
    if route.confirmation != *sent_confirmation {
        return Err(Error::InvalidSignature);
    }
    open_verified_envelope(*scope, recipient_hpke_secret, envelope)
}

/// Open the journaled grant for an exact, previously signed admission. This
/// does not resume a comparison or authorize key use. Verify the signed entry
/// at its predecessor (and enforce any saved checkpoint) before retrying or
/// accepting an admission outcome. Only the original packet may be retried.
pub fn reopen_pairing_grant(
    scope: Scope,
    entry: &SignedEntry,
    recipient_signing_key: &signature::Ed25519KeyPair,
    recipient_hpke_secret: &[u8; 32],
    envelope: &PairingEnvelope,
) -> Result<OpenedPairingCandidate, Error> {
    let Transition::PairingAdmission {
        previous,
        approval,
        proof,
        ..
    } = &entry.body().transition
    else {
        return Err(Error::UnsupportedEntryKind);
    };
    let context = approval.context();
    if approval.as_ref() != envelope.approval() || *previous != context.pin {
        return Err(Error::PairingViewMismatch);
    }
    if entry.body().actor != context.recipient.device
        || recipient_signing_key.public_key().as_ref() != context.recipient.signing_key
    {
        return Err(Error::PairingRoleMismatch);
    }
    verify_signature(
        &context.recipient.signing_key,
        &entry.body().signing_bytes(&scope),
        entry.signature(),
    )?;
    proof.verify(&scope, approval, &entry.body().operation)?;
    let opened = open_verified_envelope(scope, recipient_hpke_secret, envelope)?;
    if *opened.delivery_token != proof.token {
        return Err(Error::Authentication);
    }
    Ok(opened)
}

fn open_verified_envelope(
    scope: Scope,
    recipient_hpke_secret: &[u8; 32],
    envelope: &PairingEnvelope,
) -> Result<OpenedPairingCandidate, Error> {
    let route = &envelope.approval.route;
    let context = route.context;
    envelope.verify(&scope)?;
    let sender = public_hpke_key(context.approver.hpke_key)?;
    let (recipient, _) = local_hpke_key(recipient_hpke_secret, &context.recipient.hpke_key)?;
    let enc =
        EncappedKey::from_bytes(&envelope.encapsulation).map_err(|_| Error::InvalidPublicKey)?;
    let mut buffer = Zeroizing::new(envelope.ciphertext);
    let (ciphertext, tag) = buffer.split_at_mut(CLEAR_BYTES);
    let tag = AeadTag::<ChaCha20Poly1305>::from_bytes(tag).map_err(|_| Error::Authentication)?;
    single_shot_open_inout_detached::<ChaCha20Poly1305, HkdfSha256, Kem>(
        &OpModeR::Auth(sender),
        &recipient,
        &enc,
        &route.binding(7, &scope),
        ciphertext.into(),
        &route.binding(8, &scope),
        &tag,
    )
    .map_err(|_| Error::Authentication)?;

    let mut input = Decoder(ciphertext);
    input.array(3)?;
    let content_key = Zeroizing::new(input.bytes_fixed()?);
    let genesis_signing_key = input.bytes_fixed()?;
    let delivery_token = Zeroizing::new(input.bytes_fixed()?);
    input.finish()?;
    check_ed25519_key(genesis_signing_key)?;
    if token_hash(&scope, route, &delivery_token) != route.token_hash {
        return Err(Error::Authentication);
    }
    Ok(OpenedPairingCandidate {
        view: PairingView { scope, context },
        content_key,
        genesis_signing_key,
        delivery_token,
        approval: envelope.approval().clone(),
    })
}

impl OpenedPairingCandidate {
    /// Build the immutable admission only after verifying the log through the
    /// advertised tip using the opened genesis key and any saved checkpoint.
    /// The caller must enforce the attempt deadline and journal the signed bytes.
    pub fn sign_admission(
        &self,
        log: &VerifiedLog,
        operation: Id,
        recipient_key: &signature::Ed25519KeyPair,
    ) -> Result<SignedEntry, Error> {
        log.check_pairing_view(&self.view)?;
        let approval = &self.approval;
        let scope = &self.view.scope;
        if approval.context() != &self.view.context
            || self.genesis_signing_key != log.creator().signing_key
            || token_hash(scope, &approval.route, &self.delivery_token) != approval.route.token_hash
        {
            return Err(Error::PairingViewMismatch);
        }
        let proof = PairingProof {
            token: *self.delivery_token,
            signature: sign(
                recipient_key,
                &self.view.context.recipient.signing_key,
                &Zeroizing::new(approval.proof_bytes(scope, &operation, &self.delivery_token)),
            )?,
        };
        let counter = log
            .tip()
            .0
            .checked_add(1)
            .and_then(NonZeroU64::new)
            .ok_or(Error::LogCapacityExceeded)?;
        EntryBody {
            actor: self.view.context.recipient.device,
            operation,
            transition: Transition::PairingAdmission {
                counter,
                previous: self.view.context.pin,
                approval: Box::new(approval.clone()),
                proof,
            },
        }
        .sign(scope, recipient_key)
    }
}

enum EntropyState {
    Ready,
    Consumed,
    Invalid,
}

// The pinned DHKEM requests one 32-byte IKM. Its RNG trait cannot report an
// error, so an unexpected request poisons setup; no plaintext is sealed with it.
struct EncapsulationEntropy {
    seed: Zeroizing<[u8; 32]>,
    state: EntropyState,
}

impl TryRng for EncapsulationEntropy {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        self.try_fill_bytes(&mut [])?;
        Ok(0)
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        self.try_fill_bytes(&mut [])?;
        Ok(0)
    }

    fn try_fill_bytes(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
        if matches!(self.state, EntropyState::Ready) && out.len() == self.seed.len() {
            out.copy_from_slice(self.seed.as_slice());
            self.state = EntropyState::Consumed;
        } else {
            out.zeroize();
            self.state = EntropyState::Invalid;
        }
        self.seed.zeroize();
        Ok(())
    }
}

impl TryCryptoRng for EncapsulationEntropy {}

fn public_hpke_key(bytes: [u8; 32]) -> Result<PublicKey, Error> {
    check_x25519_encoding(bytes)?;
    PublicKey::from_bytes(&bytes).map_err(|_| Error::InvalidPublicKey)
}

fn hpke_keypair(secret: &[u8; 32]) -> Result<(PrivateKey, PublicKey), Error> {
    let secret = PrivateKey::from_bytes(secret).map_err(|_| Error::InvalidPublicKey)?;
    let public = Kem::sk_to_pk(&secret);
    Ok((secret, public))
}

pub(crate) fn hpke_public_bytes(secret: &[u8; 32]) -> Result<[u8; 32], Error> {
    let (_, public) = hpke_keypair(secret)?;
    public
        .to_bytes()
        .as_slice()
        .try_into()
        .map_err(|_| Error::InvalidPublicKey)
}

fn local_hpke_key(
    secret: &[u8; 32],
    expected: &[u8; 32],
) -> Result<(PrivateKey, PublicKey), Error> {
    let (secret, public) = hpke_keypair(secret)?;
    if public.to_bytes().as_slice() != expected {
        return Err(Error::PairingRoleMismatch);
    }
    Ok((secret, public))
}

fn comparison_confirmation_bytes(comparison: &PairingComparison<'_>) -> Vec<u8> {
    let view = comparison.view();
    confirmation_bytes(&view.scope, &view.context, &comparison.transcript_hash())
}

fn verify_confirmation(comparison: &PairingComparison<'_>, sig: &Signature) -> Result<(), Error> {
    verify_signature(
        &comparison.view().context.recipient.signing_key,
        &comparison_confirmation_bytes(comparison),
        sig,
    )
}

fn sign(
    key: &signature::Ed25519KeyPair,
    expected: &[u8; 32],
    message: &[u8],
) -> Result<Signature, Error> {
    if key.public_key().as_ref() != expected {
        return Err(Error::PairingRoleMismatch);
    }
    key.sign(message)
        .as_ref()
        .try_into()
        .map_err(|_| Error::InvalidSignature)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encapsulation_entropy_is_wiped_and_only_accepts_one_full_request() {
        let source = || EncapsulationEntropy {
            seed: Zeroizing::new([42; 32]),
            state: EntropyState::Ready,
        };
        let mut entropy = source();
        let mut output = [0; 32];
        entropy.try_fill_bytes(&mut output).unwrap();
        assert_eq!(output, [42; 32]);
        assert_eq!(*entropy.seed, [0; 32]);
        assert!(matches!(entropy.state, EntropyState::Consumed));
        entropy.try_fill_bytes(&mut output).unwrap();
        assert!(matches!(entropy.state, EntropyState::Invalid));
        assert_eq!(output, [0; 32]);

        let mut entropy = source();
        let mut short = [42; 31];
        entropy.try_fill_bytes(&mut short).unwrap();
        assert!(matches!(entropy.state, EntropyState::Invalid));
        assert_eq!(short, [0; 31]);
        assert_eq!(*entropy.seed, [0; 32]);
        entropy.try_fill_bytes(&mut output).unwrap();
        assert!(matches!(entropy.state, EntropyState::Invalid));
        assert_eq!(output, [0; 32]);
    }
}
