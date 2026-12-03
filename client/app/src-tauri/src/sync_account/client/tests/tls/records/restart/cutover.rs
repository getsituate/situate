use ring::signature::Ed25519KeyPair;
use situate_core::{
    sync_mutation_journal::MutationJournal,
    sync_pin::{Pin, PinScope, PinStore},
};
use situate_sync_protocol::{ManagementCode, RecoveryRecord};
use uuid::Uuid;

use super::*;
use crate::sync_account::restart::{
    CutoverAttempt, PreparedRestart, RestartError, Successor, cutover, verify_email,
};

const OLD_COPY: &str = "ab0abc00000040008000000000000000";
const EXPIRES: &str = "1b0000000100000000";

fn original() -> (Pin, Successor) {
    let scope = Scope::decode(&unhex(vector("scope"))).unwrap();
    let source = Pin {
        scope: PinScope {
            binding: Uuid::from_u128(42),
            service: scope.service,
            account: Uuid::from_bytes(*scope.account.as_bytes()),
            copy: Uuid::from_slice(&unhex(OLD_COPY)).unwrap(),
            device: Uuid::from_slice(&unhex(DEVICE)).unwrap(),
        },
        genesis_key: [b'O'; 32],
        counter: 1,
        entry_hash: [b'T'; 32],
        epoch: NonZeroU64::MIN,
        recovery_generation: NonZeroU64::MIN,
        head_revision: Some([b'P'; 32]),
        key_ref: None,
    };
    let successor = Successor {
        copy: scope.copy,
        genesis_key: unhex(vector("rfc8032_key")).try_into().unwrap(),
        genesis: SignedEntry::decode(&unhex(vector("restart_genesis"))).unwrap(),
        descriptor: RecoveryRecord::decode(&unhex(vector("record"))).unwrap(),
        first: SignedEntry::decode(&unhex(vector("restart_publication"))).unwrap(),
    };
    (source, successor)
}

async fn script<T>(
    tls: &mut TlsFixture,
    exchanges: &[(&str, &[u8])],
    operation: impl Future<Output = T>,
) -> T {
    let ((), result) = tokio::join!(
        async {
            for (request, response) in exchanges {
                let mut hex = String::new();
                for byte in *response {
                    write!(hex, "{byte:02x}").unwrap();
                }
                let hex = if hex.is_empty() { "-" } else { &hex };
                tls.input
                    .write_all(format!("a records {request} {hex}\n").as_bytes())
                    .await
                    .unwrap();
                assert_eq!(tls.read().await, json!({"recordRequest": true}));
            }
        },
        operation
    );
    result
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn restart_cutover_reopens_exact_intent_and_requires_matching_receipt_and_chain() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = || client.records(data.path(), vault.clone(), ADDRESS).unwrap();
    let (source, successor) = original();
    let prepared = PreparedRestart::new(source, [b'C'; 32], successor).unwrap();
    let pins = PinStore::open(data.path(), source.scope).unwrap();
    pins.initialize_new(&source).unwrap();
    let journal = MutationJournal::open(data.path(), source.scope.binding).unwrap();

    let identify = format!("8401835820{NAMESPACE}f6f61834");
    let identity = format!("{identify}80");
    let identify_ok = canonical_reply(&format!("{identify}8250{ACCOUNT}50{DEVICE}"));
    let identify_ok = (identity.as_str(), identify_ok.as_slice());
    let old = format!("8401835820{NAMESPACE}50{ACCOUNT}50{OLD_COPY}");
    let new = format!("8401835820{NAMESPACE}50{ACCOUNT}50{SUCCESSOR}");
    let cut = "43".repeat(32);
    let tx = "56".repeat(32);
    let hash = vector("restart_publication_hash");
    let status = format!("{old}1838835820{cut}50{SUCCESSOR}5820{hash}");
    let recorded =
        |state: u8| canonical_reply(&format!("{old}183884015820{tx}{EXPIRES}{state:02x}"));
    let verify = format!("{old}1836825820{tx}46303031323334");
    let deadline = VerificationDeadline {
        transaction: [b'V'; 32],
        expires: NonZeroU64::new(1 << 32).unwrap(),
    };
    let wrong_owner = canonical_reply(&format!("{identify}8250{ACCOUNT}50{SUCCESSOR}"));
    let checked = || {
        verify_email(
            records(),
            data.path(),
            &prepared,
            Some(deadline),
            ManagementCode::from_bytes(*b"001234").unwrap(),
        )
    };
    let denied = script(&mut tls, &[(&identity, &wrong_owner)], checked()).await;
    assert!(matches!(
        denied,
        Err(RestartError::Transport(RecordError::InvalidInput))
    ));
    let lost_check = script(
        &mut tls,
        &[identify_ok, (&status, &recorded(0)), (&verify, LOST)],
        checked(),
    )
    .await;
    assert!(matches!(
        lost_check,
        Err(RestartError::Transport(RecordError::Indeterminate))
    ));
    assert!(journal.pending().unwrap().is_none());
    let approval = script(
        &mut tls,
        &[
            identify_ok,
            (&status, &recorded(1)),
            (&verify, &canonical_reply(&format!("{old}183680"))),
        ],
        checked(),
    )
    .await
    .unwrap();
    assert!(journal.pending().unwrap().is_none());

    let submit = format!(
        "{old}1825825820{cut}845820{}50{SUCCESSOR}5820{tx}{}",
        "54".repeat(32),
        vector("restart_publication")
    );
    let result = script(
        &mut tls,
        &[identify_ok, (&status, &recorded(1)), (&submit, LOST)],
        cutover(
            records(),
            data.path(),
            &prepared,
            CutoverAttempt::ConfirmReplacement(Box::new(approval)),
        ),
    )
    .await;
    assert!(matches!(
        result,
        Err(RestartError::Transport(RecordError::Indeterminate))
    ));
    assert_eq!(journal.pending().unwrap().unwrap().body(), unhex(&submit));
    assert!(pins.load().unwrap() == source);

    let lookup = format!("{old}18338218255820{cut}");
    let absent = canonical_reply(&format!("{old}18338102"));
    let forbidden = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    let (reopened, mut successor) = original();
    let first = successor.first.clone();
    let mut other = first.body().clone();
    other.operation = [b'X'; 32];
    let key = Ed25519KeyPair::from_seed_unchecked(&unhex(vector("rfc8032_seed"))).unwrap();
    let successor_scope = Scope::decode(&unhex(vector("scope"))).unwrap();
    successor.first = other.sign(&successor_scope, &key).unwrap();
    let changed = PreparedRestart::new(reopened, [b'C'; 32], successor).unwrap();
    let changed_retry = cutover(
        records(),
        data.path(),
        &changed,
        CutoverAttempt::RetryOriginal,
    );
    assert!(matches!(
        script(&mut tls, &[identify_ok], changed_retry).await,
        Err(RestartError::InvalidIntent)
    ));
    let (_, successor) = original();
    let prepared = PreparedRestart::new(reopened, [b'C'; 32], successor).unwrap();
    let lookup_only = || cutover(records(), data.path(), &prepared, CutoverAttempt::Lookup);
    let committed = canonical_reply(&format!("{old}183382008250{SUCCESSOR}5820{hash}"));
    let wrong = canonical_reply(&format!(
        "{old}183382008250{SUCCESSOR}5820{}",
        "00".repeat(32)
    ));
    for reply in [&absent, &wrong] {
        let result = script(&mut tls, &[identify_ok, (&lookup, reply)], lookup_only()).await;
        assert!(matches!(result, Err(RestartError::Unconfirmed)));
    }
    let lookup_rejected = canonical_reply(&format!("{old}1833820100"));
    let looked_up = script(
        &mut tls,
        &[identify_ok, (&lookup, &lookup_rejected)],
        lookup_only(),
    )
    .await;
    assert!(matches!(looked_up, Err(RestartError::Unconfirmed)));
    assert_eq!(journal.pending().unwrap().unwrap().body(), unhex(&submit));

    let result = script(
        &mut tls,
        &[identify_ok, (&lookup, forbidden)],
        lookup_only(),
    )
    .await;
    assert!(matches!(
        result,
        Err(RestartError::Transport(RecordError::Rejected(
            StatusCode::FORBIDDEN
        )))
    ));

    let retry = || {
        cutover(
            records(),
            data.path(),
            &prepared,
            CutoverAttempt::RetryOriginal,
        )
    };
    let result = script(
        &mut tls,
        &[identify_ok, (&lookup, &absent), (&status, &recorded(2))],
        retry(),
    )
    .await;
    assert!(matches!(result, Err(RestartError::VerificationUnavailable)));

    let exact_rejected = canonical_reply(&format!("{old}1825820100"));
    let terminal = script(
        &mut tls,
        &[
            identify_ok,
            (&lookup, &lookup_rejected),
            (&submit, &exact_rejected),
        ],
        retry(),
    )
    .await;
    assert!(matches!(
        terminal,
        Err(RestartError::Rejected(
            situate_sync_protocol::ReservationRejection::StaleState
        ))
    ));
    assert_eq!(journal.pending().unwrap().unwrap().body(), unhex(&submit));

    let log_request = format!("{new}182982f602");
    let genesis = vector("restart_genesis");
    let record = vector("record");
    let genesis_only = canonical_reply(&format!(
        "{new}1829825820{}8182{genesis}{record}",
        vector("restart_genesis_hash")
    ));
    let submit_ok = canonical_reply(&format!("{old}182582008250{SUCCESSOR}5820{hash}"));
    let result = script(
        &mut tls,
        &[
            identify_ok,
            (&lookup, &absent),
            (&status, &recorded(1)),
            (&submit, &submit_ok),
            (&log_request, &genesis_only),
        ],
        retry(),
    )
    .await;
    assert!(matches!(result, Err(RestartError::Unconfirmed)));
    assert_eq!(journal.pending().unwrap().unwrap().body(), unhex(&submit));
    assert!(pins.load().unwrap() == source);

    let published = canonical_reply(&format!(
        "{new}1829825820{hash}8282{genesis}{record}82{}f6",
        vector("restart_publication")
    ));
    let proof = script(
        &mut tls,
        &[
            identify_ok,
            (&lookup, &committed),
            (&log_request, &published),
        ],
        lookup_only(),
    )
    .await
    .unwrap();
    let (old_pin, operation, chain, pin) = proof.into_parts();
    assert!(old_pin == source && pins.load().unwrap() == source);
    assert_eq!(operation, [b'C'; 32]);
    assert_eq!(pin.counter, 1);
    assert_eq!(pin.hash.as_slice(), unhex(hash));
    assert_eq!(chain.tip(), (pin.counter, pin.hash));
    assert_eq!(chain.head().unwrap().revision(), [b'R'; 32]);
    assert_eq!(journal.pending().unwrap().unwrap().body(), unhex(&submit));
    tls.stop().await;
}

#[test]
fn restart_rejects_successor_for_a_different_predecessor_or_first_entry() {
    let (mut source, successor) = original();
    source.entry_hash = [b'X'; 32];
    assert!(matches!(
        PreparedRestart::new(source, [b'C'; 32], successor),
        Err(RestartError::InvalidIntent)
    ));
    let (source, mut successor) = original();
    successor.first = SignedEntry::decode(&unhex(vector("publication"))).unwrap();
    assert!(matches!(
        PreparedRestart::new(source, [b'C'; 32], successor),
        Err(RestartError::Protocol(_))
    ));
}
