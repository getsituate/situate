use ring::{aead, hkdf, rand};
use zeroize::Zeroizing;

pub(crate) const VERSION: u8 = 2;

pub(crate) fn random<const N: usize>() -> Result<[u8; N], ()> {
    let mut bytes = [0; N];
    rand::SecureRandom::fill(&rand::SystemRandom::new(), &mut bytes).map_err(|_| ())?;
    Ok(bytes)
}

pub(crate) fn id() -> String {
    random::<24>()
        .expect("system random source unavailable")
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn supported(version: u8, nonce: &[u8]) -> bool {
    match version {
        VERSION => nonce.len() == aead::NONCE_LEN,
        #[cfg(not(target_os = "ios"))]
        1 => nonce.len() == 24,
        _ => false,
    }
}

pub(crate) fn seal(key: &[u8], nonce: [u8; 12], aad: &[u8], data: &[u8]) -> Result<Vec<u8>, ()> {
    let key =
        aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| ())?);
    let mut ciphertext = Zeroizing::new(data.to_vec());
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(aad),
        &mut *ciphertext,
    )
    .map_err(|_| ())?;
    Ok(std::mem::take(&mut *ciphertext))
}

pub(crate) fn open(
    version: u8,
    key: &[u8],
    nonce: &[u8],
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Zeroizing<Vec<u8>>, ()> {
    if !supported(version, nonce) {
        return Err(());
    }
    #[cfg(not(target_os = "ios"))]
    if version == 1 {
        use chacha20poly1305::{
            XChaCha20Poly1305,
            aead::{Aead, KeyInit, Payload},
        };
        return XChaCha20Poly1305::new_from_slice(key)
            .map_err(|_| ())?
            .decrypt(
                nonce.into(),
                Payload {
                    msg: ciphertext,
                    aad,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| ());
    }
    let key =
        aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| ())?);
    let mut data = Zeroizing::new(ciphertext.to_vec());
    let len = key
        .open_in_place(
            aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| ())?,
            aead::Aad::from(aad),
            &mut data,
        )
        .map_err(|_| ())?
        .len();
    data.truncate(len);
    Ok(data)
}

pub(crate) fn plugin_key(master: &[u8], salt: &[u8; 32]) -> Result<Zeroizing<[u8; 32]>, ()> {
    let mut key = Zeroizing::new([0; 32]);
    hkdf::Salt::new(hkdf::HKDF_SHA256, salt)
        .extract(master)
        .expand(
            &[b"situate-plugin-credential-aes-256-gcm-v2"],
            &aead::AES_256_GCM,
        )
        .map_err(|_| ())?
        .fill(&mut *key)
        .map_err(|_| ())?;
    Ok(key)
}

/// The published v1 encoder, used only to create synthetic upgrade fixtures.
#[cfg(all(test, not(target_os = "ios")))]
pub(crate) fn legacy_fixture(key: &[u8; 32], nonce: &[u8; 24], aad: &[u8], data: &[u8]) -> Vec<u8> {
    use chacha20poly1305::{
        XChaCha20Poly1305,
        aead::{Aead, KeyInit, Payload},
    };
    XChaCha20Poly1305::new(key.into())
        .encrypt(nonce.into(), Payload { msg: data, aad })
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes256_empty_message_matches_nist_vector() {
        let tag = [
            0x53, 0x0f, 0x8a, 0xfb, 0xc7, 0x45, 0x36, 0xb9, 0xa9, 0x63, 0xb4, 0xf1, 0xc4, 0xcb,
            0x73, 0x8b,
        ];
        assert_eq!(seal(&[0; 32], [0; 12], b"", b"").unwrap(), tag);
        assert!(
            open(VERSION, &[0; 32], &[0; 12], b"", &tag)
                .unwrap()
                .is_empty()
        );
        assert!(open(VERSION, &[0; 32], &[0; 12], b"other owner", &tag).is_err());
        assert!(open(0, &[0; 32], &[0; 12], b"", &tag).is_err());
    }
}
