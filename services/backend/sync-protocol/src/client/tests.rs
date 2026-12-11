use super::*;
use crate::tests::{scope, vector};

fn header(epoch: u64, id_base: u8, position: UnitPosition) -> UnitHeader {
    UnitHeader {
        epoch: NonZeroU64::new(epoch).unwrap(),
        origin: std::array::from_fn(|i| 0x40 + i as u8),
        id: std::array::from_fn(|i| id_base + i as u8),
        position,
    }
}

fn payload_header() -> UnitHeader {
    header(24, 0x60, UnitPosition::Payload(256))
}

fn epoch_key() -> [u8; 32] {
    vector("epoch_key").try_into().unwrap()
}

#[test]
fn seals_and_opens_independent_unit_vectors() {
    for (name, header) in [
        ("payload", payload_header()),
        ("manifest", header(1, 0xa0, UnitPosition::Manifest)),
    ] {
        let scope = scope();
        let key = epoch_key();
        let plaintext = vector(&format!("{name}_plaintext"));
        let wire = vector(&format!("{name}_unit"));
        let reference = UnitRef::decode(&vector(&format!("{name}_ref"))).unwrap();
        assert_eq!(
            binding(UnitDomain::Key, &scope, &header),
            vector(&format!("{name}_info"))
        );
        assert_eq!(
            binding(UnitDomain::Aad, &scope, &header),
            vector(&format!("{name}_aad"))
        );
        let sealed = seal_with_id(&scope, &key, header, &plaintext).unwrap();
        assert_eq!(sealed.bytes, wire);
        assert_eq!(sealed.reference, reference);
        assert_eq!(
            open(&scope, &key, &header, &reference, &wire),
            Ok(plaintext)
        );
    }
}

#[test]
fn rejects_cross_scope_and_wrong_key_even_with_the_correct_reference() {
    let expected = scope();
    let header = payload_header();
    let key = epoch_key();
    let reference = UnitRef::decode(&vector("payload_ref")).unwrap();
    let bytes = vector("payload_unit");
    let other: crate::UuidV4 = "12345678-9abc-4def-8123-456789abcdef".parse().unwrap();
    for changed in [
        Scope {
            service: [0; 32],
            ..expected
        },
        Scope {
            account: other,
            ..expected
        },
        Scope {
            copy: other,
            ..expected
        },
    ] {
        assert_eq!(
            open(&changed, &key, &header, &reference, &bytes),
            Err(Error::Authentication)
        );
    }
    assert_eq!(
        open(&expected, &[0; 32], &header, &reference, &bytes),
        Err(Error::Authentication)
    );
}

#[test]
fn rejects_bad_references_headers_and_authentication() {
    let scope = scope();
    let key = epoch_key();
    let header = payload_header();
    let bytes = vector("payload_unit");
    let reference = UnitRef::decode(&vector("payload_ref")).unwrap();
    let check = |header: &UnitHeader, unit_ref: &UnitRef, bytes: &[u8]| {
        open(&scope, &key, header, unit_ref, bytes)
    };
    for changed in [
        UnitHeader {
            origin: [0; 32],
            ..header
        },
        UnitHeader {
            position: UnitPosition::Manifest,
            ..header
        },
        UnitHeader {
            position: UnitPosition::Payload(257),
            ..header
        },
    ] {
        assert_eq!(
            check(&changed, &reference, &bytes),
            Err(Error::HeaderMismatch)
        );
    }
    let old_epoch = UnitHeader {
        epoch: NonZeroU64::MIN,
        ..header
    };
    assert_eq!(
        check(&old_epoch, &reference, &bytes),
        Err(Error::EpochMismatch)
    );
    let wrong_id = UnitRef::new([0; 32], reference.byte_length(), reference.digest).unwrap();
    assert_eq!(
        check(&header, &wrong_id, &bytes),
        Err(Error::UnitIdMismatch)
    );

    let wrong_length = UnitRef::decode(&vector("wrong_length_ref")).unwrap();
    let bad_tag = vector("bad_tag");
    assert_eq!(
        check(&header, &wrong_length, &bytes),
        Err(Error::InvalidLength)
    );
    assert_eq!(
        check(&header, &reference, &bad_tag),
        Err(Error::DigestMismatch)
    );

    for (unit_name, reference_name, header, error) in [
        ("bad_tag", "bad_tag_ref", header, Error::Authentication),
        (
            "rewritten_index",
            "rewritten_index_ref",
            UnitHeader {
                position: UnitPosition::Payload(257),
                ..header
            },
            Error::Authentication,
        ),
        ("long_epoch", "noncanonical_ref", header, Error::InvalidCbor),
    ] {
        let altered = UnitRef::decode(&vector(reference_name)).unwrap();
        assert_eq!(
            check(&header, &altered, &vector(unit_name)),
            Err(error),
            "{unit_name}"
        );
    }
}

#[test]
fn complete_wire_size_includes_framing_and_tag() {
    let scope = scope();
    let key = epoch_key();
    let epoch = NonZeroU64::MAX;
    let origin = [0; 32];
    let position = UnitPosition::Payload(u64::MAX);
    // 94 bytes of CBOR framing with the widest epoch and index, plus a 16-byte tag.
    let mut at_limit = vec![0x42; MAX_UNIT_BYTES - 110];
    let sealed = seal(&scope, epoch, &key, origin, position, &at_limit).unwrap();
    assert_eq!(sealed.bytes.len(), MAX_UNIT_BYTES);
    assert_eq!(
        open(
            &scope,
            &key,
            &sealed.header,
            &sealed.reference,
            &sealed.bytes
        )
        .unwrap(),
        at_limit
    );
    at_limit.push(0x42);
    assert_eq!(
        seal(&scope, epoch, &key, origin, position, &at_limit).err(),
        Some(Error::InvalidLength)
    );
    let mut oversized = sealed.bytes;
    oversized.push(0);
    assert_eq!(
        ParsedUnit::parse(&oversized, epoch, sealed.header.id).err(),
        Some(Error::InvalidLength)
    );
    assert_eq!(
        seal(&scope, epoch, &key, origin, position, &[]).err(),
        Some(Error::InvalidLength)
    );
}

#[test]
fn new_seals_have_distinct_ids_for_the_same_content() {
    let scope = scope();
    let key = epoch_key();
    let seal = || {
        seal(
            &scope,
            NonZeroU64::MIN,
            &key,
            [0; 32],
            UnitPosition::Payload(0),
            b"x",
        )
        .unwrap()
    };
    let first = seal();
    let second = seal();
    assert_eq!(first.bytes.len(), 91);
    assert_ne!(first.header.id, second.header.id);
    assert_ne!(
        ParsedUnit::parse(&first.bytes, first.header.epoch, first.header.id)
            .unwrap()
            .ciphertext(),
        ParsedUnit::parse(&second.bytes, second.header.epoch, second.header.id)
            .unwrap()
            .ciphertext(),
    );
}
