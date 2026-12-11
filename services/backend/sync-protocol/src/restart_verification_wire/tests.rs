use super::*;

fn fixture(name: &str) -> Vec<u8> {
    crate::tests::fixture(
        include_str!("../../tests/vectors/restart_verification_v1.txt"),
        name,
    )
}

fn target() -> RestartTarget {
    RestartTarget {
        old_scope: crate::tests::scope(),
        cutover: [b'C'; 32],
        successor: "00000000-0000-4000-8000-000000000001".parse().unwrap(),
        first_entry_hash: [b'H'; 32],
    }
}

fn deadline() -> VerificationDeadline {
    VerificationDeadline {
        transaction: [b'V'; 32],
        expires: NonZeroU64::new(4_294_967_296).unwrap(),
    }
}

#[test]
fn issuance_and_status_use_the_same_target_but_distinct_actions() {
    for (name, request) in [
        ("start", RestartVerificationRequest::Start(target())),
        ("status", RestartVerificationRequest::Status(target())),
    ] {
        let wire = fixture(name);
        assert_eq!(request.encode().unwrap(), wire);
        assert_eq!(
            RestartVerificationRequest::decode(&wire)
                .unwrap()
                .encode()
                .unwrap(),
            wire
        );
    }
    let start = RestartVerificationRequest::Start(target());
    let issued = RestartVerificationReply::Issued(deadline());
    assert_eq!(issued.encode(&start).unwrap(), fixture("issued"));
    assert_eq!(
        RestartVerificationReply::decode(&start, &fixture("issued")).unwrap(),
        issued
    );

    let status = RestartVerificationRequest::Status(target());
    assert_eq!(
        RestartVerificationReply::decode(&status, &fixture("absent")).unwrap(),
        RestartVerificationReply::NotRecorded
    );
    for (code, state) in [
        VerificationState::Pending,
        VerificationState::Verified,
        VerificationState::Unusable,
        VerificationState::Consumed,
    ]
    .into_iter()
    .enumerate()
    {
        let reply = RestartVerificationReply::Recorded {
            deadline: deadline(),
            state,
        };
        let wire = fixture(&format!("state_{code}"));
        assert_eq!(reply.encode(&status).unwrap(), wire);
        assert_eq!(
            RestartVerificationReply::decode(&status, &wire).unwrap(),
            reply
        );
    }
    assert!(RestartVerificationReply::decode(&status, &fixture("state_4")).is_err());
    assert!(RestartVerificationReply::decode(&status, &fixture("issued")).is_err());
    assert!(
        RestartVerificationReply::NotRecorded
            .encode(&start)
            .is_err()
    );
}

#[test]
fn checks_exact_ascii_code_including_leading_zeroes() {
    let wire = fixture("verify");
    let request = RestartVerificationRequest::decode(&wire).unwrap();
    assert_eq!(request.encode().unwrap(), wire);
    let RestartVerificationRequest::Verify {
        scope,
        transaction,
        code,
    } = &request
    else {
        panic!("expected verification")
    };
    assert_eq!(
        (*scope, *transaction, code.as_bytes()),
        (target().old_scope, deadline().transaction, b"001234")
    );
    assert_eq!(
        RestartVerificationReply::Checked.encode(&request).unwrap(),
        fixture("checked")
    );
    assert_eq!(
        RestartVerificationReply::decode(&request, &fixture("checked")).unwrap(),
        RestartVerificationReply::Checked
    );
    for name in ["bad_code", "text_code", "same_copy"] {
        assert!(RestartVerificationRequest::decode(&fixture(name)).is_err());
    }
}

#[test]
fn rejects_wrong_scope_and_noncanonical_or_oversized_records() {
    let status = RestartVerificationRequest::Status(target());
    let mut wrong_scope = fixture("absent");
    wrong_scope[5] ^= 0x01;
    assert!(RestartVerificationReply::decode(&status, &wrong_scope).is_err());

    let mut trailing = fixture("start");
    trailing.push(0);
    let mut noncanonical = fixture("start");
    noncanonical.splice(1..2, [0x18, 0x01]);
    for invalid in [trailing, noncanonical, vec![0; MAX_RECORD_BYTES + 1]] {
        assert!(RestartVerificationRequest::decode(&invalid).is_err());
    }
}
