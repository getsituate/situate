use std::num::NonZeroU64;

use situate_sync_protocol::{
    RestartAction, RestartReceipt, RestartRequest, RestartVerificationReply,
    RestartVerificationRequest, VerificationDeadline, VerificationState,
};

use super::*;

mod cutover;

const SUCCESSOR: &str = "fedcba9876544210b123456789abcdef";
const LOST: &[u8] = b"";

fn verification_vector(name: &str) -> &'static str {
    fixture(
        include_str!(
            "../../../../../../../../../services/backend/sync-protocol/tests/vectors/restart_verification_v1.txt"
        ),
        name,
    )
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn restart_records_exchange_exact_requests_and_distinguish_uncertain_mutations() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = client.records(data.path(), vault, ADDRESS).unwrap();

    let scope = Scope {
        copy: UuidV4::from_bytes(unhex(COPY).try_into().unwrap()).unwrap(),
        ..Scope::decode(&unhex(vector("scope"))).unwrap()
    };
    let successor = UuidV4::from_bytes(unhex(SUCCESSOR).try_into().unwrap()).unwrap();
    let prefix = format!("8401835820{NAMESPACE}50{ACCOUNT}50{COPY}");
    let reserve = RestartRequest::Reserve {
        scope,
        operation: [b'R'; 32],
        old_tip: [b'T'; 32],
        cutover: [b'C'; 32],
    };
    let reserve_request = format!(
        "{prefix}1824825820{}825820{}5820{}",
        "52".repeat(32),
        "54".repeat(32),
        "43".repeat(32)
    );
    assert_eq!(
        exchange_record(
            &mut tls,
            &reserve_request,
            &canonical_reply(&format!("{prefix}182482008250{SUCCESSOR}19012c")),
            records.restart(&reserve),
        )
        .await,
        Ok(RestartReceipt::Reserved {
            successor,
            expires: NonZeroU64::new(300).unwrap(),
        })
    );

    let cutover = RestartRequest::Cutover {
        scope,
        operation: [b'C'; 32],
        old_tip: [b'T'; 32],
        successor,
        verification: [b'V'; 32],
        entry: Box::new(SignedEntry::decode(&unhex(vector("restart_publication"))).unwrap()),
    };
    let cutover_request = format!(
        "{prefix}1825825820{}845820{}50{SUCCESSOR}5820{}{}",
        "43".repeat(32),
        "54".repeat(32),
        "56".repeat(32),
        vector("restart_publication")
    );
    assert_eq!(
        exchange_record(&mut tls, &cutover_request, LOST, records.restart(&cutover)).await,
        Err(RecordError::Indeterminate)
    );
    let lookup = RestartRequest::ReadReceipt {
        scope,
        action: RestartAction::Cutover,
        operation: [b'C'; 32],
    };
    let lookup_request = format!("{prefix}18338218255820{}", "43".repeat(32));
    let entry_hash = vector("restart_publication_hash");
    assert_eq!(
        exchange_record(
            &mut tls,
            &lookup_request,
            &canonical_reply(&format!("{prefix}183382008250{SUCCESSOR}5820{entry_hash}")),
            records.restart(&lookup),
        )
        .await,
        Ok(RestartReceipt::Committed {
            successor,
            entry_hash: unhex(entry_hash).try_into().unwrap(),
        })
    );
    assert_eq!(
        exchange_record(
            &mut tls,
            &lookup_request,
            &canonical_reply(&format!("{prefix}18338102")),
            records.restart(&lookup),
        )
        .await,
        Ok(RestartReceipt::NotRecorded)
    );
    assert_eq!(
        exchange_record(
            &mut tls,
            &cutover_request,
            &canonical_reply(&format!(
                "{prefix}182582008250{SUCCESSOR}5820{}",
                "00".repeat(32)
            )),
            records.restart(&cutover),
        )
        .await,
        Err(RecordError::Indeterminate)
    );
    tls.stop().await;
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn restart_verification_records_use_original_transaction_and_bound_replies() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let credentials = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(credentials.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = client.records(data.path(), vault, ADDRESS).unwrap();
    let deadline = VerificationDeadline {
        transaction: [b'V'; 32],
        expires: NonZeroU64::new(1 << 32).unwrap(),
    };
    for (request, reply, expected) in [
        (
            "start",
            "issued",
            Ok(RestartVerificationReply::Issued(deadline)),
        ),
        ("verify", "checked", Ok(RestartVerificationReply::Checked)),
        (
            "status",
            "absent",
            Ok(RestartVerificationReply::NotRecorded),
        ),
        (
            "status",
            "state_1",
            Ok(RestartVerificationReply::Recorded {
                deadline,
                state: VerificationState::Verified,
            }),
        ),
        ("status", "state_4", Err(RecordError::ReadFailed)),
        ("start", "checked", Err(RecordError::Indeterminate)),
    ] {
        let wire = verification_vector(request);
        let typed = RestartVerificationRequest::decode(&unhex(wire)).unwrap();
        assert_eq!(
            exchange_record(
                &mut tls,
                wire,
                &canonical_reply(verification_vector(reply)),
                records.restart_verification(&typed),
            )
            .await,
            expected
        );
    }
    let status = verification_vector("status");
    let request = RestartVerificationRequest::decode(&unhex(status)).unwrap();
    let mut large = b"HTTP/1.1 200 OK\r\nContent-Type: application/vnd.situate.sync+cbor\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n101\r\n".to_vec();
    large.extend([0; 257]);
    large.extend(b"\r\n0\r\n\r\n");
    assert_eq!(
        exchange_record(
            &mut tls,
            status,
            &large,
            records.restart_verification(&request)
        )
        .await,
        Err(RecordError::ReadFailed)
    );
    tls.stop().await;
}
