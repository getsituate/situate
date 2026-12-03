use situate_sync_protocol::{PairingLogRequest, PairingRequest, PairingResponse, PairingView};

use super::*;

fn wire(name: &str) -> &'static str {
    fixture(
        include_str!(
            "../../../../../../../../../services/sync/protocol/tests/vectors/pairing_admission_v1.txt"
        ),
        name,
    )
}

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn transports_exact_pairing_admission_and_refuses_misbound_replies() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = client.records(data.path(), vault, ADDRESS).unwrap();

    let open = PairingRequest::decode(&unhex(wire("open"))).unwrap();
    let response = exchange_record(
        &mut tls,
        wire("open"),
        &canonical_reply(wire("opened")),
        records.pairing(&open),
    )
    .await
    .unwrap();
    let PairingResponse::Opened(context) = response else {
        panic!()
    };
    let view = PairingView {
        scope: open.scope,
        context,
    };
    let read = PairingLogRequest::decode(&unhex(wire("candidate_log"))).unwrap();
    let page = exchange_record(
        &mut tls,
        wire("candidate_log"),
        &canonical_reply(wire("candidate_page")),
        records.read_pairing_log(read, &view),
    )
    .await
    .unwrap();
    assert_eq!(page.tip, context.pin);
    assert_eq!(
        exchange_record(
            &mut tls,
            wire("candidate_log"),
            &canonical_reply(wire("admitted_page")),
            records.read_pairing_log(read, &view)
        )
        .await,
        Err(RecordError::ReadFailed)
    );
    let wrong = PairingView {
        context: situate_sync_protocol::PairingContext {
            attempt: [0; 32],
            ..context
        },
        ..view
    };
    assert_eq!(
        records.read_pairing_log(read, &wrong).await,
        Err(RecordError::InvalidInput)
    );

    let phase = PairingRequest::decode(&unhex(wire("read4"))).unwrap();
    assert_eq!(
        exchange_record(
            &mut tls,
            wire("read4"),
            &canonical_reply(wire("phase1")),
            records.pairing(&phase)
        )
        .await,
        Err(RecordError::ReadFailed)
    );
    let write = PairingRequest::decode(&unhex(wire("write4"))).unwrap();
    assert_eq!(
        exchange_record(
            &mut tls,
            wire("write4"),
            &canonical_reply(wire("written")),
            records.pairing(&write)
        )
        .await,
        Ok(PairingResponse::Written)
    );
    let cancel = PairingRequest::decode(&unhex(wire("cancel"))).unwrap();
    assert_eq!(
        exchange_record(
            &mut tls,
            wire("cancel"),
            &canonical_reply(wire("missing")),
            records.pairing(&cancel)
        )
        .await,
        Err(RecordError::Indeterminate)
    );

    let packet = unhex(wire("admit"));
    let request = PairingRequest::decode(&packet).unwrap();
    assert_eq!(
        records.pairing(&request).await,
        Err(RecordError::InvalidInput)
    );
    let mut edited = packet.clone();
    *edited.last_mut().unwrap() ^= 1;
    assert_eq!(
        records.post_pairing_admission(&request, &edited).await,
        Err(RecordError::InvalidInput)
    );
    assert_eq!(
        exchange_record(
            &mut tls,
            wire("admit"),
            b"",
            records.post_pairing_admission(&request, &packet)
        )
        .await,
        Err(RecordError::Indeterminate)
    );
    let lookup = PairingRequest::decode(&unhex(wire("lookup_admission"))).unwrap();
    assert_eq!(
        exchange_record(
            &mut tls,
            wire("lookup_admission"),
            &canonical_reply(wire("admission_unknown")),
            records.pairing(&lookup)
        )
        .await,
        Ok(PairingResponse::Admission(EntryReceipt::NotRecorded))
    );
    let admitted = exchange_record(
        &mut tls,
        wire("admit"),
        &canonical_reply(wire("admitted")),
        records.post_pairing_admission(&request, &packet),
    )
    .await
    .unwrap();
    assert_eq!(
        admitted,
        EntryReceipt::Committed {
            entry_hash: unhex(wire("entry_hash")).try_into().unwrap()
        }
    );
    tls.stop().await;
}
