use std::num::NonZeroU64;

use situate_sync_protocol::{
    Error, PairingContext, PairingRole, PairingTranscript, PairingView, Scope,
};

use PairingRole::{Approver, Recipient};

#[cfg(feature = "client")]
#[path = "pairing_v1/envelope.rs"]
mod envelope;

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("vectors/pairing_v1.txt")
        .lines()
        .find_map(|line| {
            let (key, hex) = line.split_once(' ')?;
            (key == name).then_some(hex)
        })
        .unwrap_or_else(|| panic!("missing vector {name}"));
    let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty(), "odd-length vector {name}");
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn bytes32(name: &str) -> [u8; 32] {
    vector(name).try_into().unwrap()
}

fn view() -> PairingView {
    PairingView {
        scope: Scope::decode(&vector("scope")).unwrap(),
        context: PairingContext::decode(&vector("context")).unwrap(),
    }
}

fn committed(view: &PairingView) -> PairingTranscript {
    let mut transcript = PairingTranscript::new(*view).unwrap();
    transcript
        .record_commitment(
            view,
            Approver,
            view.context.approver.device,
            bytes32("commitment_a"),
        )
        .unwrap();
    transcript
        .record_commitment(
            view,
            Recipient,
            view.context.recipient.device,
            bytes32("commitment_b"),
        )
        .unwrap();
    transcript
}

#[test]
fn canonical_context_and_role_ordered_transcript_match_independent_vectors() {
    let view = view();
    assert_eq!(view.context.encode(), vector("context"));
    assert_eq!(view.context.attempt, [b'I'; 32]);
    assert_eq!(view.context.expires, 1_800_000_600);
    assert_eq!(view.context.pin, [b'P'; 32]);
    assert_eq!(view.context.epoch.get(), 24);
    assert_eq!(view.context.recovery_generation.get(), 256);
    let a = view.context.approver.device;
    let b = view.context.recipient.device;
    assert_eq!(a, "12345678-9abc-4def-8012-3456789abcde".parse().unwrap());
    assert_eq!(b, "0fedcba9-8765-4321-8000-112233445566".parse().unwrap());
    let salt_a = bytes32("salt_a");
    let salt_b = bytes32("salt_b");
    let c_a = view.salt_commitment(Approver, &salt_a);
    let c_b = view.salt_commitment(Recipient, &salt_b);
    assert_eq!(c_a, bytes32("commitment_a"));
    assert_eq!(c_b, bytes32("commitment_b"));
    assert_ne!(c_a, view.salt_commitment(Recipient, &salt_a));
    let phases = [(Approver, a, c_a, salt_a), (Recipient, b, c_b, salt_b)];
    for order in [[0, 1], [1, 0]] {
        let mut transcript = PairingTranscript::new(view).unwrap();
        assert!(transcript.comparison().is_none());
        for (role, sender, commitment, _) in order.map(|idx| phases[idx]) {
            for _ in 0..2 {
                transcript
                    .record_commitment(&view, role, sender, commitment)
                    .unwrap();
            }
            assert!(transcript.comparison().is_none());
        }
        for (step, (role, sender, _, salt)) in order.map(|idx| phases[idx]).into_iter().enumerate()
        {
            for _ in 0..2 {
                transcript
                    .record_opening(&view, role, sender, salt)
                    .unwrap();
            }
            assert_eq!(transcript.comparison().is_some(), step == 1);
        }
        transcript
            .record_commitment(&view, Approver, a, c_a)
            .unwrap();
        let comparison = transcript.comparison().unwrap();
        assert_eq!(comparison.view(), &view);
        assert_eq!(comparison.transcript_hash(), bytes32("transcript"));
        assert_eq!(comparison.code().as_bytes(), vector("code"));
    }
}

#[test]
fn decoder_rejects_noncanonical_and_malformed_contexts() {
    for (name, error) in [
        ("wrong_arity", Error::InvalidCbor),
        ("wrong_type", Error::InvalidCbor),
        ("short_pin", Error::InvalidLength),
        ("zero_epoch", Error::InvalidCbor),
        ("zero_generation", Error::InvalidCbor),
        ("invalid_uuid", Error::InvalidUuid),
        ("short_key", Error::InvalidLength),
        ("indefinite_array", Error::InvalidCbor),
        ("overlong_array", Error::InvalidCbor),
        ("overlong_epoch", Error::InvalidCbor),
        ("trailing_byte", Error::InvalidCbor),
    ] {
        assert_eq!(PairingContext::decode(&vector(name)), Err(error), "{name}");
    }
    let wire = vector("context");
    for end in 0..wire.len() {
        assert!(
            PairingContext::decode(&wire[..end]).is_err(),
            "prefix {end}"
        );
    }
}

#[test]
fn commitments_do_not_replay_across_views_even_if_relabelled() {
    let view = view();
    let a = view.context.approver.device;
    let salt = bytes32("salt_a");
    let changes: [fn(&mut PairingView); 15] = [
        |v| v.scope.service[0] ^= 1,
        |v| v.scope.account = v.context.approver.device,
        |v| v.scope.copy = v.context.approver.device,
        |v| v.context.attempt[0] ^= 1,
        |v| v.context.expires += 1,
        |v| v.context.pin[0] ^= 1,
        |v| v.context.epoch = NonZeroU64::MIN,
        |v| v.context.recovery_generation = NonZeroU64::MIN,
        |v| v.context.approver.device = v.scope.copy,
        |v| v.context.approver.signing_key[0] ^= 1,
        |v| v.context.approver.hpke_key[0] ^= 1,
        |v| v.context.recipient.device = v.scope.copy,
        |v| v.context.recipient.signing_key[0] ^= 1,
        |v| v.context.recipient.hpke_key[0] ^= 1,
        |v| std::mem::swap(&mut v.context.approver, &mut v.context.recipient),
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut changed = view;
        change(&mut changed);
        let mut transcript = committed(&view);
        assert_eq!(
            transcript.record_opening(&changed, Approver, a, salt),
            Err(Error::PairingViewMismatch),
            "change {index}"
        );
        assert_eq!(
            transcript.record_opening(&view, Approver, a, salt),
            Err(Error::PairingStopped)
        );
        assert!(transcript.comparison().is_none());

        let mut replay = committed(&changed);
        assert_eq!(
            replay.record_opening(&changed, Approver, changed.context.approver.device, salt),
            Err(Error::PairingOpeningMismatch),
            "change {index}"
        );
        assert!(replay.comparison().is_none());
    }
}

#[test]
fn role_reflection_is_rejected_at_identity_and_commitment_boundaries() {
    let view = view();
    let a = view.context.approver.device;
    let b = view.context.recipient.device;
    let c_a = bytes32("commitment_a");
    let salt_a = bytes32("salt_a");
    let mut transcript = PairingTranscript::new(view).unwrap();
    assert_eq!(
        transcript.record_commitment(&view, Recipient, a, c_a),
        Err(Error::PairingRoleMismatch)
    );
    assert_eq!(
        transcript.record_commitment(&view, Approver, a, c_a),
        Err(Error::PairingStopped)
    );
    assert!(transcript.comparison().is_none());

    let mut transcript = committed(&view);
    assert_eq!(
        transcript.record_opening(&view, Approver, b, salt_a),
        Err(Error::PairingRoleMismatch)
    );
    assert!(transcript.comparison().is_none());

    let mut transcript = PairingTranscript::new(view).unwrap();
    transcript
        .record_commitment(&view, Approver, a, c_a)
        .unwrap();
    transcript
        .record_commitment(&view, Recipient, b, c_a)
        .unwrap();
    transcript
        .record_opening(&view, Approver, a, salt_a)
        .unwrap();
    assert_eq!(
        transcript.record_opening(&view, Recipient, b, salt_a),
        Err(Error::PairingOpeningMismatch)
    );
    assert!(transcript.comparison().is_none());
}

#[test]
fn opening_before_both_commitments_stops_the_attempt() {
    let view = view();
    let a = view.context.approver.device;
    let b = view.context.recipient.device;
    for once_committed in [false, true] {
        let mut transcript = PairingTranscript::new(view).unwrap();
        if once_committed {
            transcript
                .record_commitment(&view, Approver, a, bytes32("commitment_a"))
                .unwrap();
        }
        assert_eq!(
            transcript.record_opening(&view, Approver, a, bytes32("salt_a")),
            Err(Error::PairingPhaseOutOfOrder)
        );
        assert_eq!(
            transcript.record_commitment(&view, Recipient, b, bytes32("commitment_b")),
            Err(Error::PairingStopped)
        );
        assert!(transcript.comparison().is_none());
    }
}

#[test]
fn changed_duplicate_poisons_pending_and_completed_transcripts() {
    let view = view();
    let a = view.context.approver.device;
    let b = view.context.recipient.device;
    for complete in [false, true] {
        for change_opening in [false, true] {
            let mut transcript = committed(&view);
            transcript
                .record_opening(&view, Approver, a, bytes32("salt_a"))
                .unwrap();
            if complete {
                transcript
                    .record_opening(&view, Recipient, b, bytes32("salt_b"))
                    .unwrap();
                assert!(transcript.comparison().is_some());
            }
            let conflict = if change_opening {
                transcript.record_opening(&view, Approver, a, bytes32("salt_b"))
            } else {
                transcript.record_commitment(&view, Approver, a, bytes32("commitment_b"))
            };
            assert_eq!(conflict, Err(Error::PairingPhaseConflict));
            assert_eq!(
                transcript.record_opening(&view, Recipient, b, bytes32("salt_b")),
                Err(Error::PairingStopped)
            );
            assert!(transcript.comparison().is_none());
        }
    }
}

#[test]
fn two_roles_cannot_share_a_device_id_or_either_enrolled_key() {
    let original = view();
    let approver = original.context.approver;
    for change in 0..3 {
        let mut view = original;
        match change {
            0 => view.context.recipient.device = approver.device,
            1 => view.context.recipient.signing_key = approver.signing_key,
            _ => view.context.recipient.hpke_key = approver.hpke_key,
        }
        assert!(matches!(
            PairingTranscript::new(view),
            Err(Error::PairingRoleMismatch)
        ));
    }
}
