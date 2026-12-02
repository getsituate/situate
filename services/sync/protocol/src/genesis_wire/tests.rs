use super::*;

fn fixture(name: &str) -> Vec<u8> {
    let hex = include_str!("../../tests/vectors/log_v1.txt")
        .lines()
        .find_map(|line| line.split_once(' ').filter(|(key, _)| *key == name))
        .unwrap()
        .1;
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

#[test]
fn ordinary_genesis_and_receipt_lookup_match_independent_bytes() {
    let scope = Scope::decode(&fixture("scope")).unwrap();
    let entry = SignedEntry::decode(&fixture("genesis")).unwrap();
    let attachment_bytes = fixture("attachment");
    let attachment = GenesisAttachment::decode(&attachment_bytes).unwrap();
    let submission = GenesisRequest::Submit(Box::new(
        GenesisSubmission::new(scope, entry, attachment).unwrap(),
    ));
    let submitted = fixture("genesis_submit");
    assert_eq!(submission.encode(), submitted);
    assert_eq!(GenesisRequest::decode(&submitted).unwrap(), submission);
    assert_eq!(submission.operation(), [b'G'; 32]);

    let committed = GenesisReceipt::Committed {
        entry_hash: fixture("genesis_hash").try_into().unwrap(),
    };
    let committed_bytes = fixture("genesis_committed");
    assert_eq!(committed.encode(&submission).unwrap(), committed_bytes);
    assert_eq!(
        GenesisReceipt::decode(&submission, &committed_bytes).unwrap(),
        committed
    );

    let lookup = GenesisRequest::ReadReceipt {
        scope,
        operation: submission.operation(),
    };
    let lookup_bytes = fixture("genesis_receipt_lookup");
    assert_eq!(lookup.encode(), lookup_bytes);
    assert_eq!(GenesisRequest::decode(&lookup_bytes).unwrap(), lookup);
    assert_eq!(
        GenesisReceipt::NotRecorded.encode(&lookup).unwrap(),
        fixture("genesis_receipt_pending")
    );
    assert_eq!(
        GenesisReceipt::decode(&lookup, &fixture("genesis_receipt_pending")).unwrap(),
        GenesisReceipt::NotRecorded
    );
}

#[test]
fn provisional_pages_use_the_exact_anchor_and_only_public_log_metadata() {
    let scope = Scope::decode(&fixture("scope")).unwrap();
    let request = ProvisionalLogRequest::new(scope, None, 128).unwrap();
    assert_eq!(request.encode(), fixture("genesis_read_log"));
    assert_eq!(
        ProvisionalLogRequest::decode(&request.encode()).unwrap(),
        request
    );
    assert!(ProvisionalLogRequest::new(scope, None, 0).is_err());
    assert!(ProvisionalLogRequest::new(scope, None, 129).is_err());

    let page = ProvisionalLogPage {
        tip: fixture("genesis_hash").try_into().unwrap(),
        genesis: Some((
            SignedEntry::decode(&fixture("genesis")).unwrap(),
            RecoveryRecord::decode(&fixture("record")).unwrap(),
        )),
    };
    assert_eq!(page.encode(request).unwrap(), fixture("genesis_page"));
    assert_eq!(
        ProvisionalLogPage::decode(request, &fixture("genesis_page")).unwrap(),
        page
    );
    let mut altered = fixture("genesis_page");
    *altered.last_mut().unwrap() ^= 1;
    assert!(ProvisionalLogPage::decode(request, &altered).is_err());
    assert!(ProvisionalLogPage::decode(request, &fixture("genesis_empty_page")).is_err());
    let anchored = ProvisionalLogRequest::new(scope, Some(page.tip), 1).unwrap();
    assert!(ProvisionalLogPage::decode(anchored, &fixture("genesis_page")).is_err());
    assert!(
        ProvisionalLogPage::decode(anchored, &fixture("genesis_empty_page"))
            .unwrap()
            .genesis
            .is_none()
    );
}

#[test]
fn rejects_unsupported_envelopes_wrong_kind_and_surplus_or_short_bytes() {
    let submitted = fixture("genesis_submit");
    let mut overlong = submitted.clone();
    overlong.push(0);
    let mut alternate_encoding = submitted.clone();
    alternate_encoding.splice(1..2, [0x18, 0x01]);
    let mut wrong_kind = submitted
        [..submitted.len() - fixture("genesis").len() - fixture("attachment").len()]
        .to_vec();
    wrong_kind.extend(fixture("publication"));
    wrong_kind.extend(fixture("attachment"));
    for malformed in [
        overlong.as_slice(),
        alternate_encoding.as_slice(),
        wrong_kind.as_slice(),
    ] {
        assert!(GenesisRequest::decode(malformed).is_err());
    }
    for len in 0..submitted.len() {
        assert!(GenesisRequest::decode(&submitted[..len]).is_err());
    }
    assert!(matches!(
        GenesisRequest::decode(&[0; MAX_GENESIS_REQUEST_BYTES + 1]),
        Err(Error::InvalidLength)
    ));
}

#[test]
fn does_not_confuse_absence_wrong_scope_or_a_different_entry_with_the_submitted_result() {
    let submitted = fixture("genesis_submit");
    let request = GenesisRequest::decode(&submitted).unwrap();
    let lookup = GenesisRequest::ReadReceipt {
        scope: request.scope(),
        operation: request.operation(),
    };
    let mut wrong_scope = fixture("genesis_committed");
    wrong_scope[5] ^= 0x01;
    let mut different_entry = fixture("genesis_committed");
    *different_entry.last_mut().unwrap() ^= 0x01;
    assert!(GenesisReceipt::decode(&request, &wrong_scope).is_err());
    assert!(GenesisReceipt::decode(&request, &different_entry).is_err());
    assert!(GenesisReceipt::decode(&lookup, &fixture("genesis_committed")).is_err());
    assert!(GenesisReceipt::NotRecorded.encode(&request).is_err());

    let refused = GenesisReceipt::Rejected(ReservationRejection::UnusableProof);
    assert_eq!(
        GenesisReceipt::decode(&request, &refused.encode(&request).unwrap()).unwrap(),
        refused
    );
}
