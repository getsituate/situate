use std::num::NonZeroU64;

use crate::{Error, ParsedUnit, Scope, UnitPosition, UnitRef, UuidV4};

pub(crate) fn vector(name: &str) -> Vec<u8> {
    fixture(include_str!("../tests/vectors/v1.txt"), name)
}

pub(crate) fn log_fixture(name: &str) -> Vec<u8> {
    fixture(include_str!("../tests/vectors/log_v1.txt"), name)
}

pub(crate) fn fixture(source: &str, name: &str) -> Vec<u8> {
    let hex = source
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find_map(|(key, value)| (key == name).then_some(value))
        .unwrap_or_else(|| panic!("missing vector {name}"));
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

pub(crate) fn scope() -> Scope {
    Scope {
        service: std::array::from_fn(|i| i as u8),
        account: "00112233-4455-4677-8899-aabbccddeeff".parse().unwrap(),
        copy: "fedcba98-7654-4210-b123-456789abcdef".parse().unwrap(),
    }
}

#[test]
fn scope_has_exact_network_order_and_canonical_bytes() {
    assert_eq!(scope().encode(), vector("scope"));
    assert_eq!(Scope::decode(&vector("scope")), Ok(scope()));
    for (name, error) in [
        ("scope_indefinite", Error::InvalidCbor),
        ("scope_null_copy", Error::InvalidCbor),
        ("scope_bad_uuid", Error::InvalidUuid),
        ("scope_text_uuid", Error::InvalidCbor),
        ("scope_wrong_service_length", Error::InvalidLength),
        ("scope_trailing", Error::InvalidCbor),
    ] {
        assert_eq!(Scope::decode(&vector(name)), Err(error), "{name}");
    }
}

#[test]
fn uuid_text_has_no_aliases_or_wrong_variant_or_version() {
    for text in [
        "00112233-4455-4677-8899-AABBCCDDEEFF",
        "00112233445546778899aabbccddeeff",
        "{00112233-4455-4677-8899-aabbccddeeff}",
        "00112233_4455-4677-8899-aabbccddeeff",
        "00112233-4455-5677-8899-aabbccddeeff",
        "00112233-4455-4677-4899-aabbccddeeff",
    ] {
        assert_eq!(text.parse::<UuidV4>(), Err(Error::InvalidUuid), "{text}");
    }
}

#[test]
fn parses_complete_units_without_keys() {
    for (name, epoch, position) in [
        ("payload", 24, UnitPosition::Payload(256)),
        ("manifest", 1, UnitPosition::Manifest),
    ] {
        let wire = vector(&format!("{name}_unit"));
        let expected_ref = vector(&format!("{name}_ref"));
        let id = match name {
            "payload" => std::array::from_fn(|i| 0x60 + i as u8),
            _ => std::array::from_fn(|i| 0xa0 + i as u8),
        };
        let parsed = ParsedUnit::parse(&wire, NonZeroU64::new(epoch).unwrap(), id).unwrap();
        assert_eq!(parsed.header().position, position);
        assert_eq!(
            parsed.header().origin,
            std::array::from_fn(|i| 0x40 + i as u8)
        );
        assert_eq!(parsed.ciphertext(), vector(&format!("{name}_ciphertext")));
        assert_eq!(parsed.reference().encode(), expected_ref);
        assert_eq!(UnitRef::decode(&expected_ref), Ok(parsed.reference()));
    }
}

#[test]
fn rejects_staged_bytes_that_do_not_match_the_reference() {
    let epoch = NonZeroU64::new(24).unwrap();
    let expected = UnitRef::decode(&vector("payload_ref")).unwrap();
    let bytes = vector("payload_unit");
    let parsed = ParsedUnit::parse(&bytes, epoch, expected.id).unwrap();
    assert_eq!(parsed.verify_reference(&expected), Ok(()));
    let wrong_length = UnitRef::decode(&vector("wrong_length_ref")).unwrap();
    assert_eq!(
        parsed.verify_reference(&wrong_length),
        Err(Error::InvalidLength)
    );

    let altered = vector("bad_tag");
    let altered = ParsedUnit::parse(&altered, epoch, expected.id).unwrap();
    assert_eq!(
        altered.verify_reference(&expected),
        Err(Error::DigestMismatch)
    );
}

#[test]
fn refuses_malformed_or_misrouted_units_and_references() {
    let wire = vector("payload_unit");
    let epoch = NonZeroU64::new(24).unwrap();
    let id = std::array::from_fn(|i| 0x60 + i as u8);
    let parse = |bytes: &[u8]| ParsedUnit::parse(bytes, epoch, id).err();
    for (name, error) in [
        ("trailing", Error::InvalidCbor),
        ("indefinite_unit", Error::InvalidCbor),
        ("long_unit_arity", Error::InvalidCbor),
        ("wrong_header_arity", Error::InvalidCbor),
        ("long_epoch", Error::InvalidCbor),
        ("long_index", Error::InvalidCbor),
        ("zero_epoch", Error::InvalidHeader),
        ("missing_kind", Error::InvalidCbor),
        ("unknown_kind", Error::InvalidHeader),
        ("manifest_index", Error::InvalidHeader),
        ("short_origin", Error::InvalidLength),
        ("short_id", Error::InvalidLength),
        ("long_ct_length", Error::InvalidCbor),
        ("indefinite_ct", Error::InvalidCbor),
        ("huge_ct_length", Error::InvalidLength),
        ("short_ct", Error::InvalidLength),
        ("empty_chunk", Error::InvalidLength),
    ] {
        assert_eq!(parse(&vector(name)), Some(error), "{name}");
    }
    for end in 0..wire.len() {
        assert!(parse(&wire[..end]).is_some(), "truncation at {end}");
    }
    assert_eq!(
        ParsedUnit::parse(&wire, epoch, [0; 32]).err(),
        Some(Error::UnitIdMismatch)
    );
    assert_eq!(
        ParsedUnit::parse(&wire, NonZeroU64::MIN, id).err(),
        Some(Error::EpochMismatch)
    );
    for (name, error) in [
        ("ref_short_digest", Error::InvalidLength),
        ("ref_over_limit", Error::InvalidLength),
        ("ref_below_minimum", Error::InvalidLength),
        ("ref_overlong_length", Error::InvalidCbor),
    ] {
        assert_eq!(UnitRef::decode(&vector(name)), Err(error), "{name}");
    }
}
