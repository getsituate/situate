use std::num::NonZeroU64;

use super::*;

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn uuid(byte: u8) -> UuidV4 {
    let mut bytes = [byte; 16];
    bytes[6..10].copy_from_slice(&[0x40, 0, 0x80, 0]);
    UuidV4::from_bytes(bytes).unwrap()
}

fn scope() -> Scope {
    Scope {
        service: [0x11; 32],
        account: uuid(0x22),
        copy: uuid(0x33),
    }
}

#[test]
fn preserves_deletion_bytes_and_digest_but_rejects_retired_requests() {
    let expected = unhex(concat!(
        "84018358201111111111111111111111111111111111111111111111111111111111111111",
        "50222222222222400080002222222222225033333333333340008000333333333333",
        "18218258205555555555555555555555555555555555555555555555555555555555555555",
        "815066666666666640008000666666666666",
    ));
    assert_eq!(
        CopyManagementRequest::decode(&expected),
        Err(Error::InvalidCbor)
    );
    let mut lookup = expected[..71].to_vec();
    let mut delete = lookup.clone();
    delete.extend([0x18, 35, 0x82, 0x58, 32]);
    delete.extend([7; 32]);
    delete.extend([0x81, 0x58, 32]);
    delete.extend([8; 32]);
    let request = CopyManagementRequest::Delete {
        scope: scope(),
        operation: [7; 32],
        verification: [8; 32],
    };
    assert_eq!(request.encode(), delete);
    assert_eq!(
        request.input_digest(uuid(0x44)).unwrap().as_slice(),
        unhex("8240b4e379f45aef8064d3cef95dcd73e56c0feeec62b578eb0b59a988a7981c")
    );
    lookup.extend([0x18, 51, 0x82, 0x18, 33, 0x58, 32]);
    lookup.extend([7; 32]);
    assert_eq!(
        CopyManagementRequest::decode(&lookup),
        Err(Error::InvalidCbor)
    );
}

#[test]
fn deletion_verification_and_receipts_are_distinct_and_scoped() {
    let start = CopyManagementRequest::StartDeletion { scope: scope() };
    let delete = CopyManagementRequest::Delete {
        scope: scope(),
        operation: [7; 32],
        verification: [8; 32],
    };
    let lookup = CopyManagementRequest::ReadReceipt {
        scope: scope(),
        action: CopyManagementAction::Delete,
        operation: [7; 32],
    };
    for request in [start, delete, lookup] {
        assert_eq!(
            CopyManagementRequest::decode(&request.encode()),
            Ok(request)
        );
    }
    let issued = CopyManagementReply::VerificationIssued(VerificationDeadline {
        transaction: [8; 32],
        expires: NonZeroU64::new(600).unwrap(),
    });
    assert_eq!(
        start.decode_reply(&start.encode_reply(issued).unwrap()),
        Ok(issued)
    );
    assert!(delete.encode_reply(issued).is_err());
    assert!(
        delete
            .encode_reply(CopyManagementReply::NotRecorded)
            .is_err()
    );
    let mut absent = lookup
        .encode_reply(CopyManagementReply::NotRecorded)
        .unwrap();
    assert!(delete.decode_reply(&absent).is_err());
    assert!(
        CopyManagementRequest::ReadReceipt {
            scope: Scope {
                copy: uuid(0x77),
                ..scope()
            },
            action: CopyManagementAction::Delete,
            operation: [7; 32],
        }
        .decode_reply(&absent)
        .is_err()
    );
    absent.push(0);
    assert!(lookup.decode_reply(&absent).is_err());
    let committed = delete.encode_reply(CopyManagementReply::Committed).unwrap();
    assert!(committed.ends_with(&[0x82, 0, 0xf6]));
}
