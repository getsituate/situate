use std::num::NonZeroU64;

use super::*;
use crate::{EntryBody, Head, MAX_PAYLOAD_REFS, MAX_UNIT_BYTES, ReservationRejection, UnitRef};

use crate::tests::log_fixture as fixture;

#[test]
fn publication_and_scoped_receipts_match_independent_vectors() {
    let scope = Scope::decode(&fixture("scope")).unwrap();
    let entry = SignedEntry::decode(&fixture("publication")).unwrap();
    let publish = PublicationRequest::publish(scope, entry.clone()).unwrap();
    let encoded = fixture("publish");
    assert_eq!(publish.encode(), encoded);
    assert_eq!(PublicationRequest::decode(&encoded).unwrap(), publish);
    assert_eq!(publish.entry(), Some(&entry));
    let committed = EntryReceipt::Committed {
        entry_hash: fixture("publication_hash").try_into().unwrap(),
    };
    assert_eq!(
        publish.encode_receipt(committed).unwrap(),
        fixture("publish_reply")
    );
    assert_eq!(
        publish.decode_receipt(&fixture("publish_reply")).unwrap(),
        committed
    );

    let lookup = PublicationRequest::read_receipt(scope, entry.body().operation);
    assert_eq!(lookup.encode(), fixture("publish_lookup"));
    assert_eq!(
        PublicationRequest::decode(&fixture("publish_lookup")).unwrap(),
        lookup
    );
    assert_eq!(lookup.operation(), [b'G'; 32]);
    let missing = EntryReceipt::Rejected(ReservationRejection::MissingMaterial);
    assert_eq!(
        lookup.encode_receipt(missing).unwrap(),
        fixture("publish_missing")
    );
    assert_eq!(
        lookup.decode_receipt(&fixture("publish_missing")).unwrap(),
        missing
    );
}

#[test]
fn rejects_other_actions_nonempty_attachments_and_different_results() {
    for name in ["genesis_submit", "genesis_receipt_lookup", "put_unit"] {
        assert!(PublicationRequest::decode(&fixture(name)).is_err());
    }
    let canonical = fixture("publish");
    let request = PublicationRequest::decode(&canonical).unwrap();
    for len in 0..canonical.len() {
        assert!(PublicationRequest::decode(&canonical[..len]).is_err());
    }
    let mut with_attachment = canonical;
    *with_attachment.last_mut().unwrap() = 0x81;
    with_attachment.push(0xf6);
    assert!(PublicationRequest::decode(&with_attachment).is_err());
    assert!(request.encode_receipt(EntryReceipt::NotRecorded).is_err());
    let mut unrelated_commit = fixture("publish_reply");
    *unrelated_commit.last_mut().unwrap() ^= 1;
    assert!(request.decode_receipt(&unrelated_commit).is_err());
    assert!(request.decode_receipt(&fixture("publish_missing")).is_err());
}

#[test]
fn permits_the_largest_supported_head_within_the_carrier_bound() {
    let scope = Scope::decode(&fixture("scope")).unwrap();
    let payload = (0..MAX_PAYLOAD_REFS)
        .map(|index| {
            let mut id = [0; 32];
            id[..2].copy_from_slice(&(index as u16).to_be_bytes());
            UnitRef::new(id, MAX_UNIT_BYTES, [0x61; 32]).unwrap()
        })
        .collect();
    let manifest = UnitRef::new([0xee; 32], MAX_UNIT_BYTES, [0x62; 32]).unwrap();
    let head = Head::new([0x30; 32], manifest, payload, Some([1; 20]), [2; 20]).unwrap();
    let body = EntryBody {
        actor: scope.account,
        operation: [0x63; 32],
        transition: Transition::Publication {
            counter: NonZeroU64::MAX,
            previous: [0x64; 32],
            head,
        },
    };
    let entry = SignedEntry::from_parts(body, [0; 64]).unwrap();
    let request = PublicationRequest::publish(scope, entry).unwrap();
    let encoded = request.encode();
    assert!(encoded.len() <= MAX_PUBLICATION_REQUEST_BYTES);
    assert_eq!(PublicationRequest::decode(&encoded).unwrap(), request);
    assert!(matches!(
        PublicationRequest::decode(&vec![0; MAX_PUBLICATION_REQUEST_BYTES + 1]),
        Err(Error::InvalidLength)
    ));
}
