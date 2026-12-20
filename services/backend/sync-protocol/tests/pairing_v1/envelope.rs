use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ring::signature::Ed25519KeyPair;
use situate_sync_protocol::{
    EntryBody, Head, PairingComparison, RecoveryRecord, Transition, UnitRef, VerifiedLog,
    pairing_envelope::{
        LocalPairingConfirmation, OpenedPairingCandidate, PairingEnvelope, PairingEpochKey,
        open_pairing_candidate, seal_pairing_envelope, sign_pairing_confirmation,
    },
};

use super::{Approver, Error, PairingTranscript, PairingView, Recipient, bytes32, view};

const CIPHERTEXT_BYTES: usize = 119;
const ENCAPSULATION_BYTES: usize = 32;
const SEALED_BYTES: usize = 1 + 2 + ENCAPSULATION_BYTES + 2 + CIPHERTEXT_BYTES;

const SENDER_SECRET: [u8; 32] =
    hex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
const RECIPIENT_SECRET: [u8; 32] =
    hex("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
const SENDER_SEED: [u8; 32] =
    hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
const RECIPIENT_SEED: [u8; 32] =
    hex("4ccd089b28ff96da9db6c346ec114e0f5b8a319f35aba624da8cf6ed4fb8a6fb");

const fn hex<const N: usize>(input: &str) -> [u8; N] {
    const fn digit(x: u8) -> u8 {
        match x {
            b'0'..=b'9' => x - b'0',
            b'a'..=b'f' => x - b'a' + 10,
            _ => panic!("invalid hex literal"),
        }
    }
    let input = input.as_bytes();
    assert!(input.len() == 2 * N);
    let mut out = [0; N];
    let mut i = 0;
    while i < N {
        out[i] = digit(input[2 * i]) * 16 + digit(input[2 * i + 1]);
        i += 1;
    }
    out
}

fn fixture(name: &str) -> Vec<u8> {
    let hex = include_str!("../vectors/pairing_envelope_v1.txt")
        .lines()
        .find_map(|line| {
            let (key, hex) = line.split_once(' ')?;
            (key == name).then_some(hex)
        })
        .unwrap_or_else(|| panic!("missing vector {name}"));
    hex.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn opened(view: PairingView, salt_b: [u8; 32]) -> PairingTranscript {
    let mut transcript = PairingTranscript::new(view).unwrap();
    let phases = [
        (Approver, view.context.approver.device, bytes32("salt_a")),
        (Recipient, view.context.recipient.device, salt_b),
    ];
    for (role, sender, salt) in phases {
        transcript
            .record_commitment(&view, role, sender, view.salt_commitment(role, &salt))
            .unwrap();
    }
    for (role, sender, salt) in phases {
        transcript
            .record_opening(&view, role, sender, salt)
            .unwrap();
    }
    transcript
}

#[test]
fn opens_openssl_envelope_and_rejects_signed_but_incorrect_hpke_messages() {
    let transcript = opened(view(), bytes32("salt_b"));
    let comparison = transcript.comparison().unwrap();
    let wire = fixture("valid");
    let envelope = PairingEnvelope::decode(&wire).unwrap();
    assert_eq!(envelope.encode(), wire);
    let confirmation = fixture("confirmation").try_into().unwrap();
    assert_eq!(
        sign_pairing_confirmation(
            &comparison,
            &Ed25519KeyPair::from_seed_unchecked(&RECIPIENT_SEED).unwrap(),
        ),
        Ok(confirmation),
    );
    let candidate =
        open_pairing_candidate(&comparison, &confirmation, &RECIPIENT_SECRET, &envelope).unwrap();
    assert_eq!(candidate.view, view());
    assert_eq!(candidate.content_key.as_slice(), fixture("content"));
    assert_eq!(candidate.genesis_signing_key.as_slice(), fixture("genesis"));
    assert_eq!(candidate.delivery_token.as_slice(), fixture("token"));

    for (name, error) in [
        ("wrong_info", Error::Authentication),
        ("wrong_aad", Error::Authentication),
        ("wrong_mode", Error::Authentication),
        ("wrong_sender", Error::Authentication),
        ("wrong_token", Error::Authentication),
        ("low_order_enc", Error::InvalidPublicKey),
    ] {
        let envelope = PairingEnvelope::decode(&fixture(name)).unwrap();
        assert_eq!(
            open_pairing_candidate(&comparison, &confirmation, &RECIPIENT_SECRET, &envelope).err(),
            Some(error),
            "{name}",
        );
    }
}

#[test]
fn rejects_a_different_local_scope_transcript_context_or_recipient() {
    let wire = fixture("valid");
    let envelope = PairingEnvelope::decode(&wire).unwrap();
    let confirmation = fixture("confirmation").try_into().unwrap();
    let mutations: [fn(&mut PairingView); 9] = [
        |v| v.scope.service[0] ^= 1,
        |v| v.scope.account = "ca112233-4455-4677-8899-aabbccddeeff".parse().unwrap(),
        |v| v.scope.copy = "01000000-0000-4000-8000-000000000001".parse().unwrap(),
        |v| v.context.pin[0] ^= 1,
        |v| v.context.attempt[0] ^= 1,
        |v| v.context.epoch = 25.try_into().unwrap(),
        |v| v.context.recovery_generation = 257.try_into().unwrap(),
        |v| v.context.approver.signing_key[0] ^= 1,
        |v| v.context.recipient.hpke_key[0] ^= 1,
    ];
    for mutate in mutations {
        let mut local = view();
        mutate(&mut local);
        let pairing = opened(local, bytes32("salt_b"));
        assert_eq!(
            open_pairing_candidate(
                &pairing.comparison().unwrap(),
                &confirmation,
                &RECIPIENT_SECRET,
                &envelope
            )
            .err(),
            Some(Error::PairingViewMismatch),
        );
    }
    let changed = opened(view(), [0; 32]);
    assert_eq!(
        open_pairing_candidate(
            &changed.comparison().unwrap(),
            &confirmation,
            &RECIPIENT_SECRET,
            &envelope
        )
        .err(),
        Some(Error::PairingViewMismatch),
    );
    let pairing = opened(view(), bytes32("salt_b"));
    let comparison = pairing.comparison().unwrap();
    assert_eq!(
        open_pairing_candidate(&comparison, &[0; 64], &RECIPIENT_SECRET, &envelope).err(),
        Some(Error::InvalidSignature),
    );
    assert_eq!(
        open_pairing_candidate(&comparison, &confirmation, &SENDER_SECRET, &envelope).err(),
        Some(Error::PairingRoleMismatch),
    );
}

#[test]
fn envelope_rejects_noncanonical_shapes_and_wire_tampering() {
    let wire = fixture("valid");
    for end in 0..wire.len() {
        assert!(PairingEnvelope::decode(&wire[..end]).is_err());
    }
    assert_eq!(
        PairingEnvelope::decode(&[&wire[..], &[0]].concat()).err(),
        Some(Error::InvalidCbor)
    );
    assert_eq!(
        PairingEnvelope::decode(&[&[0x98, 2], &wire[1..]].concat()).err(),
        Some(Error::InvalidCbor)
    );

    let pairing = opened(view(), bytes32("salt_b"));
    let comparison = pairing.comparison().unwrap();
    let confirmation = fixture("confirmation").try_into().unwrap();
    for (index, error) in [
        (wire.len() - SEALED_BYTES - 1, Error::InvalidSignature),
        (wire.len() - 1, Error::Authentication),
    ] {
        let mut corrupt = wire.clone();
        corrupt[index] ^= 1;
        let envelope = PairingEnvelope::decode(&corrupt).unwrap();
        assert_eq!(
            open_pairing_candidate(&comparison, &confirmation, &RECIPIENT_SECRET, &envelope).err(),
            Some(error),
        );
    }
}

fn genesis(local: PairingView, key: &Ed25519KeyPair) -> VerifiedLog {
    let creator = local.context.approver;
    let record = RecoveryRecord {
        epoch: 1.try_into().unwrap(),
        generation: 1.try_into().unwrap(),
        id: [4; 32],
        recovery_key: local.context.recipient.signing_key,
        ciphertext_hash: [5; 32],
    };
    let entry = EntryBody {
        actor: creator.device,
        operation: [6; 32],
        transition: Transition::Genesis {
            creator,
            record_hash: record.hash(&local.scope),
            restart: None,
        },
    }
    .sign(&local.scope, key)
    .unwrap();
    VerifiedLog::from_genesis(local.scope, creator.signing_key, &entry, record).unwrap()
}

fn publish(log: &mut VerifiedLog, key: &Ed25519KeyPair) {
    let counter = (log.tip().0 + 1) as u8;
    let entry = EntryBody {
        actor: log.creator().device,
        operation: [counter; 32],
        transition: Transition::Publication {
            counter: u64::from(counter).try_into().unwrap(),
            previous: log.tip().1,
            head: Head::new(
                [counter; 32],
                UnitRef::new([counter; 32], 256, [7; 32]).unwrap(),
                vec![],
                log.head().map(Head::git_target),
                [counter; 20],
            )
            .unwrap(),
        },
    }
    .sign(log.scope(), key)
    .unwrap();
    log.replay_publication(&entry).unwrap();
}

fn live_view(log: &VerifiedLog) -> PairingView {
    let mut local = view();
    local.context.expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 600;
    local.context.pin = log.tip().1;
    local.context.epoch = log.record().epoch;
    local.context.recovery_generation = log.record().generation;
    local.context.approver = *log.creator();
    local
}

#[test]
fn confirmed_initial_creator_seals_only_with_local_keys_and_fresh_encapsulation() {
    let approver = Ed25519KeyPair::from_seed_unchecked(&SENDER_SEED).unwrap();
    let mut log = genesis(view(), &approver);
    publish(&mut log, &approver);
    let local = live_view(&log);
    let pairing = opened(local, bytes32("salt_b"));
    let comparison = pairing.comparison().unwrap();
    let recipient = Ed25519KeyPair::from_seed_unchecked(&RECIPIENT_SEED).unwrap();
    let confirmation = sign_pairing_confirmation(&comparison, &recipient).unwrap();
    let joined = Instant::now();
    let key = || PairingEpochKey {
        scope: &local.scope,
        epoch: local.context.epoch,
        content_key: &[42; 32],
    };
    let seal = |confirmation, signing, secret, material| {
        let local =
            LocalPairingConfirmation::record_after_user_comparison(&comparison, joined).unwrap();
        seal_pairing_envelope(
            &comparison,
            local,
            confirmation,
            &log,
            signing,
            secret,
            material,
        )
    };
    for (signature, signing, secret, material, error) in [
        (
            [0; 64],
            &approver,
            &SENDER_SECRET,
            key(),
            Error::InvalidSignature,
        ),
        (
            confirmation,
            &recipient,
            &SENDER_SECRET,
            key(),
            Error::PairingRoleMismatch,
        ),
        (
            confirmation,
            &approver,
            &RECIPIENT_SECRET,
            key(),
            Error::PairingRoleMismatch,
        ),
        (
            confirmation,
            &approver,
            &SENDER_SECRET,
            PairingEpochKey {
                epoch: 25.try_into().unwrap(),
                ..key()
            },
            Error::EpochMismatch,
        ),
    ] {
        assert_eq!(
            seal(signature, signing, secret, material).err(),
            Some(error),
        );
    }

    let seal_fresh = || {
        seal(confirmation, &approver, &SENDER_SECRET, key())
            .unwrap()
            .encode()
    };
    let open = |wire: &[u8]| -> OpenedPairingCandidate {
        let envelope = PairingEnvelope::decode(wire).unwrap();
        open_pairing_candidate(&comparison, &confirmation, &RECIPIENT_SECRET, &envelope).unwrap()
    };
    let (a, b) = (seal_fresh(), seal_fresh());
    let encapsulation = |wire: &[u8]| {
        let end = wire.len() - 2 - CIPHERTEXT_BYTES;
        end - ENCAPSULATION_BYTES..end
    };
    assert_ne!(a[encapsulation(&a)], b[encapsulation(&b)]);
    let (a, b) = (open(&a), open(&b));
    assert_eq!(*a.content_key, *key().content_key);
    assert_eq!(a.genesis_signing_key, log.creator().signing_key);
    assert!(a.delivery_token.as_slice() != b.delivery_token.as_slice());
}

#[test]
fn refuses_to_seal_after_tip_advances_in_the_same_epoch() {
    let signer = Ed25519KeyPair::from_seed_unchecked(&SENDER_SEED).unwrap();
    let mut log = genesis(view(), &signer);
    publish(&mut log, &signer);
    let pairing = opened(live_view(&log), bytes32("salt_b"));
    let comparison = pairing.comparison().unwrap();
    let local = LocalPairingConfirmation::record_after_user_comparison(&comparison, Instant::now())
        .unwrap();
    publish(&mut log, &signer);
    assert_eq!(log.record().epoch, comparison.view().context.epoch);
    assert_eq!(
        log.record().generation,
        comparison.view().context.recovery_generation
    );
    assert_ne!(log.tip().1, comparison.view().context.pin);
    assert_eq!(
        seal_for_log(&comparison, local, &log, &signer).err(),
        Some(Error::PairingViewMismatch)
    );
}

#[test]
fn refuses_unpublished_log_or_different_scope_epoch_generation_or_creator() {
    let signer = Ed25519KeyPair::from_seed_unchecked(&SENDER_SEED).unwrap();
    let mut log = genesis(view(), &signer);
    let try_seal = |local_view, log: &VerifiedLog| {
        let pairing = opened(local_view, bytes32("salt_b"));
        let comparison = pairing.comparison().unwrap();
        let local =
            LocalPairingConfirmation::record_after_user_comparison(&comparison, Instant::now())
                .unwrap();
        seal_for_log(&comparison, local, log, &signer).err()
    };
    assert_eq!(
        try_seal(live_view(&log), &log),
        Some(Error::PairingViewMismatch)
    );
    publish(&mut log, &signer);
    type ViewMutation = fn(&mut PairingView);
    let cases: [(ViewMutation, Error); 6] = [
        (|v| v.scope.service[0] ^= 1, Error::PairingViewMismatch),
        (
            |v| v.context.epoch = 2.try_into().unwrap(),
            Error::EpochMismatch,
        ),
        (
            |v| v.context.recovery_generation = 2.try_into().unwrap(),
            Error::PairingViewMismatch,
        ),
        (
            |v| v.context.approver.device = "ca112233-4455-4677-8899-aabbccddeeff".parse().unwrap(),
            Error::PairingRoleMismatch,
        ),
        (
            |v| v.context.approver.signing_key[0] ^= 1,
            Error::PairingRoleMismatch,
        ),
        (
            |v| v.context.approver.hpke_key[0] ^= 1,
            Error::PairingRoleMismatch,
        ),
    ];
    for (mutate, error) in cases {
        let mut local = live_view(&log);
        mutate(&mut local);
        assert_eq!(try_seal(local, &log), Some(error));
    }
}

#[test]
fn local_confirmation_cannot_move_to_another_transcript_or_outlive_either_deadline() {
    let signer = Ed25519KeyPair::from_seed_unchecked(&SENDER_SEED).unwrap();
    let mut log = genesis(view(), &signer);
    publish(&mut log, &signer);
    let live = live_view(&log);
    let a = opened(live, bytes32("salt_b"));
    let b = opened(live, [0; 32]);
    let joined = Instant::now();
    let comparison = a.comparison().unwrap();
    let local =
        LocalPairingConfirmation::record_after_user_comparison(&comparison, joined).unwrap();
    assert_eq!(
        seal_for_log(&b.comparison().unwrap(), local, &log, &signer).err(),
        Some(Error::PairingViewMismatch)
    );

    let too_old = joined - Duration::from_secs(600);
    assert_eq!(
        LocalPairingConfirmation::record_after_user_comparison(&comparison, too_old).err(),
        Some(Error::PairingStopped)
    );
    let mut expired = live;
    expired.context.expires = 0;
    let expired = opened(expired, bytes32("salt_b"));
    assert_eq!(
        LocalPairingConfirmation::record_after_user_comparison(
            &expired.comparison().unwrap(),
            joined
        )
        .err(),
        Some(Error::PairingStopped)
    );
}

fn seal_for_log(
    comparison: &PairingComparison<'_>,
    local_confirmation: LocalPairingConfirmation,
    log: &VerifiedLog,
    approver: &Ed25519KeyPair,
) -> Result<PairingEnvelope, Error> {
    let recipient = Ed25519KeyPair::from_seed_unchecked(&RECIPIENT_SEED).unwrap();
    let confirmation = sign_pairing_confirmation(comparison, &recipient).unwrap();
    seal_pairing_envelope(
        comparison,
        local_confirmation,
        confirmation,
        log,
        approver,
        &SENDER_SECRET,
        PairingEpochKey {
            scope: &comparison.view().scope,
            epoch: comparison.view().context.epoch,
            content_key: &[42; 32],
        },
    )
}
