use super::*;

const SERVICE: Id = [0x11; 32];
const OPERATION: Id = [0x22; 32];
const ACCOUNT_BYTES: [u8; 16] = [
    0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x46, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
];
const COPY_BYTES: [u8; 16] = [
    0x12, 0x22, 0x32, 0x42, 0x42, 0x52, 0x42, 0x72, 0x82, 0x92, 0xa2, 0xb2, 0xc2, 0xd2, 0xe2, 0xf2,
];

fn prefix(account: bool, action: u8) -> Vec<u8> {
    let mut bytes = vec![0x84, 0x01, 0x83, 0x58, 0x20];
    bytes.extend(SERVICE);
    if account {
        bytes.push(0x50);
        bytes.extend(ACCOUNT_BYTES);
    } else {
        bytes.push(0xf6);
    }
    bytes.extend([0xf6, 0x18, action]);
    bytes
}

fn scope() -> AccountScope {
    AccountScope {
        service: SERVICE,
        account: UuidV4::from_bytes(ACCOUNT_BYTES).unwrap(),
    }
}

#[test]
fn encodes_and_decodes_bootstrap_requests_as_canonical_arrays() {
    let identify = ReservationRequest::Identify { service: SERVICE };
    let mut expected = prefix(false, 0x34);
    expected.push(0x80);
    assert_eq!(identify.encode(), expected);
    assert_eq!(ReservationRequest::decode(&expected), Ok(identify));

    let reserve = ReservationRequest::Reserve {
        scope: scope(),
        operation: OPERATION,
    };
    let mut expected = prefix(true, 0x20);
    expected.extend([0x82, 0x58, 0x20]);
    expected.extend(OPERATION);
    expected.push(0x80);
    assert_eq!(reserve.encode(), expected);
    assert_eq!(ReservationRequest::decode(&expected), Ok(reserve));

    let receipt = ReservationRequest::ReadReceipt {
        scope: scope(),
        operation: OPERATION,
    };
    let mut expected = prefix(true, 0x33);
    expected.extend([0x82, 0x18, 0x20, 0x58, 0x20]);
    expected.extend(OPERATION);
    assert_eq!(receipt.encode(), expected);
    assert_eq!(ReservationRequest::decode(&expected), Ok(receipt));
}

#[test]
fn requires_supported_actions_and_exact_scope_and_payload() {
    let mut wrong_scope = prefix(true, 0x34);
    wrong_scope.push(0x80);
    let mut wrong_version = ReservationRequest::Identify { service: SERVICE }.encode();
    wrong_version[1] = 2;
    let mut noncanonical = ReservationRequest::Identify { service: SERVICE }.encode();
    noncanonical.splice(1..2, [0x18, 0x01]);
    let mut wrong_action = prefix(true, 0x33);
    wrong_action.extend([0x82, 0x18, 0x23, 0x58, 0x20]);
    wrong_action.extend(OPERATION);
    let mut trailing = ReservationRequest::Identify { service: SERVICE }.encode();
    trailing.push(0x00);
    for input in [
        wrong_scope,
        wrong_version,
        noncanonical,
        wrong_action,
        trailing,
    ] {
        assert_eq!(ReservationRequest::decode(&input), Err(Error::InvalidCbor));
    }
}

#[test]
fn matches_response_route_and_does_not_confuse_absence_with_rejection() {
    let identify = ReservationRequest::Identify { service: SERVICE };
    let identity = ReservationResponse::Identity(SessionIdentity {
        account: scope().account,
        device: UuidV4::from_bytes(COPY_BYTES).unwrap(),
    });
    let mut expected = prefix(false, 0x34);
    expected.extend([0x82, 0x50]);
    expected.extend(ACCOUNT_BYTES);
    expected.push(0x50);
    expected.extend(COPY_BYTES);
    assert_eq!(identity.encode(identify), Ok(expected.clone()));
    assert_eq!(
        ReservationResponse::decode(identify, &expected),
        Ok(identity)
    );
    assert_eq!(
        ReservationResponse::decode(
            ReservationRequest::Identify {
                service: [0x33; 32]
            },
            &expected
        ),
        Err(Error::InvalidCbor)
    );

    let receipt = ReservationRequest::ReadReceipt {
        scope: scope(),
        operation: OPERATION,
    };
    let reserve = ReservationRequest::Reserve {
        scope: scope(),
        operation: OPERATION,
    };
    let mut expected = prefix(true, 0x33);
    expected.extend([0x82, 0x00, 0x50]);
    expected.extend(COPY_BYTES);
    let committed = ReservationResponse::Receipt(ReservationReceipt::Committed {
        copy: UuidV4::from_bytes(COPY_BYTES).unwrap(),
    });
    assert_eq!(committed.encode(receipt), Ok(expected.clone()));
    assert_eq!(
        ReservationResponse::decode(receipt, &expected),
        Ok(committed)
    );
    assert_eq!(
        ReservationResponse::decode(reserve, &expected),
        Err(Error::InvalidCbor)
    );
    let mut absent = prefix(true, 0x33);
    absent.extend([0x81, 0x02]);
    let not_recorded = ReservationResponse::Receipt(ReservationReceipt::NotRecorded);
    assert_eq!(not_recorded.encode(receipt), Ok(absent.clone()));
    assert_eq!(
        ReservationResponse::decode(receipt, &absent),
        Ok(not_recorded)
    );
    assert_eq!(not_recorded.encode(reserve), Err(Error::InvalidCbor));
}
