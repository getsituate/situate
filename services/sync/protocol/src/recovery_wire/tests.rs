use super::*;

fn wire(name: &str) -> Vec<u8> {
    crate::tests::fixture(
        include_str!("../../tests/vectors/recovery_wire_v1.txt"),
        name,
    )
}

#[test]
fn opening_carries_only_the_exact_recipient_bound_recovery_attachment() {
    let encoded = wire("open");
    let request = OpenRecoveryRequest::decode(&encoded).unwrap();
    assert_eq!(request.encode(), encoded);
    let bytes = wire("opening");
    let opening = RecoveryOpening::decode(request, &bytes).unwrap();
    assert_eq!(opening.encode(request).unwrap(), bytes);
    assert_eq!(opening.challenge.recipient, request.recipient);
    assert!(matches!(
        RecoveryOpening::decode(
            OpenRecoveryRequest {
                recipient: DeviceRecord {
                    signing_key: [0; 32],
                    ..request.recipient
                },
                ..request
            },
            &bytes,
        ),
        Err(Error::InvalidRecord)
    ));
    let mut altered = bytes;
    *altered.last_mut().unwrap() ^= 1;
    assert!(RecoveryOpening::decode(request, &altered).is_err());
}

#[cfg(feature = "verify")]
#[test]
fn a_structurally_valid_prefix_cannot_be_used_as_a_complete_chain() {
    let scope = OpenRecoveryRequest::decode(&wire("open")).unwrap().scope;
    let request = RecoveryLogRequest::new(scope, None, 128, None).unwrap();
    let page = RecoveryLogPage::decode(request, &wire("full_page"), None).unwrap();
    let key = crate::tests::fixture(
        include_str!("../../tests/vectors/recovery_challenge_v1.txt"),
        "genesis_key",
    )
    .try_into()
    .unwrap();
    let verified = page.verify_complete(scope, key, None).unwrap();
    assert_eq!(verified.tip(), (1, page.tip));
    let mut prefix = page;
    prefix.entries.pop();
    assert!(matches!(
        prefix.verify_complete(scope, key, None),
        Err(Error::PinNotReached)
    ));
}

#[test]
fn candidate_log_requires_its_fixed_challenge_tip_but_member_log_does_not() {
    let open = OpenRecoveryRequest::decode(&wire("open")).unwrap();
    let opening_bytes = wire("opening");
    let challenge = RecoveryOpening::decode(open, &opening_bytes)
        .unwrap()
        .challenge;
    let candidate = RecoveryLogRequest::new(open.scope, None, 128, Some(challenge.id)).unwrap();
    let member = RecoveryLogRequest::new(open.scope, None, 128, None).unwrap();
    assert_eq!(candidate.encode(), wire("candidate_log"));
    assert_eq!(member.encode(), wire("member_log"));
    assert_eq!(
        RecoveryLogRequest::decode(&wire("candidate_log")).unwrap(),
        candidate
    );
    assert_eq!(
        RecoveryLogRequest::decode(&wire("member_log")).unwrap(),
        member
    );
    assert!(RecoveryLogRequest::decode(&wire("wrong_purpose")).is_err());

    let page = wire("full_page");
    let decoded = RecoveryLogPage::decode(candidate, &page, Some(challenge.pin)).unwrap();
    assert_eq!(decoded.encode(candidate).unwrap(), page);
    assert!(decoded.entries[0].1.is_some());
    assert!(decoded.entries[1].1.is_none());
    assert_eq!(
        RecoveryLogPage::decode(member, &page, None).unwrap(),
        decoded
    );
    assert!(RecoveryLogPage::decode(candidate, &page, None).is_err());
    assert!(matches!(
        RecoveryLogPage::decode(candidate, &page, Some([0; 32])),
        Err(Error::PinMismatch)
    ));
    for invalid in ["unordered_page", "private_attachment", "empty_before_tip"] {
        assert!(RecoveryLogPage::decode(candidate, &wire(invalid), Some(challenge.pin)).is_err());
    }
}
