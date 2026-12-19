use std::{fmt::Write as _, num::NonZeroU64};

use ring::{aead, hkdf, rand, rand::SecureRandom as _, signature, signature::KeyPair as _};
use zeroize::Zeroizing;

use crate::{Error, GenesisAttachment, Id, RECOVERY_CIPHERTEXT_BYTES, RecoveryRecord, Scope, cbor};

mod challenge;
pub use challenge::{LocalRecoveryRecipient, ReceivedRecoveryChallenge, RecoveryProofError};
mod replacement;
pub use replacement::PendingRecoveryReplacement;

const PREFIX: &str = "situate-r1-";
const NONCE: [u8; 12] = [0; 12];
const CLEAR_BYTES: usize = RECOVERY_CIPHERTEXT_BYTES - 16;

pub struct RecoveryKey(Zeroizing<[u8; 32]>);

impl RecoveryKey {
    pub fn parse(text: &str) -> Result<Self, Error> {
        let hex = text
            .strip_prefix(PREFIX)
            .ok_or(Error::Authentication)?
            .as_bytes();
        if hex.len() != 64 {
            return Err(Error::Authentication);
        }
        fn digit(byte: u8) -> Result<u8, Error> {
            match byte {
                b'0'..=b'9' => Ok(byte - b'0'),
                b'a'..=b'f' => Ok(byte - b'a' + 10),
                _ => Err(Error::Authentication),
            }
        }
        let mut secret = Zeroizing::new([0; 32]);
        let (pairs, _) = hex.as_chunks::<2>();
        for (pair, output) in pairs.iter().zip(secret.as_mut_slice()) {
            *output = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        Ok(Self(secret))
    }

    /// Use only while showing, saving or printing the newly generated key.
    pub fn for_export(&self) -> Zeroizing<String> {
        let mut text = Zeroizing::new(String::with_capacity(PREFIX.len() + 64));
        text.push_str(PREFIX);
        for byte in self.0.iter() {
            write!(&mut *text, "{byte:02x}").expect("writing to String cannot fail");
        }
        text
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryEnvelope {
    pub record: RecoveryRecord,
    pub ciphertext: [u8; RECOVERY_CIPHERTEXT_BYTES],
}

pub struct OpenedRecovery {
    pub content_key: Zeroizing<[u8; 32]>,
    pub genesis_signing_key: [u8; 32],
}

/// Generates a new recovery secret and record ID. The caller must confirm that
/// the recovery key is secured before submitting the enclosing mutation.
pub fn create_recovery(
    scope: &Scope,
    epoch: NonZeroU64,
    generation: NonZeroU64,
    content_key: &[u8; 32],
    genesis_signing_key: &[u8; 32],
) -> Result<(RecoveryKey, RecoveryEnvelope), Error> {
    let rng = rand::SystemRandom::new();
    let mut secret = Zeroizing::new([0; 32]);
    let mut id = [0; 32];
    rng.fill(secret.as_mut_slice())
        .map_err(|_| Error::Randomness)?;
    rng.fill(&mut id).map_err(|_| Error::Randomness)?;
    let key = RecoveryKey(secret);
    let envelope = seal(
        scope,
        &key,
        epoch,
        generation,
        id,
        content_key,
        genesis_signing_key,
    )?;
    Ok((key, envelope))
}

fn seal(
    scope: &Scope,
    key: &RecoveryKey,
    epoch: NonZeroU64,
    generation: NonZeroU64,
    id: Id,
    content_key: &[u8; 32],
    genesis_signing_key: &[u8; 32],
) -> Result<RecoveryEnvelope, Error> {
    let mut record = RecoveryRecord {
        epoch,
        generation,
        id,
        recovery_key: recovery_signing_key(scope, key, generation, &id)?
            .public_key()
            .as_ref()
            .try_into()
            .map_err(|_| Error::InvalidRecord)?,
        ciphertext_hash: [0; 32],
    };
    let mut plaintext = Zeroizing::new(Vec::with_capacity(CLEAR_BYTES));
    cbor::array(&mut plaintext, 2);
    cbor::bytes(&mut plaintext, content_key);
    cbor::bytes(&mut plaintext, genesis_signing_key);
    let mut ciphertext = [0; RECOVERY_CIPHERTEXT_BYTES];
    let tag = wrapping_key(scope, key, &record)?
        .seal_in_place_separate_tag(
            aead::Nonce::assume_unique_for_key(NONCE),
            aead::Aad::from(header_binding(15, scope, &record)),
            &mut plaintext,
        )
        .map_err(|_| Error::Encryption)?;
    ciphertext[..CLEAR_BYTES].copy_from_slice(&plaintext);
    ciphertext[CLEAR_BYTES..].copy_from_slice(tag.as_ref());
    record.ciphertext_hash = RecoveryRecord::ciphertext_hash(scope, &ciphertext);
    Ok(RecoveryEnvelope { record, ciphertext })
}

/// Authenticates the envelope against the provided scope and recovery secret.
/// The result is provisional until the caller verifies the signed log and any
/// saved checkpoint against the opened genesis key and exact record.
pub fn open_recovery(
    scope: &Scope,
    key: &RecoveryKey,
    attachment: GenesisAttachment<'_>,
) -> Result<OpenedRecovery, Error> {
    open_with_signer(scope, key, attachment).map(|(opened, _)| opened)
}

fn open_with_signer(
    scope: &Scope,
    key: &RecoveryKey,
    attachment: GenesisAttachment<'_>,
) -> Result<(OpenedRecovery, signature::Ed25519KeyPair), Error> {
    attachment.verify_ciphertext(scope)?;
    let record = attachment.record;
    let signer = recovery_signing_key(scope, key, record.generation, &record.id)?;
    if signer.public_key().as_ref() != record.recovery_key {
        return Err(Error::Authentication);
    }
    let mut buffer = Zeroizing::new(*attachment.ciphertext);
    let plaintext = wrapping_key(scope, key, &record)?
        .open_in_place(
            aead::Nonce::assume_unique_for_key(NONCE),
            aead::Aad::from(header_binding(15, scope, &record)),
            buffer.as_mut_slice(),
        )
        .map_err(|_| Error::Authentication)?;
    let mut decoder = cbor::Decoder(plaintext);
    decoder.array(2)?;
    let content_key = Zeroizing::new(decoder.bytes_fixed()?);
    let genesis_signing_key = decoder.bytes_fixed()?;
    decoder.finish()?;
    Ok((
        OpenedRecovery {
            content_key,
            genesis_signing_key,
        },
        signer,
    ))
}

struct SeedLength;
impl hkdf::KeyType for SeedLength {
    fn len(&self) -> usize {
        32
    }
}

fn recovery_signing_key(
    scope: &Scope,
    key: &RecoveryKey,
    generation: NonZeroU64,
    id: &Id,
) -> Result<signature::Ed25519KeyPair, Error> {
    let mut info = cbor::binding(13, scope);
    cbor::array(&mut info, 2);
    cbor::uint(&mut info, generation.get());
    cbor::bytes(&mut info, id);
    let mut seed = Zeroizing::new([0; 32]);
    extract(key)
        .expand(&[info.as_slice()], SeedLength)
        .and_then(|okm| okm.fill(seed.as_mut_slice()))
        .map_err(|_| Error::Encryption)?;
    signature::Ed25519KeyPair::from_seed_unchecked(seed.as_slice())
        .map_err(|_| Error::InvalidRecord)
}

fn wrapping_key(
    scope: &Scope,
    key: &RecoveryKey,
    record: &RecoveryRecord,
) -> Result<aead::LessSafeKey, Error> {
    let info = header_binding(14, scope, record);
    let segments = [info.as_slice()];
    let prk = extract(key);
    let okm = prk
        .expand(&segments, &aead::CHACHA20_POLY1305)
        .map_err(|_| Error::Encryption)?;
    Ok(aead::LessSafeKey::new(okm.into()))
}

fn extract(key: &RecoveryKey) -> hkdf::Prk {
    hkdf::Salt::new(hkdf::HKDF_SHA256, &[0; 32]).extract(key.0.as_slice())
}

fn header_binding(domain: u64, scope: &Scope, record: &RecoveryRecord) -> Vec<u8> {
    let mut out = cbor::binding(domain, scope);
    cbor::array(&mut out, 4);
    cbor::uint(&mut out, record.epoch.get());
    cbor::uint(&mut out, record.generation.get());
    cbor::bytes(&mut out, &record.id);
    cbor::bytes(&mut out, &record.recovery_key);
    out
}

#[cfg(test)]
mod tests;
