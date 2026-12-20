use super::*;
use situate_sync_protocol::{VerifiedLog, open_recovery};

fn attempt(operation: u8) -> (Scope, UuidV4, SetupDraft) {
    let scope = Scope {
        service: [1; 32],
        account: "7ed69152-b6b5-48d3-83f8-dcc2d33183ca".parse().unwrap(),
        copy: "2bbe1d65-1206-4824-8fd6-7d5972daca80".parse().unwrap(),
    };
    let device = "7bca847d-870d-44c9-9384-9f49186e8455".parse().unwrap();
    (
        scope,
        device,
        SetupDraft::new(Uuid::new_v4(), scope, device, [operation; 32]).unwrap(),
    )
}

#[test]
fn saved_key_opens_the_exact_genesis_for_the_selected_copy() {
    let (scope, device, draft) = attempt(12);
    let (shown, printed) = draft.show();
    let confirmed = shown.confirm_saved();
    let submitted = confirmed.genesis_submission().unwrap();
    assert_eq!(confirmed.device, device);
    assert_eq!(submitted.scope(), scope);
    assert_eq!(submitted.entry().body().operation, [12; 32]);
    let recovery = RecoveryKey::parse(&printed).unwrap();
    let opened = open_recovery(&scope, &recovery, submitted.attachment()).unwrap();
    assert_eq!(*opened.content_key, *confirmed.content_key);
    let verified = VerifiedLog::from_genesis(
        scope,
        opened.genesis_signing_key,
        submitted.entry(),
        submitted.attachment().record,
    )
    .unwrap();
    let signing = Ed25519KeyPair::from_seed_unchecked(&*confirmed.signing_seed).unwrap();
    let recipient =
        LocalRecoveryRecipient::from_local_keys(device, &signing, &confirmed.hpke_secret).unwrap();
    assert_eq!(verified.creator(), &recipient.record());
    assert_eq!(verified.tip().0, 0);
    assert!(verified.head().is_none());
    assert!(
        open_recovery(
            &Scope {
                copy: device,
                ..scope
            },
            &recovery,
            submitted.attachment()
        )
        .is_err()
    );
}

#[test]
fn discarding_the_displayed_key_does_not_make_it_valid_for_a_new_attempt() {
    let (_, _, discarded) = attempt(12);
    let (discarded, first_key) = discarded.show();
    drop(discarded);
    let (scope, _, new) = attempt(13);
    let (shown, second_key) = new.show();
    assert_ne!(*first_key, *second_key);
    let confirmed = shown.confirm_saved();
    let submitted = confirmed.genesis_submission().unwrap();
    assert!(
        open_recovery(
            &scope,
            &RecoveryKey::parse(&first_key).unwrap(),
            submitted.attachment()
        )
        .is_err()
    );
}
