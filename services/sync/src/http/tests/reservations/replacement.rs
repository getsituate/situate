use ring::signature::{Ed25519KeyPair, KeyPair};
use situate_sync_protocol::{
    EntryBody, EntryReceipt, GenesisAttachment, RecoveryKey, RecoveryReplacementRequest, Scope,
    SignedEntry, Transition, create_recovery,
};

use super::*;

pub(super) async fn replace_after_first_publication(
    app: &Router,
    owner: &str,
    scope: Scope,
    first: &SignedEntry,
) -> (RecoveryReplacementRequest, [u8; 32], RecoveryKey) {
    let signer = Ed25519KeyPair::from_seed_unchecked(&[1; 32]).unwrap();
    let (key, envelope) = create_recovery(
        &scope,
        1.try_into().unwrap(),
        2.try_into().unwrap(),
        &[1; 32],
        &signer.public_key().as_ref().try_into().unwrap(),
    )
    .unwrap();
    let entry = EntryBody {
        actor: first.body().actor,
        operation: [0x73; 32],
        transition: Transition::RecoveryReplacement {
            counter: 2.try_into().unwrap(),
            previous: first.hash(&scope),
            record_hash: envelope.record.hash(&scope),
        },
    }
    .sign(&scope, &signer)
    .unwrap();
    let tip = entry.hash(&scope);
    let request = RecoveryReplacementRequest::submit(
        scope,
        entry,
        GenesisAttachment {
            record: envelope.record,
            ciphertext: &envelope.ciphertext,
        },
    )
    .unwrap();
    let response = call_records(app, Some(owner), CBOR, request.encode()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let receipt = to_bytes(response.into_body(), 128).await.unwrap();
    assert_eq!(
        request.decode_receipt(&receipt).unwrap(),
        EntryReceipt::Committed { entry_hash: tip }
    );
    (request, tip, key)
}
