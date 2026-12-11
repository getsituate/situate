use super::*;

fn fixture<const N: usize>(name: &str) -> [u8; N] {
    let encoded = include_str!("../../tests/vectors/recovery_v1.txt")
        .lines()
        .find_map(|line| line.split_once('=').filter(|(key, _)| *key == name))
        .unwrap()
        .1;
    assert_eq!(encoded.len(), N * 2);
    std::array::from_fn(|index| u8::from_str_radix(&encoded[index * 2..index * 2 + 2], 16).unwrap())
}

fn scope() -> Scope {
    Scope {
        service: [0x33; 32],
        account: "00112233-4455-4677-8899-aabbccddeeff".parse().unwrap(),
        copy: "10112233-4455-4677-8899-aabbccddeeff".parse().unwrap(),
    }
}

const EXAMPLE_KEY: &str =
    "situate-r1-000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const CONTENT_KEY: [u8; 32] = [0x88; 32];

fn vector_envelope(scope: &Scope, key: &RecoveryKey) -> RecoveryEnvelope {
    seal(
        scope,
        key,
        NonZeroU64::MIN,
        NonZeroU64::new(2).unwrap(),
        std::array::from_fn(|index| (32 + index) as u8),
        &CONTENT_KEY,
        &fixture("genesis_pub"),
    )
    .unwrap()
}

#[test]
fn seals_and_opens_an_independently_generated_recovery_envelope() {
    let scope = scope();
    let key = RecoveryKey::parse(EXAMPLE_KEY).unwrap();
    assert_eq!(key.for_export().as_str(), EXAMPLE_KEY);
    let envelope = vector_envelope(&scope, &key);
    assert_eq!(envelope.ciphertext, fixture("ciphertext"));
    assert_eq!(envelope.record.encode(), fixture::<106>("record"));
    assert_eq!(envelope.record.hash(&scope), fixture("record_hash"));
    let opened = open_recovery(
        &scope,
        &key,
        GenesisAttachment {
            record: RecoveryRecord::decode(&fixture::<106>("record")).unwrap(),
            ciphertext: &fixture("ciphertext"),
        },
    )
    .unwrap();
    assert_eq!(*opened.content_key, CONTENT_KEY);
    assert_eq!(opened.genesis_signing_key, fixture("genesis_pub"));
}

#[test]
fn rejects_modified_records_and_ciphertext_even_after_public_digest_is_recomputed() {
    let scope = scope();
    let key = RecoveryKey::parse(EXAMPLE_KEY).unwrap();
    let envelope = vector_envelope(&scope, &key);
    let other_key = RecoveryKey::parse(&format!("{PREFIX}{}", "aa".repeat(32))).unwrap();
    let wrong_key = GenesisAttachment {
        record: envelope.record,
        ciphertext: &envelope.ciphertext,
    };
    assert!(matches!(
        open_recovery(&scope, &other_key, wrong_key),
        Err(Error::Authentication)
    ));

    let mut wrong_epoch = envelope.record;
    wrong_epoch.epoch = NonZeroU64::new(2).unwrap();
    assert!(matches!(
        open_recovery(
            &scope,
            &key,
            GenesisAttachment {
                record: wrong_epoch,
                ciphertext: &envelope.ciphertext,
            }
        ),
        Err(Error::Authentication)
    ));

    let mut ciphertext = envelope.ciphertext;
    ciphertext[0] ^= 1;
    let mut rehashed = envelope.record;
    rehashed.ciphertext_hash = RecoveryRecord::ciphertext_hash(&scope, &ciphertext);
    assert!(matches!(
        open_recovery(
            &scope,
            &key,
            GenesisAttachment {
                record: rehashed,
                ciphertext: &ciphertext,
            }
        ),
        Err(Error::Authentication)
    ));

    let different_copy = Scope {
        copy: "20112233-4455-4677-8899-aabbccddeeff".parse().unwrap(),
        ..scope
    };
    rehashed.ciphertext_hash =
        RecoveryRecord::ciphertext_hash(&different_copy, &envelope.ciphertext);
    assert!(matches!(
        open_recovery(
            &different_copy,
            &key,
            GenesisAttachment {
                record: rehashed,
                ciphertext: &envelope.ciphertext,
            }
        ),
        Err(Error::Authentication)
    ));
}

#[test]
fn replacements_generate_distinct_keys_and_ids() {
    let scope = scope();
    let (old, first) = create_recovery(
        &scope,
        NonZeroU64::MIN,
        NonZeroU64::MIN,
        &CONTENT_KEY,
        &fixture("genesis_pub"),
    )
    .unwrap();
    let (new, second) = create_recovery(
        &scope,
        NonZeroU64::MIN,
        NonZeroU64::new(2).unwrap(),
        &CONTENT_KEY,
        &fixture("genesis_pub"),
    )
    .unwrap();
    assert!(old.for_export().as_str() != new.for_export().as_str());
    assert_ne!(first.record.id, second.record.id);
    let current = GenesisAttachment {
        record: second.record,
        ciphertext: &second.ciphertext,
    };
    assert!(matches!(
        open_recovery(&scope, &old, current),
        Err(Error::Authentication)
    ));
    assert_eq!(
        *open_recovery(&scope, &new, current).unwrap().content_key,
        CONTENT_KEY
    );
}

#[test]
fn accepts_only_the_exact_printed_key_encoding() {
    for input in [
        format!("{PREFIX}{}", "AA".repeat(32)),
        EXAMPLE_KEY.to_ascii_uppercase(),
        format!("{EXAMPLE_KEY} "),
        format!(" {EXAMPLE_KEY}"),
        format!("{PREFIX}{}", "æ".repeat(32)),
        format!("{PREFIX}{}", "0".repeat(63)),
    ] {
        assert!(matches!(
            RecoveryKey::parse(&input),
            Err(Error::Authentication)
        ));
    }
}
