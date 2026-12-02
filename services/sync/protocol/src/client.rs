use std::num::NonZeroU64;

use rand::SecureRandom as _;
use ring::{aead, hkdf, rand};

use crate::cbor;
use crate::unit::TAG_BYTES;
use crate::{Error, Id, MAX_UNIT_BYTES, ParsedUnit, Scope, UnitHeader, UnitPosition, UnitRef};

const NONCE: [u8; 12] = [0; 12];

#[derive(Debug)]
pub struct SealedUnit {
    pub header: UnitHeader,
    pub reference: UnitRef,
    pub bytes: Vec<u8>,
}

/// Seals a new unit with a fresh OS-random ID. There is no way to supply a prior ID.
///
/// Use the epoch key belonging to this scope and epoch. Save the exact sealed bytes
/// before uploading them. Retry by resending those bytes, not by calling `seal` again.
/// If the bytes are lost, abandon their ID.
pub fn seal(
    scope: &Scope,
    epoch: NonZeroU64,
    epoch_key: &[u8; 32],
    origin: Id,
    position: UnitPosition,
    plaintext: &[u8],
) -> Result<SealedUnit, Error> {
    let mut id = [0; 32];
    rand::SystemRandom::new()
        .fill(&mut id)
        .map_err(|_| Error::Randomness)?;
    seal_with_id(
        scope,
        epoch_key,
        UnitHeader {
            epoch,
            origin,
            id,
            position,
        },
        plaintext,
    )
}

fn seal_with_id(
    scope: &Scope,
    epoch_key: &[u8; 32],
    header: UnitHeader,
    plaintext: &[u8],
) -> Result<SealedUnit, Error> {
    if !(1..=MAX_UNIT_BYTES - TAG_BYTES).contains(&plaintext.len()) {
        return Err(Error::InvalidLength);
    }
    let ct_len = plaintext.len() + TAG_BYTES;
    let mut bytes = Vec::new();
    cbor::array(&mut bytes, 2);
    header.write(&mut bytes);
    cbor::bytes_head(&mut bytes, ct_len);
    let ct_start = bytes.len();
    if ct_start + ct_len > MAX_UNIT_BYTES {
        return Err(Error::InvalidLength);
    }

    bytes.reserve_exact(ct_len);
    bytes.extend_from_slice(plaintext);
    let key = unit_key(scope, epoch_key, &header)?;
    let tag = key
        .seal_in_place_separate_tag(
            aead::Nonce::assume_unique_for_key(NONCE),
            aead::Aad::from(binding(UnitDomain::Aad, scope, &header)),
            &mut bytes[ct_start..],
        )
        .map_err(|_| Error::Encryption)?;
    bytes.extend_from_slice(tag.as_ref());
    let reference = UnitRef::for_unit(header.id, &bytes);
    Ok(SealedUnit {
        header,
        reference,
        bytes,
    })
}

/// Opens a unit using the configured scope and expected epoch key. Use a header
/// and reference from authenticated metadata, not from the downloaded bytes.
/// Manifest plaintext remains opaque.
pub fn open(
    scope: &Scope,
    epoch_key: &[u8; 32],
    expected_header: &UnitHeader,
    expected_reference: &UnitRef,
    bytes: &[u8],
) -> Result<Vec<u8>, Error> {
    open_bounded(
        scope,
        epoch_key,
        expected_header,
        expected_reference,
        bytes,
        MAX_UNIT_BYTES,
    )
}

pub(crate) fn open_bounded(
    scope: &Scope,
    epoch_key: &[u8; 32],
    expected_header: &UnitHeader,
    expected_reference: &UnitRef,
    bytes: &[u8],
    max_plaintext_bytes: usize,
) -> Result<Vec<u8>, Error> {
    if bytes.len() != expected_reference.byte_length() {
        return Err(Error::InvalidLength);
    }
    let unit = ParsedUnit::parse(bytes, expected_header.epoch, expected_header.id)?;
    unit.verify_reference(expected_reference)?;
    if unit.header() != *expected_header {
        return Err(Error::HeaderMismatch);
    }

    let ciphertext = unit.ciphertext();
    if ciphertext.len() - TAG_BYTES > max_plaintext_bytes {
        return Err(Error::PlaintextTooLarge);
    }
    let key = unit_key(scope, epoch_key, expected_header)?;
    let mut buffer = ciphertext.to_vec();
    let plaintext_len = key
        .open_in_place(
            aead::Nonce::assume_unique_for_key(NONCE),
            aead::Aad::from(binding(UnitDomain::Aad, scope, expected_header)),
            &mut buffer,
        )
        .map_err(|_| Error::Authentication)?
        .len();
    buffer.truncate(plaintext_len);
    Ok(buffer)
}

#[repr(u8)]
enum UnitDomain {
    Key = 18,
    Aad = 19,
}

fn binding(domain: UnitDomain, scope: &Scope, header: &UnitHeader) -> Vec<u8> {
    let mut out = cbor::binding(domain as u64, scope);
    header.write(&mut out);
    out
}

fn unit_key(
    scope: &Scope,
    epoch_key: &[u8; 32],
    header: &UnitHeader,
) -> Result<aead::LessSafeKey, Error> {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &[0; 32]).extract(epoch_key);
    let info = binding(UnitDomain::Key, scope, header);
    let segments = [info.as_slice()];
    let okm = prk
        .expand(&segments, &aead::CHACHA20_POLY1305)
        .map_err(|_| Error::Encryption)?;
    Ok(aead::LessSafeKey::new(okm.into()))
}

#[cfg(test)]
mod tests;
