use super::*;
use crate::{Scope, tests::log_fixture as fixture};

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

    let page = CreatorLogPage {
        tip: fixture("genesis_hash").try_into().unwrap(),
        genesis: Some((
            SignedEntry::decode(&fixture("genesis")).unwrap(),
            RecoveryRecord::decode(&fixture("record")).unwrap(),
        )),
        publication: None,
    };
    assert_eq!(page.encode(request).unwrap(), fixture("genesis_page"));
    assert_eq!(
        CreatorLogPage::decode(request, &fixture("genesis_page")).unwrap(),
        page
    );
    let mut altered = fixture("genesis_page");
    *altered.last_mut().unwrap() ^= 1;
    assert!(CreatorLogPage::decode(request, &altered).is_err());
    assert!(CreatorLogPage::decode(request, &fixture("genesis_empty_page")).is_err());
    let anchored = ProvisionalLogRequest::new(scope, Some(page.tip), 1).unwrap();
    assert!(CreatorLogPage::decode(anchored, &fixture("genesis_page")).is_err());
    assert!(
        CreatorLogPage::decode(anchored, &fixture("genesis_empty_page"))
            .unwrap()
            .genesis
            .is_none()
    );
}

#[test]
fn returns_the_published_tip_on_every_page_with_contiguous_entries() {
    let scope = Scope::decode(&fixture("scope")).unwrap();
    let genesis = SignedEntry::decode(&fixture("genesis")).unwrap();
    let record = RecoveryRecord::decode(&fixture("record")).unwrap();
    let publication = SignedEntry::decode(&fixture("publication")).unwrap();
    let tip = fixture("publication_hash").try_into().unwrap();
    let first = Some((genesis.clone(), record));
    let last = Some(publication);
    for (name, anchor, limit, genesis, publication) in [
        ("published_log", None, 128, first.clone(), last.clone()),
        ("published_log_first_page", None, 1, first, None),
        (
            "published_log_next_page",
            Some(genesis.hash(&scope)),
            1,
            None,
            last,
        ),
    ] {
        let request = ProvisionalLogRequest::new(scope, anchor, limit).unwrap();
        let page = CreatorLogPage {
            tip,
            genesis,
            publication,
        };
        let vector = fixture(name);
        assert_eq!(page.encode(request).unwrap(), vector);
        assert_eq!(CreatorLogPage::decode(request, &vector).unwrap(), page);
    }
}

#[cfg(feature = "verify")]
#[test]
fn complete_pages_require_an_independent_key_and_cannot_roll_back_a_saved_tip() {
    let scope = Scope::decode(&fixture("scope")).unwrap();
    let read = ProvisionalLogRequest::new(scope, None, 2).unwrap();
    let genesis_key = fixture("rfc8032_key").try_into().unwrap();
    let published = CreatorLogPage::decode(read, &fixture("published_log")).unwrap();
    let prior = CreatorLogPage::decode(read, &fixture("genesis_page")).unwrap();
    let pin = crate::LogPin {
        counter: 1,
        hash: published.tip,
    };
    assert_eq!(
        published
            .verify_complete(scope, genesis_key, Some(pin))
            .unwrap()
            .tip(),
        (1, published.tip)
    );
    assert!(matches!(
        prior.verify_complete(scope, genesis_key, Some(pin)),
        Err(Error::PinNotReached)
    ));
    assert!(matches!(
        published.verify_complete(scope, [0; 32], None),
        Err(Error::InvalidSigner)
    ));

    let fake_entry =
        SignedEntry::from_parts(published.publication.unwrap().body().clone(), [0; 64]).unwrap();
    let fake_tip = fake_entry.hash(&scope);
    let forged = CreatorLogPage {
        tip: fake_tip,
        publication: Some(fake_entry),
        ..published
    };
    assert!(matches!(
        forged.verify_complete(scope, genesis_key, None),
        Err(Error::InvalidSignature)
    ));
}

#[test]
fn refuses_inconsistent_page_contents_and_incomplete_full_pages() {
    let scope = Scope::decode(&fixture("scope")).unwrap();
    let full = ProvisionalLogRequest::new(scope, None, 128).unwrap();
    let first = ProvisionalLogRequest::new(scope, None, 1).unwrap();
    let different_anchor = ProvisionalLogRequest::new(scope, Some([0x38; 32]), 1).unwrap();
    assert!(CreatorLogPage::decode(full, &fixture("published_log_first_page")).is_err());
    assert!(CreatorLogPage::decode(first, &fixture("published_log")).is_err());
    assert!(CreatorLogPage::decode(different_anchor, &fixture("published_log_next_page")).is_err());
    let mut altered = fixture("published_log");
    altered[76] ^= 0x01;
    assert!(CreatorLogPage::decode(full, &altered).is_err());
    assert!(matches!(
        CreatorLogPage::decode(full, &vec![0; MAX_CREATOR_LOG_PAGE_BYTES + 1]),
        Err(Error::InvalidLength)
    ));
}
