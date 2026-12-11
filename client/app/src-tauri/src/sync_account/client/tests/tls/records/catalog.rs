use reqwest::StatusCode;
use situate_sync_protocol::{
    CopyCatalogRequest, CopyCatalogRow, CopyCatalogState, CopyDeviceStatus, MAX_COPY_CATALOG_BYTES,
};

use super::*;

#[tokio::test]
#[ignore = "requires Python 3 and OpenSSL CLI to generate ephemeral private TLS fixtures"]
async fn transports_bound_catalog_pages_and_fails_closed() {
    let pki = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let vault_dir = tempfile::tempdir().unwrap();
    let vault = Arc::new(TestVault(vault_dir.path().to_owned()));
    let mut tls = TlsFixture::start(pki.path());
    let launch = tls.read().await;
    let client = fixture_client(&launch, "a", NAMESPACE);
    sign_in(&mut tls, "a", &client, data.path(), &vault).await;
    let records = client.records(data.path(), vault, ADDRESS).unwrap();
    let wire = |name| {
        fixture(
            include_str!(
                "../../../../../../../../../services/backend/sync-protocol/tests/vectors/copy_catalog_v1.txt"
            ),
            name,
        )
    };
    let request = CopyCatalogRequest::decode(&unhex(wire("request"))).unwrap();
    let wrong_service = CopyCatalogRequest::new(
        AccountScope {
            service: [0; 32],
            ..request.scope()
        },
        None,
        2,
    )
    .unwrap();
    assert_eq!(
        records.list_copies(wrong_service).await,
        Err(RecordError::InvalidInput)
    );

    let page = exchange_record(
        &mut tls,
        wire("request"),
        &canonical_reply(wire("page")),
        records.list_copies(request),
    )
    .await
    .unwrap();
    assert_eq!(
        page.rows,
        [CopyCatalogRow {
            copy: UuidV4::from_bytes(unhex(COPY).try_into().unwrap()).unwrap(),
            state: CopyCatalogState::Active {
                tip: [0xdd; 32],
                devices: vec![(
                    UuidV4::from_bytes(unhex(DEVICE).try_into().unwrap()).unwrap(),
                    CopyDeviceStatus::Eligible
                )],
            },
        }]
    );

    let mut wrong_account = unhex(wire("page"));
    wrong_account[38] ^= 1;
    let oversize = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.situate.sync+cbor\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        MAX_COPY_CATALOG_BYTES + 1
    );
    for (response, error) in [
        (record_reply(&wrong_account), RecordError::ReadFailed),
        (oversize.into_bytes(), RecordError::ReadFailed),
        (b"HTTP/1.1 302 Found\r\nLocation: /v1/copies\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(), RecordError::ReadFailed),
        (b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(), RecordError::Rejected(StatusCode::FORBIDDEN)),
    ] {
        assert_eq!(exchange_record(&mut tls, wire("request"), &response, records.list_copies(request)).await, Err(error));
    }
}
